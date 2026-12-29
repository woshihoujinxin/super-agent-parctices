//! ACP implementation of the [`Agent`] abstraction.
//!
//! `AcpAgent` is one concrete backend: it sends planner and worker jobs to the
//! ACP driver (`acp-gateway` -> `acp-bridge` -> a local ACP agent process such
//! as `opencode acp`, `dsh acp`, a Codex ACP adapter, `kode-acp`, or the
//! deterministic `mock` ACP agent).
//!
//! The Agent abstraction itself (`projects/agent`) knows nothing about ACP,
//! HTTP or local processes. This crate is where ACP is proven to be *one
//! implementation* of `Agent`:
//!
//! ```text
//! Agent (abstraction)  <-- impl Agent --  AcpAgent (this crate)
//!                                            |  ACP driver
//!                                            v
//!                                  acp-gateway + acp-bridge + ACP agent process
//! ```

use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt};
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use super_agent_agent::{
    Agent, AgentDescriptor, AgentError, AgentErrorKind, AgentHealth, AgentJob, AgentOutcome,
};
use super_agent_contracts::{
    AGENT_SPI, ExecuteRequest, ExecuteResponse, PlannerRequest, PlannerResponse,
};

pub const ACP_KIND: &str = "acp";
/// Per-job header pinning the ACP adapter/agent id registered in acp-bridge.
pub const ACP_AGENT_HEADER: &str = "x-acp-agent";
/// Per-job header pinning the model for the selected ACP adapter.
pub const ACP_MODEL_HEADER: &str = "x-acp-model";
/// Per-job HTTP timeout for the gateway call; must not cut off healthy long
/// worker runs (gateway idle/hard-cap governs execution). 1h default.
const DEFAULT_TIMEOUT_MS: u64 = 3_600_000;
const PLANNER_ENDPOINT: &str = "/api/planner/decide";
const WORKER_ENDPOINT: &str = "/api/worker/execute";

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

/// Declarative definition of one ACP Agent execution binding. Runtime id is
/// derived as `acp:<agent>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpAgentSpec {
    /// ACP adapter/agent id registered in acp-bridge (`opencode`, `dsh`, `codex`, `mock`, ...).
    pub agent: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Optional model override sent as `x-acp-model` and in role requests.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional per-agent persona/instructions passed to planner/worker jobs.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Optional gateway base URL override; defaults to the supplied gateway URL.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Per-request HTTP timeout in milliseconds (default 1h, minimum 50ms).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

impl AcpAgentSpec {
    pub fn for_agent(agent: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            name: None,
            description: None,
            model: None,
            instructions: None,
            base_url: None,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

fn display_name(agent: &str) -> String {
    match agent.to_ascii_lowercase().as_str() {
        "opencode" => "OpenCode".into(),
        "codex" | "codex-acp" => "Codex".into(),
        "dsh" => "DSH".into(),
        "kode" | "kode-acp" => "Kode".into(),
        "mock" => "Mock ACP".into(),
        other => other.to_string(),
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

fn error_detail(text: &str) -> String {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(err) = value.get("error").and_then(|v| v.as_str())
        && !err.trim().is_empty()
    {
        return truncate(err.trim(), 300);
    }
    if trimmed.is_empty() {
        "(empty body)".into()
    } else {
        truncate(trimmed, 300)
    }
}

/// `Agent` implementation backed by the ACP driver.
pub struct AcpAgent {
    descriptor: AgentDescriptor,
    base_url: String,
    timeout_ms: u64,
    instructions: Option<String>,
    client: Client,
    probe: Client,
}

impl AcpAgent {
    pub fn new(spec: AcpAgentSpec, gateway_base_url: &str) -> Result<Self, String> {
        let agent = spec.agent.trim().to_string();
        if agent.is_empty() {
            return Err("ACP agent requires a non-empty adapter id".into());
        }
        let base_url = spec
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(gateway_base_url.trim())
            .trim_end_matches('/')
            .to_string();
        if base_url.is_empty() {
            return Err(format!("ACP agent `{agent}` has no gateway base URL"));
        }
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(format!(
                "ACP agent `{agent}` has invalid gateway base URL `{base_url}`"
            ));
        }
        let model = spec
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let name = spec
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} (ACP)", display_name(&agent)));
        let description = spec
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "ACP agent `{agent}` ({AGENT_SPI}) via acp-gateway -> acp-bridge -> local ACP process"
                )
            });
        let instructions = spec
            .instructions
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let timeout_ms = spec.timeout_ms.max(50);
        let descriptor = AgentDescriptor {
            id: format!("{ACP_KIND}:{agent}"),
            kind: ACP_KIND.into(),
            name,
            description,
            endpoint: Some(base_url.clone()),
            agent,
            model,
        };
        let client = Client::builder()
            .timeout(Duration::from_millis(timeout_ms))
            .build()
            .map_err(|e| format!("build HTTP client for `{}` failed: {e}", descriptor.id))?;
        let probe = Client::builder()
            .timeout(Duration::from_millis(2_000))
            .build()
            .map_err(|e| format!("build probe client for `{}` failed: {e}", descriptor.id))?;
        Ok(Self {
            descriptor,
            base_url,
            timeout_ms,
            instructions,
            client,
            probe,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }

    pub fn planner_endpoint(&self) -> String {
        format!("{}{PLANNER_ENDPOINT}", self.base_url)
    }

    pub fn worker_endpoint(&self) -> String {
        format!("{}{WORKER_ENDPOINT}", self.base_url)
    }

    fn map_transport_error(&self, err: reqwest::Error) -> AgentError {
        let kind = if err.is_timeout() {
            AgentErrorKind::Timeout
        } else if err.is_connect() {
            AgentErrorKind::Unavailable
        } else {
            AgentErrorKind::Transport
        };
        let message = if err.is_timeout() {
            format!("agent request timed out after {} ms", self.timeout_ms)
        } else {
            format!("agent request failed: {err}")
        };
        AgentError::new(&self.descriptor.id, kind, message)
    }

    async fn post_job<T: DeserializeOwned>(
        &self,
        url: &str,
        body: &impl Serialize,
        model_header: Option<&str>,
    ) -> Result<T, AgentError> {
        let mut builder = self
            .client
            .post(url)
            .header(ACP_AGENT_HEADER, &self.descriptor.agent)
            .json(body);
        if let Some(model) = model_header {
            builder = builder.header(ACP_MODEL_HEADER, model);
        }
        let response = builder
            .send()
            .await
            .map_err(|e| self.map_transport_error(e))?;
        let status = response.status();
        let text = response.text().await.map_err(|err| {
            AgentError::new(
                &self.descriptor.id,
                AgentErrorKind::Transport,
                format!("read gateway response failed: {err}"),
            )
        })?;
        if !status.is_success() {
            let kind = if status.is_client_error() {
                AgentErrorKind::Rejected
            } else {
                AgentErrorKind::Unavailable
            };
            return Err(AgentError::new(
                &self.descriptor.id,
                kind,
                format!("HTTP {}: {}", status.as_u16(), error_detail(&text)),
            ));
        }
        serde_json::from_str::<T>(&text).map_err(|err| {
            AgentError::new(
                &self.descriptor.id,
                AgentErrorKind::Protocol,
                format!(
                    "invalid {} response: {err}; body={}",
                    std::any::type_name::<T>(),
                    truncate(text.trim(), 200)
                ),
            )
        })
    }
}

impl Agent for AcpAgent {
    fn descriptor(&self) -> AgentDescriptor {
        self.descriptor.clone()
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, AgentHealth> {
        async move {
            let url = format!("{}/health", self.base_url);
            match self.probe.get(&url).send().await {
                Ok(response) => {
                    let status = response.status();
                    let text = response.text().await.unwrap_or_default();
                    if !status.is_success() {
                        return AgentHealth::down(format!(
                            "gateway health HTTP {}",
                            status.as_u16()
                        ));
                    }
                    let detail = serde_json::from_str::<serde_json::Value>(&text)
                        .ok()
                        .and_then(|value| {
                            let service = value.get("service").and_then(|v| v.as_str());
                            let bridge_ok = value.get("bridge_ok").and_then(|v| v.as_bool());
                            match (service, bridge_ok) {
                                (Some(s), Some(true)) => Some(format!("{s} (bridge reachable)")),
                                (Some(s), Some(false)) => Some(format!("{s} (bridge unreachable)")),
                                (Some(s), None) => Some(s.to_string()),
                                _ => None,
                            }
                        })
                        .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                    AgentHealth::ok(detail)
                }
                Err(err) if err.is_timeout() => {
                    AgentHealth::down("gateway health check timed out (2s)")
                }
                Err(err) => AgentHealth::down(format!("unreachable: {err}")),
            }
        }
        .boxed()
    }

    fn execute<'a>(&'a self, job: &'a AgentJob) -> BoxFuture<'a, Result<AgentOutcome, AgentError>> {
        async move {
            match job {
                AgentJob::Planner(req) => {
                    // The orchestrator's planner AgentDefinition pins the ACP
                    // adapter/model in the request; fill gaps from this ACP
                    // binding so direct gateway calls stay explicit too.
                    let mut request: PlannerRequest = req.clone();
                    if request
                        .agent
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        request.agent = Some(self.descriptor.agent.clone());
                    }
                    // Planner model/instructions are owned by the planner
                    // AgentDefinition request (a shared ACP binding may carry
                    // worker-specific model/instructions); never leak those.
                    let model = request.model.clone();
                    let response: PlannerResponse = self
                        .post_job(&self.planner_endpoint(), &request, model.as_deref())
                        .await?;
                    Ok(AgentOutcome::Planner(response))
                }
                AgentJob::Worker(req) => {
                    let mut request: ExecuteRequest = req.clone();
                    if request
                        .instructions
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        request.instructions = self.instructions.clone();
                    }
                    let response: ExecuteResponse = self
                        .post_job(
                            &self.worker_endpoint(),
                            &request,
                            self.descriptor.model.as_deref(),
                        )
                        .await?;
                    Ok(AgentOutcome::Worker(response))
                }
            }
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::{get, post},
    };
    use super_agent_contracts::{
        AgentRole, CheckResult, ContextEntry, ConversationKind, ToolTraceStep, Usage,
    };

    type SeenRequest = (String, Option<String>, Option<String>, String);

    #[derive(Clone, Default)]
    struct MockGateway {
        seen: Arc<Mutex<Vec<SeenRequest>>>,
        mode: Arc<Mutex<String>>,
    }

    impl MockGateway {
        fn record(&self, path: &str, headers: &HeaderMap, body: &impl Serialize) {
            let agent = headers
                .get(ACP_AGENT_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let model = headers
                .get(ACP_MODEL_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let body = serde_json::to_string(body).unwrap_or_default();
            self.seen
                .lock()
                .unwrap()
                .push((path.into(), agent, model, body));
        }
        fn mode(&self) -> String {
            self.mode.lock().unwrap().clone()
        }
    }

    async fn health(State(gw): State<MockGateway>) -> Json<serde_json::Value> {
        let _ = gw;
        Json(serde_json::json!({"status": "ok", "service": "acp-gateway", "bridge_ok": true}))
    }

    async fn planner(
        State(gw): State<MockGateway>,
        headers: HeaderMap,
        Json(req): Json<PlannerRequest>,
    ) -> Result<Json<PlannerResponse>, (StatusCode, Json<serde_json::Value>)> {
        gw.record("planner", &headers, &req);
        match gw.mode().as_str() {
            "rejected" => Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": "unknown ACP agent"})),
            )),
            "server_error" => Err((
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({"error": "all ACP agents failed"})),
            )),
            "bad_json" => {
                // Return a body that does not match PlannerResponse.
                Err((
                    StatusCode::OK,
                    Json(serde_json::json!({"unexpected": true})),
                ))
            }
            _ => Ok(Json(PlannerResponse {
                decision: "reply".into(),
                reply: Some("hello from gateway".into()),
                question: None,
                hints: vec![],
                instruction: None,
                rationale: Some("mock".into()),
                assumptions: vec![],
                title: None,
                acceptance: None,
                max_parallel: None,
                nodes: vec![],
                source: format!("acp:{}", req.agent.unwrap_or_default()),
                agent: Some("mock".into()),
                acp_session_id: Some("ses_gw".into()),
                trace: vec![ToolTraceStep {
                    tool: "read".into(),
                    summary: "mock trace".into(),
                    ok: true,
                    duration_ms: 3,
                }],
            })),
        }
    }

    async fn worker(
        State(gw): State<MockGateway>,
        headers: HeaderMap,
        Json(req): Json<ExecuteRequest>,
    ) -> Result<Json<ExecuteResponse>, (StatusCode, Json<serde_json::Value>)> {
        gw.record("worker", &headers, &req);
        if gw.mode() == "rejected" {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": "bridge HTTP 400"})),
            ));
        }
        Ok(Json(ExecuteResponse {
            status: "done".into(),
            summary: "worker done".into(),
            output: serde_json::json!({"ok": true}),
            artifacts: vec![],
            checks: vec![CheckResult {
                name: "ok".into(),
                passed: true,
                detail: "yes".into(),
            }],
            usage: Usage {
                tokens: 0,
                wall_clock_ms: 12,
                executor: format!(
                    "acp:{}",
                    headers
                        .get(ACP_AGENT_HEADER)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("?")
                ),
            },
            error: None,
            trace: vec![],
        }))
    }

    async fn spawn_gateway() -> (MockGateway, String) {
        let gw = MockGateway::default();
        *gw.mode.lock().unwrap() = "ok".into();
        let app = Router::new()
            .route("/health", get(health))
            .route("/api/planner/decide", post(planner))
            .route("/api/worker/execute", post(worker))
            .with_state(gw.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (gw, format!("http://{addr}"))
    }

    fn planner_job() -> AgentJob {
        AgentJob::Planner(PlannerRequest {
            conversation_id: "c_agent".into(),
            conversation_kind: ConversationKind::Direct,
            trigger_id: "tg_1".into(),
            requester_id: "u_me".into(),
            requester_name: "我".into(),
            text: "你好".into(),
            history: vec![],
            agent: Some("mock".into()),
            model: Some("mock-model".into()),
            instructions: Some("be brief".into()),
            shared_context: vec![ContextEntry {
                at: "2026-12-26T00:00:00Z".into(),
                author: "human".into(),
                kind: "request".into(),
                node_key: None,
                text: "prior request".into(),
            }],
            available_agents: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_context: None,
        })
    }

    fn worker_job(runtime: Option<&str>) -> AgentJob {
        AgentJob::Worker(ExecuteRequest {
            work_item_id: "wn_1".into(),
            root_work_item_id: "wi_1".into(),
            attempt: 1,
            key: "build".into(),
            title: "Build".into(),
            kind: "build".into(),
            description: "desc".into(),
            instruction: "write file".into(),
            request_text: "request".into(),
            conversation_kind: ConversationKind::Direct,
            dependency_results: vec![],
            revision_note: None,
            runtime: runtime.map(str::to_string),
            instructions: None,
            shared_context: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_context: None,
        })
    }

    #[test]
    fn descriptor_is_acp_runtime_binding() {
        let mut spec = AcpAgentSpec::for_agent("mock");
        spec.model = Some("mock-model".into());
        let agent = AcpAgent::new(spec, "http://127.0.0.1:8085/").unwrap();
        let d = agent.descriptor();
        assert_eq!(d.id, "acp:mock");
        assert_eq!(d.kind, ACP_KIND);
        assert_eq!(d.name, "Mock ACP (ACP)");
        assert_eq!(d.agent, "mock");
        assert_eq!(d.model.as_deref(), Some("mock-model"));
        assert_eq!(d.endpoint.as_deref(), Some("http://127.0.0.1:8085"));
        assert_eq!(
            agent.planner_endpoint(),
            "http://127.0.0.1:8085/api/planner/decide"
        );
        assert_eq!(
            agent.worker_endpoint(),
            "http://127.0.0.1:8085/api/worker/execute"
        );
        assert_eq!(
            agent.planner_endpoint(),
            format!("http://127.0.0.1:8085/api/planner/decide")
        );

        assert!(AcpAgent::new(AcpAgentSpec::for_agent(" "), "http://127.0.0.1:8085").is_err());
        assert!(AcpAgent::new(AcpAgentSpec::for_agent("x"), "ftp://bad").is_err());
        let mut custom = AcpAgentSpec::for_agent("dsh");
        custom.name = Some("DSH (ACP)".into());
        let agent = AcpAgent::new(custom, "http://127.0.0.1:1").unwrap();
        assert_eq!(agent.descriptor().name, "DSH (ACP)");
    }

    #[tokio::test]
    async fn executes_planner_and_worker_jobs_with_role_headers_and_shared_context() {
        let (gw, base) = spawn_gateway().await;
        let mut spec = AcpAgentSpec::for_agent("mock");
        spec.model = Some("mock-model".into());
        spec.instructions = Some("agent persona".into());
        let agent = AcpAgent::new(spec, &base).unwrap();

        let health = agent.health().await;
        assert!(health.ok);
        assert!(health.detail.unwrap().contains("bridge reachable"));

        let exec = agent.execute(&planner_job()).await.unwrap();
        match exec {
            AgentOutcome::Planner(resp) => {
                assert_eq!(resp.decision, "reply");
                assert_eq!(resp.source, "acp:mock");
                assert_eq!(resp.acp_session_id.as_deref(), Some("ses_gw"));
                assert_eq!(resp.trace.len(), 1);
            }
            _ => panic!("expected planner outcome"),
        }

        let exec = agent.execute(&worker_job(Some("acp:mock"))).await.unwrap();
        match exec {
            AgentOutcome::Worker(resp) => {
                assert_eq!(resp.status, "done");
                assert_eq!(resp.usage.executor, "acp:mock");
            }
            _ => panic!("expected worker outcome"),
        }

        let seen = gw.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, "planner");
        assert_eq!(seen[0].1.as_deref(), Some("mock"));
        assert_eq!(seen[0].2.as_deref(), Some("mock-model"));
        assert!(seen[0].3.contains("prior request"));
        assert!(seen[0].3.contains("be brief"));
        assert_eq!(seen[1].0, "worker");
        assert_eq!(seen[1].1.as_deref(), Some("mock"));
        assert_eq!(seen[1].2.as_deref(), Some("mock-model"));
        assert!(seen[1].3.contains("\"runtime\":\"acp:mock\""));
    }

    #[tokio::test]
    async fn maps_transport_and_protocol_failures() {
        let (gw, base) = spawn_gateway().await;
        let agent = AcpAgent::new(AcpAgentSpec::for_agent("mock"), &base).unwrap();

        *gw.mode.lock().unwrap() = "rejected".into();
        let err = agent.execute(&planner_job()).await.unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::Rejected);
        assert!(err.message.contains("HTTP 400"));
        assert!(err.message.contains("unknown ACP agent"));

        *gw.mode.lock().unwrap() = "server_error".into();
        let err = agent.execute(&planner_job()).await.unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::Unavailable);
        assert!(err.message.contains("HTTP 502"));

        *gw.mode.lock().unwrap() = "bad_json".into();
        let err = agent.execute(&planner_job()).await.unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::Protocol);
        assert!(err.message.contains("invalid"));

        // Unreachable gateway maps to Unavailable.
        let dead = AcpAgent::new(AcpAgentSpec::for_agent("mock"), "http://127.0.0.1:1").unwrap();
        let err = dead.execute(&worker_job(None)).await.unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::Unavailable);
        let health = dead.health().await;
        assert!(!health.ok);
        let _ = AgentRole::Planner.as_str();
    }
}
