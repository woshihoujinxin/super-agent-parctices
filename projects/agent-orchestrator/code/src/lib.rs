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
pub mod planner;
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
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub roots: Arc<RwLock<HashMap<String, RootWork>>>,
    pub triggers: Arc<Mutex<HashMap<String, TriggerResponse>>>,
    pub active_roots: Arc<Mutex<HashSet<String>>>,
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

impl AppState {
    pub async fn load(config: Config, data_dir: PathBuf) -> Self {
        tokio::fs::create_dir_all(&data_dir).await.ok();
        let roots_path = data_dir.join("roots.json");
        let mut roots = HashMap::new();
        if let Ok(text) = tokio::fs::read_to_string(&roots_path).await
            && let Ok(list) = serde_json::from_str::<Vec<RootWork>>(&text)
        {
            for mut root in list {
                // Crash recovery / lease reclaim: any node left Running by a
                // dead orchestrator is returned to Pending so the sweeper can
                // dispatch it again without consuming an extra attempt.
                if root.state == RootState::Running {
                    for node in &mut root.nodes {
                        if node.status == NodeStatus::Running {
                            node.status = NodeStatus::Pending;
                            node.attempt = node.attempt.saturating_sub(1);
                        }
                    }
                }
                roots.insert(root.id.clone(), root);
            }
        }
        let contexts_path = data_dir.join("contexts.json");
        let mut contexts = HashMap::new();
        if let Ok(text) = tokio::fs::read_to_string(&contexts_path).await
            && let Ok(map) = serde_json::from_str::<HashMap<String, Vec<ContextEntry>>>(&text)
        {
            contexts = map;
        }
        let http = reqwest::Client::builder()
            // Workers are real agents doing file edits and commands; allow long turns.
            .timeout(Duration::from_secs(900))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let (agent_pool, catalog) = agents::build(&config);
        Self {
            roots: Arc::new(RwLock::new(roots)),
            triggers: Arc::new(Mutex::new(HashMap::new())),
            active_roots: Arc::new(Mutex::new(HashSet::new())),
            events_lock: Arc::new(Mutex::new(())),
            data_dir,
            config,
            http,
            agents: Arc::new(agent_pool),
            catalog: Arc::new(catalog),
            contexts: Arc::new(RwLock::new(contexts)),
        }
    }

    pub async fn persist_roots(&self) {
        let mut list: Vec<RootWork> = self.roots.read().await.values().cloned().collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        let json = serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into());
        let path = self.data_dir.join("roots.json");
        if let Err(err) = tokio::fs::write(&path, json).await {
            eprintln!("[orchestrator] persist roots failed: {err}");
        }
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
        let path = self.data_dir.join("contexts.json");
        if let Err(err) = tokio::fs::write(&path, json).await {
            eprintln!("[orchestrator] persist contexts failed: {err}");
        }
    }

    pub async fn conversation_context(&self, conversation_id: &str) -> Vec<ContextEntry> {
        self.contexts
            .read()
            .await
            .get(conversation_id)
            .cloned()
            .unwrap_or_default()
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
            let list = contexts.entry(conversation_id).or_default();
            context_board::push_limited(list, entry);
        }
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
        .route("/api/agents", get(list_agents))
        .route("/api/contexts/{conversation_id}", get(get_context))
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
