//! acp-bridge: our own Agent Client Protocol (ACP) client bridge.
//!
//! Spawns an ACP-compatible agent process (opencode first; other agents can be
//! added via `BRIDGE_AGENTS_CONFIG`), performs the ACP v1 handshake
//! (`initialize` → `session/new` → optional `session/set_config_option` →
//! `session/prompt`), auto-approves/denies `session/request_permission`
//! according to policy, collects streamed message chunks and tool call updates
//! as `ToolTraceStep`s, and exposes a small HTTP API for `acp-gateway`.
//!
//! Layer boundary: acp-gateway owns roles/prompts/workspaces/output contracts;
//! acp-bridge only knows how to talk ACP to an agent process.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::{
    ConnectionTo,
    schema::{
        ContentBlock, ImageContent, Implementation, InitializeRequest, ListSessionsRequest,
        LoadSessionRequest, NewSessionRequest, PermissionOptionKind, PromptRequest,
        RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
        ResumeSessionRequest, SelectedPermissionOutcome, SessionId, SessionNotification,
        SessionUpdate, SetSessionConfigOptionRequest, TextContent, ToolCallStatus, ToolKind,
    },
};

/// ACP initialize request carrying a non-empty client identity. Some agents
/// (e.g. Doubao CLI) reject initialize without `clientInfo.name`.
fn initialize_request() -> InitializeRequest {
    InitializeRequest::new(ProtocolVersion::V1).client_info(Implementation::new(
        "super-agent",
        env!("CARGO_PKG_VERSION"),
    ))
}
use agent_client_protocol::{
    AcpAgent, AcpAgentConfig, Agent, Client, on_receive_notification, on_receive_request,
};
use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use base64::Engine as _;
use super_agent_contracts::{Attachment, ToolTraceStep, new_id, now_iso};
use tokio::sync::Mutex as AsyncMutex;
use tower_http::cors::{Any, CorsLayer};

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpRunRequest {
    /// Agent adapter id; defaults to the bridge's default agent (`opencode`).
    #[serde(default)]
    pub agent: Option<String>,
    /// Role label for auditing (`planner`, `worker`, ...). Not sent to ACP.
    #[serde(default)]
    pub role: String,
    /// Working directory for the ACP session (must exist).
    pub cwd: String,
    pub prompt: String,
    /// Optional ACP session config option `model` value (agent-specific).
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// When false (e.g. planner), permission requests are denied instead of approved.
    #[serde(default)]
    pub auto_approve_permissions: Option<bool>,
    /// Optional caller-chosen run id (lets the gateway poll `/api/acp/live/{id}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Existing ACP session id to resume/load instead of creating a new session.
    /// When set, the agent must support `session/resume` or `session/load`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    /// When true (and no explicit session id is given), pick the most recently
    /// updated native session for this agent + cwd via `session/list` and resume it.
    #[serde(default)]
    pub auto_resume: Option<bool>,
    /// Optional user attachments (local file paths). Image attachments are sent
    /// as ACP `image` content blocks when the agent advertises that capability;
    /// otherwise the prompt already lists their workspace paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpRunResponse {
    pub run_id: String,
    pub agent: String,
    pub role: String,
    pub acp_session_id: Option<String>,
    /// Whether this run attached to an existing session instead of creating a new one.
    #[serde(default)]
    pub resumed: bool,
    /// `resume` (ACP session/resume) | `load` (ACP session/load) | None for new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_mode: Option<String>,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub stop_reason: Option<String>,
    pub output: String,
    /// Collected agent thinking/thought text (bounded tail), if the agent streams it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thought_text: String,
    pub thought_chars: usize,
    pub tool_calls: Vec<ToolTraceStep>,
    pub permission_grants: u32,
    pub permission_denials: u32,
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub model_requested: Option<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentAdapter {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub description: String,
}

impl AgentAdapter {
    pub fn is_available(&self) -> bool {
        if self.command.contains('/')
            || self.command.contains('\\')
            || Path::new(&self.command).is_absolute()
        {
            Path::new(&self.command).is_file()
        } else {
            find_in_path(&self.command).is_some()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_id: String,
    pub agent: String,
    pub role: String,
    pub cwd: String,
    pub status: String,
    pub acp_session_id: Option<String>,
    pub stop_reason: Option<String>,
    pub duration_ms: u64,
    pub output_chars: usize,
    pub tool_calls: usize,
    pub permissions_granted: u32,
    pub permissions_denied: u32,
    pub model: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
}

/// One live progress event forwarded to the web runtime view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveEvent {
    pub at: String,
    pub kind: String,
    pub text: String,
}

/// Live view of one tool call currently tracked by the bridge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveToolStep {
    pub tool: String,
    pub summary: String,
    /// `pending` | `in_progress` | `completed` | `failed`
    pub status: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// In-flight (or just-finished) ACP execution snapshot. Updated on every
/// `session/update` so the web UI can show what the agent is doing in real time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveRun {
    pub run_id: String,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    pub role: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `starting` | `running` | `done` | `error`
    pub status: String,
    pub started_at: String,
    pub updated_at: String,
    pub elapsed_ms: u64,
    #[serde(skip)]
    pub started: Option<Instant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    pub output_chars: usize,
    pub thought_chars: usize,
    /// Streaming agent thought/thinking text (bounded tail) for UI display.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thought_text: String,
    pub last_text: String,
    pub tool_steps: Vec<LiveToolStep>,
    pub tool_count: usize,
    pub active_tools: usize,
    pub permission_grants: u32,
    pub permission_denials: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Current human-readable activity, e.g. `调用工具 bash：运行测试`.
    pub activity: String,
    pub events: Vec<LiveEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl LiveRun {
    pub fn new(run_id: &str, adapter: &AgentAdapter, req: &AcpRunRequest) -> Self {
        let model = req
            .model
            .clone()
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());
        Self {
            run_id: run_id.to_string(),
            agent: adapter.id.clone(),
            agent_name: Some(adapter.name.clone()),
            agent_version: None,
            role: req.role.clone(),
            cwd: req.cwd.clone(),
            model,
            status: "starting".into(),
            started_at: now_iso(),
            updated_at: now_iso(),
            elapsed_ms: 0,
            started: Some(Instant::now()),
            acp_session_id: None,
            stop_reason: None,
            output_chars: 0,
            thought_chars: 0,
            thought_text: String::new(),
            last_text: String::new(),
            tool_steps: Vec::new(),
            tool_count: 0,
            active_tools: 0,
            permission_grants: 0,
            permission_denials: 0,
            context_tokens: None,
            context_window: None,
            activity: "启动 ACP 会话".into(),
            events: Vec::new(),
            error: None,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "starting" | "running")
    }

    pub fn touch(&mut self) {
        if let Some(started) = self.started {
            self.elapsed_ms = started.elapsed().as_millis() as u64;
        }
        if self.is_active() {
            self.updated_at = now_iso();
        }
    }

    /// Refresh elapsed time for read-only snapshots WITHOUT bumping
    /// `updated_at`: progress detectors rely on `updated_at` changing only on
    /// real agent activity, otherwise every poll looks like progress and idle
    /// timeouts never fire.
    pub fn refresh_elapsed(&mut self) {
        if self.is_active()
            && let Some(started) = self.started
        {
            self.elapsed_ms = started.elapsed().as_millis() as u64;
        }
    }

    pub fn push_event(&mut self, kind: &str, text: impl Into<String>) {
        self.events.push(LiveEvent {
            at: now_iso(),
            kind: kind.to_string(),
            text: truncate(&text.into(), 280),
        });
        while self.events.len() > 60 {
            self.events.remove(0);
        }
    }
}

fn tail_chars(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    text.chars().skip(total - max_chars).collect()
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub data_dir: PathBuf,
    pub default_agent: String,
    pub default_timeout_ms: u64,
    pub max_timeout_ms: u64,
    pub agents: Vec<AgentAdapter>,
}

impl Config {
    pub fn from_env() -> Self {
        let parse = |key: &str, default: u64| {
            std::env::var(key)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        let default_agent =
            std::env::var("BRIDGE_DEFAULT_AGENT").unwrap_or_else(|_| "opencode".into());
        let agents = load_agents_from_env();
        Self {
            bind: std::env::var("BRIDGE_BIND").unwrap_or_else(|_| "127.0.0.1:8086".into()),
            data_dir: PathBuf::from(
                std::env::var("BRIDGE_DATA_DIR")
                    .unwrap_or_else(|_| "projects/acp-bridge/artifacts/data".into()),
            ),
            default_agent,
            // Absolute wall-clock limit is only a safety net; healthy long
            // runs are governed by the gateway's progress/idle monitor. Keep
            // the cap high (24h) instead of the old hard 900s clamp.
            default_timeout_ms: parse("BRIDGE_DEFAULT_TIMEOUT_MS", 3_600_000)
                .clamp(1_000, 86_400_000),
            max_timeout_ms: parse("BRIDGE_MAX_TIMEOUT_MS", 86_400_000)
                .clamp(1_000, 86_400_000),
            agents,
        }
    }
}

/// Default adapter: opencode ACP, with Windows wrapper resolution.
pub fn default_opencode_adapter() -> AgentAdapter {
    let (command, args) = resolve_opencode_launch();
    AgentAdapter {
        id: "opencode".into(),
        name: "OpenCode".into(),
        command,
        args,
        env: BTreeMap::new(),
        description:
            "OpenCode ACP agent (`opencode acp`); supports model config option and tool calls."
                .into(),
    }
}

fn resolve_opencode_launch() -> (String, Vec<String>) {
    let mut args: Vec<String> = std::env::var("ACP_OPENCODE_ARGS")
        .ok()
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec!["acp".into()]);
    if let Ok(cmd) = std::env::var("ACP_OPENCODE_COMMAND")
        && !cmd.trim().is_empty()
    {
        return (cmd.trim().to_string(), args);
    }
    #[cfg(windows)]
    {
        if let Ok(path_var) = std::env::var("PATH") {
            for raw in path_var.split(';') {
                let dir = raw.trim().trim_matches('"');
                if dir.is_empty() {
                    continue;
                }
                let dir = Path::new(dir);
                let exe = dir.join("opencode.exe");
                if exe.is_file() {
                    return (exe.to_string_lossy().into_owned(), args);
                }
                let cmd = dir.join("opencode.cmd");
                if cmd.is_file() {
                    let bundled = dir
                        .join("node_modules")
                        .join("@opencode")
                        .join("cli")
                        .join("bin")
                        .join("opencode.exe");
                    if bundled.is_file() {
                        return (bundled.to_string_lossy().into_owned(), args);
                    }
                    let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
                    let mut wrapped = vec!["/C".to_string(), cmd.to_string_lossy().into_owned()];
                    wrapped.extend(args);
                    args = wrapped;
                    return (comspec, args);
                }
            }
        }
        ("opencode".into(), args)
    }
    #[cfg(not(windows))]
    {
        if let Some(found) = find_in_path("opencode") {
            return (found.to_string_lossy().into_owned(), args);
        }
        ("opencode".into(), args)
    }
}

fn load_agents_from_env() -> Vec<AgentAdapter> {
    if let Ok(path) = std::env::var("BRIDGE_AGENTS_CONFIG") {
        let path = path.trim();
        if !path.is_empty() {
            match std::fs::read_to_string(path) {
                Ok(text) => {
                    let parsed: Result<Vec<AgentAdapter>, _> =
                        serde_json::from_str(&text).or_else(|_| {
                            serde_json::from_str::<Value>(&text).and_then(|v| {
                                let list = v.get("agents").cloned().unwrap_or(Value::Null);
                                serde_json::from_value::<Vec<AgentAdapter>>(list)
                            })
                        });
                    match parsed {
                        Ok(mut list) if !list.is_empty() => {
                            // Resolve commands via PATH and wrap Windows `.cmd`/`.bat`
                            // shims (e.g. `dsh`, codex adapters installed via npm/pnpm)
                            // so registered adapters spawn reliably.
                            for adapter in &mut list {
                                normalize_adapter_launch(adapter);
                            }
                            return list;
                        }
                        Ok(_) => {
                            eprintln!("[acp-bridge] agents config is empty; using default opencode")
                        }
                        Err(err) => eprintln!(
                            "[acp-bridge] invalid agents config {path}: {err}; using default opencode"
                        ),
                    }
                }
                Err(err) => eprintln!("[acp-bridge] cannot read agents config {path}: {err}"),
            }
        }
    }
    vec![default_opencode_adapter()]
}

/// Resolve an adapter command against PATH and, on Windows, wrap `.cmd`/`.bat`
/// shims with `cmd.exe /C` (CreateProcess cannot start batch files directly).
/// Shared by `BRIDGE_AGENTS_CONFIG` loading so tools like `dsh` or ACP shims
/// can be registered by bare command name.
fn resolve_launch(command: &str, args: Vec<String>) -> (String, Vec<String>) {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return (command.to_string(), args);
    }
    let resolved = if Path::new(trimmed).is_file() {
        Some(PathBuf::from(trimmed))
    } else if !trimmed.contains('/') && !trimmed.contains('\\') {
        find_in_path(trimmed)
    } else {
        None
    };
    let Some(resolved) = resolved else {
        return (trimmed.to_string(), args);
    };
    #[cfg(windows)]
    {
        let ext = resolved
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "cmd" || ext == "bat" {
            let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
            let mut wrapped = vec!["/C".to_string(), resolved.to_string_lossy().into_owned()];
            wrapped.extend(args);
            return (comspec, wrapped);
        }
    }
    (resolved.to_string_lossy().into_owned(), args)
}

fn normalize_adapter_launch(adapter: &mut AgentAdapter) {
    let (command, args) = resolve_launch(&adapter.command, adapter.args.clone());
    adapter.command = command;
    adapter.args = args;
}

fn path_extensions() -> Vec<String> {
    #[cfg(windows)]
    {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        pathext
            .split(';')
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_lowercase())
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn find_in_path(program: &str) -> Option<PathBuf> {
    if Path::new(program).is_file() {
        return Some(PathBuf::from(program));
    }
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    {
        let exts = path_extensions();
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            // A bare name with an explicit extension (e.g. `codex-acp.cmd`) can
            // match directly. Extensionless files on Windows are usually Unix
            // shell shims (npm/pnpm `bin` scripts), not spawnable binaries, so
            // for bare names only PATHEXT candidates are considered.
            if Path::new(program).extension().is_some() {
                let direct = dir.join(program);
                if direct.is_file() {
                    return Some(direct);
                }
            }
            for ext in &exts {
                let candidate = dir.join(format!("{program}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let direct = dir.join(program);
            if direct.is_file() {
                return Some(direct);
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// ACP run
// ---------------------------------------------------------------------------

struct ToolEntry {
    name: String,
    title: String,
    status: ToolCallStatus,
    started: Instant,
    duration_ms: Option<u64>,
}

#[derive(Default)]
struct Collector {
    output: String,
    thought_chars: usize,
    thought_text: String,
    entries: Vec<ToolEntry>,
    index: HashMap<String, usize>,
    permission_grants: u32,
    permission_denials: u32,
    session_id: Option<String>,
    resumed: bool,
    resume_mode: Option<String>,
    suppress_updates: bool,
    load_session_supported: bool,
    resume_supported: bool,
    list_sessions_supported: bool,
    stop_reason: Option<String>,
    agent_name: Option<String>,
    agent_version: Option<String>,
    context_tokens: Option<u64>,
    context_window: Option<u64>,
    error: Option<String>,
    /// Optional shared live snapshot exposed by `/api/acp/live`.
    live: Option<Arc<Mutex<LiveRun>>>,
    activity: String,
}

impl Collector {
    /// Push the current collector state into the shared live snapshot.
    fn sync_live(&self) {
        let Some(live) = &self.live else { return };
        let mut guard = live.lock().unwrap_or_else(|e| e.into_inner());
        guard.agent_name = self
            .agent_name
            .clone()
            .or_else(|| guard.agent_name.clone());
        guard.agent_version = self
            .agent_version
            .clone()
            .or_else(|| guard.agent_version.clone());
        guard.acp_session_id = self.session_id.clone();
        guard.stop_reason = self.stop_reason.clone();
        guard.output_chars = self.output.chars().count();
        guard.thought_chars = self.thought_chars;
        guard.thought_text = self.thought_text.clone();
        guard.last_text = tail_chars(&self.output, 480);
        guard.tool_steps = self.live_tool_steps();
        guard.tool_count = guard.tool_steps.len();
        guard.active_tools = guard
            .tool_steps
            .iter()
            .filter(|step| matches!(step.status.as_str(), "in_progress" | "pending"))
            .count();
        guard.permission_grants = self.permission_grants;
        guard.permission_denials = self.permission_denials;
        guard.context_tokens = self.context_tokens;
        guard.context_window = self.context_window;
        guard.error = self.error.clone();
        if !self.activity.is_empty() {
            guard.activity = self.activity.clone();
        }
        if guard.is_active() {
            guard.status = "running".into();
        }
        guard.touch();
    }

    fn live_push_event(&mut self, kind: &str, text: impl Into<String>) {
        if let Some(live) = &self.live {
            let mut guard = live.lock().unwrap_or_else(|e| e.into_inner());
            guard.push_event(kind, text);
        }
    }

    fn live_tool_steps(&self) -> Vec<LiveToolStep> {
        self.entries
            .iter()
            .map(|entry| {
                let status = match entry.status {
                    ToolCallStatus::Pending => "pending",
                    ToolCallStatus::InProgress => "in_progress",
                    ToolCallStatus::Completed => "completed",
                    ToolCallStatus::Failed => "failed",
                    _ => "pending",
                };
                LiveToolStep {
                    tool: if entry.name.trim().is_empty() {
                        "tool".into()
                    } else {
                        entry.name.clone()
                    },
                    summary: truncate(&entry.title, 8000),
                    status: status.into(),
                    ok: matches!(entry.status, ToolCallStatus::Completed),
                    duration_ms: entry.duration_ms,
                }
            })
            .collect()
    }

    fn on_notification(&mut self, notification: SessionNotification) {
        if self.suppress_updates {
            return;
        }
        match notification.update {
            SessionUpdate::AgentMessageChunk(chunk) => {
                if let ContentBlock::Text(text) = chunk.content {
                    self.output.push_str(&text.text);
                    self.activity = "生成回复中".into();
                    self.sync_live();
                }
            }
            SessionUpdate::AgentThoughtChunk(chunk) => {
                if let ContentBlock::Text(text) = chunk.content {
                    self.thought_chars += text.text.chars().count();
                    self.thought_text.push_str(&text.text);
                    // Keep the live/UI copy bounded (tail of last 32K chars).
                    if self.thought_text.len() > 160 * 1024 {
                        self.thought_text = format!("…{}", tail_chars(&self.thought_text, 32_000));
                    }
                    self.activity = "思考中".into();
                    self.sync_live();
                }
            }
            SessionUpdate::ToolCall(tc) => {
                let id = tc.tool_call_id.0.to_string();
                let name = tc
                    .name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| tool_kind_label(&tc.kind));
                let label = format!("调用工具 {}：{}", name, truncate(&tc.title, 120));
                self.activity = label.clone();
                let entry = ToolEntry {
                    name,
                    title: tc.title,
                    status: tc.status,
                    started: Instant::now(),
                    duration_ms: None,
                };
                if let Some(idx) = self.index.get(&id).copied() {
                    self.entries[idx] = entry;
                } else {
                    self.index.insert(id, self.entries.len());
                    self.entries.push(entry);
                }
                self.live_push_event("tool_call", &label);
                self.sync_live();
            }
            SessionUpdate::ToolCallUpdate(update) => {
                let id = update.tool_call_id.0.to_string();
                let idx = self.index.get(&id).copied();
                let mut finished: Option<(String, bool)> = None;
                match idx {
                    Some(idx) => {
                        let entry = &mut self.entries[idx];
                        if let Some(title) = update.fields.title {
                            entry.title = title;
                        }
                        if let Some(name) = update.fields.name
                            && !name.trim().is_empty()
                        {
                            entry.name = name;
                        }
                        if let Some(kind) = update.fields.kind
                            && entry.name.is_empty()
                        {
                            entry.name = tool_kind_label(&kind);
                        }
                        if let Some(status) = update.fields.status {
                            entry.status = status;
                            if matches!(status, ToolCallStatus::Completed | ToolCallStatus::Failed)
                                && entry.duration_ms.is_none()
                            {
                                entry.duration_ms =
                                    Some(entry.started.elapsed().as_millis() as u64);
                                finished = Some((
                                    entry.name.clone(),
                                    matches!(entry.status, ToolCallStatus::Completed),
                                ));
                            }
                        }
                    }
                    None => {
                        let title = update
                            .fields
                            .title
                            .clone()
                            .unwrap_or_else(|| "tool call".into());
                        let name = update
                            .fields
                            .name
                            .clone()
                            .filter(|n| !n.trim().is_empty())
                            .or_else(|| update.fields.kind.as_ref().map(tool_kind_label))
                            .unwrap_or_else(|| "tool".into());
                        let entry = ToolEntry {
                            name,
                            title,
                            status: update.fields.status.unwrap_or(ToolCallStatus::InProgress),
                            started: Instant::now(),
                            duration_ms: None,
                        };
                        self.index.insert(id, self.entries.len());
                        self.entries.push(entry);
                    }
                }
                if let Some((name, ok)) = finished {
                    let text = if ok {
                        format!("工具 {} 执行完成", name)
                    } else {
                        format!("工具 {} 执行失败", name)
                    };
                    self.activity = text.clone();
                    self.live_push_event("tool_result", text);
                }
                self.sync_live();
            }
            SessionUpdate::UsageUpdate(usage) => {
                self.context_tokens = Some(usage.used);
                self.context_window = Some(usage.size);
                self.sync_live();
            }
            _ => {}
        }
    }

    fn trace(&self, total_ms: u64) -> Vec<ToolTraceStep> {
        self.entries
            .iter()
            .map(|entry| {
                let (ok, suffix) = match entry.status {
                    ToolCallStatus::Completed => (true, ""),
                    ToolCallStatus::Failed => (false, " (failed)"),
                    ToolCallStatus::Pending | ToolCallStatus::InProgress => {
                        (false, " (incomplete)")
                    }
                    _ => (false, ""),
                };
                ToolTraceStep {
                    tool: if entry.name.trim().is_empty() {
                        "tool".into()
                    } else {
                        entry.name.clone()
                    },
                    summary: truncate(&format!("{}{suffix}", entry.title), 8000),
                    ok,
                    duration_ms: entry.duration_ms.unwrap_or(total_ms),
                }
            })
            .collect()
    }
}

fn tool_kind_label(kind: &ToolKind) -> String {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Execute => "execute",
        ToolKind::Think => "think",
        ToolKind::Fetch => "fetch",
        ToolKind::SwitchMode => "switch_mode",
        _ => "tool",
    }
    .to_string()
}

fn stop_reason_label(reason: agent_client_protocol::v1::schema::StopReason) -> &'static str {
    use agent_client_protocol::v1::schema::StopReason;
    match reason {
        StopReason::EndTurn => "end_turn",
        StopReason::MaxTokens => "max_tokens",
        StopReason::MaxTurnRequests => "max_turn_requests",
        StopReason::Refusal => "refusal",
        StopReason::Cancelled => "cancelled",
        _ => "unknown",
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

/// Execute a single ACP prompt turn against `adapter` and return the collected result.
pub async fn run_acp(
    adapter: &AgentAdapter,
    req: &AcpRunRequest,
    run_id: &str,
    timeout_ms: u64,
) -> Result<AcpRunResponse, String> {
    run_acp_with_live(adapter, req, run_id, timeout_ms, None, None).await
}

/// Same as [`run_acp`], additionally mirroring progress into a shared
/// [`LiveRun`] snapshot on every ACP `session/update` event. `cancel` can be
/// notified by `POST /api/acp/runs/{id}/cancel` (e.g. gateway idle-timeout
/// monitor) to terminate the ACP connection/process early.
pub async fn run_acp_with_live(
    adapter: &AgentAdapter,
    req: &AcpRunRequest,
    run_id: &str,
    timeout_ms: u64,
    live: Option<Arc<Mutex<LiveRun>>>,
    cancel: Option<Arc<tokio::sync::Notify>>,
) -> Result<AcpRunResponse, String> {
    let cwd = PathBuf::from(req.cwd.trim());
    if !cwd.is_dir() {
        return Err(format!(
            "cwd does not exist or is not a directory: {}",
            req.cwd
        ));
    }
    if req.prompt.trim().is_empty() {
        return Err("prompt is empty".into());
    }
    if !adapter.is_available() {
        return Err(format!(
            "agent `{}` command is not available: {}",
            adapter.id, adapter.command
        ));
    }

    let auto_approve = req.auto_approve_permissions.unwrap_or(true);
    let collector = Arc::new(Mutex::new(Collector {
        live: live.clone(),
        ..Default::default()
    }));
    let collector_notif = collector.clone();
    let collector_perm = collector.clone();
    let collector_closure = collector.clone();

    let config = AcpAgentConfig::new(&adapter.command)
        .args(adapter.args.clone())
        .envs(adapter.env.clone());
    let agent = AcpAgent::new(config);

    let prompt = req.prompt.clone();
    let attachments = req.attachments.clone();
    let model = req
        .model
        .clone()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    let started = Instant::now();

    let connection = Client
        .v1()
        .name("super-agent-acp-bridge")
        .on_receive_notification(
            async move |notification: SessionNotification, _cx| {
                let mut guard = collector_notif.lock().unwrap_or_else(|e| e.into_inner());
                guard.on_notification(notification);
                Ok(())
            },
            on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _connection| {
                if auto_approve {
                    let option_id = [
                        PermissionOptionKind::AllowOnce,
                        PermissionOptionKind::AllowAlways,
                    ]
                    .iter()
                    .find_map(|kind| {
                        request
                            .options
                            .iter()
                            .find(|option| option.kind == *kind)
                            .map(|option| option.option_id.clone())
                    });
                    if let Some(id) = option_id {
                        {
                            let mut guard = collector_perm
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            guard.permission_grants += 1;
                            guard.activity = "已自动批准 agent 权限请求".into();
                            guard.live_push_event("permission", "已批准 agent 权限请求");
                            guard.sync_live();
                        }
                        let _ = responder.respond(RequestPermissionResponse::new(
                            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
                        ));
                        return Ok(());
                    }
                }
                {
                    let mut guard = collector_perm
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    guard.permission_denials += 1;
                    guard.live_push_event("permission", "已拒绝 agent 权限请求");
                    guard.sync_live();
                }
                let _ = responder.respond(RequestPermissionResponse::new(
                    RequestPermissionOutcome::Cancelled,
                ));
                Ok(())
            },
            on_receive_request!(),
        )
        .connect_with(agent, move |connection: ConnectionTo<Agent>| async move {
            let c = collector_closure.clone();
            let explicit_session = req.acp_session_id.clone();
            let auto_resume = req.auto_resume.unwrap_or(false);
            let cwd_for_session = cwd.clone();
            let result: agent_client_protocol::Result<()> = async {
                let init = connection
                    .send_request(initialize_request())
                    .block_task()
                    .await?;
                if let Some(info) = init.agent_info {
                    let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                    guard.agent_name = Some(info.name);
                    guard.agent_version = Some(info.version);
                    guard.sync_live();
                }
                let list_supported = init.agent_capabilities.session_capabilities.list.is_some();
                let resume_supported = init.agent_capabilities.session_capabilities.resume.is_some();
                let load_supported = init.agent_capabilities.load_session;
                let image_supported = init.agent_capabilities.prompt_capabilities.image;
                {
                    let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                    guard.list_sessions_supported = list_supported;
                    guard.resume_supported = resume_supported;
                    guard.load_session_supported = load_supported;
                    guard.sync_live();
                }

                // Decide whether to attach to an existing ACP session:
                // explicit `acp_session_id` wins; otherwise `auto_resume`
                // asks the agent for its latest session in this cwd.
                let mut target = explicit_session.clone();
                if target.is_none() && auto_resume && list_supported {
                    match connection
                        .send_request(ListSessionsRequest::new().cwd(cwd_for_session.clone()))
                        .block_task()
                        .await
                    {
                        Ok(list) => {
                            let mut sessions = list.sessions;
                            sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                            target = sessions
                                .into_iter()
                                .next()
                                .map(|session| session.session_id.0.to_string());
                        }
                        Err(err) => {
                            let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                            guard.live_push_event(
                                "session",
                                format!("查询历史会话失败，将创建新会话：{err}"),
                            );
                            guard.sync_live();
                        }
                    }
                }

                let mut attached: Option<(SessionId, &'static str)> = None;
                if let Some(target_id) = target.clone() {
                    let mut mode: Option<&'static str> = None;
                    if resume_supported {
                        match connection
                            .send_request(ResumeSessionRequest::new(
                                SessionId::from(target_id.clone()),
                                cwd_for_session.clone(),
                            ))
                            .block_task()
                            .await
                        {
                            Ok(_) => mode = Some("resume"),
                            Err(err) => {
                                if explicit_session.is_some() && !load_supported {
                                    let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                                    guard.error = Some(format!(
                                        "resume ACP session `{target_id}` failed: {err}"
                                    ));
                                    guard.activity = "ACP 会话恢复失败".into();
                                    guard.live_push_event(
                                        "error",
                                        format!("恢复 ACP 会话 `{target_id}` 失败：{err}"),
                                    );
                                    guard.sync_live();
                                    return Ok(());
                                }
                            }
                        }
                    }
                    if mode.is_none() && load_supported {
                        {
                            let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                            guard.suppress_updates = true;
                        }
                        let res = connection
                            .send_request(LoadSessionRequest::new(
                                SessionId::from(target_id.clone()),
                                cwd_for_session.clone(),
                            ))
                            .block_task()
                            .await;
                        {
                            let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                            guard.suppress_updates = false;
                        }
                        match res {
                            Ok(_) => mode = Some("load"),
                            Err(err) => {
                                if explicit_session.is_some() {
                                    let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                                    guard.error = Some(format!(
                                        "load ACP session `{target_id}` failed: {err}"
                                    ));
                                    guard.activity = "ACP 会话加载失败".into();
                                    guard.live_push_event(
                                        "error",
                                        format!("加载 ACP 会话 `{target_id}` 失败：{err}"),
                                    );
                                    guard.sync_live();
                                    return Ok(());
                                }
                            }
                        }
                    }
                    if let Some(mode) = mode {
                        attached = Some((SessionId::from(target_id.clone()), mode));
                    } else if explicit_session.is_some() {
                        let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                        guard.error = Some(format!(
                            "agent `{}` does not support resuming session `{target_id}` (no session/resume or session/load capability)",
                            adapter.id
                        ));
                        guard.activity = "ACP 会话不支持恢复".into();
                        guard.live_push_event(
                            "error",
                            format!("agent `{}` 不支持恢复已有会话", adapter.id),
                        );
                        guard.sync_live();
                        return Ok(());
                    }
                }

                let session_id = match attached {
                    Some((session_id, mode)) => {
                        let sid = session_id.0.to_string();
                        {
                            let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                            guard.session_id = Some(sid.clone());
                            guard.resumed = true;
                            guard.resume_mode = Some(mode.to_string());
                            guard.activity = format!("ACP 会话已恢复（{mode}）：{sid}");
                            guard.live_push_event(
                                "session",
                                format!("ACP 会话已恢复（{mode}）：{sid}"),
                            );
                            guard.sync_live();
                        }
                        session_id
                    }
                    None => {
                        let new_session = connection
                            .send_request(NewSessionRequest::new(cwd.clone()))
                            .block_task()
                            .await?;
                        let session_id = new_session.session_id;
                        {
                            let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                            guard.session_id = Some(session_id.0.to_string());
                            guard.activity = "ACP 会话已创建".into();
                            guard.live_push_event(
                                "session",
                                format!("ACP 会话已创建：{}", session_id.0),
                            );
                            guard.sync_live();
                        }
                        session_id
                    }
                };

                if let Some(model) = model.as_deref() {
                    {
                        let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                        guard.activity = format!("设置模型：{model}");
                        guard.live_push_event("model", format!("设置模型：{model}"));
                        guard.sync_live();
                    }
                    connection
                        .send_request(SetSessionConfigOptionRequest::new(
                            session_id.clone(),
                            "model",
                            model,
                        ))
                        .block_task()
                        .await?;
                }

                {
                    let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                    guard.activity = "已发送任务提示词，等待 agent 执行".into();
                    guard.live_push_event("prompt", "已发送任务提示词，等待 agent 执行");
                    guard.sync_live();
                }
                let mut prompt_blocks = vec![ContentBlock::Text(TextContent::new(prompt))];
                if image_supported {
                    const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
                    for att in &attachments {
                        let mime = att.media_type.trim().to_ascii_lowercase();
                        if !mime.starts_with("image/") {
                            continue;
                        }
                        let path = std::path::Path::new(&att.path);
                        let meta = match tokio::fs::metadata(path).await {
                            Ok(m) => m,
                            Err(_) => continue,
                        };
                        if meta.len() == 0 || meta.len() > MAX_IMAGE_BYTES {
                            continue;
                        }
                        let bytes = match tokio::fs::read(path).await {
                            Ok(b) => b,
                            Err(_) => continue,
                        };
                        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
                        prompt_blocks.push(ContentBlock::Image(ImageContent::new(data, mime)));
                    }
                }
                let prompt_response = connection
                    .send_request(PromptRequest::new(session_id, prompt_blocks))
                    .block_task()
                    .await?;
                {
                    let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                    guard.stop_reason =
                        Some(stop_reason_label(prompt_response.stop_reason).to_string());
                    guard.sync_live();
                }
                Ok(())
            }
            .await;
            if let Err(err) = &result {
                let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                if guard.error.is_none() {
                    guard.error = Some(format!("ACP error: {err}"));
                }
                guard.activity = "ACP 会话出错".into();
                guard.live_push_event("error", format!("ACP error: {err}"));
                guard.sync_live();
            }
            result
        });

    let cancel_fut = async {
        match &cancel {
            Some(notify) => notify.notified().await,
            None => std::future::pending::<()>().await,
        }
    };
    let outcome = tokio::select! {
        res = tokio::time::timeout(Duration::from_millis(timeout_ms), connection) => Some(res),
        _ = cancel_fut => None,
    };
    let duration_ms = started.elapsed().as_millis() as u64;
    match outcome {
        None => {
            let mut guard = collector.lock().unwrap_or_else(|e| e.into_inner());
            guard.error.get_or_insert_with(|| {
                "ACP run cancelled (cancel request / idle timeout; agent process terminated)"
                    .to_string()
            });
            guard.activity = "已取消（空闲超时 / 取消请求）".into();
            guard.live_push_event("cancel", "ACP 运行被取消（空闲超时 / 取消请求）");
            guard.sync_live();
        }
        Some(Err(_)) => {
            let mut guard = collector.lock().unwrap_or_else(|e| e.into_inner());
            guard.error.get_or_insert_with(|| {
                format!("ACP run timed out after {timeout_ms} ms (agent process terminated)")
            });
        }
        Some(Ok(Err(err))) => {
            let mut guard = collector.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .error
                .get_or_insert_with(|| format!("ACP connection failed: {err}"));
        }
        Some(Ok(Ok(()))) => {}
    }

    let guard = collector.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(err) = guard.error.clone() {
        return Err(err);
    }
    let tool_calls = guard.trace(duration_ms);
    Ok(AcpRunResponse {
        run_id: run_id.to_string(),
        agent: adapter.id.clone(),
        role: req.role.clone(),
        acp_session_id: guard.session_id.clone(),
        resumed: guard.resumed,
        resume_mode: guard.resume_mode.clone(),
        agent_name: guard.agent_name.clone(),
        agent_version: guard.agent_version.clone(),
        stop_reason: guard.stop_reason.clone(),
        output: guard.output.clone(),
        thought_text: tail_chars(&guard.thought_text, 32_000),
        thought_chars: guard.thought_chars,
        tool_calls,
        permission_grants: guard.permission_grants,
        permission_denials: guard.permission_denials,
        context_tokens: guard.context_tokens,
        context_window: guard.context_window,
        model_requested: req.model.clone().filter(|m| !m.trim().is_empty()),
        duration_ms,
    })
}

/// Session summary returned by `GET /api/acp/sessions`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSessionInfo {
    pub session_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// Ask an ACP agent for its sessions via `session/list` (no prompt is sent).
/// Only agents advertising the `session/list` capability support this.
pub async fn list_agent_sessions(
    adapter: &AgentAdapter,
    cwd: Option<&str>,
    timeout_ms: u64,
) -> Result<Vec<AgentSessionInfo>, String> {
    if !adapter.is_available() {
        return Err(format!(
            "agent `{}` command is not available: {}",
            adapter.id, adapter.command
        ));
    }
    let collected = Arc::new(Mutex::new(Vec::<AgentSessionInfo>::new()));
    let collected_closure = collected.clone();
    let cwd_filter = cwd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let config = AcpAgentConfig::new(&adapter.command)
        .args(adapter.args.clone())
        .envs(adapter.env.clone());
    let agent = AcpAgent::new(config);
    let connection = Client
        .v1()
        .name("super-agent-acp-bridge")
        .connect_with(agent, move |connection: ConnectionTo<Agent>| async move {
            let result: agent_client_protocol::Result<()> = async {
                let init = connection
                    .send_request(initialize_request())
                    .block_task()
                    .await?;
                if init.agent_capabilities.session_capabilities.list.is_none() {
                    let mut out = collected_closure.lock().unwrap_or_else(|e| e.into_inner());
                    *out = Vec::new();
                    return Ok(());
                }
                let mut request = ListSessionsRequest::new();
                if let Some(cwd) = cwd_filter.clone() {
                    request = request.cwd(cwd);
                }
                let response = connection.send_request(request).block_task().await?;
                let mut out = collected_closure.lock().unwrap_or_else(|e| e.into_inner());
                *out = response
                    .sessions
                    .into_iter()
                    .map(|session| AgentSessionInfo {
                        session_id: session.session_id.0.to_string(),
                        cwd: session.cwd.to_string_lossy().into_owned(),
                        title: session.title,
                        updated_at: session.updated_at,
                    })
                    .collect();
                Ok(())
            }
            .await;
            result
        });
    match tokio::time::timeout(Duration::from_millis(timeout_ms), connection).await {
        Ok(Ok(())) => {
            let out = collected.lock().unwrap_or_else(|e| e.into_inner()).clone();
            Ok(out)
        }
        Ok(Err(err)) => Err(format!("ACP session/list failed: {err}")),
        Err(_) => Err(format!(
            "ACP session/list timed out after {timeout_ms} ms"
        )),
    }
}

// ---------------------------------------------------------------------------
// HTTP service
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct AppState {
    pub agents: Arc<HashMap<String, AgentAdapter>>,
    pub default_agent: String,
    pub recent_runs: Arc<Mutex<VecDeque<RunRecord>>>,
    /// Live snapshots (active + recently finished) exposed by `/api/acp/live`.
    pub live_runs: Arc<Mutex<VecDeque<Arc<Mutex<LiveRun>>>>>,
    /// Cancellation signals for active runs (`POST /api/acp/runs/{id}/cancel`).
    pub active_cancels: Arc<Mutex<HashMap<String, Arc<tokio::sync::Notify>>>>,
    pub data_dir: PathBuf,
    pub default_timeout_ms: u64,
    pub max_timeout_ms: u64,
    write_lock: Arc<AsyncMutex<()>>,
}

impl AppState {
    pub fn from_config(config: Config) -> Self {
        let mut agents = HashMap::new();
        for agent in config.agents {
            agents.insert(agent.id.clone(), agent);
        }
        Self {
            agents: Arc::new(agents),
            default_agent: config.default_agent,
            recent_runs: Arc::new(Mutex::new(VecDeque::new())),
            live_runs: Arc::new(Mutex::new(VecDeque::new())),
            active_cancels: Arc::new(Mutex::new(HashMap::new())),
            data_dir: config.data_dir,
            default_timeout_ms: config.default_timeout_ms,
            max_timeout_ms: config.max_timeout_ms,
            write_lock: Arc::new(AsyncMutex::new(())),
        }
    }

    pub fn with_agents(agents: Vec<AgentAdapter>, default_agent: &str, data_dir: PathBuf) -> Self {
        Self::from_config(Config {
            bind: "127.0.0.1:0".into(),
            data_dir,
            default_agent: default_agent.to_string(),
            default_timeout_ms: 15_000,
            max_timeout_ms: 60_000,
            agents,
        })
    }

    async fn record_run(&self, record: RunRecord) {
        {
            let mut recent = self.recent_runs.lock().unwrap_or_else(|e| e.into_inner());
            recent.push_front(record.clone());
            while recent.len() > 100 {
                recent.pop_back();
            }
        }
        let _guard = self.write_lock.lock().await;
        tokio::fs::create_dir_all(&self.data_dir).await.ok();
        let mut line = serde_json::to_string(&record).unwrap_or_else(|_| "{}".into());
        line.push('\n');
        if let Ok(mut file) = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.data_dir.join("runs.jsonl"))
            .await
        {
            use tokio::io::AsyncWriteExt;
            let _ = file.write_all(line.as_bytes()).await;
        }
    }
}

pub fn app(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);
    Router::new()
        .route("/health", get(health))
        .route("/api/agents", get(list_agents))
        .route("/api/acp/sessions", get(list_sessions))
        .route("/api/acp/runs", get(list_runs).post(create_run))
        .route("/api/acp/runs/{id}", get(get_run))
        .route("/api/acp/live", get(list_live))
        .route("/api/acp/live/{id}", get(get_live))
        .route("/api/acp/runs/{id}/cancel", axum::routing::post(cancel_run))
        .layer(cors)
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    let recent = state.recent_runs.lock().map(|r| r.len()).unwrap_or(0);
    Json(json!({
        "status": "ok",
        "service": "acp-bridge",
        "default_agent": state.default_agent,
        "agents": state.agents.len(),
        "recent_runs": recent,
    }))
}

async fn list_agents(State(state): State<AppState>) -> Json<Value> {
    let mut agents: Vec<&AgentAdapter> = state.agents.values().collect();
    agents.sort_by(|a, b| a.id.cmp(&b.id));
    let list: Vec<Value> = agents
        .into_iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "description": a.description,
                "command": a.command,
                "args": a.args,
                "available": a.is_available(),
                "is_default": a.id == state.default_agent,
            })
        })
        .collect();
    Json(json!({ "default_agent": state.default_agent, "agents": list }))
}

async fn list_sessions(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let agent_id = params
        .get("agent")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| state.default_agent.clone());
    let Some(adapter) = state.agents.get(&agent_id).cloned() else {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("unknown ACP agent `{agent_id}`"),
        ));
    };
    let cwd = params.get("cwd").map(String::as_str);
    let sessions = list_agent_sessions(&adapter, cwd, 20_000)
        .await
        .map_err(|err| api_error(StatusCode::BAD_GATEWAY, err))?;
    Ok(Json(json!({
        "agent": agent_id,
        "cwd": cwd,
        "sessions": sessions,
    })))
}

async fn create_run(
    State(state): State<AppState>,
    Json(req): Json<AcpRunRequest>,
) -> Result<Json<AcpRunResponse>, (StatusCode, Json<Value>)> {
    let agent_id = req
        .agent
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.default_agent.clone());
    let Some(adapter) = state.agents.get(&agent_id).cloned() else {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("unknown ACP agent `{agent_id}`; available: {}", {
                let mut ids: Vec<&String> = state.agents.keys().collect();
                ids.sort();
                ids.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
        ));
    };
    let timeout_ms = req
        .timeout_ms
        .unwrap_or(state.default_timeout_ms)
        .clamp(1_000, state.max_timeout_ms);
    let run_id = req
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| new_id("acp_run"));
    let live = Arc::new(Mutex::new(LiveRun::new(&run_id, &adapter, &req)));
    let cancel = Arc::new(tokio::sync::Notify::new());
    {
        let mut runs = state
            .live_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        runs.push_front(live.clone());
        while runs.len() > 40 {
            runs.pop_back();
        }
    }
    state
        .active_cancels
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(run_id.clone(), cancel.clone());
    let outcome = run_acp_with_live(
        &adapter,
        &req,
        &run_id,
        timeout_ms,
        Some(live.clone()),
        Some(cancel),
    )
    .await;
    state
        .active_cancels
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&run_id);
    match outcome {
        Ok(resp) => {
            finish_live_done(&live, &resp);
            state
                .record_run(RunRecord {
                    run_id: run_id.clone(),
                    agent: agent_id,
                    role: req.role.clone(),
                    cwd: req.cwd.clone(),
                    status: "done".into(),
                    acp_session_id: resp.acp_session_id.clone(),
                    stop_reason: resp.stop_reason.clone(),
                    duration_ms: resp.duration_ms,
                    output_chars: resp.output.chars().count(),
                    tool_calls: resp.tool_calls.len(),
                    permissions_granted: resp.permission_grants,
                    permissions_denied: resp.permission_denials,
                    model: resp.model_requested.clone(),
                    error: None,
                    created_at: now_iso(),
                })
                .await;
            Ok(Json(resp))
        }
        Err(err) => {
            finish_live_error(&live, &err);
            state
                .record_run(RunRecord {
                    run_id: run_id.clone(),
                    agent: agent_id,
                    role: req.role.clone(),
                    cwd: req.cwd.clone(),
                    status: "error".into(),
                    acp_session_id: None,
                    stop_reason: None,
                    duration_ms: 0,
                    output_chars: 0,
                    tool_calls: 0,
                    permissions_granted: 0,
                    permissions_denied: 0,
                    model: req.model.clone(),
                    error: Some(err.clone()),
                    created_at: now_iso(),
                })
                .await;
            Err(api_error(StatusCode::BAD_GATEWAY, err))
        }
    }
}

fn finish_live_done(live: &Arc<Mutex<LiveRun>>, resp: &AcpRunResponse) {
    let mut guard = live.lock().unwrap_or_else(|e| e.into_inner());
    guard.status = "done".into();
    guard.agent_name = resp.agent_name.clone().or_else(|| guard.agent_name.clone());
    guard.agent_version = resp.agent_version.clone().or_else(|| guard.agent_version.clone());
    guard.acp_session_id = resp.acp_session_id.clone();
    guard.stop_reason = resp.stop_reason.clone();
    guard.elapsed_ms = resp.duration_ms;
    guard.output_chars = resp.output.chars().count();
    guard.thought_chars = resp.thought_chars;
    if !resp.thought_text.is_empty() {
        guard.thought_text = resp.thought_text.clone();
    }
    guard.last_text = tail_chars(&resp.output, 480);
    guard.tool_steps = resp
        .tool_calls
        .iter()
        .map(|step| LiveToolStep {
            tool: step.tool.clone(),
            summary: step.summary.clone(),
            status: if step.ok { "completed" } else { "failed" }.into(),
            ok: step.ok,
            duration_ms: Some(step.duration_ms),
        })
        .collect();
    guard.tool_count = guard.tool_steps.len();
    guard.active_tools = 0;
    guard.permission_grants = resp.permission_grants;
    guard.permission_denials = resp.permission_denials;
    guard.context_tokens = resp.context_tokens;
    guard.context_window = resp.context_window;
    guard.activity = "执行完成".into();
    guard.error = None;
    guard.updated_at = now_iso();
    let tool_count = guard.tool_count;
    guard.push_event(
        "done",
        format!(
            "ACP 运行完成（{tool_count} 次工具调用，{} ms）",
            resp.duration_ms
        ),
    );
}

fn finish_live_error(live: &Arc<Mutex<LiveRun>>, err: &str) {
    let mut guard = live.lock().unwrap_or_else(|e| e.into_inner());
    guard.status = "error".into();
    guard.error = Some(err.to_string());
    guard.activity = "执行失败".into();
    guard.touch();
    guard.updated_at = now_iso();
    guard.push_event("error", err.to_string());
}

fn snapshot_live(runs: &Arc<Mutex<VecDeque<Arc<Mutex<LiveRun>>>>>) -> Vec<LiveRun> {
    let guard = runs.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .iter()
        .map(|live| {
            let mut run = live.lock().unwrap_or_else(|e| e.into_inner());
            run.refresh_elapsed();
            run.clone()
        })
        .collect()
}

/// Cancel an active run (gateway idle/progress monitor or explicit cancel).
async fn cancel_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Json<Value> {
    let notify = state
        .active_cancels
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned();
    match notify {
        Some(notify) => {
            notify.notify_one();
            Json(json!({ "run_id": id, "cancelled": true }))
        }
        None => Json(json!({ "run_id": id, "cancelled": false, "detail": "run is not active" })),
    }
}

async fn list_live(State(state): State<AppState>) -> Json<Value> {
    let entries = snapshot_live(&state.live_runs);
    let active = entries.iter().filter(|run| run.is_active()).count();
    Json(json!({ "runs": entries, "active": active }))
}

async fn get_live(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<LiveRun>, (StatusCode, Json<Value>)> {
    let entries = snapshot_live(&state.live_runs);
    match entries.into_iter().find(|run| run.run_id == id) {
        Some(run) => Ok(Json(run)),
        None => Err(api_error(
            StatusCode::NOT_FOUND,
            format!("live run {id} not found"),
        )),
    }
}

async fn list_runs(State(state): State<AppState>) -> Json<Value> {
    let runs: Vec<RunRecord> = state
        .recent_runs
        .lock()
        .map(|r| r.iter().cloned().collect())
        .unwrap_or_default();
    Json(json!({ "runs": runs }))
}

async fn get_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<RunRecord>, (StatusCode, Json<Value>)> {
    let found = state
        .recent_runs
        .lock()
        .ok()
        .and_then(|r| r.iter().find(|rec| rec.run_id == id).cloned());
    match found {
        Some(rec) => Ok(Json(rec)),
        None => Err(api_error(
            StatusCode::NOT_FOUND,
            format!("run {id} not found in recent memory"),
        )),
    }
}

fn api_error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message.into() })))
}

pub async fn bind_and_serve(bind: &str, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let agents: Vec<String> = {
        let mut ids: Vec<String> = state
            .agents
            .values()
            .map(|a| {
                format!(
                    "{}={} ({})",
                    a.id,
                    a.command,
                    if a.is_available() {
                        "available"
                    } else {
                        "missing"
                    }
                )
            })
            .collect();
        ids.sort();
        ids
    };
    println!(
        "[acp-bridge] listening on http://{bind}; agents: {}",
        agents.join(", ")
    );
    axum::serve(listener, app(state)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn mock_adapter() -> AgentAdapter {
        AgentAdapter {
            id: "mock".into(),
            name: "Mock ACP Agent".into(),
            command: "node".into(),
            args: vec![format!(
                "{}/tests/fixtures/mock_acp_agent.mjs",
                env!("CARGO_MANIFEST_DIR")
            )],
            env: BTreeMap::new(),
            description: "fixture for tests".into(),
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("acp-bridge-{tag}-{}", new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn run_acp_streams_output_auto_approves_permission_and_maps_tools() {
        let adapter = mock_adapter();
        let cwd = temp_dir("run");
        let req = AcpRunRequest {
            agent: None,
            role: "planner".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: "say hello".into(),
            model: Some("mock/model-x".into()),
            timeout_ms: None,
            auto_approve_permissions: Some(true),
            run_id: None,
            acp_session_id: None,
            auto_resume: None,
            attachments: vec![],
        };
        let resp = run_acp(&adapter, &req, "acp_run_test", 10_000)
            .await
            .unwrap();
        assert_eq!(resp.acp_session_id.as_deref(), Some("ses_mock_1"));
        assert_eq!(resp.agent_name.as_deref(), Some("Mock ACP Agent"));
        assert_eq!(resp.agent_version.as_deref(), Some("0.1.0"));
        assert_eq!(resp.stop_reason.as_deref(), Some("end_turn"));
        assert!(resp.output.contains("mock says:"), "output={}", resp.output);
        assert!(
            resp.output
                .contains("done permission=selected model=mock/model-x"),
            "output={}",
            resp.output
        );
        assert!(
            resp.output.contains("permission=selected"),
            "output={}",
            resp.output
        );
        assert_eq!(resp.permission_grants, 1);
        assert_eq!(resp.permission_denials, 0);
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].tool, "bash");
        assert_eq!(resp.tool_calls[0].summary, "Run node test.js");
        assert!(resp.tool_calls[0].ok);
        assert_eq!(resp.model_requested.as_deref(), Some("mock/model-x"));
    }

    #[tokio::test]
    async fn deny_policy_cancels_permission_requests() {
        let adapter = mock_adapter();
        let cwd = temp_dir("deny");
        let req = AcpRunRequest {
            agent: None,
            role: "planner".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: "say hello".into(),
            model: None,
            timeout_ms: None,
            auto_approve_permissions: Some(false),
            run_id: None,
            acp_session_id: None,
            auto_resume: None,
            attachments: vec![],
        };
        let resp = run_acp(&adapter, &req, "acp_run_deny", 10_000)
            .await
            .unwrap();
        assert_eq!(resp.permission_grants, 0);
        assert_eq!(resp.permission_denials, 1);
        assert!(
            resp.output.contains("permission=cancelled"),
            "output={}",
            resp.output
        );
    }

    #[tokio::test]
    async fn hanging_agent_times_out_and_kills_process() {
        let adapter = mock_adapter();
        let cwd = temp_dir("hang");
        let req = AcpRunRequest {
            agent: None,
            role: "worker".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: "HANG".into(),
            model: None,
            timeout_ms: None,
            auto_approve_permissions: Some(true),
            run_id: None,
            acp_session_id: None,
            auto_resume: None,
            attachments: vec![],
        };
        let started = Instant::now();
        let err = run_acp(&adapter, &req, "acp_run_hang", 900)
            .await
            .unwrap_err();
        assert!(err.contains("timed out"), "err={err}");
        assert!(
            started.elapsed().as_secs() < 8,
            "took too long: {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn http_api_runs_agent_and_records_run() {
        let data_dir = temp_dir("api");
        let state = AppState::with_agents(vec![mock_adapter()], "mock", data_dir.clone());
        let app = app(state);
        let cwd = temp_dir("api-cwd");
        let body = json!({
            "role": "worker",
            "cwd": cwd.to_string_lossy(),
            "prompt": "write something",
            "timeout_ms": 15000
        });
        let resp = app
            .clone()
            .oneshot(
                Request::post("/api/acp/runs")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["agent"], "mock");
        assert_eq!(json["stop_reason"], "end_turn");
        assert_eq!(json["tool_calls"][0]["tool"], "bash");
        assert!(json["run_id"].as_str().unwrap().starts_with("acp_run_"));
        assert!(json["output"].as_str().unwrap().contains("mock says:"));

        let live = app
            .clone()
            .oneshot(Request::get("/api/acp/live").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(live.status(), StatusCode::OK);
        let live_json: Value =
            serde_json::from_slice(&live.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(live_json["runs"].as_array().unwrap().len(), 1);
        assert_eq!(live_json["runs"][0]["status"], "done");
        assert_eq!(live_json["runs"][0]["tool_count"], 1);
        assert_eq!(live_json["runs"][0]["tool_steps"][0]["tool"], "bash");
        assert!(
            live_json["runs"][0]["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|evt| evt["kind"] == "done")
        );

        let runs = app
            .oneshot(Request::get("/api/acp/runs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let runs_json: Value =
            serde_json::from_slice(&runs.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(runs_json["runs"].as_array().unwrap().len(), 1);
        assert_eq!(runs_json["runs"][0]["role"], "worker");
        assert!(data_dir.join("runs.jsonl").exists());
    }

    #[tokio::test]
    async fn http_cancel_stops_active_run_quickly() {
        let data_dir = std::env::temp_dir().join(format!("acp-bridge-cancel-{}", new_id("t")));
        let state = AppState::with_agents(vec![mock_adapter()], "mock", data_dir);
        let app = app(state);
        let cwd = temp_dir("cancel-cwd");
        let body = json!({
            "agent": "mock",
            "role": "worker",
            "cwd": cwd.to_string_lossy(),
            "prompt": "HANG",
            "timeout_ms": 60000,
            "run_id": "acp_run_cancel_test",
            "auto_approve_permissions": true
        });
        let run_app = app.clone();
        let run_task = tokio::spawn(async move {
            let resp = run_app
                .oneshot(
                    Request::post("/api/acp/runs")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            (
                resp.status(),
                resp.into_body().collect().await.unwrap().to_bytes(),
            )
        });
        // Wait until the handler registered the active run.
        let mut active = false;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let live = app
                .clone()
                .oneshot(Request::get("/api/acp/live").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let json: Value = serde_json::from_slice(
                &live.into_body().collect().await.unwrap().to_bytes(),
            )
            .unwrap();
            if json["active"].as_u64().unwrap_or(0) >= 1 {
                active = true;
                break;
            }
        }
        assert!(active, "run should be active before cancel");
        let cancel = app
            .oneshot(
                Request::post("/api/acp/runs/acp_run_cancel_test/cancel")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cancel.status(), StatusCode::OK);
        let cancel_json: Value =
            serde_json::from_slice(&cancel.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(cancel_json["cancelled"], true);

        let (status, bytes) = tokio::time::timeout(std::time::Duration::from_secs(5), run_task)
            .await
            .expect("cancelled run must finish promptly")
            .unwrap();
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("cancelled"), "body={text}");
    }

    #[test]
    fn resolve_launch_normalizes_path_and_wraps_windows_batch_shims() {
        // Bare command name resolved from PATH (`node` exists in test env).
        let (node_cmd, node_args) = resolve_launch("node", vec!["-v".into()]);
        assert!(
            Path::new(&node_cmd).is_file(),
            "node should resolve to a real executable: {node_cmd}"
        );
        assert_eq!(node_args, vec!["-v".to_string()]);

        // Explicit .cmd shim: on Windows wrap with cmd.exe /C, elsewhere keep path.
        let dir = temp_dir("shim");
        let shim = dir.join("fake-agent.cmd");
        std::fs::write(&shim, "@echo off\r\n").unwrap();
        let (cmd, args) =
            resolve_launch(&shim.to_string_lossy(), vec!["acp".into(), "--flag".into()]);
        #[cfg(windows)]
        {
            assert!(
                cmd.to_ascii_lowercase().ends_with("cmd.exe"),
                "expected ComSpec, got {cmd}"
            );
            assert_eq!(args[0], "/C");
            assert_eq!(args[1], shim.to_string_lossy());
            assert_eq!(&args[2..], ["acp", "--flag"]);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(cmd, shim.to_string_lossy());
            assert_eq!(args, vec!["acp".to_string(), "--flag".to_string()]);
        }
    }

    #[tokio::test]
    async fn resume_existing_session_by_id_and_auto_resume_latest() {
        let adapter = mock_adapter();
        let cwd = temp_dir("resume");
        let base = AcpRunRequest {
            agent: None,
            role: "worker".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: "continue".into(),
            model: None,
            timeout_ms: None,
            auto_approve_permissions: Some(true),
            run_id: None,
            acp_session_id: None,
            auto_resume: None,
            attachments: vec![],
        };
        let first = run_acp(&adapter, &base, "acp_new", 10_000).await.unwrap();
        assert_eq!(first.acp_session_id.as_deref(), Some("ses_mock_1"));
        assert!(!first.resumed);
        assert!(first.resume_mode.is_none());

        let mut explicit = base.clone();
        explicit.acp_session_id = Some("ses_mock_1".into());
        let resumed = run_acp(&adapter, &explicit, "acp_resume", 10_000)
            .await
            .unwrap();
        assert_eq!(resumed.acp_session_id.as_deref(), Some("ses_mock_1"));
        assert!(resumed.resumed);
        assert_eq!(resumed.resume_mode.as_deref(), Some("resume"));
        assert!(!resumed.output.contains("REPLAYED_OLD_OUTPUT"));
        assert!(resumed.output.contains("mock says:"));

        let mut auto = base.clone();
        auto.auto_resume = Some(true);
        let auto_resp = run_acp(&adapter, &auto, "acp_auto", 10_000).await.unwrap();
        assert_eq!(auto_resp.acp_session_id.as_deref(), Some("ses_mock_1"));
        assert!(auto_resp.resumed);
        assert_eq!(auto_resp.resume_mode.as_deref(), Some("resume"));

        let sessions = list_agent_sessions(&adapter, Some(&base.cwd), 10_000)
            .await
            .unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "ses_mock_1");
        assert_eq!(sessions[0].title.as_deref(), Some("Mock session"));
    }

    #[tokio::test]
    async fn session_load_replay_is_suppressed_when_resume_is_unavailable() {
        let mut adapter = mock_adapter();
        adapter.env.insert("MOCK_ACP_NO_RESUME".into(), "1".into());
        let cwd = temp_dir("load");
        let req = AcpRunRequest {
            agent: None,
            role: "worker".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: "continue".into(),
            model: None,
            timeout_ms: None,
            auto_approve_permissions: Some(true),
            run_id: None,
            acp_session_id: Some("ses_mock_1".into()),
            auto_resume: None,
            attachments: vec![],
        };
        let resp = run_acp(&adapter, &req, "acp_load", 10_000).await.unwrap();
        assert_eq!(resp.acp_session_id.as_deref(), Some("ses_mock_1"));
        assert!(resp.resumed);
        assert_eq!(resp.resume_mode.as_deref(), Some("load"));
        assert!(
            !resp.output.contains("REPLAYED_OLD_OUTPUT"),
            "history replay must not leak into output: {}",
            resp.output
        );
        assert!(resp.output.contains("mock says:"));
    }

    #[tokio::test]
    async fn http_session_list_endpoint() {
        let data_dir = temp_dir("sessions-api");
        let state = AppState::with_agents(vec![mock_adapter()], "mock", data_dir);
        let app = app(state);
        let cwd = temp_dir("sessions-cwd");
        let url = format!(
            "/api/acp/sessions?agent=mock&cwd={}",
            cwd.to_string_lossy().replace('\\', "%5C")
        );
        let resp = app
            .oneshot(Request::get(url).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(json["agent"], "mock");
        assert_eq!(json["sessions"][0]["session_id"], "ses_mock_1");
    }
}
