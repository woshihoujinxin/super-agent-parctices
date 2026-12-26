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
        ContentBlock, InitializeRequest, NewSessionRequest, PermissionOptionKind, PromptRequest,
        RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
        SelectedPermissionOutcome, SessionNotification, SessionUpdate,
        SetSessionConfigOptionRequest, TextContent, ToolCallStatus, ToolKind,
    },
};
use agent_client_protocol::{
    AcpAgent, AcpAgentConfig, Agent, Client, on_receive_notification, on_receive_request,
};
use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super_agent_contracts::{ToolTraceStep, new_id, now_iso};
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpRunResponse {
    pub run_id: String,
    pub agent: String,
    pub role: String,
    pub acp_session_id: Option<String>,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub stop_reason: Option<String>,
    pub output: String,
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
            default_timeout_ms: parse("BRIDGE_DEFAULT_TIMEOUT_MS", 600_000).clamp(1_000, 900_000),
            max_timeout_ms: parse("BRIDGE_MAX_TIMEOUT_MS", 900_000).clamp(1_000, 900_000),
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
    entries: Vec<ToolEntry>,
    index: HashMap<String, usize>,
    permission_grants: u32,
    permission_denials: u32,
    session_id: Option<String>,
    stop_reason: Option<String>,
    agent_name: Option<String>,
    agent_version: Option<String>,
    context_tokens: Option<u64>,
    context_window: Option<u64>,
    error: Option<String>,
}

impl Collector {
    fn on_notification(&mut self, notification: SessionNotification) {
        match notification.update {
            SessionUpdate::AgentMessageChunk(chunk) => {
                if let ContentBlock::Text(text) = chunk.content {
                    self.output.push_str(&text.text);
                }
            }
            SessionUpdate::AgentThoughtChunk(chunk) => {
                if let ContentBlock::Text(text) = chunk.content {
                    self.thought_chars += text.text.chars().count();
                }
            }
            SessionUpdate::ToolCall(tc) => {
                let id = tc.tool_call_id.0.to_string();
                let name = tc
                    .name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| tool_kind_label(&tc.kind));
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
            }
            SessionUpdate::ToolCallUpdate(update) => {
                let id = update.tool_call_id.0.to_string();
                let idx = self.index.get(&id).copied();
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
            }
            SessionUpdate::UsageUpdate(usage) => {
                self.context_tokens = Some(usage.used);
                self.context_window = Some(usage.size);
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
                    summary: truncate(&format!("{}{suffix}", entry.title), 180),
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
    let collector = Arc::new(Mutex::new(Collector::default()));
    let collector_notif = collector.clone();
    let collector_perm = collector.clone();
    let collector_closure = collector.clone();

    let config = AcpAgentConfig::new(&adapter.command)
        .args(adapter.args.clone())
        .envs(adapter.env.clone());
    let agent = AcpAgent::new(config);

    let prompt = req.prompt.clone();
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
                        collector_perm
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .permission_grants += 1;
                        let _ = responder.respond(RequestPermissionResponse::new(
                            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
                        ));
                        return Ok(());
                    }
                }
                collector_perm
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .permission_denials += 1;
                let _ = responder.respond(RequestPermissionResponse::new(
                    RequestPermissionOutcome::Cancelled,
                ));
                Ok(())
            },
            on_receive_request!(),
        )
        .connect_with(agent, move |connection: ConnectionTo<Agent>| async move {
            let c = collector_closure.clone();
            let result: agent_client_protocol::Result<()> = async {
                let init = connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                if let Some(info) = init.agent_info {
                    let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                    guard.agent_name = Some(info.name);
                    guard.agent_version = Some(info.version);
                }

                let new_session = connection
                    .send_request(NewSessionRequest::new(cwd.clone()))
                    .block_task()
                    .await?;
                let session_id = new_session.session_id;
                c.lock().unwrap_or_else(|e| e.into_inner()).session_id =
                    Some(session_id.0.to_string());

                if let Some(model) = model.as_deref() {
                    connection
                        .send_request(SetSessionConfigOptionRequest::new(
                            session_id.clone(),
                            "model",
                            model,
                        ))
                        .block_task()
                        .await?;
                }

                let prompt_response = connection
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task()
                    .await?;
                c.lock().unwrap_or_else(|e| e.into_inner()).stop_reason =
                    Some(stop_reason_label(prompt_response.stop_reason).to_string());
                Ok(())
            }
            .await;
            if let Err(err) = &result {
                let mut guard = c.lock().unwrap_or_else(|e| e.into_inner());
                if guard.error.is_none() {
                    guard.error = Some(format!("ACP error: {err}"));
                }
            }
            result
        });

    let outcome = tokio::time::timeout(Duration::from_millis(timeout_ms), connection).await;
    let duration_ms = started.elapsed().as_millis() as u64;
    match outcome {
        Err(_) => {
            let mut guard = collector.lock().unwrap_or_else(|e| e.into_inner());
            guard.error.get_or_insert_with(|| {
                format!("ACP run timed out after {timeout_ms} ms (agent process terminated)")
            });
        }
        Ok(Err(err)) => {
            let mut guard = collector.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .error
                .get_or_insert_with(|| format!("ACP connection failed: {err}"));
        }
        Ok(Ok(())) => {}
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
        agent_name: guard.agent_name.clone(),
        agent_version: guard.agent_version.clone(),
        stop_reason: guard.stop_reason.clone(),
        output: guard.output.clone(),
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

// ---------------------------------------------------------------------------
// HTTP service
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct AppState {
    pub agents: Arc<HashMap<String, AgentAdapter>>,
    pub default_agent: String,
    pub recent_runs: Arc<Mutex<VecDeque<RunRecord>>>,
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
        .route("/api/acp/runs", get(list_runs).post(create_run))
        .route("/api/acp/runs/{id}", get(get_run))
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
    let run_id = new_id("acp_run");
    match run_acp(&adapter, &req, &run_id, timeout_ms).await {
        Ok(resp) => {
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
}
