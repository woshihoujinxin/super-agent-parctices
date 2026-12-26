//! Agent orchestrator microservice.
//!
//! Hybrid design: the official dsh-superagent concepts (Source/Trigger intake,
//! Ticket-like root work, Assignment attempts, Attention for human acceptance,
//! single writer + append-only events) plus the v11 Worker system concepts
//! (WorkItem DAG, fixed plan, ready set, maxParallel, acceptance policy,
//! waker sweep, delivery bundle, unified Feedback).

pub mod domain;
pub mod engine;
pub mod planner;
pub mod runtimes;
pub mod workitems;

use std::{
    collections::{HashMap, HashSet},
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
use super_agent_contracts::{ActionResult, AgentAction, AgentTrigger, TriggerResponse, now_iso};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex, RwLock},
};
use tower_http::cors::{Any, CorsLayer};

use crate::domain::{NodeStatus, RootState, RootWork};

#[derive(Debug, Clone)]
pub struct Config {
    pub im_url: String,
    pub artifact_url: String,
    /// ACP gateway: the single worker driver (planner + ACP worker runtime)
    /// and the base URL for `acp:<agent>` runtimes. `off`/`none`/`0`/empty
    /// disables ACP (the service then has no planner and no worker runtime).
    pub acp_gateway_url: Option<String>,
    /// Work item (工单) component. Empty env value disables ticket sync.
    pub workitem_url: Option<String>,
    /// ACP agent bound to the built-in `acp:<agent>` worker runtime.
    pub worker_agent: String,
    /// Explicit default worker runtime id (`WORKER_RUNTIME`); `None` derives
    /// `acp:<WORKER_AGENT>` when the gateway is configured.
    pub worker_runtime: Option<String>,
    /// Explicit fallback chain (`WORKER_FALLBACK_RUNTIMES`) among registered
    /// ACP runtimes; `None` uses the config file's list or none.
    pub worker_fallbacks: Option<Vec<String>>,
    /// Optional JSON file registering additional ACP agent runtimes
    /// (`WORKER_RUNTIMES_CONFIG`).
    pub worker_runtimes_config: Option<PathBuf>,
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
        let acp_gateway_url =
            std::env::var("ACP_GATEWAY_URL").unwrap_or_else(|_| "http://127.0.0.1:8085".into());
        let acp_gateway_url = {
            let trimmed = acp_gateway_url.trim();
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
        let workitem_url =
            std::env::var("WORKITEM_URL").unwrap_or_else(|_| "http://127.0.0.1:8087".into());
        let workitem_url = {
            let trimmed = workitem_url.trim();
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
        let worker_agent = std::env::var("WORKER_AGENT")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| runtimes::DEFAULT_WORKER_AGENT.into());
        let worker_runtime = std::env::var("WORKER_RUNTIME")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let worker_fallbacks = std::env::var("WORKER_FALLBACK_RUNTIMES")
            .ok()
            .map(|raw| runtimes::parse_runtime_list(&raw));
        let worker_runtimes_config = std::env::var("WORKER_RUNTIMES_CONFIG")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self {
            im_url: std::env::var("IM_URL").unwrap_or_else(|_| "http://127.0.0.1:8081".into()),
            artifact_url: std::env::var("ARTIFACT_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8084".into()),
            acp_gateway_url,
            workitem_url,
            worker_agent,
            worker_runtime,
            worker_fallbacks,
            worker_runtimes_config,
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
            worker_agent: runtimes::DEFAULT_WORKER_AGENT.into(),
            worker_runtime: None,
            worker_fallbacks: None,
            worker_runtimes_config: None,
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
    /// ACP worker runtime registry (SPI) built from `Config`: built-in
    /// `acp:<WORKER_AGENT>` + `WORKER_RUNTIMES_CONFIG`, default + fallback chain.
    pub runtimes: Arc<runtimes::RuntimeRegistry>,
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
        let http = reqwest::Client::builder()
            // Workers are real agents doing file edits and commands; allow long turns.
            .timeout(Duration::from_secs(900))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let runtimes = runtimes::build(&config);
        Self {
            roots: Arc::new(RwLock::new(roots)),
            triggers: Arc::new(Mutex::new(HashMap::new())),
            active_roots: Arc::new(Mutex::new(HashSet::new())),
            events_lock: Arc::new(Mutex::new(())),
            data_dir,
            config,
            http,
            runtimes: Arc::new(runtimes),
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
        .route("/api/runtimes", get(list_runtimes))
        .layer(cors)
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    let root_count = state.roots.read().await.len();
    Json(json!({
        "status": "ok",
        "service": "agent-orchestrator",
        "roots": root_count,
        "active": state.active_roots.lock().await.len(),
        "worker_runtime": runtimes::summary(&state.runtimes),
    }))
}

/// Discovery for the Worker Runtime SPI: configured default + fallback chain
/// and every registered runtime with descriptor/capabilities + live health.
async fn list_runtimes(State(state): State<AppState>) -> Json<Value> {
    let statuses = state.runtimes.statuses().await;
    Json(json!({
        "spi": super_agent_contracts::WORKER_RUNTIME_SPI,
        "default_runtime": state.runtimes.default_runtime(),
        "fallbacks": state.runtimes.fallbacks(),
        "runtimes": statuses,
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
