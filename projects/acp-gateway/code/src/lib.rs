//! acp-gateway: the runtime channel between conversations/tasks and agents.
//!
//! Roles:
//! - **planner** (faces humans): receives a `PlannerRequest` with recent
//!   conversation history, runs the configured planner agent through
//!   `acp-bridge`, parses/validates its JSON decision (retrying once on invalid
//!   output) and returns a `PlannerResponse`.
//! - **worker** (faces tasks): receives an `ExecuteRequest` (one DAG node),
//!   prepares the shared per-root workspace, snapshots it, runs the worker
//!   agent in that workspace through ACP, collects the files the agent
//!   actually created/changed as artifacts, parses its final summary/checks
//!   and returns a standard `ExecuteResponse`.
//!
//! Agent selection is per role (`PLANNER_AGENT`, `WORKER_AGENT`, default
//! `opencode`); adding another ACP-compatible agent later (Claude, Gemini,
//! ...) only requires registering it in acp-bridge's `BRIDGE_AGENTS_CONFIG`
//! and changing the role binding here.

pub mod deploy;
pub mod planner;
pub mod util;
pub mod worker;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use acp_bridge::{AcpRunRequest, AcpRunResponse};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super_agent_contracts::{
    AGENT_SPI, ExecuteRequest, ExecuteResponse, PlannerRequest, PlannerResponse, Usage, new_id,
    now_iso,
};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};
use tower_http::cors::{Any, CorsLayer};

use crate::planner::{build_planner_prompt_with, build_retry_prompt, parse_planner_output};
use crate::worker::{
    build_worker_prompt_with, collect_changed_artifacts, finalize_worker_checks,
    planner_workspace_dir, snapshot_workspace, trace_for_agent, workspace_dir,
};

pub const ACP_AGENT_HEADER: &str = "x-acp-agent";
pub const ACP_MODEL_HEADER: &str = "x-acp-model";

// ---------------------------------------------------------------------------
// Config / state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Config {
    pub bridge_url: String,
    pub workspace_root: PathBuf,
    pub data_dir: PathBuf,
    pub planner_agent: String,
    pub worker_agent: String,
    pub planner_model: Option<String>,
    pub worker_model: Option<String>,
    pub planner_timeout_ms: u64,
    pub worker_timeout_ms: u64,
    pub planner_max_attempts: u32,
    pub max_worker_runs: usize,
    pub deploy_health_timeout_ms: u64,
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
        Self {
            bridge_url: std::env::var("ACP_BRIDGE_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8086".into()),
            workspace_root: PathBuf::from(
                std::env::var("GATEWAY_WORKSPACE_ROOT")
                    .unwrap_or_else(|_| "projects/acp-gateway/artifacts/workspaces".into()),
            ),
            data_dir: PathBuf::from(
                std::env::var("GATEWAY_DATA_DIR")
                    .unwrap_or_else(|_| "projects/acp-gateway/artifacts/data".into()),
            ),
            planner_agent: nonempty("PLANNER_AGENT").unwrap_or_else(|| "opencode".into()),
            worker_agent: nonempty("WORKER_AGENT").unwrap_or_else(|| "opencode".into()),
            planner_model: nonempty("ACP_PLANNER_MODEL"),
            worker_model: nonempty("ACP_WORKER_MODEL"),
            planner_timeout_ms: parse("GATEWAY_PLANNER_TIMEOUT_MS", 120_000).clamp(5_000, 600_000),
            worker_timeout_ms: parse("GATEWAY_WORKER_TIMEOUT_MS", 600_000).clamp(5_000, 900_000),
            planner_max_attempts: parse("GATEWAY_PLANNER_MAX_ATTEMPTS", 2).clamp(1, 3) as u32,
            max_worker_runs: parse("GATEWAY_MAX_WORKER_RUNS", 4).clamp(1, 16) as usize,
            deploy_health_timeout_ms: parse("GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS", 20_000)
                .clamp(1_000, 120_000),
        }
    }

    pub fn for_tests(bridge_url: String, workspace_root: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            bridge_url,
            workspace_root,
            data_dir,
            planner_agent: "mock".into(),
            worker_agent: "mock".into(),
            planner_model: None,
            worker_model: None,
            planner_timeout_ms: 15_000,
            worker_timeout_ms: 30_000,
            planner_max_attempts: 2,
            max_worker_runs: 2,
            deploy_health_timeout_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayRunRecord {
    pub id: String,
    /// `planner` | `worker`
    pub kind: String,
    pub agent: String,
    pub model: Option<String>,
    /// `trigger_id` for planner, `root_work_item_id` for worker.
    pub request_ref: String,
    pub status: String,
    pub acp_session_id: Option<String>,
    pub attempts: u32,
    pub duration_ms: u64,
    pub tool_calls: usize,
    pub output_chars: usize,
    pub error: Option<String>,
    pub created_at: String,
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub http: reqwest::Client,
    pub recent_runs: Arc<Mutex<VecDeque<GatewayRunRecord>>>,
    pub worker_gate: Arc<Semaphore>,
    /// Latest local deployment per root work item (deployed from `deploy.json`).
    pub deployments: Arc<Mutex<HashMap<String, deploy::DeploymentRecord>>>,
    pub deploy_lock: Arc<AsyncMutex<()>>,
    write_lock: Arc<AsyncMutex<()>>,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        let max_worker_runs = config.max_worker_runs.max(1);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(900))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let mut deployments = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(config.data_dir.join("deployments.json"))
            && let Ok(records) = serde_json::from_str::<Vec<deploy::DeploymentRecord>>(&text)
        {
            for record in records {
                deployments.insert(record.root_id.clone(), record);
            }
        }
        Self {
            config: Arc::new(config),
            http,
            recent_runs: Arc::new(Mutex::new(VecDeque::new())),
            worker_gate: Arc::new(Semaphore::new(max_worker_runs)),
            deployments: Arc::new(Mutex::new(deployments)),
            deploy_lock: Arc::new(AsyncMutex::new(())),
            write_lock: Arc::new(AsyncMutex::new(())),
        }
    }

    async fn persist_deployments(&self) {
        let records: Vec<deploy::DeploymentRecord> = self
            .deployments
            .lock()
            .map(|map| map.values().cloned().collect())
            .unwrap_or_default();
        let mut records = records;
        records.sort_by(|a, b| a.root_id.cmp(&b.root_id));
        if let Ok(text) = serde_json::to_string_pretty(&records) {
            tokio::fs::create_dir_all(&self.config.data_dir).await.ok();
            if let Err(err) =
                tokio::fs::write(self.config.data_dir.join("deployments.json"), text).await
            {
                eprintln!("[acp-gateway] persist deployments failed: {err}");
            }
        }
    }

    async fn upsert_deployment(&self, record: deploy::DeploymentRecord) {
        {
            let mut map = self.deployments.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(record.root_id.clone(), record);
        }
        self.persist_deployments().await;
    }

    async fn record_run(&self, record: GatewayRunRecord) {
        {
            let mut recent = self.recent_runs.lock().unwrap_or_else(|e| e.into_inner());
            recent.push_front(record.clone());
            while recent.len() > 100 {
                recent.pop_back();
            }
        }
        let _guard = self.write_lock.lock().await;
        tokio::fs::create_dir_all(&self.config.data_dir).await.ok();
        let mut line = serde_json::to_string(&record).unwrap_or_else(|_| "{}".into());
        line.push('\n');
        if let Ok(mut file) = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.config.data_dir.join("gateway-runs.jsonl"))
            .await
        {
            use tokio::io::AsyncWriteExt;
            let _ = file.write_all(line.as_bytes()).await;
        }
    }
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn app(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);
    Router::new()
        .route("/health", get(health))
        .route("/api/agents", get(list_agents))
        .route("/api/planner/decide", post(planner_decide))
        .route("/api/worker/execute", post(worker_execute))
        .route("/api/runs", get(list_runs))
        .route("/api/runs/{id}", get(get_run))
        .route("/api/deployments", get(list_deployments))
        .route("/api/deployments/{root_id}", get(get_deployment))
        .route("/api/deployments/{root_id}/stop", post(stop_deployment))
        .layer(cors)
        .with_state(state)
}

type ApiError = (StatusCode, Json<Value>);

fn api_error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({ "error": message.into() })))
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    let bridge_url = format!("{}/health", state.config.bridge_url.trim_end_matches('/'));
    let bridge_ok = match state
        .http
        .get(&bridge_url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
    {
        Ok(resp) => resp.status().is_success(),
        Err(_) => false,
    };
    let runs = state.recent_runs.lock().map(|r| r.len()).unwrap_or(0);
    let deployments = state.deployments.lock().map(|map| map.len()).unwrap_or(0);
    Json(json!({
        "status": "ok",
        "service": "acp-gateway",
        "implements": AGENT_SPI,
        "driver": "acp",
        "bridge_url": state.config.bridge_url,
        "bridge_ok": bridge_ok,
        "role_bindings": {
            "planner": {"agent": state.config.planner_agent, "model": state.config.planner_model},
            "worker": {"agent": state.config.worker_agent, "model": state.config.worker_model},
        },
        "recent_runs": runs,
        "deployments": deployments,
    }))
}

async fn list_agents(State(state): State<AppState>) -> Json<Value> {
    let url = format!(
        "{}/api/agents",
        state.config.bridge_url.trim_end_matches('/')
    );
    let mut bridge_value = Value::Null;
    let mut bridge_error: Option<String> = None;
    match state
        .http
        .get(&url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            bridge_value = resp.json::<Value>().await.unwrap_or(Value::Null);
        }
        Ok(resp) => bridge_error = Some(format!("bridge returned HTTP {}", resp.status())),
        Err(err) => bridge_error = Some(format!("bridge unreachable: {err}")),
    }
    Json(json!({
        "role_bindings": {
            "planner": {"agent": state.config.planner_agent, "model": state.config.planner_model},
            "worker": {"agent": state.config.worker_agent, "model": state.config.worker_model},
        },
        "bridge": bridge_value,
        "bridge_error": bridge_error,
    }))
}

async fn list_runs(State(state): State<AppState>) -> Json<Value> {
    let runs: Vec<GatewayRunRecord> = state
        .recent_runs
        .lock()
        .map(|r| r.iter().cloned().collect())
        .unwrap_or_default();
    Json(json!({ "runs": runs }))
}

async fn get_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<GatewayRunRecord>, ApiError> {
    let found = state
        .recent_runs
        .lock()
        .ok()
        .and_then(|r| r.iter().find(|rec| rec.id == id).cloned());
    match found {
        Some(rec) => Ok(Json(rec)),
        None => Err(api_error(
            StatusCode::NOT_FOUND,
            format!("run {id} not found in recent memory"),
        )),
    }
}

async fn call_bridge(state: &AppState, req: &AcpRunRequest) -> Result<AcpRunResponse, String> {
    let url = format!(
        "{}/api/acp/runs",
        state.config.bridge_url.trim_end_matches('/')
    );
    let timeout_ms = req.timeout_ms.unwrap_or(120_000);
    let response = state
        .http
        .post(&url)
        .json(req)
        .timeout(Duration::from_millis(timeout_ms + 30_000))
        .send()
        .await
        .map_err(|e| format!("ACP bridge unreachable: {e}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("read ACP bridge response failed: {e}"))?;
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| util::truncate(text.trim(), 300));
        return Err(format!("bridge HTTP {status}: {detail}"));
    }
    serde_json::from_str::<AcpRunResponse>(&text)
        .map_err(|e| format!("invalid ACP bridge response: {e}"))
}

// ---------------------------------------------------------------------------
// Planner endpoint
// ---------------------------------------------------------------------------

async fn planner_decide(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PlannerRequest>,
) -> Result<Json<PlannerResponse>, ApiError> {
    let started = Instant::now();
    let run_id = new_id("gw_plan");
    // Agent selection: PlannerRequest (from AgentDefinition) -> x-acp-agent
    // header -> gateway role binding.
    let agent = req
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| header_override(&headers, ACP_AGENT_HEADER))
        .unwrap_or_else(|| state.config.planner_agent.clone());
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| state.config.planner_model.clone());
    let instructions = req
        .instructions
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cwd = planner_workspace_dir(&state.config.workspace_root, &req.conversation_id);
    if let Err(err) = tokio::fs::create_dir_all(&cwd).await {
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("create planner workspace failed: {err}"),
        ));
    }
    // ACP agents require an absolute cwd.
    let cwd = std::path::absolute(&cwd).unwrap_or(cwd);
    // Context abstraction: read the latest native session for this workspace
    // (if one exists) and materialize the shared context board file.
    let native_context = agent_context::ContextBridge::with_native_adapters()
        .read_latest_for_workspace(&agent, &cwd)
        .ok()
        .flatten();
    let board = agent_context::render_context_markdown(
        &agent,
        &req.shared_context,
        native_context.as_ref(),
    );
    let board_path = cwd.join(agent_context::WORKSPACE_CONTEXT_FILE);
    if let Err(err) = tokio::fs::write(&board_path, board).await {
        eprintln!("[acp-gateway] write planner context board failed: {err}");
    }
    let base_prompt =
        build_planner_prompt_with(&req, native_context.as_ref(), instructions.as_deref());
    let mut prompt = base_prompt.clone();
    let max_attempts = state.config.planner_max_attempts.max(1);
    let mut attempts = 0u32;
    let mut last_err = String::new();
    let mut total_tool_calls = 0usize;
    let mut last_session: Option<String> = None;
    let mut last_agent = agent.clone();
    let mut last_output_chars = 0usize;

    for attempt in 1..=max_attempts {
        attempts = attempt;
        let run_req = AcpRunRequest {
            agent: Some(agent.clone()),
            role: "planner".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: prompt.clone(),
            model: model.clone(),
            timeout_ms: Some(state.config.planner_timeout_ms),
            auto_approve_permissions: Some(false),
        };
        match call_bridge(&state, &run_req).await {
            Ok(acp) => {
                total_tool_calls += acp.tool_calls.len();
                last_session = acp.acp_session_id.clone();
                last_agent = acp.agent.clone();
                last_output_chars = acp.output.chars().count();
                match parse_planner_output(&acp.output) {
                    Ok(mut decision) => {
                        decision.source = format!("acp:{}", acp.agent);
                        decision.agent = Some(acp.agent.clone());
                        decision.acp_session_id = acp.acp_session_id.clone();
                        decision.trace = acp.tool_calls.clone();
                        state
                            .record_run(GatewayRunRecord {
                                id: run_id,
                                kind: "planner".into(),
                                agent: acp.agent,
                                model: model.clone(),
                                request_ref: req.trigger_id.clone(),
                                status: "done".into(),
                                acp_session_id: acp.acp_session_id,
                                attempts,
                                duration_ms: started.elapsed().as_millis() as u64,
                                tool_calls: total_tool_calls,
                                output_chars: last_output_chars,
                                error: None,
                                created_at: now_iso(),
                            })
                            .await;
                        return Ok(Json(decision));
                    }
                    Err(err) => {
                        last_err = format!("planner output rejected: {err}");
                        prompt = build_retry_prompt(&base_prompt, &last_err, &acp.output);
                    }
                }
            }
            Err(err) => {
                last_err = err;
                break;
            }
        }
    }

    state
        .record_run(GatewayRunRecord {
            id: run_id,
            kind: "planner".into(),
            agent: last_agent,
            model: model.clone(),
            request_ref: req.trigger_id.clone(),
            status: "error".into(),
            acp_session_id: last_session,
            attempts,
            duration_ms: started.elapsed().as_millis() as u64,
            tool_calls: total_tool_calls,
            output_chars: last_output_chars,
            error: Some(last_err.clone()),
            created_at: now_iso(),
        })
        .await;
    Err(api_error(
        StatusCode::BAD_GATEWAY,
        format!("planner agent failed: {last_err}"),
    ))
}

// ---------------------------------------------------------------------------
// Worker endpoint
// ---------------------------------------------------------------------------

/// Per-job adapter/model headers set by the orchestrator's `AcpAgent`
/// (e.g. worker binding `acp:codex` -> `x-acp-agent: codex`).
fn header_override(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

async fn worker_execute(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ExecuteRequest>,
) -> Result<Json<ExecuteResponse>, ApiError> {
    let started = Instant::now();
    let run_id = new_id("gw_worker");
    // Default = role binding (`WORKER_AGENT`); an explicit Agent binding can
    // pin a different ACP adapter/model registered in acp-bridge.
    let agent = header_override(&headers, ACP_AGENT_HEADER)
        .unwrap_or_else(|| state.config.worker_agent.clone());
    let model =
        header_override(&headers, ACP_MODEL_HEADER).or_else(|| state.config.worker_model.clone());

    let permit = state
        .worker_gate
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| api_error(StatusCode::SERVICE_UNAVAILABLE, "worker gate closed"))?;

    let workspace = workspace_dir(&state.config.workspace_root, &req.root_work_item_id);
    if let Err(err) = tokio::fs::create_dir_all(&workspace).await {
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("create worker workspace failed: {err}"),
        ));
    }
    // ACP agents require an absolute cwd.
    let workspace = std::path::absolute(&workspace).unwrap_or(workspace);

    // Context abstraction: read native session context for this agent (if any),
    // then materialize the shared board into the workspace BEFORE the snapshot
    // so AGENT_CONTEXT.md is shared context, never collected as a deliverable.
    let native_context = agent_context::ContextBridge::with_native_adapters()
        .read_latest_for_workspace(&agent, &workspace)
        .ok()
        .flatten();
    let board = agent_context::render_context_markdown(
        &agent,
        &req.shared_context,
        native_context.as_ref(),
    );
    let board_path = workspace.join(agent_context::WORKSPACE_CONTEXT_FILE);
    if let Err(err) = tokio::fs::write(&board_path, board).await {
        eprintln!("[acp-gateway] write worker context board failed: {err}");
    }

    let before = snapshot_workspace(&workspace).unwrap_or_default();
    let existing: Vec<String> = before.keys().cloned().collect();
    let prompt = build_worker_prompt_with(&req, &workspace, &existing, native_context.as_ref());
    let run_req = AcpRunRequest {
        agent: Some(agent.clone()),
        role: "worker".into(),
        cwd: workspace.to_string_lossy().into_owned(),
        prompt,
        model: model.clone(),
        timeout_ms: Some(state.config.worker_timeout_ms),
        auto_approve_permissions: Some(true),
    };
    let outcome = call_bridge(&state, &run_req).await;
    drop(permit);

    match outcome {
        Ok(acp) => {
            let after = snapshot_workspace(&workspace).unwrap_or_default();
            let (artifacts, skipped) = collect_changed_artifacts(&workspace, &before, &after);
            let report = worker::parse_worker_report(&acp.output);

            // Local deployment convention: a worker writing/updating
            // `deploy.json` triggers gateway start/replace + health check.
            let deploy_changed = before.get("deploy.json").map(|s| s.digest.clone())
                != after.get("deploy.json").map(|s| s.digest.clone());
            let mut deploy_attempt: Option<deploy::DeployAttempt> = None;
            if after.contains_key("deploy.json") {
                let _deploy_guard = state.deploy_lock.lock().await;
                let existing = state
                    .deployments
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&req.root_work_item_id)
                    .cloned();
                if let Some(attempt) = deploy::maybe_deploy(
                    &state.http,
                    &req.root_work_item_id,
                    &workspace,
                    deploy_changed,
                    existing,
                    state.config.deploy_health_timeout_ms,
                )
                .await
                {
                    state.upsert_deployment(attempt.record.clone()).await;
                    deploy_attempt = Some(attempt);
                }
            }

            let mut checks = finalize_worker_checks(&req.kind, report.checks, &artifacts, &acp);
            let mut trace = trace_for_agent(&acp);
            if let Some(attempt) = &deploy_attempt {
                trace.push(attempt.trace_step());
                checks.push(attempt.check());
            }
            let names: Vec<&str> = artifacts.iter().map(|a| a.name.as_str()).collect();
            let output = json!({
                "executor": format!("acp-worker:{}", acp.agent),
                "role": "worker",
                "acp_session_id": acp.acp_session_id,
                "acp_agent_name": acp.agent_name,
                "stop_reason": acp.stop_reason,
                "files": names,
                "artifact_names": names,
                "has_artifact": !artifacts.is_empty(),
                "skipped_files": skipped,
                "tool_calls": trace.len(),
                "context_tokens": acp.context_tokens,
                "context_window": acp.context_window,
                "permission_grants": acp.permission_grants,
                "deployment": deploy_attempt.as_ref().map(|a| deploy::deployment_json(&a.record)),
                "preview": util::one_line(&report.summary, 240),
            });
            let duration_ms = started.elapsed().as_millis() as u64;
            let resp = ExecuteResponse {
                status: "done".into(),
                summary: report.summary.clone(),
                output,
                artifacts,
                checks,
                usage: Usage {
                    tokens: acp.context_tokens.unwrap_or(0),
                    wall_clock_ms: duration_ms,
                    executor: format!("acp-worker:{}", acp.agent),
                },
                error: None,
                trace,
            };
            state
                .record_run(GatewayRunRecord {
                    id: run_id,
                    kind: "worker".into(),
                    agent: acp.agent,
                    model,
                    request_ref: req.root_work_item_id.clone(),
                    status: "done".into(),
                    acp_session_id: acp.acp_session_id,
                    attempts: 1,
                    duration_ms,
                    tool_calls: resp.trace.len(),
                    output_chars: acp.output.chars().count(),
                    error: None,
                    created_at: now_iso(),
                })
                .await;
            Ok(Json(resp))
        }
        Err(err) => {
            state
                .record_run(GatewayRunRecord {
                    id: run_id,
                    kind: "worker".into(),
                    agent,
                    model,
                    request_ref: req.root_work_item_id.clone(),
                    status: "error".into(),
                    acp_session_id: None,
                    attempts: 1,
                    duration_ms: started.elapsed().as_millis() as u64,
                    tool_calls: 0,
                    output_chars: 0,
                    error: Some(err.clone()),
                    created_at: now_iso(),
                })
                .await;
            Err(api_error(
                StatusCode::BAD_GATEWAY,
                format!("worker agent failed: {err}"),
            ))
        }
    }
}

async fn list_deployments(State(state): State<AppState>) -> Json<Value> {
    let mut records: Vec<deploy::DeploymentRecord> = state
        .deployments
        .lock()
        .map(|map| map.values().cloned().collect())
        .unwrap_or_default();
    records.sort_by(|a, b| a.root_id.cmp(&b.root_id));
    Json(json!({ "deployments": records }))
}

async fn get_deployment(
    State(state): State<AppState>,
    Path(root_id): Path<String>,
) -> Result<Json<deploy::DeploymentRecord>, ApiError> {
    let found = state
        .deployments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&root_id)
        .cloned();
    found.map(Json).ok_or_else(|| {
        api_error(
            StatusCode::NOT_FOUND,
            format!("no deployment for root `{root_id}`"),
        )
    })
}

async fn stop_deployment(
    State(state): State<AppState>,
    Path(root_id): Path<String>,
) -> Result<Json<deploy::DeploymentRecord>, ApiError> {
    let existing = state
        .deployments
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&root_id)
        .cloned();
    let Some(mut record) = existing else {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            format!("no deployment for root `{root_id}`"),
        ));
    };
    let _guard = state.deploy_lock.lock().await;
    deploy::stop_process(record.pid);
    record.status = "stopped".into();
    record.detail = Some("stopped via gateway API".into());
    record.updated_at = now_iso();
    state.upsert_deployment(record.clone()).await;
    Ok(Json(record))
}

pub async fn bind_and_serve(bind: &str, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!(
        "[acp-gateway] listening on http://{bind}; bridge={} planner={} worker={}",
        state.config.bridge_url, state.config.planner_agent, state.config.worker_agent
    );
    axum::serve(listener, app(state)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::extract::State as AxumState;
    use axum::http::Request;
    use axum::routing::post as axum_post;
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use super_agent_contracts::{ConversationKind, HistoryTurn, ToolTraceStep};
    use tower::ServiceExt;

    struct MockBridge {
        planner_calls: Arc<AtomicUsize>,
        bad_first: bool,
        last_planner_prompt: Arc<Mutex<String>>,
        last_worker_prompt: Arc<Mutex<String>>,
        last_worker_agent: Arc<Mutex<Option<String>>>,
        last_worker_model: Arc<Mutex<Option<String>>>,
    }

    struct MockHandle {
        url: String,
        planner_calls: Arc<AtomicUsize>,
        last_planner_prompt: Arc<Mutex<String>>,
        last_worker_prompt: Arc<Mutex<String>>,
        last_worker_agent: Arc<Mutex<Option<String>>>,
        last_worker_model: Arc<Mutex<Option<String>>>,
    }

    async fn mock_bridge_runs(
        AxumState(mock): AxumState<Arc<MockBridge>>,
        Json(req): Json<AcpRunRequest>,
    ) -> Json<AcpRunResponse> {
        let base = AcpRunResponse {
            run_id: "acp_run_mock".into(),
            agent: req.agent.clone().unwrap_or_else(|| "mock".into()),
            role: req.role.clone(),
            acp_session_id: Some(format!("ses_mock_{}", req.role)),
            agent_name: Some("Mock Agent".into()),
            agent_version: Some("0.1.0".into()),
            stop_reason: Some("end_turn".into()),
            output: String::new(),
            thought_chars: 15,
            tool_calls: vec![],
            permission_grants: 0,
            permission_denials: 0,
            context_tokens: Some(4200),
            context_window: Some(100000),
            model_requested: req.model.clone(),
            duration_ms: 12,
        };
        match req.role.as_str() {
            "planner" => {
                *mock.last_planner_prompt.lock().unwrap() = req.prompt.clone();
                let call = mock.planner_calls.fetch_add(1, Ordering::SeqCst) + 1;
                if mock.bad_first && call == 1 {
                    return Json(AcpRunResponse {
                        output: "这次忘了输出 JSON，只说了一句话".into(),
                        ..base
                    });
                }
                let plan = json!({
                    "decision": "plan",
                    "rationale": "需求是写一个 Node CLI 计算器并写测试和 README；拆为两步",
                    "assumptions": ["使用 Node.js", "测试用 node 直接运行"],
                    "title": "实现 Node CLI 计算器",
                    "acceptance": "rule",
                    "max_parallel": 1,
                    "nodes": [
                        {
                            "key": "write_impl",
                            "title": "编写计算器与测试",
                            "description": "实现 calculator.js 与 test.js 并运行测试",
                            "instruction": "写 calculator.js 与 test.js，运行 node test.js",
                            "kind": "build",
                            "deps": []
                        },
                        {
                            "key": "write_readme",
                            "title": "编写 README",
                            "description": "写使用说明",
                            "instruction": "写 README.md，说明用法与验证结果",
                            "kind": "doc",
                            "deps": ["write_impl"]
                        }
                    ]
                });
                let output = format!("好的，拆解如下：\n```json\n{}\n```", plan);
                Json(AcpRunResponse { output, ..base })
            }
            "worker" => {
                *mock.last_worker_prompt.lock().unwrap() = req.prompt.clone();
                *mock.last_worker_agent.lock().unwrap() = req.agent.clone();
                *mock.last_worker_model.lock().unwrap() = req.model.clone();
                let cwd = PathBuf::from(&req.cwd);
                std::fs::create_dir_all(&cwd).unwrap();
                std::fs::write(
                    cwd.join("calculator.js"),
                    "function add(a,b){return a+b;}\nmodule.exports = { add };\n",
                )
                .unwrap();
                std::fs::write(
                    cwd.join("README.md"),
                    "# Node CLI 计算器\n\n用法：`node calculator.js + 2 3`\n验证：`node test.js`\n",
                )
                .unwrap();
                let output = "已编写 calculator.js 与 README.md，并运行 node test.js 通过。\n```json\n{\"summary\":\"实现 calculator.js 并完成文档与测试验证\",\"checks\":[{\"name\":\"node test.js 通过\",\"passed\":true,\"detail\":\"exit 0\"}]}\n```";
                Json(AcpRunResponse {
                    output: output.into(),
                    tool_calls: vec![
                        ToolTraceStep {
                            tool: "write".into(),
                            summary: "write_file calculator.js".into(),
                            ok: true,
                            duration_ms: 4,
                        },
                        ToolTraceStep {
                            tool: "bash".into(),
                            summary: "run node test.js -> exit 0".into(),
                            ok: true,
                            duration_ms: 40,
                        },
                    ],
                    permission_grants: 3,
                    ..base
                })
            }
            other => Json(AcpRunResponse {
                output: format!("unknown role {other}"),
                ..base
            }),
        }
    }

    async fn spawn_mock_bridge(bad_first: bool) -> MockHandle {
        let calls = Arc::new(AtomicUsize::new(0));
        let last_planner = Arc::new(Mutex::new(String::new()));
        let last_worker = Arc::new(Mutex::new(String::new()));
        let last_worker_agent = Arc::new(Mutex::new(None));
        let last_worker_model = Arc::new(Mutex::new(None));
        let mock = Arc::new(MockBridge {
            planner_calls: calls.clone(),
            bad_first,
            last_planner_prompt: last_planner.clone(),
            last_worker_prompt: last_worker.clone(),
            last_worker_agent: last_worker_agent.clone(),
            last_worker_model: last_worker_model.clone(),
        });
        let app = Router::new()
            .route("/api/acp/runs", axum_post(mock_bridge_runs))
            .with_state(mock);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        MockHandle {
            url: format!("http://{addr}"),
            planner_calls: calls,
            last_planner_prompt: last_planner,
            last_worker_prompt: last_worker,
            last_worker_agent,
            last_worker_model,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("acp-gateway-{tag}-{}", new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn body_json(resp: axum::response::Response) -> Value {
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn planner_req() -> PlannerRequest {
        PlannerRequest {
            conversation_id: "c_agent".into(),
            conversation_kind: ConversationKind::Direct,
            trigger_id: "tg_test_1".into(),
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            text: "帮我用 Node 写一个 CLI 计算器并写测试和 README".into(),
            history: vec![HistoryTurn {
                role: "human".into(),
                speaker: "你".into(),
                text: "之前聊过 Node 脚本".into(),
            }],
            agent: Some("mock".into()),
            model: None,
            instructions: Some("planner persona".into()),
            shared_context: vec![
                super_agent_contracts::ContextEntry {
                    at: "2026-12-26T00:00:00Z".into(),
                    author: "human".into(),
                    kind: "request".into(),
                    node_key: None,
                    text: "上一轮请求：写一个 Node 脚本".into(),
                },
                super_agent_contracts::ContextEntry {
                    at: "2026-12-26T00:00:05Z".into(),
                    author: "worker:write_impl".into(),
                    kind: "node_result".into(),
                    node_key: Some("write_impl".into()),
                    text: "上一轮 worker 结果：calculator.js 已写入".into(),
                },
            ],
        }
    }

    fn execute_req(root: &str) -> ExecuteRequest {
        ExecuteRequest {
            work_item_id: "wn_impl".into(),
            root_work_item_id: root.into(),
            attempt: 1,
            key: "write_impl".into(),
            title: "编写计算器与测试".into(),
            kind: "build".into(),
            description: "实现 calculator.js 与 test.js".into(),
            instruction: "写 calculator.js 与 test.js，运行 node test.js".into(),
            request_text: "帮我用 Node 写一个 CLI 计算器并写测试和 README".into(),
            conversation_kind: ConversationKind::Direct,
            dependency_results: vec![],
            revision_note: None,
            runtime: None,
            instructions: Some("worker persona".into()),
            shared_context: vec![
                super_agent_contracts::ContextEntry {
                    at: "2026-12-26T00:00:00Z".into(),
                    author: "human".into(),
                    kind: "request".into(),
                    node_key: None,
                    text: "帮我用 Node 写一个 CLI 计算器".into(),
                },
                super_agent_contracts::ContextEntry {
                    at: "2026-12-26T00:00:03Z".into(),
                    author: "planner:mock".into(),
                    kind: "plan".into(),
                    node_key: None,
                    text: "plan: Node CLI calculator | nodes: [write_impl, write_readme]".into(),
                },
            ],
        }
    }

    #[tokio::test]
    async fn planner_endpoint_returns_agent_plan_with_provenance() {
        let mock = spawn_mock_bridge(false).await;
        let workspace_root = temp_dir("ws");
        let state = AppState::new(Config::for_tests(
            mock.url.clone(),
            workspace_root.clone(),
            temp_dir("data"),
        ));
        let app = app(state);

        let resp = app
            .clone()
            .oneshot(
                Request::post("/api/planner/decide")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&planner_req()).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json = body_json(resp).await;
        assert_eq!(json["decision"], "plan");
        assert_eq!(json["title"], "实现 Node CLI 计算器");
        assert_eq!(json["acceptance"], "rule");
        assert_eq!(json["source"], "acp:mock");
        assert_eq!(json["agent"], "mock");
        assert_eq!(json["acp_session_id"], "ses_mock_planner");
        assert_eq!(json["nodes"][0]["key"], "write_impl");
        assert_eq!(json["nodes"][1]["deps"][0], "write_impl");
        assert_eq!(mock.planner_calls.load(Ordering::SeqCst), 1);
        let prompt = mock.last_planner_prompt.lock().unwrap().clone();
        assert!(
            prompt.contains("之前聊过 Node 脚本"),
            "history must reach planner agent"
        );
        assert!(prompt.contains("帮我用 Node 写一个 CLI 计算器"));
        assert!(
            prompt.contains("上一轮 worker 结果：calculator.js 已写入"),
            "shared context board must be injected into planner prompt"
        );
        assert!(
            prompt.contains("planner persona"),
            "AgentDefinition instructions must reach planner prompt"
        );
        let board = workspace_root
            .join("planner")
            .join("c_agent")
            .join(agent_context::WORKSPACE_CONTEXT_FILE);
        let board_text = std::fs::read_to_string(&board).unwrap();
        assert!(board_text.contains("上一轮请求：写一个 Node 脚本"));
        assert!(board_text.contains("worker:write_impl"));

        let runs = app
            .oneshot(Request::get("/api/runs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let runs_json = body_json(runs).await;
        assert_eq!(runs_json["runs"][0]["kind"], "planner");
        assert_eq!(runs_json["runs"][0]["status"], "done");
        assert_eq!(runs_json["runs"][0]["attempts"], 1);
    }

    #[tokio::test]
    async fn planner_retries_once_when_agent_output_is_invalid() {
        let mock = spawn_mock_bridge(true).await;
        let state = AppState::new(Config::for_tests(
            mock.url.clone(),
            temp_dir("ws-retry"),
            temp_dir("data-retry"),
        ));
        let app = app(state);
        let resp = app
            .oneshot(
                Request::post("/api/planner/decide")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&planner_req()).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json = body_json(resp).await;
        assert_eq!(json["decision"], "plan");
        assert_eq!(mock.planner_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn worker_endpoint_collects_real_files_checks_and_tool_trace() {
        let mock = spawn_mock_bridge(false).await;
        let workspace_root = temp_dir("ws-worker");
        let data_dir = temp_dir("data-worker");
        let state = AppState::new(Config::for_tests(
            mock.url.clone(),
            workspace_root.clone(),
            data_dir.clone(),
        ));
        let app = app(state);
        let req = execute_req("wi_gateway_test");

        let resp = app
            .clone()
            .oneshot(
                Request::post("/api/worker/execute")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json = body_json(resp).await;
        assert_eq!(json["status"], "done");
        assert_eq!(json["summary"], "实现 calculator.js 并完成文档与测试验证");
        assert_eq!(json["usage"]["executor"], "acp-worker:mock");
        assert_eq!(json["output"]["executor"], "acp-worker:mock");
        assert_eq!(json["output"]["acp_session_id"], "ses_mock_worker");
        assert_eq!(json["output"]["has_artifact"], true);
        let names: Vec<&str> = json["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["README.md", "calculator.js"]);
        assert!(
            json["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == "node test.js 通过" && c["passed"] == true)
        );
        assert!(
            json["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == "产物文件已落盘" && c["passed"] == true)
        );
        let tools: Vec<&str> = json["trace"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["tool"].as_str().unwrap())
            .collect();
        assert_eq!(tools, vec!["write", "bash"]);

        let ws = workspace_root.join("wi_gateway_test");
        assert!(ws.join("calculator.js").is_file());
        assert!(ws.join("README.md").is_file());
        let board =
            std::fs::read_to_string(ws.join(agent_context::WORKSPACE_CONTEXT_FILE)).unwrap();
        assert!(
            board.contains("plan: Node CLI calculator")
                && board.contains("帮我用 Node 写一个 CLI 计算器"),
            "gateway must materialize the shared context board before worker runs"
        );
        assert!(!names.contains(&agent_context::WORKSPACE_CONTEXT_FILE));
        let prompt = mock.last_worker_prompt.lock().unwrap().clone();
        assert!(
            prompt.contains("写 calculator.js 与 test.js"),
            "planner instruction must reach worker"
        );
        assert!(prompt.contains("```json"));
        assert!(
            prompt.contains("共享上下文") && prompt.contains("plan: Node CLI calculator"),
            "shared context must reach worker prompt"
        );
        assert!(
            prompt.contains("worker persona"),
            "worker AgentDefinition instructions must reach prompt"
        );

        assert!(data_dir.join("gateway-runs.jsonl").is_file());
        let runs = app
            .oneshot(Request::get("/api/runs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let runs_json = body_json(runs).await;
        assert_eq!(runs_json["runs"][0]["kind"], "worker");
        assert_eq!(runs_json["runs"][0]["request_ref"], "wi_gateway_test");
        assert_eq!(runs_json["runs"][0]["agent"], "mock");
    }

    #[tokio::test]
    async fn worker_endpoint_routes_to_requested_acp_agent_and_model() {
        let mock = spawn_mock_bridge(false).await;
        let workspace_root = temp_dir("ws-override");
        let data_dir = temp_dir("data-override");
        let state = AppState::new(Config::for_tests(
            mock.url.clone(),
            workspace_root,
            data_dir,
        ));
        let app = app(state);

        let resp = app
            .clone()
            .oneshot(
                Request::post("/api/worker/execute")
                    .header("content-type", "application/json")
                    .header("x-acp-agent", "codex-acp")
                    .header("x-acp-model", "codex-mini")
                    .body(Body::from(
                        serde_json::to_vec(&execute_req("wi_runtime_override")).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json = body_json(resp).await;
        assert_eq!(json["usage"]["executor"], "acp-worker:codex-acp");
        assert_eq!(json["output"]["executor"], "acp-worker:codex-acp");
        assert_eq!(
            *mock.last_worker_agent.lock().unwrap(),
            Some("codex-acp".to_string()),
            "agent override must reach acp-bridge"
        );
        assert_eq!(
            *mock.last_worker_model.lock().unwrap(),
            Some("codex-mini".to_string()),
            "model override must reach acp-bridge"
        );

        let runs = app
            .oneshot(Request::get("/api/runs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let runs_json = body_json(runs).await;
        assert_eq!(runs_json["runs"][0]["agent"], "codex-acp");
        assert_eq!(runs_json["runs"][0]["model"], "codex-mini");
    }

    #[tokio::test]
    async fn planner_falls_back_to_502_when_bridge_is_unreachable() {
        let state = AppState::new(Config::for_tests(
            "http://127.0.0.1:1".into(),
            temp_dir("ws-down"),
            temp_dir("data-down"),
        ));
        let app = app(state);
        let resp = app
            .oneshot(
                Request::post("/api/planner/decide")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&planner_req()).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        let json = body_json(resp).await;
        assert!(
            json["error"]
                .as_str()
                .unwrap()
                .contains("planner agent failed")
        );
    }
}
