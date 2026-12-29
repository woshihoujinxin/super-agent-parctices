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
    AGENT_SPI, Attachment, ExecuteRequest, ExecuteResponse, PlannerRequest, PlannerResponse, Usage,
    attachment_rel_path, new_id, now_iso,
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

/// Copy user attachments into `<cwd>/uploads/` so the agent can read them via
/// workspace-relative paths. Must run before the worker snapshot so uploaded
/// inputs are never mistaken for worker-generated deliverables.
async fn materialize_attachments(cwd: &std::path::Path, attachments: &[Attachment]) {
    const MAX_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
    for att in attachments {
        let src = std::path::Path::new(&att.path);
        let meta = match tokio::fs::metadata(src).await {
            Ok(m) => m,
            Err(err) => {
                eprintln!("[acp-gateway] attachment missing ({}): {err}", att.path);
                continue;
            }
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ATTACHMENT_BYTES {
            eprintln!("[acp-gateway] attachment skipped (size/type): {}", att.name);
            continue;
        }
        let dest = cwd.join(attachment_rel_path(&att.name));
        if let Some(parent) = dest.parent() {
            if let Err(err) = tokio::fs::create_dir_all(parent).await {
                eprintln!("[acp-gateway] create uploads dir failed: {err}");
                continue;
            }
        }
        if let Err(err) = tokio::fs::copy(src, &dest).await {
            eprintln!("[acp-gateway] copy attachment {} failed: {err}", att.name);
        }
    }
}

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
    /// Kill a worker only after this many ms without any ACP progress event.
    pub worker_idle_timeout_ms: u64,
    /// Soft wall-clock budget: warn at 80% so the prompt/prompt-tail can wrap up.
    pub worker_soft_budget_ms: u64,
    /// Absolute safety cap (0 = unlimited); normal tasks never reach it.
    pub worker_hard_cap_ms: u64,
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
            // Soft wall-clock default 30min; idle monitor + hard cap govern
            // long-running healthy workers instead of a hard 10/15-minute kill.
            worker_timeout_ms: parse("GATEWAY_WORKER_TIMEOUT_MS", 1_800_000)
                .clamp(5_000, 86_400_000),
            worker_idle_timeout_ms: parse("GATEWAY_WORKER_IDLE_TIMEOUT_MS", 180_000)
                .clamp(1_000, 3_600_000),
            worker_soft_budget_ms: parse("GATEWAY_WORKER_BUDGET_MS", 1_800_000)
                .clamp(1_000, 86_400_000),
            worker_hard_cap_ms: parse("GATEWAY_WORKER_HARD_CAP_MS", 14_400_000)
                .min(86_400_000),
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
            worker_idle_timeout_ms: 180_000,
            worker_soft_budget_ms: 1_800_000,
            worker_hard_cap_ms: 14_400_000,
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
    /// Worker node identity (present for worker records; lets runtime/replay
    /// map historical gateway runs back to a DAG node).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
}

/// One gateway-side progress event for the live runtime view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveGatewayEvent {
    pub at: String,
    pub text: String,
}

/// Live (in-flight + recently finished) planner/worker run enriched with the
/// ACP agent snapshot polled from acp-bridge. This is what turns "静默等待" into
/// a visible execution: which agent runs which node, what tool it is calling,
/// how many tokens/chars streamed, elapsed time and last output tail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveGatewayRun {
    pub id: String,
    /// `planner` | `worker`
    pub kind: String,
    /// `running` | `done` | `error`
    pub status: String,
    /// `queued` | `running` | `collecting` | `deploying` | `done`
    pub phase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_work_item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<String>,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    pub started_at: String,
    pub updated_at: String,
    pub elapsed_ms: u64,
    #[serde(skip)]
    pub started: Option<Instant>,
    pub output_chars: usize,
    pub tool_calls: usize,
    pub last_text: String,
    pub activity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Snapshot of the matching acp-bridge `/api/acp/live/{id}` record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp: Option<Value>,
    pub events: Vec<LiveGatewayEvent>,
}

impl LiveGatewayRun {
    pub fn new_planner(
        id: &str,
        agent: &str,
        model: Option<String>,
        conversation_id: &str,
        trigger_id: &str,
    ) -> Self {
        Self {
            id: id.to_string(),
            kind: "planner".into(),
            status: "running".into(),
            phase: "queued".into(),
            root_work_item_id: None,
            node_key: None,
            node_title: None,
            node_kind: None,
            attempt: None,
            conversation_id: Some(conversation_id.to_string()),
            trigger_id: Some(trigger_id.to_string()),
            agent: agent.to_string(),
            model,
            bridge_run_id: None,
            acp_session_id: None,
            started_at: now_iso(),
            updated_at: now_iso(),
            elapsed_ms: 0,
            started: Some(Instant::now()),
            output_chars: 0,
            tool_calls: 0,
            last_text: String::new(),
            activity: "规划任务：等待 planner agent".into(),
            summary: None,
            error: None,
            acp: None,
            events: vec![LiveGatewayEvent {
                at: now_iso(),
                text: format!("创建 planner 运行：agent={agent}"),
            }],
        }
    }

    pub fn new_worker(id: &str, agent: &str, model: Option<String>, req: &ExecuteRequest) -> Self {
        Self {
            id: id.to_string(),
            kind: "worker".into(),
            status: "running".into(),
            phase: "queued".into(),
            root_work_item_id: Some(req.root_work_item_id.clone()),
            node_key: Some(req.key.clone()),
            node_title: Some(req.title.clone()),
            node_kind: Some(req.kind.clone()),
            attempt: Some(req.attempt),
            conversation_id: None,
            trigger_id: None,
            agent: agent.to_string(),
            model,
            bridge_run_id: None,
            acp_session_id: None,
            started_at: now_iso(),
            updated_at: now_iso(),
            elapsed_ms: 0,
            started: Some(Instant::now()),
            output_chars: 0,
            tool_calls: 0,
            last_text: String::new(),
            activity: "排队等待 worker 执行槽".into(),
            summary: None,
            error: None,
            acp: None,
            events: vec![LiveGatewayEvent {
                at: now_iso(),
                text: format!(
                    "创建 worker 运行：node={}（{}） agent={agent}",
                    req.key, req.title
                ),
            }],
        }
    }

    pub fn is_active(&self) -> bool {
        self.status == "running"
    }

    pub fn touch(&mut self) {
        if let Some(started) = self.started {
            self.elapsed_ms = started.elapsed().as_millis() as u64;
        }
        if self.is_active() {
            self.updated_at = now_iso();
        }
    }

    pub fn push_event(&mut self, text: impl Into<String>) {
        self.events.push(LiveGatewayEvent {
            at: now_iso(),
            text: util::truncate(&text.into(), 240),
        });
        while self.events.len() > 40 {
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

/// Rehydrate `/api/live` with recent persisted run records after a gateway
/// restart so the runtime view keeps showing recent planner/worker activity
/// (streaming details are lost, but agent/model/session/duration/tool counts stay).
fn live_run_from_record(record: GatewayRunRecord) -> LiveGatewayRun {
    let is_worker = record.kind == "worker";
    let status = if record.status == "done" { "done" } else { "error" };
    let activity = if status == "done" {
        "执行完成（历史记录）"
    } else {
        "执行失败（历史记录）"
    };
    LiveGatewayRun {
        id: record.id.clone(),
        kind: record.kind.clone(),
        status: status.into(),
        phase: "done".into(),
        root_work_item_id: if is_worker {
            Some(record.request_ref.clone())
        } else {
            None
        },
        node_key: record.node_key.clone(),
        node_title: record.node_title.clone(),
        node_kind: None,
        attempt: record
            .attempt
            .or(Some(record.attempts.max(1))),
        conversation_id: None,
        trigger_id: if is_worker {
            None
        } else {
            Some(record.request_ref.clone())
        },
        agent: record.agent.clone(),
        model: record.model.clone(),
        bridge_run_id: None,
        acp_session_id: record.acp_session_id.clone(),
        started_at: record.created_at.clone(),
        updated_at: record.created_at.clone(),
        elapsed_ms: record.duration_ms,
        started: None,
        output_chars: record.output_chars,
        tool_calls: record.tool_calls,
        last_text: String::new(),
        activity: activity.into(),
        summary: record.error.clone().or_else(|| {
            Some(format!(
                "历史记录 · {} · {}ms",
                record.acp_session_id.as_deref().unwrap_or("-"),
                record.duration_ms
            ))
        }),
        error: record.error,
        acp: None,
        events: vec![LiveGatewayEvent {
            at: record.created_at,
            text: "从 gateway-runs.jsonl 恢复的历史运行记录".into(),
        }],
    }
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub http: reqwest::Client,
    pub recent_runs: Arc<Mutex<VecDeque<GatewayRunRecord>>>,
    pub worker_gate: Arc<Semaphore>,
    /// Latest local deployment per root work item (deployed from `deploy.json`).
    pub deployments: Arc<Mutex<HashMap<String, deploy::DeploymentRecord>>>,
    /// Live planner/worker runs for the real-time runtime view.
    pub live_runs: Arc<Mutex<VecDeque<LiveGatewayRun>>>,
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
        let records: Vec<GatewayRunRecord> =
            std::fs::read_to_string(config.data_dir.join("gateway-runs.jsonl"))
                .ok()
                .map(|text| {
                    text.lines()
                        .filter_map(|line| serde_json::from_str::<GatewayRunRecord>(line).ok())
                        .collect()
                })
                .unwrap_or_default();
        // Restore recent run audit (newest first, max 100) so /api/runs and the
        // web runtime replay still have history after a gateway restart.
        let mut restored_runs = VecDeque::new();
        for record in records.iter().rev().take(100) {
            restored_runs.push_back(record.clone());
        }
        let mut live_runs = VecDeque::new();
        for record in records.into_iter().rev().take(60) {
            live_runs.push_back(live_run_from_record(record));
        }
        Self {
            config: Arc::new(config),
            http,
            recent_runs: Arc::new(Mutex::new(restored_runs)),
            worker_gate: Arc::new(Semaphore::new(max_worker_runs)),
            deployments: Arc::new(Mutex::new(deployments)),
            live_runs: Arc::new(Mutex::new(live_runs)),
            deploy_lock: Arc::new(AsyncMutex::new(())),
            write_lock: Arc::new(AsyncMutex::new(())),
        }
    }

    fn push_live_run(&self, run: LiveGatewayRun) {
        let mut runs = self.live_runs.lock().unwrap_or_else(|e| e.into_inner());
        runs.push_front(run);
        while runs.len() > 60 {
            runs.pop_back();
        }
    }

    fn update_live_run(&self, id: &str, f: impl FnOnce(&mut LiveGatewayRun)) {
        let mut runs = self.live_runs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(run) = runs.iter_mut().find(|run| run.id == id) {
            f(run);
            // Keep the embedded ACP snapshot consistent with the gateway's
            // terminal status when the poller stopped on the last running tick.
            if let Some(acp) = run.acp.as_mut().and_then(Value::as_object_mut) {
                if run.status == "done" {
                    acp.insert("status".into(), json!("done"));
                    acp.insert("activity".into(), json!("执行完成"));
                } else if run.status == "error" {
                    acp.insert("status".into(), json!("error"));
                }
            }
            run.touch();
        }
    }

    fn fail_live_run(&self, id: &str, error: impl Into<String>) {
        let error = error.into();
        self.update_live_run(id, move |run| {
            run.status = "error".into();
            run.phase = "done".into();
            run.activity = "执行失败".into();
            run.error = Some(error);
            run.push_event("执行失败");
        });
    }

    /// Poll acp-bridge `/api/acp/live/{bridge_run_id}` and mirror the live ACP
    /// snapshot (tool calls / streamed text / activity) into the gateway run.
    fn spawn_bridge_poller(
        &self,
        gateway_run_id: String,
        bridge_run_id: String,
        idle_timeout_ms: u64,
        soft_budget_ms: u64,
        hard_cap_ms: u64,
    ) {
        let http = self.http.clone();
        let base = self.config.bridge_url.trim_end_matches('/').to_string();
        let live_runs = self.live_runs.clone();
        let url = format!("{base}/api/acp/live/{bridge_run_id}");
        let cancel_url = format!("{base}/api/acp/runs/{bridge_run_id}/cancel");
        tokio::spawn(async move {
            let started = Instant::now();
            let mut last_progress = Instant::now();
            let mut last_signature = String::new();
            let mut cancel_sent = false;
            let mut cancel_deadline: Option<Instant> = None;
            let mut budget_warned = false;
            let mut poll_failures: u32 = 0;
            loop {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let active = {
                    let runs = live_runs.lock().unwrap_or_else(|e| e.into_inner());
                    runs.iter()
                        .find(|run| run.id == gateway_run_id)
                        .is_some_and(|run| run.status == "running")
                };
                if !active {
                    break;
                }
                let elapsed_ms = started.elapsed().as_millis() as u64;
                // Soft budget: warn once at 80% via live event; agent keeps going.
                if soft_budget_ms > 0
                    && !budget_warned
                    && elapsed_ms >= soft_budget_ms.saturating_mul(8) / 10
                {
                    budget_warned = true;
                    let mut runs = live_runs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(run) = runs.iter_mut().find(|run| run.id == gateway_run_id) {
                        run.push_event(format!(
                            "已用预算 {}ms 的 80%，请尽快收尾并落盘已有进展",
                            soft_budget_ms
                        ));
                        run.touch();
                    }
                }
                // Idle / hard-cap cancellation (once per run).
                let mut should_cancel: Option<String> = None;
                if !cancel_sent {
                    if hard_cap_ms > 0 && elapsed_ms >= hard_cap_ms {
                        should_cancel = Some(format!(
                            "超过硬上限 {}s，已请求取消 agent",
                            hard_cap_ms / 1000
                        ));
                    } else if idle_timeout_ms > 0
                        && last_progress.elapsed().as_millis() as u64 >= idle_timeout_ms
                    {
                        should_cancel = Some(format!(
                            "空闲超时（{}s 无进展事件），已请求取消 agent 并保留部分产物",
                            idle_timeout_ms / 1000
                        ));
                    }
                }
                if let Some(reason) = should_cancel {
                    cancel_sent = true;
                    cancel_deadline = Some(Instant::now() + Duration::from_secs(10));
                    let cancel_res = http
                        .post(&cancel_url)
                        .timeout(Duration::from_secs(2))
                        .send()
                        .await;
                    let ok = cancel_res.as_ref().is_ok_and(|resp| resp.status().is_success());
                    let mut runs = live_runs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(run) = runs.iter_mut().find(|run| run.id == gateway_run_id) {
                        run.activity = reason.clone();
                        run.error = Some(reason.clone());
                        run.push_event(if ok {
                            format!("{reason}（bridge cancel 已受理）")
                        } else {
                            format!("{reason}（bridge cancel 请求失败）")
                        });
                        run.touch();
                    }
                }
                let Ok(resp) = http
                    .get(&url)
                    .timeout(Duration::from_millis(900))
                    .send()
                    .await
                else {
                    poll_failures += 1;
                    if poll_failures >= 10 {
                        let mut runs = live_runs.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(run) = runs.iter_mut().find(|run| run.id == gateway_run_id) {
                            if run.status == "running" {
                                run.status = "error".into();
                                run.phase = "done".into();
                                run.activity = "执行中断（ACP bridge 连接丢失）".into();
                                run.error = Some("ACP bridge 不可达或运行记录已丢失".into());
                                run.push_event("轮询 ACP bridge 连续失败，标记执行中断");
                            }
                        }
                        break;
                    }
                    continue;
                };
                if !resp.status().is_success() {
                    poll_failures += 1;
                    if poll_failures >= 10 {
                        let bridge_status = resp.status();
                        let mut runs = live_runs.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(run) = runs.iter_mut().find(|run| run.id == gateway_run_id) {
                            if run.status == "running" {
                                run.status = "error".into();
                                run.phase = "done".into();
                                run.activity = "执行中断（ACP bridge 运行时丢失）".into();
                                run.error = Some(format!(
                                    "ACP bridge live 查询失败（HTTP {bridge_status}），运行记录可能因 bridge 重启丢失"
                                ));
                                run.push_event("ACP bridge 运行时丢失，标记执行中断");
                            }
                        }
                        break;
                    }
                    continue;
                }
                let Ok(value) = resp.json::<Value>().await else {
                    poll_failures += 1;
                    if poll_failures >= 10 {
                        break;
                    }
                    continue;
                };
                poll_failures = 0;
                let finished = matches!(
                    value.get("status").and_then(Value::as_str),
                    Some("done") | Some("error")
                );
                let session_id = value
                    .get("acp_session_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let output_chars = value
                    .get("output_chars")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                let tool_count = value
                    .get("tool_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                let last_text = value
                    .get("last_text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let activity = value
                    .get("activity")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let acp_updated = value
                    .get("updated_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let error = value
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                // Progress = any change in streamed output, tool activity,
                // ACP updated_at timestamp (touched on every session/update),
                // or activity text. Only a lack of progress counts as "stuck".
                let signature = format!(
                    "{output_chars}|{tool_count}|{acp_updated}|{activity}|{last_text}"
                );
                if signature != last_signature {
                    last_signature = signature;
                    last_progress = Instant::now();
                }
                {
                    let mut runs = live_runs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(run) = runs.iter_mut().find(|run| run.id == gateway_run_id) {
                        run.acp = Some(value);
                        if let Some(session_id) = session_id {
                            run.acp_session_id = Some(session_id);
                        }
                        run.output_chars = output_chars;
                        run.tool_calls = tool_count;
                        run.last_text = last_text;
                        if !activity.is_empty() && !cancel_sent {
                            run.activity = activity;
                        }
                        if error.is_some() && !cancel_sent {
                            run.error = error;
                        }
                        run.touch();
                    }
                }
                if finished {
                    break;
                }
                // After a cancel request, give the bridge a short grace window;
                // if it still reports running (e.g. hung ACP child / dead pipe),
                // stop showing this run as "executing" forever.
                if let Some(deadline) = cancel_deadline
                    && Instant::now() >= deadline
                {
                    let mut runs = live_runs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(run) = runs.iter_mut().find(|run| run.id == gateway_run_id) {
                        if run.status == "running" {
                            run.status = "error".into();
                            run.phase = "done".into();
                            run.activity = "执行中断（取消宽限期已过）".into();
                            run.error = Some(
                                "agent 未在取消宽限期内结束，终止跟踪（可查看 bridge 日志）".into(),
                            );
                            run.push_event("取消后 ACP 运行仍未结束，标记执行中断并停止跟踪");
                        }
                    }
                    break;
                }
            }
        });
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
        .route("/api/live", get(list_live))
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

async fn list_live(State(state): State<AppState>) -> Json<Value> {
    let runs: Vec<LiveGatewayRun> = {
        let mut guard = state.live_runs.lock().unwrap_or_else(|e| e.into_inner());
        for run in guard.iter_mut() {
            run.touch();
        }
        guard.iter().cloned().collect()
    };
    let active = runs.iter().filter(|run| run.is_active()).count();
    Json(json!({ "now": now_iso(), "active": active, "runs": runs }))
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
    state.push_live_run(LiveGatewayRun::new_planner(
        &run_id,
        &agent,
        model.clone(),
        &req.conversation_id,
        &req.trigger_id,
    ));
    let cwd = planner_workspace_dir(&state.config.workspace_root, &req.conversation_id);
    if let Err(err) = tokio::fs::create_dir_all(&cwd).await {
        let message = format!("create planner workspace failed: {err}");
        state.fail_live_run(&run_id, &message);
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            message,
        ));
    }
    // ACP agents require an absolute cwd.
    let cwd = std::path::absolute(&cwd).unwrap_or(cwd);
    materialize_attachments(&cwd, &req.attachments).await;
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
        let bridge_run_id = format!("{run_id}_a{attempt}");
        state.update_live_run(&run_id, |run| {
            run.phase = "running".into();
            run.attempt = Some(attempt);
            run.bridge_run_id = Some(bridge_run_id.clone());
            run.acp_session_id = None;
            run.acp = None;
            run.error = None;
            run.activity = format!("ACP planner agent 执行中（第 {attempt} 次尝试）");
            run.push_event(format!("调用 planner agent `{agent}`（第 {attempt}/{max_attempts} 次）"));
        });
        state.spawn_bridge_poller(
            run_id.clone(),
            bridge_run_id.clone(),
            state.config.worker_idle_timeout_ms,
            state.config.worker_soft_budget_ms,
            state.config.worker_hard_cap_ms,
        );
        let run_req = AcpRunRequest {
            agent: Some(agent.clone()),
            role: "planner".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: prompt.clone(),
            model: model.clone(),
            timeout_ms: Some(state.config.planner_timeout_ms),
            auto_approve_permissions: Some(false),
            run_id: Some(bridge_run_id),
            acp_session_id: None,
            // Planner workspace is per conversation: reattach to its own ACP
            // session across turns so the planner keeps its native memory.
            auto_resume: Some(true),
            attachments: req.attachments.clone(),
        };
        match call_bridge(&state, &run_req).await {
            Ok(acp) => {
                total_tool_calls += acp.tool_calls.len();
                last_session = acp.acp_session_id.clone();
                last_agent = acp.agent.clone();
                last_output_chars = acp.output.chars().count();
                let acp_session = acp.acp_session_id.clone();
                let acp_tool_count = acp.tool_calls.len();
                let acp_output_chars = last_output_chars;
                let acp_last_text = tail_chars(&acp.output, 480);
                match parse_planner_output(&acp.output) {
                    Ok(mut decision) => {
                        decision.source = format!("acp:{}", acp.agent);
                        decision.agent = Some(acp.agent.clone());
                        decision.acp_session_id = acp.acp_session_id.clone();
                        decision.trace = acp.tool_calls.clone();
                        let decision_label = decision.decision.clone();
                        let decision_title = decision.title.clone().unwrap_or_default();
                        let final_summary = format!(
                            "decision={decision_label}{}",
                            if decision_title.is_empty() {
                                String::new()
                            } else {
                                format!(" · {decision_title}")
                            }
                        );
                        let live_elapsed = started.elapsed().as_millis() as u64;
                        state.update_live_run(&run_id, |run| {
                            run.status = "done".into();
                            run.phase = "done".into();
                            run.acp_session_id = acp_session.clone();
                            run.output_chars = acp_output_chars;
                            run.tool_calls = acp_tool_count;
                            run.last_text = acp_last_text.clone();
                            run.elapsed_ms = live_elapsed;
                            run.summary = Some(final_summary.clone());
                            run.activity = "决策完成".into();
                            run.error = None;
                            run.push_event(format!("planner 决策完成：{decision_label}"));
                        });
                        state
                            .record_run(GatewayRunRecord {
                                id: run_id.clone(),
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
                                node_key: None,
                                node_title: None,
                                attempt: None,
                            })
                            .await;
                        return Ok(Json(decision));
                    }
                    Err(err) => {
                        last_err = format!("planner output rejected: {err}");
                        state.update_live_run(&run_id, |run| {
                            run.acp_session_id = acp_session.clone();
                            run.output_chars = acp_output_chars;
                            run.tool_calls = acp_tool_count;
                            run.last_text = acp_last_text.clone();
                            run.error = Some(last_err.clone());
                            run.activity = format!("输出校验失败，准备重试：{err}");
                            run.push_event(format!("planner 输出校验失败：{err}"));
                        });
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

    state.fail_live_run(&run_id, &last_err);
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
            node_key: None,
            node_title: None,
            attempt: None,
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
    state.push_live_run(LiveGatewayRun::new_worker(
        &run_id,
        &agent,
        model.clone(),
        &req,
    ));

    let permit = match state.worker_gate.clone().acquire_owned().await {
        Ok(permit) => permit,
        Err(_) => {
            let message = "worker gate closed".to_string();
            state.fail_live_run(&run_id, &message);
            return Err(api_error(StatusCode::SERVICE_UNAVAILABLE, message));
        }
    };

    let workspace = workspace_dir(&state.config.workspace_root, &req.root_work_item_id);
    if let Err(err) = tokio::fs::create_dir_all(&workspace).await {
        let message = format!("create worker workspace failed: {err}");
        state.fail_live_run(&run_id, &message);
        return Err(api_error(StatusCode::INTERNAL_SERVER_ERROR, message));
    }
    // ACP agents require an absolute cwd.
    let workspace = std::path::absolute(&workspace).unwrap_or(workspace);

    let bridge_run_id = format!("{run_id}_a1");
    state.update_live_run(&run_id, |run| {
        run.phase = "running".into();
        run.attempt = Some(req.attempt);
        run.bridge_run_id = Some(bridge_run_id.clone());
        run.activity = "准备共享工作区与共享上下文，启动 ACP worker".into();
        run.push_event(format!(
            "启动 worker agent `{agent}`（节点 {} · attempt {}）",
            req.key, req.attempt
        ));
    });
    state.spawn_bridge_poller(
            run_id.clone(),
            bridge_run_id.clone(),
            state.config.worker_idle_timeout_ms,
            state.config.worker_soft_budget_ms,
            state.config.worker_hard_cap_ms,
        );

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
    materialize_attachments(&workspace, &req.attachments).await;

    let before = snapshot_workspace(&workspace).unwrap_or_default();
    let existing: Vec<String> = before.keys().cloned().collect();
    let prompt = build_worker_prompt_with(&req, &workspace, &existing, native_context.as_ref());
    let resume_session = worker::load_session_id(&workspace, &req.key, &agent);
    let run_req = AcpRunRequest {
        agent: Some(agent.clone()),
        role: "worker".into(),
        cwd: workspace.to_string_lossy().into_owned(),
        prompt,
        model: model.clone(),
        timeout_ms: Some(state.config.worker_timeout_ms),
        auto_approve_permissions: Some(true),
        run_id: Some(bridge_run_id),
        acp_session_id: resume_session.clone(),
        auto_resume: Some(false),
        attachments: req.attachments.clone(),
    };
    let outcome = call_bridge(&state, &run_req).await;
    drop(permit);

    match outcome {
        Ok(acp) => {
            let acp_session_id = acp.acp_session_id.clone();
            if let Some(sid) = acp_session_id.as_deref() {
                worker::save_session_id(&workspace, &req.key, &agent, sid);
            }
            let acp_tool_count = acp.tool_calls.len();
            let acp_output_chars = acp.output.chars().count();
            let acp_last_text = tail_chars(&acp.output, 480);
            state.update_live_run(&run_id, |run| {
                run.phase = "collecting".into();
                run.acp_session_id = acp_session_id.clone();
                run.tool_calls = acp_tool_count;
                run.output_chars = acp_output_chars;
                run.last_text = acp_last_text.clone();
                run.activity = "收集产物 / 解析 checks".into();
                run.push_event("ACP worker 执行结束，收集产物与检查结果");
            });
            // Completed successfully: clear the per-node resume checkpoint.
            let _ = tokio::fs::remove_file(workspace.join(worker::resume_file_name(&req.key))).await;
            let after = snapshot_workspace(&workspace).unwrap_or_default();
            let (artifacts, skipped) = collect_changed_artifacts(&workspace, &before, &after);
            let report = worker::parse_worker_report(&acp.output);

            // Local deployment convention: a worker writing/updating
            // `deploy.json` triggers gateway start/replace + health check.
            let deploy_changed = before.get("deploy.json").map(|s| s.digest.clone())
                != after.get("deploy.json").map(|s| s.digest.clone());
            let mut deploy_attempt: Option<deploy::DeployAttempt> = None;
            if after.contains_key("deploy.json") {
                state.update_live_run(&run_id, |run| {
                    run.phase = "deploying".into();
                    run.activity = "按 deploy.json 启动服务并健康检查".into();
                    run.push_event("检测到 deploy.json，执行自动部署与健康检查");
                });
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
                "thought_text": acp.thought_text,
                "thought_chars": acp.thought_chars,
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
            let passed_checks = resp.checks.iter().filter(|c| c.passed).count();
            let total_checks = resp.checks.len();
            let artifact_count = resp.artifacts.len();
            let tool_count = resp.trace.len();
            let summary = resp.summary.clone();
            let output_chars = acp.output.chars().count();
            state.update_live_run(&run_id, |run| {
                run.status = "done".into();
                run.phase = "done".into();
                run.acp_session_id = acp_session_id.clone();
                run.output_chars = output_chars;
                run.tool_calls = tool_count;
                run.last_text = acp_last_text.clone();
                run.elapsed_ms = duration_ms;
                run.summary = Some(summary.clone());
                run.error = None;
                run.activity = "执行完成".into();
                run.push_event(format!(
                    "worker 完成：产物 {artifact_count} 个，checks {passed_checks}/{total_checks} 通过，工具 {tool_count} 步"
                ));
            });
            state
                .record_run(GatewayRunRecord {
                    id: run_id.clone(),
                    kind: "worker".into(),
                    agent: acp.agent,
                    model,
                    request_ref: req.root_work_item_id.clone(),
                    status: "done".into(),
                    acp_session_id: acp.acp_session_id,
                    attempts: 1,
                    duration_ms,
                    tool_calls: resp.trace.len(),
                    output_chars,
                    error: None,
                    created_at: now_iso(),
                    node_key: Some(req.key.clone()),
                    node_title: Some(req.title.clone()),
                    attempt: Some(req.attempt),
                })
                .await;
            Ok(Json(resp))
        }
        Err(err) => {
            // Timeout / cancel / failure still recovers partial progress:
            // collect files already written and persist a per-node RESUME
            // checkpoint so the next attempt continues instead of restarting.
            let after = snapshot_workspace(&workspace).unwrap_or_default();
            let (partial_artifacts, _skipped) = collect_changed_artifacts(&workspace, &before, &after);
            let partial_names: Vec<String> = partial_artifacts
                .iter()
                .map(|artifact| artifact.name.clone())
                .collect();
            let (session_id, last_text) = {
                let runs = state.live_runs.lock().unwrap_or_else(|e| e.into_inner());
                match runs.iter().find(|run| run.id == run_id) {
                    Some(run) => {
                        let acp_text = run
                            .acp
                            .as_ref()
                            .and_then(|acp| acp.get("last_text"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let text = if acp_text.trim().is_empty() {
                            run.last_text.clone()
                        } else {
                            acp_text
                        };
                        (run.acp_session_id.clone(), text)
                    }
                    None => (None, String::new()),
                }
            };
            let resume_path = workspace.join(worker::resume_file_name(&req.key));
            let resume = format!(
                "# RESUME 续跑检查点\n\n- node: `{}` · {}\n- attempt: {}\n- failed_at: {}\n- error: {}\n- session_id: {}\n- partial_files: [{}]\n\n## 上次输出片段（如有）\n{}\n\n## 续跑要求\n请先检查工作区已有文件（尤其是 partial_files 中列出的半成品），从中断处继续完成剩余内容，不要重做已完成部分；保持已有文件路径与格式，最终仍需在回复末尾输出 summary/checks JSON。\n",
                req.key,
                req.title,
                req.attempt,
                now_iso(),
                err,
                session_id.as_deref().unwrap_or("-"),
                partial_names.join(", "),
                tail_chars(&last_text, 1200)
            );
            if let Err(write_err) = tokio::fs::write(&resume_path, resume).await {
                eprintln!(
                    "[acp-gateway] write resume checkpoint {} failed: {write_err}",
                    resume_path.display()
                );
            }
            if let Some(sid) = session_id.as_deref() {
                worker::save_session_id(&workspace, &req.key, &agent, sid);
            }
            let err_with_partial = if partial_names.is_empty() {
                err.clone()
            } else {
                format!(
                    "{err} (partial files preserved: {})",
                    partial_names.join(", ")
                )
            };
            state.fail_live_run(&run_id, &err_with_partial);
            state.update_live_run(&run_id, |run| {
                run.summary = Some(format!(
                    "失败（已保留 {} 个部分产物，写入续跑检查点 {}）",
                    partial_names.len(),
                    worker::resume_file_name(&req.key)
                ));
            });
            state
                .record_run(GatewayRunRecord {
                    id: run_id.clone(),
                    kind: "worker".into(),
                    agent,
                    model,
                    request_ref: req.root_work_item_id.clone(),
                    status: "error".into(),
                    acp_session_id: session_id,
                    attempts: 1,
                    duration_ms: started.elapsed().as_millis() as u64,
                    tool_calls: 0,
                    output_chars: 0,
                    error: Some(err_with_partial.clone()),
                    created_at: now_iso(),
                    node_key: Some(req.key.clone()),
                    node_title: Some(req.title.clone()),
                    attempt: Some(req.attempt),
                })
                .await;
            Err(api_error(
                StatusCode::BAD_GATEWAY,
                format!("worker agent failed: {err_with_partial}"),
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
            resumed: false,
            resume_mode: None,
            agent_name: Some("Mock Agent".into()),
            agent_version: Some("0.1.0".into()),
            stop_reason: Some("end_turn".into()),
            output: String::new(),
            thought_text: "mock thinking".into(),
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
            available_agents: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_context: None,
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
            attachments: vec![],
            pinned_agent: None,
            experience_context: None,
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

        let live = app
            .clone()
            .oneshot(Request::get("/api/live").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let live_json = body_json(live).await;
        assert_eq!(live_json["runs"][0]["kind"], "planner");
        assert_eq!(live_json["runs"][0]["status"], "done");
        assert_eq!(live_json["runs"][0]["phase"], "done");
        assert_eq!(live_json["runs"][0]["agent"], "mock");
        assert_eq!(live_json["runs"][0]["conversation_id"], "c_agent");
        assert!(
            live_json["runs"][0]["summary"]
                .as_str()
                .unwrap()
                .contains("decision=plan")
        );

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
        let live = app
            .clone()
            .oneshot(Request::get("/api/live").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let live_json = body_json(live).await;
        assert_eq!(live_json["runs"][0]["kind"], "worker");
        assert_eq!(live_json["runs"][0]["status"], "done");
        assert_eq!(live_json["runs"][0]["root_work_item_id"], "wi_gateway_test");
        assert_eq!(live_json["runs"][0]["node_key"], "write_impl");
        assert!(live_json["runs"][0]["tool_calls"].as_u64().unwrap() >= 1);
        assert!(live_json["runs"][0]["summary"].as_str().unwrap().contains("calculator"));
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
    async fn live_runs_rehydrate_from_persisted_run_log() {
        let data_dir = temp_dir("data-hydrate");
        let record = serde_json::json!({
            "id": "gw_worker_hist1",
            "kind": "worker",
            "agent": "opencode",
            "model": null,
            "request_ref": "wi_hist",
            "status": "done",
            "acp_session_id": "ses_hist",
            "attempts": 1,
            "duration_ms": 12345,
            "tool_calls": 4,
            "output_chars": 678,
            "error": null,
            "created_at": "2026-12-27T00:00:00Z"
        });
        tokio::fs::write(
            data_dir.join("gateway-runs.jsonl"),
            format!("{}\n", record),
        )
        .await
        .unwrap();
        let state = AppState::new(Config::for_tests(
            "http://127.0.0.1:1".into(),
            temp_dir("ws-hydrate"),
            data_dir,
        ));
        let app = app(state);
        let resp = app
            .oneshot(Request::get("/api/live").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let json = body_json(resp).await;
        assert_eq!(json["runs"][0]["id"], "gw_worker_hist1");
        assert_eq!(json["runs"][0]["kind"], "worker");
        assert_eq!(json["runs"][0]["status"], "done");
        assert_eq!(json["runs"][0]["root_work_item_id"], "wi_hist");
        assert_eq!(json["runs"][0]["acp_session_id"], "ses_hist");
        assert_eq!(json["runs"][0]["tool_calls"], 4);
    }

    #[tokio::test]
    async fn worker_failure_writes_resume_checkpoint_and_keeps_workspace() {
        let workspace_root = temp_dir("ws-resume");
        let state = AppState::new(Config::for_tests(
            "http://127.0.0.1:1".into(),
            workspace_root.clone(),
            temp_dir("data-resume"),
        ));
        let app = app(state);
        let req = execute_req("wi_resume_test");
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
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        let workspace = workspace_root.join("wi_resume_test");
        let resume = workspace.join(worker::resume_file_name(&req.key));
        assert!(resume.is_file(), "resume checkpoint must be written: {}", resume.display());
        let text = std::fs::read_to_string(&resume).unwrap();
        assert!(text.contains("续跑要求"));
        assert!(text.contains("write_impl"));
        let live = app
            .oneshot(Request::get("/api/live").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let live_json = body_json(live).await;
        assert_eq!(live_json["runs"][0]["status"], "error");
        assert!(
            live_json["runs"][0]["summary"]
                .as_str()
                .unwrap()
                .contains("续跑")
        );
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
