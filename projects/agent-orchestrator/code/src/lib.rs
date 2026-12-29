//! Agent orchestrator microservice.
//!
//! Application layer over the Agent abstraction: planner and worker are both
//! first-class agents (`AgentDefinition`) executed through `AgentRegistry` /
//! `AgentJob`; the only execution backend wired here is `acp-agent` (ACP
//! driver `acp-gateway` + `acp-bridge` + local ACP agent process).
//!
//! Besides DAG scheduling and human acceptance, the orchestrator owns the
//! shared context board (`contexts.json` + per-root snapshots) written by
//! humans, the planner agent and worker agents. The gateway injects that board
//! into agent prompts and `AGENT_CONTEXT.md`.

pub mod agents;
pub mod context_board;
pub mod domain;
pub mod engine;
pub mod experience;
mod planner;
pub mod workitems;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super_agent_agent::AgentRegistry;
use super_agent_contracts::{
    ActionResult, AgentAction, AgentTrigger, ContextEntry, TriggerResponse, now_iso,
};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex, RwLock},
};
use tower_http::cors::{Any, CorsLayer};

use crate::agents::AgentCatalog;
use crate::domain::{NodeStatus, RootState, RootWork};

#[derive(Debug, Clone)]
pub struct Config {
    pub im_url: String,
    pub artifact_url: String,
    /// ACP driver gateway base URL. `off`/`none`/`0`/empty disables ACP (the
    /// service then has no executable Agent at all).
    pub acp_gateway_url: Option<String>,
    /// Work item (工单) component. Empty env value disables ticket sync.
    pub workitem_url: Option<String>,
    /// Planner Agent ACP adapter id (`PLANNER_AGENT`, default `opencode`).
    pub planner_agent: String,
    pub planner_model: Option<String>,
    pub planner_instructions: Option<String>,
    /// Worker Agent ACP adapter id (`WORKER_AGENT`, default `opencode`).
    pub worker_agent: String,
    pub worker_model: Option<String>,
    pub worker_instructions: Option<String>,
    /// Explicit default Agent execution binding (`AGENT_DEFAULT`, e.g.
    /// `acp:opencode`); `None` derives `acp:<WORKER_AGENT>`.
    pub default_agent: Option<String>,
    /// Explicit fallback chain (`AGENT_FALLBACKS`) among registered agents.
    pub agent_fallbacks: Option<Vec<String>>,
    /// Optional JSON file registering additional ACP agents (`ACP_AGENTS_CONFIG`).
    pub agent_config: Option<PathBuf>,
    pub max_attempts: u32,
    pub retry_delay_ms: u64,
    pub sweep_interval_ms: u64,
    /// Experience library service base URL (`EXPERIENCE_URL`; unset disables
    /// retrieval + capture gracefully).
    pub experience_url: Option<String>,
    pub experience_top_k: usize,
    pub experience_timeout_ms: u64,
}

impl Config {
    pub fn from_env() -> Self {
        let parse = |key: &str, default: u64| {
            std::env::var(key)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        let nonempty = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let enabled = |raw: String| {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("off")
                || trimmed.eq_ignore_ascii_case("none")
                || trimmed == "0"
            {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let acp_gateway_url = enabled(
            std::env::var("ACP_GATEWAY_URL").unwrap_or_else(|_| "http://127.0.0.1:8085".into()),
        );
        let workitem_url = enabled(
            std::env::var("WORKITEM_URL").unwrap_or_else(|_| "http://127.0.0.1:8087".into()),
        );
        let agent_fallbacks = std::env::var("AGENT_FALLBACKS")
            .ok()
            .map(|raw| agents::parse_agent_list(&raw));
        let agent_config = nonempty("ACP_AGENTS_CONFIG").map(PathBuf::from);
        Self {
            im_url: std::env::var("IM_URL").unwrap_or_else(|_| "http://127.0.0.1:8081".into()),
            artifact_url: std::env::var("ARTIFACT_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8084".into()),
            acp_gateway_url,
            workitem_url,
            planner_agent: nonempty("PLANNER_AGENT")
                .unwrap_or_else(|| agents::DEFAULT_ACP_AGENT.into()),
            planner_model: nonempty("ACP_PLANNER_MODEL"),
            planner_instructions: nonempty("PLANNER_INSTRUCTIONS"),
            worker_agent: nonempty("WORKER_AGENT")
                .unwrap_or_else(|| agents::DEFAULT_ACP_AGENT.into()),
            worker_model: nonempty("ACP_WORKER_MODEL"),
            worker_instructions: nonempty("WORKER_INSTRUCTIONS"),
            default_agent: nonempty("AGENT_DEFAULT"),
            agent_fallbacks,
            agent_config,
            max_attempts: parse("ORCH_MAX_ATTEMPTS", 3).max(1) as u32,
            retry_delay_ms: parse("ORCH_RETRY_DELAY_MS", 400),
            sweep_interval_ms: parse("ORCH_SWEEP_MS", 1000).max(200),
            experience_url: enabled(std::env::var("EXPERIENCE_URL").unwrap_or_default()),
            experience_top_k: parse("EXPERIENCE_TOP_K", 3).clamp(1, 10) as usize,
            experience_timeout_ms: parse("EXPERIENCE_TIMEOUT_MS", 300).clamp(50, 5_000),
        }
    }

    pub fn for_tests(im_url: String, artifact_url: String) -> Self {
        Self {
            im_url,
            artifact_url,
            acp_gateway_url: None,
            workitem_url: None,
            planner_agent: agents::DEFAULT_ACP_AGENT.into(),
            planner_model: None,
            planner_instructions: None,
            worker_agent: agents::DEFAULT_ACP_AGENT.into(),
            worker_model: None,
            worker_instructions: None,
            default_agent: None,
            agent_fallbacks: None,
            agent_config: None,
            max_attempts: 3,
            retry_delay_ms: 100,
            sweep_interval_ms: 200,
            experience_url: None,
            experience_top_k: 3,
            experience_timeout_ms: 300,
        }
    }
}

/// One line of the append-only planner context journal (`context_journal.jsonl`).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ContextJournalEntry {
    conversation_id: String,
    entry: ContextEntry,
}

#[derive(Clone)]
pub struct AppState {
    pub roots: Arc<RwLock<HashMap<String, RootWork>>>,
    pub triggers: Arc<Mutex<HashMap<String, TriggerResponse>>>,
    pub active_roots: Arc<Mutex<HashSet<String>>>,
    /// Full append-only planner context journal replayed on restart, used to
    /// recover both the context board and planner conversation history.
    context_journal: Arc<RwLock<Vec<ContextJournalEntry>>>,
    journal_lock: Arc<Mutex<()>>,
    events_lock: Arc<Mutex<()>>,
    pub data_dir: PathBuf,
    pub config: Config,
    pub http: reqwest::Client,
    /// Agent execution pool (abstraction `super_agent_agent::AgentRegistry`,
    /// ACP backend `acp_agent::AcpAgent`).
    pub agents: Arc<AgentRegistry>,
    /// First-class Agent definitions exposed by `/api/agents` (planner + workers).
    pub catalog: Arc<AgentCatalog>,
    /// Shared context board per conversation (planner / worker / human).
    pub contexts: Arc<RwLock<HashMap<String, Vec<ContextEntry>>>>,
}

/// Write `<name>` atomically (tmp + backup previous + rename).
async fn write_json_atomic(data_dir: &std::path::Path, name: &str, json: &str) {
    if let Err(err) = tokio::fs::create_dir_all(data_dir).await {
        eprintln!("[orchestrator] persist {name} failed (mkdir): {err}");
        return;
    }
    let path = data_dir.join(name);
    let backup = data_dir.join(format!("{name}.bak"));
    let tmp = data_dir.join(format!("{name}.tmp"));
    let write_result: std::io::Result<()> = async {
        let mut file = tokio::fs::File::create(&tmp).await?;
        file.write_all(json.as_bytes()).await?;
        file.sync_all().await?;
        Ok(())
    }
    .await;
    if let Err(err) = write_result {
        eprintln!("[orchestrator] persist {name} failed (tmp): {err}");
        return;
    }
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        let _ = tokio::fs::copy(&path, &backup).await;
    }
    let _ = tokio::fs::remove_file(&path).await;
    if let Err(err) = tokio::fs::rename(&tmp, &path).await {
        eprintln!("[orchestrator] persist {name} failed (rename): {err}");
    }
}

/// Read `<name>`, falling back to `<name>.bak` when the primary file is missing
/// or corrupt (e.g. crash mid-write or accidental reset).
async fn read_json_with_backup<T: serde::de::DeserializeOwned>(
    data_dir: &std::path::Path,
    name: &str,
) -> Option<T> {
    for candidate in [name.to_string(), format!("{name}.bak")] {
        let path = data_dir.join(&candidate);
        let Ok(text) = tokio::fs::read_to_string(&path).await else {
            continue;
        };
        match serde_json::from_str::<T>(&text) {
            Ok(value) => return Some(value),
            Err(err) => eprintln!("[orchestrator] {candidate} invalid ({err}); trying backup"),
        }
    }
    None
}

impl AppState {
    pub async fn load(config: Config, data_dir: PathBuf) -> Self {
        tokio::fs::create_dir_all(&data_dir).await.ok();
        let mut roots = HashMap::new();
        if let Some(list) = read_json_with_backup::<Vec<RootWork>>(&data_dir, "roots.json").await {
            for mut root in list {
                // Lifecycle recovery / invariant repair on load:
                // 1) every root gets a started_at fallback (legacy data);
                // 2) a Running root with a Running node means the previous
                //    orchestrator died mid-attempt: reset it to Pending and
                //    refund the attempt so the sweeper re-dispatches it;
                // 3) terminal roots must not keep active nodes: normalize
                //    leftovers (Cancelled/Failed/Closed) and backfill finished_at.
                root.ensure_lifecycle_timestamps();
                if root.state == RootState::Running {
                    root.finished_at = None;
                    root.duration_ms = None;
                    for node in &mut root.nodes {
                        if node.status == NodeStatus::Running {
                            node.status = NodeStatus::Pending;
                            node.attempt = node.attempt.saturating_sub(1);
                            node.started_at = None;
                            node.finished_at = None;
                            node.duration_ms = None;
                        }
                    }
                } else if matches!(
                    root.state,
                    RootState::Closed | RootState::Cancelled | RootState::Failed
                ) {
                    for node in &mut root.nodes {
                        match (root.state, node.status) {
                            (RootState::Cancelled, NodeStatus::Pending | NodeStatus::Running) => {
                                node.status = NodeStatus::Cancelled;
                                node.finished_at = Some(now_iso());
                            }
                            (RootState::Failed, NodeStatus::Running) => {
                                node.finish_attempt(NodeStatus::Failed);
                            }
                            (RootState::Closed, NodeStatus::Running) => {
                                node.finish_attempt(NodeStatus::Done);
                            }
                            _ => {}
                        }
                    }
                    if root.finished_at.is_none() {
                        root.finished_at = Some(root.updated_at.clone());
                        root.duration_ms = Some(crate::domain::duration_between_ms(
                            root.started_at.as_deref(),
                            Some(root.updated_at.as_str()),
                        ));
                    }
                }
                roots.insert(root.id.clone(), root);
            }
        }
        let mut contexts = read_json_with_backup::<HashMap<String, Vec<ContextEntry>>>(
            &data_dir,
            "contexts.json",
        )
        .await
        .unwrap_or_default();
        // Replay the append-only planner context journal on top of the
        // snapshot: committed request/reply/plan/node entries survive even if
        // contexts.json was lost, and feed planner history recovery.
        let mut context_journal: Vec<ContextJournalEntry> = Vec::new();
        let mut journal_replayed = false;
        if let Ok(text) = tokio::fs::read_to_string(data_dir.join("context_journal.jsonl")).await {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                match serde_json::from_str::<ContextJournalEntry>(line) {
                    Ok(item) => {
                        let list = contexts.entry(item.conversation_id.clone()).or_default();
                        if !list.iter().any(|existing| {
                            existing.at == item.entry.at
                                && existing.kind == item.entry.kind
                                && existing.text == item.entry.text
                        }) {
                            list.push(item.entry.clone());
                        }
                        context_journal.push(item);
                        journal_replayed = true;
                    }
                    Err(err) => {
                        eprintln!("[orchestrator] skipped invalid context journal line: {err}")
                    }
                }
            }
            for list in contexts.values_mut() {
                list.sort_by(|a, b| a.at.cmp(&b.at));
                if list.len() > context_board::MAX_CONTEXT_ENTRIES {
                    let excess = list.len() - context_board::MAX_CONTEXT_ENTRIES;
                    list.drain(0..excess);
                }
            }
        }
        let http = reqwest::Client::builder()
            // Workers are real agents doing file edits and commands; allow long turns.
            .timeout(Duration::from_secs(900))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let (agent_pool, catalog) = agents::build(&config);
        let state = Self {
            roots: Arc::new(RwLock::new(roots)),
            triggers: Arc::new(Mutex::new(HashMap::new())),
            active_roots: Arc::new(Mutex::new(HashSet::new())),
            context_journal: Arc::new(RwLock::new(context_journal)),
            journal_lock: Arc::new(Mutex::new(())),
            events_lock: Arc::new(Mutex::new(())),
            data_dir,
            config,
            http,
            agents: Arc::new(agent_pool),
            catalog: Arc::new(catalog),
            contexts: Arc::new(RwLock::new(contexts)),
        };
        // Rebuild planner shared context from persisted task records when
        // contexts.json was lost / incomplete (e.g. restored from roots.json).
        state.recover_contexts().await;
        if journal_replayed {
            // Re-materialize contexts.json from the replayed journal snapshot.
            state.persist_contexts().await;
        }
        state
    }

    /// Merge task-record entries (`roots.json`) into the conversation context
    /// boards, restoring missing request/plan/node_result entries after a
    /// restart or partial data loss. Returns true when anything was recovered.
    pub async fn recover_contexts(&self) -> bool {
        let roots: Vec<RootWork> = self.roots.read().await.values().cloned().collect();
        let changed = {
            let mut contexts = self.contexts.write().await;
            context_board::merge_recovered_context(&roots, &mut contexts)
        };
        if changed {
            self.persist_contexts().await;
        }
        changed
    }

    pub async fn persist_roots(&self) {
        let mut list: Vec<RootWork> = self.roots.read().await.values().cloned().collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        let json = serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into());
        write_json_atomic(&self.data_dir, "roots.json", &json).await;
    }

    pub async fn persist_contexts(&self) {
        let map: BTreeMap<String, Vec<ContextEntry>> = {
            let contexts = self.contexts.read().await;
            contexts
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        let json = serde_json::to_string_pretty(&map).unwrap_or_else(|_| "{}".into());
        write_json_atomic(&self.data_dir, "contexts.json", &json).await;
    }

    pub async fn conversation_context(&self, conversation_id: &str) -> Vec<ContextEntry> {
        self.contexts
            .read()
            .await
            .get(conversation_id)
            .cloned()
            .unwrap_or_default()
    }

    /// All journaled context entries of one conversation, oldest first.
    pub async fn conversation_journal(&self, conversation_id: &str) -> Vec<ContextEntry> {
        self.context_journal
            .read()
            .await
            .iter()
            .filter(|item| item.conversation_id == conversation_id)
            .map(|item| item.entry.clone())
            .collect()
    }

    /// Append one entry to the durable planner context journal (write + fsync).
    async fn record_context_journal(&self, conversation_id: &str, entry: &ContextEntry) {
        let item = ContextJournalEntry {
            conversation_id: conversation_id.to_string(),
            entry: entry.clone(),
        };
        let Ok(line) = serde_json::to_string(&item) else {
            return;
        };
        {
            let _guard = self.journal_lock.lock().await;
            tokio::fs::create_dir_all(&self.data_dir).await.ok();
            match tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.data_dir.join("context_journal.jsonl"))
                .await
            {
                Ok(mut file) => {
                    let mut bytes = line.into_bytes();
                    bytes.push(b'\n');
                    if let Err(err) = file.write_all(&bytes).await {
                        eprintln!("[orchestrator] context journal append failed: {err}");
                    } else if let Err(err) = file.sync_data().await {
                        eprintln!("[orchestrator] context journal fsync failed: {err}");
                    }
                }
                Err(err) => eprintln!("[orchestrator] context journal open failed: {err}"),
            }
        }
        self.context_journal.write().await.push(item);
    }

    /// Append an entry to a conversation's shared context board.
    pub async fn append_conversation_context(
        &self,
        conversation_id: &str,
        entry: ContextEntry,
    ) -> ContextEntry {
        {
            let mut contexts = self.contexts.write().await;
            let list = contexts.entry(conversation_id.to_string()).or_default();
            context_board::push_limited(list, entry.clone());
        }
        self.record_context_journal(conversation_id, &entry).await;
        self.persist_contexts().await;
        entry
    }

    /// Append an entry to a root's shared context snapshot and to the
    /// conversation board it belongs to.
    pub async fn append_root_context(&self, root_id: &str, entry: ContextEntry) -> bool {
        let conversation_id = {
            let mut roots = self.roots.write().await;
            let Some(root) = roots.get_mut(root_id) else {
                return false;
            };
            context_board::push_limited(&mut root.shared_context, entry.clone());
            root.updated_at = now_iso();
            Some(root.conversation_id.clone())
        };
        let Some(conversation_id) = conversation_id else {
            return false;
        };
        {
            let mut contexts = self.contexts.write().await;
            let list = contexts.entry(conversation_id.clone()).or_default();
            context_board::push_limited(list, entry.clone());
        }
        self.record_context_journal(&conversation_id, &entry).await;
        self.persist_roots().await;
        self.persist_contexts().await;
        true
    }

    pub async fn append_event(&self, event: Value) {
        let _guard = self.events_lock.lock().await;
        let path = self.data_dir.join("events.jsonl");
        let mut line = event.to_string();
        line.push('\n');
        match tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .await
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(line.as_bytes()).await {
                    eprintln!("[orchestrator] append event failed: {err}");
                }
            }
            Err(err) => eprintln!("[orchestrator] open events failed: {err}"),
        }
    }
}

/// Append a workitem event to the append-only log.
pub async fn record_event(state: &AppState, kind: &str, root_id: Option<&str>, data: Value) {
    state
        .append_event(json!({
            "at": now_iso(),
            "kind": kind,
            "root_work_item_id": root_id,
            "data": data,
        }))
        .await;
}

pub fn app(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);
    Router::new()
        .route("/health", get(health))
        .route("/api/triggers", post(trigger))
        .route("/api/actions", post(action))
        .route("/api/roots", get(list_roots))
        .route("/api/roots/{id}", get(get_root))
        .route("/api/roots/{id}/tickets", get(root_tickets))
        .route("/api/roots/{id}/history", get(root_history))
        .route("/api/agents", get(list_agents))
        .route("/api/contexts/{conversation_id}", get(get_context))
        .route("/api/runtime", get(runtime_overview))
        .layer(cors)
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    let root_count = state.roots.read().await.len();
    let context_count = state.contexts.read().await.len();
    Json(json!({
        "status": "ok",
        "service": "agent-orchestrator",
        "roots": root_count,
        "active": state.active_roots.lock().await.len(),
        "agent_pool": agents::summary(&state.agents),
        "agent_definitions": state.catalog.definitions.len(),
        "contexts": context_count,
    }))
}

/// Discovery of first-class Agent definitions (planner + workers) and the
/// registered Agent execution pool with live health.
async fn list_agents(State(state): State<AppState>) -> Json<Value> {
    let statuses = state.agents.statuses().await;
    Json(json!({
        "spi": super_agent_contracts::AGENT_SPI,
        "driver": agents::ACP_DRIVER,
        "default_agent": state.agents.default_agent(),
        "fallbacks": state.agents.fallbacks(),
        "agents": statuses,
        "definitions": state.catalog.definitions,
    }))
}

async fn get_context(
    State(state): State<AppState>,
    Path(conversation_id): Path<String>,
) -> Json<Value> {
    let entries = state.conversation_context(&conversation_id).await;
    Json(json!({
        "conversation_id": conversation_id,
        "entries": entries,
    }))
}

/// Chronological audit events belonging to one root (for DAG replay).
async fn read_root_events(
    data_dir: &std::path::Path,
    root_id: &str,
    limit: usize,
) -> Vec<Value> {
    let Ok(text) = tokio::fs::read_to_string(data_dir.join("events.jsonl")).await else {
        return vec![];
    };
    let lines: Vec<Value> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| {
            event.get("root_work_item_id").and_then(Value::as_str) == Some(root_id)
        })
        .collect();
    let start = lines.len().saturating_sub(limit);
    lines[start..].to_vec()
}

async fn read_recent_events(data_dir: &std::path::Path, limit: usize) -> Vec<Value> {
    let Ok(text) = tokio::fs::read_to_string(data_dir.join("events.jsonl")).await else {
        return vec![];
    };
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(limit);
    lines[start..]
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

/// One aggregated snapshot for the web runtime view: agents pool + definitions,
/// every root DAG with live node status, gateway live runs (with ACP snapshots
/// polled from acp-bridge), and recent orchestrator audit events.
async fn runtime_overview(State(state): State<AppState>) -> Json<Value> {
    let statuses = state.agents.statuses().await;
    let definitions = state.catalog.definitions.clone();
    let default_worker = state.catalog.workers().first().cloned();
    let mut roots: Vec<Value> = {
        let guard = state.roots.read().await;
        let mut list: Vec<&RootWork> = guard.values().collect();
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
        list.into_iter()
            .filter_map(|root| serde_json::to_value(root).ok())
            .collect()
    };
    let (gateway_live, gateway_error) = match state.config.acp_gateway_url.as_deref() {
        Some(base) => {
            let url = format!("{}/api/live", base.trim_end_matches('/'));
            match state
                .http
                .get(&url)
                .timeout(Duration::from_millis(1200))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                    Ok(value) => (Some(value), None),
                    Err(err) => (None, Some(format!("invalid gateway live response: {err}"))),
                },
                Ok(resp) => (
                    None,
                    Some(format!("gateway /api/live HTTP {}", resp.status())),
                ),
                Err(err) => (None, Some(format!("gateway /api/live unreachable: {err}"))),
            }
        }
        None => (None, Some("ACP gateway disabled".into())),
    };
    let live_runs: Vec<Value> = gateway_live
        .as_ref()
        .and_then(|value| value.get("runs"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let now_text = now_iso();
    for root_val in &mut roots {
        let Some(root_id) = root_val
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        // Aggregate lifecycle/timing hints for the web runtime view.
        let root_started = root_val
            .get("started_at")
            .and_then(Value::as_str)
            .or_else(|| root_val.get("created_at").and_then(Value::as_str))
            .map(str::to_string);
        let root_finished = root_val
            .get("finished_at")
            .and_then(Value::as_str)
            .map(str::to_string);
        let root_duration = root_val.get("duration_ms").and_then(Value::as_u64);
        let root_elapsed = root_duration.unwrap_or_else(|| {
            crate::domain::duration_between_ms(
                root_started.as_deref(),
                Some(root_finished.as_deref().unwrap_or(now_text.as_str())),
            )
        });
        let mut total_nodes = 0usize;
        let mut done_nodes = 0usize;
        let mut running_nodes = 0usize;
        let mut pending_nodes = 0usize;
        let mut failed_nodes = 0usize;
        if let Some(nodes) = root_val.get_mut("nodes").and_then(Value::as_array_mut) {
            total_nodes = nodes.len();
            for node_val in nodes {
                let status = node_val
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending")
                    .to_string();
                match status.as_str() {
                    "done" => done_nodes += 1,
                    "running" => running_nodes += 1,
                    "failed" => failed_nodes += 1,
                    _ => pending_nodes += 1,
                }
                let Some(key) = node_val
                    .get("key")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                else {
                    continue;
                };
                let matches_node = |run: &&Value| {
                    run.get("kind").and_then(Value::as_str) == Some("worker")
                        && run.get("root_work_item_id").and_then(Value::as_str)
                            == Some(root_id.as_str())
                        && run.get("node_key").and_then(Value::as_str) == Some(key.as_str())
                };
                let matched = live_runs
                    .iter()
                    .filter(matches_node)
                    .find(|run| run.get("status").and_then(Value::as_str) == Some("running"))
                    .or_else(|| live_runs.iter().find(matches_node))
                    .cloned();
                let executing = matched
                    .as_ref()
                    .and_then(|run| {
                        if run.get("status").and_then(Value::as_str) == Some("running") {
                            let agent = run
                                .get("agent")
                                .and_then(Value::as_str)
                                .unwrap_or("opencode");
                            Some(json!({
                                "definition_id": format!("worker:{agent}"),
                                "runtime": format!("acp:{agent}"),
                                "agent": agent,
                                "model": run.get("model"),
                                "phase": run.get("phase"),
                                "activity": run.get("activity"),
                                "live_run_id": run.get("id"),
                                "elapsed_ms": run.get("elapsed_ms"),
                            }))
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        default_worker.as_ref().map(|def| {
                            json!({
                                "definition_id": def.id,
                                "runtime": def.runtime,
                                "agent": def.agent,
                                "model": def.model,
                                "phase": "idle",
                                "activity": "尚未启动执行（等待调度 / 依赖）",
                            })
                        })
                    });
                let live_elapsed = matched
                    .as_ref()
                    .and_then(|run| run.get("elapsed_ms"))
                    .and_then(Value::as_u64);
                let node_duration = node_val.get("duration_ms").and_then(Value::as_u64);
                let node_started = node_val
                    .get("started_at")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let node_finished = node_val
                    .get("finished_at")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let node_elapsed = if status == "running" {
                    live_elapsed.unwrap_or_else(|| {
                        crate::domain::duration_between_ms(
                            node_started.as_deref(),
                            Some(now_text.as_str()),
                        )
                    })
                } else {
                    node_duration.unwrap_or_else(|| {
                        crate::domain::duration_between_ms(
                            node_started.as_deref(),
                            Some(node_finished.as_deref().unwrap_or(now_text.as_str())),
                        )
                    })
                };
                if let Some(obj) = node_val.as_object_mut() {
                    obj.insert(
                        "planned_agent".into(),
                        default_worker
                            .as_ref()
                            .map(|def| {
                                json!({
                                    "definition_id": def.id,
                                    "runtime": def.runtime,
                                    "agent": def.agent,
                                    "model": def.model,
                                })
                            })
                            .unwrap_or(Value::Null),
                    );
                    obj.insert("executing".into(), executing.unwrap_or(Value::Null));
                    obj.insert("live".into(), matched.unwrap_or(Value::Null));
                    obj.insert("elapsed_ms".into(), json!(node_elapsed));
                }
            }
        }
        if let Some(obj) = root_val.as_object_mut() {
            obj.insert("elapsed_ms".into(), json!(root_elapsed));
            obj.insert("total_nodes".into(), json!(total_nodes));
            obj.insert("done_nodes".into(), json!(done_nodes));
            obj.insert("running_nodes".into(), json!(running_nodes));
            obj.insert("pending_nodes".into(), json!(pending_nodes));
            obj.insert("failed_nodes".into(), json!(failed_nodes));
        }
    }
    let events = read_recent_events(&state.data_dir, 80).await;
    let persona_sources = json!({
        "planner": if state.config.planner_instructions.is_some() {
            "PLANNER_INSTRUCTIONS（覆盖内置默认）"
        } else {
            "内置默认 Planner 人设（拆分原则）"
        },
        "worker": if state.config.worker_instructions.is_some() {
            "WORKER_INSTRUCTIONS（覆盖内置默认）"
        } else if state.config.agent_config.is_some() {
            "ACP_AGENTS_CONFIG 条目 instructions 或内置默认 Worker 人设"
        } else {
            "内置默认 Worker 人设"
        },
        "injection": "AgentDefinition.instructions → PlannerRequest/ExecuteRequest.instructions → acp-gateway 注入 ACP agent prompt（无需修改 opencode 本地配置；opencode 自身的 AGENTS.md 可选）",
    });
    Json(json!({
        "at": now_text,
        "spi": super_agent_contracts::AGENT_SPI,
        "driver": agents::ACP_DRIVER,
        "default_agent": state.agents.default_agent(),
        "fallbacks": state.agents.fallbacks(),
        "agents": statuses,
        "definitions": definitions,
        "persona_sources": persona_sources,
        "roots": roots,
        "live_runs": live_runs,
        "gateway_live": gateway_live,
        "gateway_error": gateway_error,
        "events": events,
    }))
}

async fn trigger(
    State(state): State<AppState>,
    Json(payload): Json<AgentTrigger>,
) -> Result<Json<TriggerResponse>, (StatusCode, Json<Value>)> {
    match engine::on_trigger(&state, payload).await {
        Ok(response) => Ok(Json(response)),
        Err(err) => Err((StatusCode::BAD_GATEWAY, Json(json!({ "error": err })))),
    }
}

async fn action(
    State(state): State<AppState>,
    Json(payload): Json<AgentAction>,
) -> Result<Json<ActionResult>, (StatusCode, Json<Value>)> {
    match engine::on_action(&state, payload).await {
        Ok(result) => Ok(Json(result)),
        Err(err) => Err((StatusCode::BAD_REQUEST, Json(json!({ "error": err })))),
    }
}

async fn list_roots(State(state): State<AppState>) -> Json<Value> {
    let roots = state.roots.read().await;
    let mut items: Vec<Value> = roots
        .values()
        .map(|r| {
            json!({
                "id": r.id,
                "title": r.title,
                "state": r.state.as_str(),
                "acceptance": r.acceptance.as_str(),
                "acceptance_state": r.acceptance_state.as_str(),
                "conversation_id": r.conversation_id,
                "nodes": r.nodes.len(),
                "created_at": r.created_at,
                "updated_at": r.updated_at,
            })
        })
        .collect();
    items.sort_by(|a, b| a["created_at"].as_str().cmp(&b["created_at"].as_str()));
    Json(json!({ "roots": items }))
}

async fn get_root(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RootWork>, (StatusCode, Json<Value>)> {
    let roots = state.roots.read().await;
    match roots.get(&id) {
        Some(root) => Ok(Json(root.clone())),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "root not found" })),
        )),
    }
}

/// Per-root execution history for DAG replay: orchestrator audit events plus
/// matching worker run records from the gateway (`/api/runs`).
async fn root_history(State(state): State<AppState>, Path(root_id): Path<String>) -> Json<Value> {
    let events = read_root_events(&state.data_dir, &root_id, 600).await;
    let (runs, runs_error) = match state.config.acp_gateway_url.as_deref() {
        Some(base) => {
            let url = format!("{}/api/runs", base.trim_end_matches('/'));
            match state
                .http
                .get(&url)
                .timeout(Duration::from_millis(1200))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                    Ok(value) => {
                        let filtered: Vec<Value> = value
                            .get("runs")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|run| {
                                run.get("request_ref").and_then(Value::as_str)
                                    == Some(root_id.as_str())
                            })
                            .collect();
                        (filtered, None)
                    }
                    Err(err) => (
                        vec![],
                        Some(format!("invalid gateway runs response: {err}")),
                    ),
                },
                Ok(resp) => (
                    vec![],
                    Some(format!("gateway /api/runs HTTP {}", resp.status())),
                ),
                Err(err) => (
                    vec![],
                    Some(format!("gateway /api/runs unreachable: {err}")),
                ),
            }
        }
        None => (vec![], Some("ACP gateway disabled".into())),
    };
    Json(json!({
        "root_id": root_id,
        "events": events,
        "runs": runs,
        "runs_error": runs_error,
    }))
}

async fn root_tickets(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match crate::workitems::fetch_graph(&state, &id).await {
        Ok(graph) => Json(graph).into_response(),
        Err(err) if err.contains("HTTP 404") => {
            (StatusCode::NOT_FOUND, Json(json!({ "error": err }))).into_response()
        }
        Err(err) if err.contains("not configured") => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": err })),
        )
            .into_response(),
        Err(err) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": err }))).into_response(),
    }
}

pub async fn bind_and_serve(bind: &str, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    engine::spawn_sweeper(state.clone());
    println!("[agent-orchestrator] listening on http://{bind}");
    axum::serve(listener, app(state)).await
}

// Small convenience so `IntoResponse` import stays used if handlers evolve.
#[allow(dead_code)]
fn _status_anchor(status: StatusCode) -> impl IntoResponse {
    status
}

#[cfg(test)]
mod runtime_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use axum::routing::get as axum_get;
    use crate::domain::{AcceptancePolicy, AcceptanceState, NodeStatus, WorkNode};
    use http_body_util::BodyExt;
    use super_agent_contracts::{ConversationKind, new_id};
    use tower::ServiceExt;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orch-runtime-{tag}-{}", new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn runtime_overview_merges_agents_roots_dag_and_live_worker() {
        async fn mock_live() -> Json<Value> {
            Json(json!({
                "now": "2026-12-26T00:00:00Z",
                "active": 1,
                "runs": [{
                    "id": "gw_worker_1",
                    "kind": "worker",
                    "status": "running",
                    "phase": "running",
                    "root_work_item_id": "wi_runtime",
                    "node_key": "build",
                    "node_title": "Build",
                    "node_kind": "build",
                    "attempt": 1,
                    "agent": "opencode",
                    "elapsed_ms": 1234,
                    "tool_calls": 2,
                    "output_chars": 42,
                    "activity": "调用工具 bash：运行测试",
                    "events": [{"at": "2026-12-26T00:00:01Z", "text": "调用 planner"}],
                    "acp": {
                        "status": "running",
                        "activity": "调用工具 bash：运行测试",
                        "tool_count": 1,
                        "active_tools": 1,
                        "tool_steps": [{
                            "tool": "bash",
                            "summary": "run tests",
                            "status": "in_progress",
                            "ok": false
                        }],
                        "events": [{"at": "2026-12-26T00:00:02Z", "kind": "tool_call", "text": "调用工具 bash：运行测试"}],
                        "last_text": "partial answer"
                    }
                }]
            }))
        }
        let mock_app = Router::new().route("/api/live", axum_get(mock_live));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });

        let mut config = Config::for_tests("http://127.0.0.1:9".into(), "http://127.0.0.1:9".into());
        config.acp_gateway_url = Some(format!("http://{addr}"));
        config.workitem_url = None;
        let state = AppState::load(config, temp_dir("data")).await;
        let now = now_iso();
        let root = RootWork {
            id: "wi_runtime".into(),
            title: "Runtime test".into(),
            request_text: "x".into(),
            conversation_id: "c_agent".into(),
            conversation_kind: ConversationKind::Direct,
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            agent_user_id: None,
            agent_instructions: None,
            trigger_message_id: "m1".into(),
            state: RootState::Running,
            acceptance: AcceptancePolicy::Auto,
            acceptance_state: AcceptanceState::NotRequired,
            acceptance_by: None,
            max_parallel: 2,
            nodes: vec![WorkNode {
                id: "wn_build".into(),
                key: "build".into(),
                title: "Build".into(),
                description: "desc".into(),
                instruction: "do it".into(),
                kind: "build".into(),
                deps: vec![],
                agent: None,
                ticket_code: Some("WO-0002".into()),
                status: NodeStatus::Running,
                attempt: 1,
                result: None,
                last_error: None,
                started_at: Some(now.clone()),
                finished_at: None,
                duration_ms: None,
            }],
            plan_source: "acp:opencode".into(),
            plan_rationale: Some("rationale".into()),
            plan_assumptions: vec!["assumption".into()],
            ticket_code: Some("WO-0001".into()),
            card_message_id: None,
            delivery_message_id: None,
            bundle: None,
            revision_note: None,
            rejection_reason: None,
            shared_context: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_refs: Vec::new(),
            started_at: Some(now.clone()),
            finished_at: None,
            duration_ms: None,
            created_at: now.clone(),
            updated_at: now,
        };
        state.roots.write().await.insert(root.id.clone(), root);

        let resp = app(state)
            .oneshot(Request::get("/api/runtime").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes).unwrap();

        assert_eq!(json["spi"], "agent/v1");
        assert_eq!(json["driver"], "acp");
        assert_eq!(json["default_agent"], "acp:opencode");
        assert!(
            json["agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["id"] == "acp:opencode")
        );
        assert_eq!(json["definitions"].as_array().unwrap().len(), 2);
        assert_eq!(json["roots"][0]["id"], "wi_runtime");
        assert_eq!(json["roots"][0]["ticket_code"], "WO-0001");
        let node = &json["roots"][0]["nodes"][0];
        assert_eq!(node["key"], "build");
        assert_eq!(node["status"], "running");
        assert_eq!(node["instruction"], "do it");
        assert_eq!(node["planned_agent"]["definition_id"], "worker:opencode");
        assert_eq!(node["executing"]["definition_id"], "worker:opencode");
        assert_eq!(node["executing"]["live_run_id"], "gw_worker_1");
        assert_eq!(node["live"]["phase"], "running");
        assert_eq!(node["live"]["acp"]["tool_steps"][0]["tool"], "bash");
        assert_eq!(
            json["gateway_live"]["runs"][0]["root_work_item_id"],
            "wi_runtime"
        );
        assert_eq!(json["live_runs"][0]["node_key"], "build");
        assert!(json["gateway_error"].is_null());
    }

    #[tokio::test]
    async fn load_recovers_planner_context_from_task_records_and_backup() {
        let dir = temp_dir("recover");
        let now = now_iso();
        let root = RootWork {
            id: "wi_recover".into(),
            title: "生日记录".into(),
            request_text: "我想告诉你侯哥的生日，帮我记下来 生日19901010".into(),
            conversation_id: "c_agent".into(),
            conversation_kind: ConversationKind::Direct,
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            agent_user_id: None,
            agent_instructions: None,
            trigger_message_id: "m1".into(),
            state: RootState::Closed,
            acceptance: AcceptancePolicy::Auto,
            acceptance_state: AcceptanceState::Accepted,
            acceptance_by: Some("bfa:auto".into()),
            max_parallel: 1,
            nodes: vec![WorkNode {
                id: "wn_note".into(),
                key: "note".into(),
                title: "写备注".into(),
                description: "desc".into(),
                instruction: "write note.md".into(),
                kind: "doc".into(),
                deps: vec![],
                agent: None,
                ticket_code: Some("WO-0002".into()),
                status: NodeStatus::Done,
                attempt: 1,
                result: Some(crate::domain::NodeResult {
                    summary: "已写入 note.md".into(),
                    output: json!({}),
                    artifacts: vec![],
                    checks: vec![],
                    trace: vec![],
                }),
                last_error: None,
                started_at: Some(now.clone()),
                finished_at: Some(now.clone()),
                duration_ms: Some(1000),
            }],
            plan_source: "acp:opencode".into(),
            plan_rationale: Some("简单记录任务".into()),
            plan_assumptions: vec![],
            ticket_code: Some("WO-0001".into()),
            card_message_id: None,
            delivery_message_id: None,
            bundle: None,
            revision_note: None,
            rejection_reason: None,
            shared_context: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_refs: Vec::new(),
            started_at: Some(now.clone()),
            finished_at: Some(now.clone()),
            duration_ms: Some(1000),
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        // Only roots.json exists (contexts.json missing) -> planner context must
        // be rebuilt from the persisted task record on load.
        let json = serde_json::to_string_pretty(&vec![root]).unwrap();
        tokio::fs::write(dir.join("roots.json"), json).await.unwrap();
        let config = Config::for_tests("http://127.0.0.1:9".into(), "http://127.0.0.1:9".into());
        let state = AppState::load(config, dir.clone()).await;
        let entries = state.conversation_context("c_agent").await;
        assert!(
            entries
                .iter()
                .any(|e| e.kind == "request" && e.text.contains("生日19901010"))
        );
        assert!(entries.iter().any(|e| e.kind == "plan" && e.text.contains("生日记录")));
        assert!(
            entries
                .iter()
                .any(|e| e.kind == "node_result" && e.text.contains("已写入 note.md"))
        );
        assert!(dir.join("contexts.json").exists());

        // Primary roots.json corrupt -> load falls back to roots.json.bak.
        let bak_dir = temp_dir("recover-bak");
        tokio::fs::write(bak_dir.join("roots.json"), "{bad").await.unwrap();
        let root_clone = state.roots.read().await.values().next().unwrap().clone();
        tokio::fs::write(
            bak_dir.join("roots.json.bak"),
            serde_json::to_string_pretty(&vec![root_clone]).unwrap(),
        )
        .await
        .unwrap();
        let config2 = Config::for_tests("http://127.0.0.1:9".into(), "http://127.0.0.1:9".into());
        let recovered = AppState::load(config2, bak_dir).await;
        assert_eq!(recovered.roots.read().await.len(), 1);
    }

    #[tokio::test]
    async fn root_history_returns_events_and_matching_gateway_runs() {
        async fn mock_runs() -> Json<Value> {
            Json(json!({
                "runs": [
                    {"id": "gw_w1", "kind": "worker", "request_ref": "wi_h", "node_key": "build", "status": "done", "duration_ms": 100},
                    {"id": "gw_w2", "kind": "worker", "request_ref": "wi_other", "node_key": "x", "status": "done", "duration_ms": 100}
                ]
            }))
        }
        let mock_app = Router::new().route("/api/runs", axum_get(mock_runs));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });
        let dir = temp_dir("history");
        let events = [
            json!({"at": "2026-12-27T00:00:00Z", "kind": "root.created", "root_work_item_id": "wi_h", "data": {"title": "T"}}),
            json!({"at": "2026-12-27T00:00:01Z", "kind": "node.started", "root_work_item_id": "wi_h", "data": {"node_key": "build", "attempt": 1}}),
            json!({"at": "2026-12-27T00:00:02Z", "kind": "root.closed", "root_work_item_id": "wi_other", "data": {}}),
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        tokio::fs::write(dir.join("events.jsonl"), events).await.unwrap();
        let mut config = Config::for_tests("http://127.0.0.1:9".into(), "http://127.0.0.1:9".into());
        config.acp_gateway_url = Some(format!("http://{addr}"));
        let state = AppState::load(config, dir).await;
        let resp = app(state)
            .oneshot(
                Request::get("/api/roots/wi_h/history")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["events"].as_array().unwrap().len(), 2);
        assert_eq!(json["events"][0]["kind"], "root.created");
        assert_eq!(json["runs"].as_array().unwrap().len(), 1);
        assert_eq!(json["runs"][0]["id"], "gw_w1");
        assert!(json["runs_error"].is_null());
    }

    #[tokio::test]
    async fn context_journal_recovers_planner_context_without_snapshots() {
        let dir = temp_dir("journal");
        let config = Config::for_tests("http://127.0.0.1:9".into(), "http://127.0.0.1:9".into());
        let state = AppState::load(config, dir.clone()).await;
        let entry = context_board::make_entry(
            "human",
            "request",
            None,
            "你: 侯哥生日是 1990-10-10，帮我记住",
        );
        state
            .append_conversation_context("c_agent", entry.clone())
            .await;
        assert!(dir.join("context_journal.jsonl").exists());
        // Delete both snapshots; only the fsync'd journal remains.
        let _ = tokio::fs::remove_file(dir.join("contexts.json")).await;
        let _ = tokio::fs::remove_file(dir.join("contexts.json.bak")).await;
        let _ = tokio::fs::remove_file(dir.join("roots.json")).await;
        let _ = tokio::fs::remove_file(dir.join("roots.json.bak")).await;
        let config2 = Config::for_tests("http://127.0.0.1:9".into(), "http://127.0.0.1:9".into());
        let reloaded = AppState::load(config2, dir.clone()).await;
        let board = reloaded.conversation_context("c_agent").await;
        assert!(
            board
                .iter()
                .any(|e| e.kind == "request" && e.text.contains("1990-10-10")),
            "contexts must be replayed from context_journal.jsonl"
        );
        let journal = reloaded.conversation_journal("c_agent").await;
        assert!(journal.iter().any(|e| e.text == entry.text));
        assert!(dir.join("contexts.json").exists());
    }
}
