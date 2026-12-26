//! Worker runtime abstraction — **ACP driver only**.
//!
//! A worker is a role contract: one `ExecuteRequest` in, one `ExecuteResponse`
//! out (`worker-runtime/v1`). The only execution implementation is the **ACP
//! driver**: `acp-gateway` (`/api/worker/execute`) + `acp-bridge` +
//! an ACP-compatible agent process.
//!
//! Runtime ids are `acp:<agent>` (`acp:opencode` default; additional real ACP
//! agents such as `acp:dsh` / `acp:codex` are registered through
//! `WORKER_RUNTIMES_CONFIG` and routed by the `x-worker-agent` /
//! `x-worker-model` request headers that `acp-gateway` forwards to
//! `acp-bridge`). There is no hand-rolled local LLM loop or deterministic
//! worker service: deterministic tests use a mock ACP agent through the same
//! gateway/bridge path (`acp:mock`).
//!
//! Selection: `ExecuteRequest.runtime` hint > `WORKER_RUNTIME` > config file
//! default > derived `acp:<WORKER_AGENT>`; then ordered fallbacks from
//! `WORKER_FALLBACK_RUNTIMES` / config file. Runtime transport failures (`Err`)
//! advance to the next runtime; work-quality failures returned as a normal
//! `ExecuteResponse` (failed checks, `status != done`) stay with the
//! orchestrator's node retry policy.

use std::{
    fmt,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::future::{BoxFuture, join_all};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use super_agent_contracts::{ExecuteRequest, ExecuteResponse};

use crate::Config;

pub const ACP_DRIVER: &str = "acp";
pub const DEFAULT_WORKER_AGENT: &str = "opencode";

// ---------------------------------------------------------------------------
// Descriptor / health
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeDescriptor {
    /// `acp:<agent>`.
    pub id: String,
    /// Driver family; always `acp`.
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// ACP agent id registered in acp-bridge (sent as `x-worker-agent`).
    pub agent: String,
    /// Optional model override for this runtime (sent as `x-worker-model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeHealth {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl RuntimeHealth {
    pub fn ok(detail: impl Into<String>) -> Self {
        Self {
            ok: true,
            detail: Some(detail.into()),
        }
    }

    pub fn down(detail: impl Into<String>) -> Self {
        Self {
            ok: false,
            detail: Some(detail.into()),
        }
    }
}

/// Descriptor + live health, returned by `GET /api/runtimes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeStatus {
    #[serde(flatten)]
    pub descriptor: RuntimeDescriptor,
    pub health: RuntimeHealth,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeErrorKind {
    /// Cannot connect to the gateway / upstream (connection refused, 5xx).
    Unavailable,
    /// The runtime did not answer within its timeout.
    Timeout,
    /// Transport failed after connecting (reset, read error, ...).
    Transport,
    /// The runtime answered, but not with a valid `ExecuteResponse`.
    Protocol,
    /// The gateway rejected the request (4xx, e.g. unknown ACP agent).
    Rejected,
    /// The requested runtime id is not registered.
    UnknownRuntime,
    /// No default runtime / runtime chain configured.
    NotConfigured,
}

impl RuntimeErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeErrorKind::Unavailable => "unavailable",
            RuntimeErrorKind::Timeout => "timeout",
            RuntimeErrorKind::Transport => "transport",
            RuntimeErrorKind::Protocol => "protocol",
            RuntimeErrorKind::Rejected => "rejected",
            RuntimeErrorKind::UnknownRuntime => "unknown_runtime",
            RuntimeErrorKind::NotConfigured => "not_configured",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeError {
    pub runtime_id: String,
    pub kind: RuntimeErrorKind,
    pub message: String,
}

impl RuntimeError {
    pub fn new(
        runtime_id: impl Into<String>,
        kind: RuntimeErrorKind,
        message: impl Into<String>,
    ) -> Self {
        Self {
            runtime_id: runtime_id.into(),
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.runtime_id.is_empty() {
            write!(f, "{}: {}", self.kind.as_str(), self.message)
        } else {
            write!(
                f,
                "[{}] {}: {}",
                self.runtime_id,
                self.kind.as_str(),
                self.message
            )
        }
    }
}

impl std::error::Error for RuntimeError {}

// ---------------------------------------------------------------------------
// SPI trait + registry
// ---------------------------------------------------------------------------

/// One worker runtime implementation. The only production implementation is
/// the ACP driver ([`AcpWorkerRuntime`]); tests may implement this trait with
/// in-process fakes.
pub trait WorkerRuntime: Send + Sync {
    fn descriptor(&self) -> RuntimeDescriptor;

    fn health<'a>(&'a self) -> BoxFuture<'a, RuntimeHealth>;

    /// Execute one WorkItem. `Err` means the runtime channel failed and the
    /// registry may fall back to the next runtime; a completed run that found
    /// problems must be returned as `Ok(ExecuteResponse)` with failed checks.
    fn execute<'a>(
        &'a self,
        req: &'a ExecuteRequest,
    ) -> BoxFuture<'a, Result<ExecuteResponse, RuntimeError>>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeAttempt {
    pub runtime_id: String,
    pub ok: bool,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Result of a successful registry execution: which runtime answered plus
/// every attempt made before it (failed fallbacks first, successful last).
#[derive(Debug, Clone)]
pub struct RuntimeExecution {
    pub response: ExecuteResponse,
    pub runtime: RuntimeDescriptor,
    pub attempts: Vec<RuntimeAttempt>,
}

impl RuntimeExecution {
    pub fn runtime_id(&self) -> &str {
        &self.runtime.id
    }

    /// Failed attempts that happened before the runtime that succeeded.
    pub fn failed_attempts(&self) -> impl Iterator<Item = &RuntimeAttempt> {
        self.attempts.iter().filter(|a| !a.ok)
    }

    pub fn did_fallback(&self) -> bool {
        self.attempts.iter().any(|a| !a.ok)
    }
}

/// Holds registered ACP worker runtimes and executes requests through the
/// resolved chain (request hint / default, then ordered fallbacks).
#[derive(Default)]
pub struct RuntimeRegistry {
    runtimes: Vec<Arc<dyn WorkerRuntime>>,
    default_runtime: Option<String>,
    fallbacks: Vec<String>,
}

impl RuntimeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a runtime. Re-registering the same id replaces it in place.
    pub fn register(&mut self, runtime: Arc<dyn WorkerRuntime>) -> &mut Self {
        let id = runtime.descriptor().id;
        if let Some(pos) = self
            .runtimes
            .iter()
            .position(|r| r.descriptor().id == id)
        {
            self.runtimes[pos] = runtime;
        } else {
            self.runtimes.push(runtime);
        }
        self
    }

    pub fn set_default(&mut self, id: impl Into<String>) -> &mut Self {
        let id = id.into();
        let trimmed = id.trim();
        self.default_runtime = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self
    }

    pub fn set_fallbacks<I, S>(&mut self, ids: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.fallbacks = ids
            .into_iter()
            .map(Into::into)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self
    }

    pub fn default_runtime(&self) -> Option<&str> {
        self.default_runtime.as_deref()
    }

    pub fn fallbacks(&self) -> &[String] {
        &self.fallbacks
    }

    pub fn is_empty(&self) -> bool {
        self.runtimes.is_empty()
    }

    pub fn ids(&self) -> Vec<String> {
        self.runtimes.iter().map(|r| r.descriptor().id).collect()
    }

    pub fn has(&self, id: &str) -> bool {
        self.runtimes.iter().any(|r| r.descriptor().id == id)
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn WorkerRuntime>> {
        self.runtimes
            .iter()
            .find(|r| r.descriptor().id == id)
            .cloned()
    }

    pub fn descriptors(&self) -> Vec<RuntimeDescriptor> {
        self.runtimes.iter().map(|r| r.descriptor()).collect()
    }

    /// Resolve the ordered execution chain for a request hint.
    pub fn resolve_chain(&self, preferred: Option<&str>) -> Result<Vec<String>, RuntimeError> {
        let hint = preferred.map(str::trim).filter(|s| !s.is_empty());
        let primary = hint
            .or(self.default_runtime.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                RuntimeError::new(
                    "",
                    RuntimeErrorKind::NotConfigured,
                    "no worker runtime configured (set ACP_GATEWAY_URL/WORKER_AGENT or WORKER_RUNTIME)",
                )
            })?
            .to_string();
        if !self.has(&primary) {
            return Err(RuntimeError::new(
                &primary,
                RuntimeErrorKind::UnknownRuntime,
                format!(
                    "worker runtime `{primary}` is not registered (registered: {})",
                    self.ids().join(", ")
                ),
            ));
        }
        let mut chain = vec![primary];
        for fallback in &self.fallbacks {
            if fallback.is_empty() || chain.iter().any(|id| id == fallback) || !self.has(fallback) {
                continue;
            }
            chain.push(fallback.clone());
        }
        Ok(chain)
    }

    /// Execute `req` through the resolved chain. Runtime errors fall through to
    /// the next runtime; the first `Ok(ExecuteResponse)` wins. All runtime
    /// errors yield an aggregate `Err` mentioning every attempted runtime.
    pub async fn execute(&self, req: &ExecuteRequest) -> Result<RuntimeExecution, RuntimeError> {
        let chain = self.resolve_chain(req.runtime.as_deref())?;
        let mut attempts = Vec::new();
        let mut last: Option<RuntimeError> = None;
        for id in &chain {
            let Some(runtime) = self.get(id) else {
                continue;
            };
            let started = Instant::now();
            match runtime.execute(req).await {
                Ok(response) => {
                    attempts.push(RuntimeAttempt {
                        runtime_id: id.clone(),
                        ok: true,
                        duration_ms: started.elapsed().as_millis() as u64,
                        error_kind: None,
                        error: None,
                    });
                    return Ok(RuntimeExecution {
                        response,
                        runtime: runtime.descriptor(),
                        attempts,
                    });
                }
                Err(err) => {
                    attempts.push(RuntimeAttempt {
                        runtime_id: id.clone(),
                        ok: false,
                        duration_ms: started.elapsed().as_millis() as u64,
                        error_kind: Some(err.kind.as_str().to_string()),
                        error: Some(err.message.clone()),
                    });
                    last = Some(err);
                }
            }
        }
        let detail = attempts
            .iter()
            .map(|a| {
                format!(
                    "{}: {}",
                    a.runtime_id,
                    a.error.as_deref().unwrap_or("failed")
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        Err(RuntimeError {
            runtime_id: last
                .as_ref()
                .map(|e| e.runtime_id.clone())
                .unwrap_or_default(),
            kind: last.map(|e| e.kind).unwrap_or(RuntimeErrorKind::Unavailable),
            message: format!("all worker runtimes failed: {detail}"),
        })
    }

    /// Probe every registered runtime (concurrently) for discovery/ops.
    pub async fn statuses(&self) -> Vec<RuntimeStatus> {
        let probes = self.runtimes.iter().map(|runtime| async move {
            let descriptor = runtime.descriptor();
            let health = runtime.health().await;
            RuntimeStatus { descriptor, health }
        });
        join_all(probes).await
    }
}

// ---------------------------------------------------------------------------
// ACP driver (HTTP client to acp-gateway)
// ---------------------------------------------------------------------------

fn default_timeout_ms() -> u64 {
    900_000
}

/// Declarative definition of an ACP agent runtime. Used for the built-in
/// `acp:<WORKER_AGENT>` runtime and for `WORKER_RUNTIMES_CONFIG` entries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpRuntimeSpec {
    /// ACP agent id registered in acp-bridge (runtime id becomes `acp:<agent>`).
    pub agent: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Optional model override (sent as `x-worker-model`).
    #[serde(default)]
    pub model: Option<String>,
    /// Optional gateway base URL override; defaults to `ACP_GATEWAY_URL`.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Per-request timeout in milliseconds (default 900s, min 50ms).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

/// `WorkerRuntime` implementation for the ACP driver: POSTs
/// `ExecuteRequest` to `acp-gateway /api/worker/execute` with
/// `x-worker-agent` / optional `x-worker-model` headers.
pub struct AcpWorkerRuntime {
    descriptor: RuntimeDescriptor,
    base_url: String,
    spec: AcpRuntimeSpec,
    client: Client,
    probe: Client,
}

impl AcpWorkerRuntime {
    pub fn new(spec: AcpRuntimeSpec, gateway_base_url: &str) -> Result<Self, String> {
        let agent = spec.agent.trim().to_string();
        if agent.is_empty() {
            return Err("ACP runtime requires a non-empty agent id".into());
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
            return Err(format!("ACP runtime for agent `{agent}` has no gateway base URL"));
        }
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(format!(
                "ACP runtime for agent `{agent}` has invalid gateway base URL `{base_url}`"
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
            .unwrap_or_else(|| format!("{} (ACP)", agent_display_name(&agent)));
        let description = spec
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "ACP worker agent `{agent}` driven by acp-gateway -> acp-bridge (per-root workspace, artifacts, checks, trace, deploy.json)"
                )
            });
        let descriptor = RuntimeDescriptor {
            id: format!("{ACP_DRIVER}:{agent}"),
            kind: ACP_DRIVER.into(),
            name,
            description,
            endpoint: Some(format!("{base_url}/api/worker/execute")),
            agent,
            model,
        };
        let mut spec = spec;
        spec.agent = descriptor.agent.clone();
        spec.model = descriptor.model.clone();
        spec.base_url = Some(base_url.clone());
        spec.timeout_ms = spec.timeout_ms.max(50);
        let client = Client::builder()
            .timeout(Duration::from_millis(spec.timeout_ms))
            .build()
            .map_err(|e| format!("build HTTP client for `{}` failed: {e}", descriptor.id))?;
        let probe = Client::builder()
            .timeout(Duration::from_millis(2_000))
            .build()
            .map_err(|e| format!("build probe client for `{}` failed: {e}", descriptor.id))?;
        Ok(Self {
            descriptor,
            base_url,
            spec,
            client,
            probe,
        })
    }

    fn map_transport_error(&self, err: reqwest::Error) -> RuntimeError {
        let kind = if err.is_timeout() {
            RuntimeErrorKind::Timeout
        } else if err.is_connect() {
            RuntimeErrorKind::Unavailable
        } else {
            RuntimeErrorKind::Transport
        };
        let message = if err.is_timeout() {
            format!(
                "runtime request timed out after {} ms",
                self.spec.timeout_ms
            )
        } else {
            format!("runtime request failed: {err}")
        };
        RuntimeError::new(&self.descriptor.id, kind, message)
    }
}

fn agent_display_name(agent: &str) -> String {
    match agent.to_ascii_lowercase().as_str() {
        "opencode" => "OpenCode".to_string(),
        "codex" | "codex-acp" => "Codex".to_string(),
        "dsh" => "DSH".to_string(),
        "mock" => "Mock ACP Agent".to_string(),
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
    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && let Some(err) = value.get("error").and_then(Value::as_str)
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

impl WorkerRuntime for AcpWorkerRuntime {
    fn descriptor(&self) -> RuntimeDescriptor {
        self.descriptor.clone()
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, RuntimeHealth> {
        Box::pin(async move {
            let url = format!("{}/health", self.base_url);
            match self.probe.get(&url).send().await {
                Ok(response) => {
                    let status = response.status();
                    let text = response.text().await.unwrap_or_default();
                    if !status.is_success() {
                        return RuntimeHealth::down(format!("gateway health HTTP {}", status.as_u16()));
                    }
                    let detail = serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|value| {
                            let service = value.get("service").and_then(Value::as_str);
                            let bridge_ok = value.get("bridge_ok").and_then(Value::as_bool);
                            match (service, bridge_ok) {
                                (Some(s), Some(true)) => Some(format!("{s} (bridge reachable)")),
                                (Some(s), Some(false)) => Some(format!("{s} (bridge unreachable)")),
                                (Some(s), None) => Some(s.to_string()),
                                _ => None,
                            }
                        })
                        .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                    RuntimeHealth::ok(detail)
                }
                Err(err) if err.is_timeout() => {
                    RuntimeHealth::down("gateway health check timed out (2s)")
                }
                Err(err) => RuntimeHealth::down(format!("unreachable: {err}")),
            }
        })
    }

    fn execute<'a>(
        &'a self,
        req: &'a ExecuteRequest,
    ) -> BoxFuture<'a, Result<ExecuteResponse, RuntimeError>> {
        Box::pin(async move {
            let url = format!("{}/api/worker/execute", self.base_url);
            let mut builder = self
                .client
                .post(&url)
                .header("x-worker-agent", &self.descriptor.agent)
                .json(req);
            if let Some(model) = self.descriptor.model.as_deref() {
                builder = builder.header("x-worker-model", model);
            }
            let response = builder
                .send()
                .await
                .map_err(|e| self.map_transport_error(e))?;
            let status = response.status();
            let text = response.text().await.map_err(|err| {
                RuntimeError::new(
                    &self.descriptor.id,
                    RuntimeErrorKind::Transport,
                    format!("read gateway response failed: {err}"),
                )
            })?;
            if !status.is_success() {
                let kind = if status.is_client_error() {
                    RuntimeErrorKind::Rejected
                } else {
                    RuntimeErrorKind::Unavailable
                };
                return Err(RuntimeError::new(
                    &self.descriptor.id,
                    kind,
                    format!("HTTP {}: {}", status.as_u16(), error_detail(&text)),
                ));
            }
            serde_json::from_str::<ExecuteResponse>(&text).map_err(|err| {
                RuntimeError::new(
                    &self.descriptor.id,
                    RuntimeErrorKind::Protocol,
                    format!(
                        "invalid ExecuteResponse: {err}; body={}",
                        truncate(text.trim(), 200)
                    ),
                )
            })
        })
    }
}

// ---------------------------------------------------------------------------
// Config file + registry assembly
// ---------------------------------------------------------------------------

/// `WORKER_RUNTIMES_CONFIG` file shape: additional ACP agents sharing the
/// gateway. A bare array of [`AcpRuntimeSpec`] is also accepted.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RuntimeConfigFile {
    #[serde(default)]
    pub default_runtime: Option<String>,
    #[serde(default)]
    pub fallbacks: Option<Vec<String>>,
    #[serde(default)]
    pub runtimes: Vec<AcpRuntimeSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RuntimeConfigShape {
    File(RuntimeConfigFile),
    List(Vec<AcpRuntimeSpec>),
}

impl RuntimeConfigShape {
    fn into_file(self) -> RuntimeConfigFile {
        match self {
            RuntimeConfigShape::File(file) => file,
            RuntimeConfigShape::List(runtimes) => RuntimeConfigFile {
                runtimes,
                ..Default::default()
            },
        }
    }
}

/// Parse a comma/whitespace separated runtime id list. Empty / `off` / `none` /
/// `-` mean "no runtimes".
pub fn parse_runtime_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed == "-"
    {
        return Vec::new();
    }
    trimmed
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn endpoint_enabled(url: &str) -> bool {
    let trimmed = url.trim();
    !(trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed == "0")
}

fn load_config_file(path: &Path) -> RuntimeConfigFile {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<RuntimeConfigShape>(&text) {
            Ok(shape) => shape.into_file(),
            Err(err) => {
                eprintln!(
                    "[orchestrator] invalid WORKER_RUNTIMES_CONFIG {}: {err}",
                    path.display()
                );
                RuntimeConfigFile::default()
            }
        },
        Err(err) => {
            eprintln!(
                "[orchestrator] cannot read WORKER_RUNTIMES_CONFIG {}: {err}",
                path.display()
            );
            RuntimeConfigFile::default()
        }
    }
}

/// Build the ACP runtime registry from orchestrator config: built-in
/// `acp:<WORKER_AGENT>` (when the gateway is enabled) + ACP runtimes from
/// `WORKER_RUNTIMES_CONFIG` + selection/fallback policy.
pub fn build(config: &Config) -> RuntimeRegistry {
    let worker_agent = {
        let raw = config.worker_agent.trim();
        if raw.is_empty() {
            DEFAULT_WORKER_AGENT
        } else {
            raw
        }
    };
    let gateway_base = config
        .acp_gateway_url
        .as_deref()
        .map(str::trim)
        .filter(|s| endpoint_enabled(s));
    let acp_default_id = format!("{ACP_DRIVER}:{worker_agent}");

    let file = config
        .worker_runtimes_config
        .as_deref()
        .map(load_config_file)
        .unwrap_or_default();
    let mut specs: Vec<AcpRuntimeSpec> = Vec::new();
    if let Some(base) = gateway_base {
        specs.push(AcpRuntimeSpec {
            agent: worker_agent.to_string(),
            name: None,
            description: None,
            model: None,
            base_url: Some(base.to_string()),
            timeout_ms: default_timeout_ms(),
        });
    }
    specs.extend(file.runtimes);

    let mut registry = RuntimeRegistry::new();
    for spec in specs {
        let agent = spec.agent.trim().to_string();
        if agent.is_empty() {
            eprintln!("[orchestrator] ignoring ACP runtime entry with empty agent");
            continue;
        }
        let base = spec
            .base_url
            .clone()
            .unwrap_or_else(|| gateway_base.unwrap_or_default().to_string());
        if !endpoint_enabled(&base) {
            eprintln!(
                "[orchestrator] ignoring ACP runtime `acp:{agent}`: no gateway base URL (ACP_GATEWAY_URL is off)"
            );
            continue;
        }
        match AcpWorkerRuntime::new(spec, &base) {
            Ok(runtime) => {
                registry.register(Arc::new(runtime) as Arc<dyn WorkerRuntime>);
            }
            Err(err) => eprintln!("[orchestrator] ACP runtime `acp:{agent}` not registered: {err}"),
        }
    }

    let default_runtime = config
        .worker_runtime
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            file.default_runtime
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| gateway_base.map(|_| acp_default_id.clone()));
    let fallbacks = match &config.worker_fallbacks {
        Some(list) => list.clone(),
        None => file.fallbacks.clone().unwrap_or_default(),
    };
    if let Some(default) = default_runtime {
        registry.set_default(default);
    }
    registry.set_fallbacks(fallbacks);
    if let Some(default) = registry.default_runtime()
        && !registry.has(default)
    {
        eprintln!(
            "[orchestrator] default worker runtime `{default}` is not registered (registered: {})",
            registry.ids().join(", ")
        );
    }
    registry
}

/// Short summary for `/health` and startup logs.
pub fn summary(registry: &RuntimeRegistry) -> Value {
    serde_json::json!({
        "spi": super_agent_contracts::WORKER_RUNTIME_SPI,
        "driver": ACP_DRIVER,
        "default": registry.default_runtime(),
        "fallbacks": registry.fallbacks(),
        "registered": registry.ids(),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::{get, post},
    };
    use serde_json::json;
    use super_agent_contracts::{
        CheckResult, ConversationKind, RuntimeArtifact, ToolTraceStep, Usage, new_id,
    };

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("orch-runtimes-{tag}-{}", new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn base_config() -> Config {
        let mut config = Config::for_tests("http://127.0.0.1:1".into(), "http://127.0.0.1:2".into());
        config.acp_gateway_url = Some("http://127.0.0.1:8085".into());
        config.worker_agent = "opencode".into();
        config
    }

    fn sample_request(runtime: Option<&str>) -> ExecuteRequest {
        ExecuteRequest {
            work_item_id: "wn_1".into(),
            root_work_item_id: "wi_root".into(),
            attempt: 1,
            key: "build".into(),
            title: "Build".into(),
            kind: "build".into(),
            description: "desc".into(),
            instruction: "do it".into(),
            request_text: "request".into(),
            conversation_kind: ConversationKind::Direct,
            dependency_results: vec![],
            revision_note: None,
            runtime: runtime.map(str::to_string),
        }
    }

    #[test]
    fn defaults_derive_acp_runtime_without_local_fallback() {
        let registry = build(&base_config());
        assert_eq!(registry.default_runtime(), Some("acp:opencode"));
        assert!(registry.fallbacks().is_empty());
        assert_eq!(registry.ids(), vec!["acp:opencode"]);
        let acp = registry.descriptors().into_iter().next().unwrap();
        assert_eq!(acp.id, "acp:opencode");
        assert_eq!(acp.kind, "acp");
        assert_eq!(acp.name, "OpenCode (ACP)");
        assert_eq!(acp.agent, "opencode");
        assert_eq!(
            acp.endpoint.as_deref(),
            Some("http://127.0.0.1:8085/api/worker/execute")
        );
        assert_eq!(registry.resolve_chain(None).unwrap(), ["acp:opencode"]);

        // With ACP gateway disabled there is no built-in runtime at all.
        let mut no_gateway = base_config();
        no_gateway.acp_gateway_url = None;
        let registry = build(&no_gateway);
        assert!(registry.is_empty());
        assert_eq!(registry.default_runtime(), None);
        let err = registry.resolve_chain(None).unwrap_err();
        assert_eq!(err.kind, RuntimeErrorKind::NotConfigured);
    }

    #[test]
    fn config_file_adds_acp_agents_and_env_selects_chain() {
        let dir = temp_dir("cfg");
        let cfg_path = dir.join("runtimes.json");
        std::fs::write(
            &cfg_path,
            serde_json::to_string_pretty(&json!({
                "runtimes": [
                    {
                        "agent": "dsh",
                        "name": "DSH (ACP)",
                        "description": "DeepSeek Harness via ACP"
                    },
                    {
                        "agent": "codex",
                        "name": "Codex (ACP)",
                        "model": "codex-mini"
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let mut config = base_config();
        config.worker_runtimes_config = Some(cfg_path);
        let registry = build(&config);
        let ids = registry.ids();
        assert!(ids.contains(&"acp:opencode".to_string()));
        assert!(ids.contains(&"acp:dsh".to_string()));
        assert!(ids.contains(&"acp:codex".to_string()));
        let codex = registry
            .descriptors()
            .into_iter()
            .find(|d| d.id == "acp:codex")
            .unwrap();
        assert_eq!(codex.agent, "codex");
        assert_eq!(codex.model.as_deref(), Some("codex-mini"));
        assert_eq!(
            codex.endpoint.as_deref(),
            Some("http://127.0.0.1:8085/api/worker/execute"),
            "config entries inherit ACP_GATEWAY_URL"
        );
        assert_eq!(
            registry.resolve_chain(Some("acp:dsh")).unwrap(),
            ["acp:dsh"]
        );

        config.worker_runtime = Some("acp:codex".into());
        config.worker_fallbacks = Some(vec!["acp:dsh".into(), "acp:opencode".into()]);
        let registry = build(&config);
        assert_eq!(registry.default_runtime(), Some("acp:codex"));
        assert_eq!(
            registry.resolve_chain(None).unwrap(),
            ["acp:codex", "acp:dsh", "acp:opencode"]
        );

        config.worker_fallbacks = Some(Vec::new());
        let registry = build(&config);
        assert_eq!(registry.resolve_chain(None).unwrap(), ["acp:codex"]);
    }

    #[test]
    fn runtime_list_parser_and_config_file_defaults() {
        assert_eq!(
            parse_runtime_list("acp:codex, acp:dsh"),
            ["acp:codex", "acp:dsh"]
        );
        assert!(parse_runtime_list("none").is_empty());
        assert!(parse_runtime_list(" off ").is_empty());
        assert!(parse_runtime_list("-").is_empty());
        assert!(parse_runtime_list("  ").is_empty());

        let dir = temp_dir("cfg2");
        let cfg_path = dir.join("runtimes.json");
        std::fs::write(
            &cfg_path,
            serde_json::to_string(&json!([{ "agent": "kode", "name": "Kode (ACP)" }])).unwrap(),
        )
        .unwrap();
        let mut config = base_config();
        config.worker_runtimes_config = Some(cfg_path.clone());
        let registry = build(&config);
        assert!(registry.has("acp:kode"));
        assert_eq!(registry.default_runtime(), Some("acp:opencode"));

        std::fs::write(
            &cfg_path,
            serde_json::to_string(&json!({
                "default_runtime": "acp:kode",
                "fallbacks": ["acp:opencode"],
                "runtimes": []
            }))
            .unwrap(),
        )
        .unwrap();
        let registry = build(&config);
        assert_eq!(registry.default_runtime(), Some("acp:kode"));
        assert!(registry.resolve_chain(None).is_err());
    }

    #[tokio::test]
    async fn acp_runtime_forwards_agent_model_and_parses_response() {
        async fn health() -> Json<Value> {
            Json(json!({"status": "ok", "service": "acp-gateway", "bridge_ok": true}))
        }
        async fn execute(
            headers: HeaderMap,
            Json(req): Json<ExecuteRequest>,
        ) -> Json<ExecuteResponse> {
            let agent = headers
                .get("x-worker-agent")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let model = headers
                .get("x-worker-model")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("default");
            Json(ExecuteResponse {
                status: "done".into(),
                summary: format!("agent={agent} model={model} key={}", req.key),
                output: json!({"executor": format!("acp-worker:{agent}")}),
                artifacts: vec![RuntimeArtifact {
                    name: "out.md".into(),
                    media_type: "text/markdown; charset=utf-8".into(),
                    content: "# ok".into(),
                }],
                checks: vec![CheckResult {
                    name: "done".into(),
                    passed: true,
                    detail: "ok".into(),
                }],
                usage: Usage {
                    tokens: 1,
                    wall_clock_ms: 2,
                    executor: format!("acp-worker:{agent}"),
                },
                error: None,
                trace: vec![ToolTraceStep {
                    tool: "write_file".into(),
                    summary: "out.md".into(),
                    ok: true,
                    duration_ms: 1,
                }],
            })
        }
        let app = Router::new()
            .route("/health", get(health))
            .route("/api/worker/execute", post(execute));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let runtime = AcpWorkerRuntime::new(
            AcpRuntimeSpec {
                agent: "codex".into(),
                name: None,
                description: None,
                model: Some("codex-mini".into()),
                base_url: None,
                timeout_ms: 5_000,
            },
            &format!("http://{addr}"),
        )
        .unwrap();
        let descriptor = runtime.descriptor();
        assert_eq!(descriptor.id, "acp:codex");
        assert_eq!(descriptor.kind, "acp");
        assert_eq!(descriptor.name, "Codex (ACP)");
        assert_eq!(descriptor.agent, "codex");
        assert_eq!(descriptor.model.as_deref(), Some("codex-mini"));
        assert_eq!(
            descriptor.endpoint.as_deref(),
            Some(format!("http://{addr}/api/worker/execute").as_str())
        );

        let resp = runtime.execute(&sample_request(None)).await.unwrap();
        assert_eq!(resp.summary, "agent=codex model=codex-mini key=build");
        assert_eq!(resp.artifacts[0].name, "out.md");
        assert_eq!(resp.trace[0].tool, "write_file");
        let health = runtime.health().await;
        assert!(health.ok);
        assert!(health.detail.unwrap().contains("bridge reachable"));
    }

    #[tokio::test]
    async fn acp_runtime_maps_errors_and_timeouts() {
        async fn slow() -> &'static str {
            tokio::time::sleep(Duration::from_millis(400)).await;
            "late"
        }
        let app = Router::new()
            .route(
                "/api/worker/execute",
                post(|| async {
                    (StatusCode::BAD_GATEWAY, Json(json!({"error": "worker agent failed"})))
                }),
            )
            .route("/bad/api/worker/execute", post(|| async { "not json" }))
            .route("/slow/api/worker/execute", post(slow))
            .route(
                "/rej/api/worker/execute",
                post(|| async { (StatusCode::BAD_REQUEST, Json(json!({"error": "unknown ACP agent"}))) }),
            )
            .route("/health", get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "down") }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let spec = |agent: &str, base_url: Option<String>, timeout_ms: u64| AcpRuntimeSpec {
            agent: agent.into(),
            name: None,
            description: None,
            model: None,
            base_url,
            timeout_ms,
        };

        let runtime = AcpWorkerRuntime::new(spec("opencode", None, 5_000), &base).unwrap();
        let err = runtime.execute(&sample_request(None)).await.unwrap_err();
        assert_eq!(err.kind, RuntimeErrorKind::Unavailable);
        assert!(err.message.contains("HTTP 502"), "err={err}");
        assert!(err.message.contains("worker agent failed"), "err={err}");
        assert!(!runtime.health().await.ok);

        let runtime = AcpWorkerRuntime::new(spec("x", Some(format!("{base}/bad")), 5_000), &base).unwrap();
        let err = runtime.execute(&sample_request(None)).await.unwrap_err();
        assert_eq!(err.kind, RuntimeErrorKind::Protocol);

        let runtime = AcpWorkerRuntime::new(spec("x", Some(format!("{base}/rej")), 5_000), &base).unwrap();
        let err = runtime.execute(&sample_request(None)).await.unwrap_err();
        assert_eq!(err.kind, RuntimeErrorKind::Rejected);
        assert!(err.message.contains("unknown ACP agent"), "err={err}");

        let runtime = AcpWorkerRuntime::new(spec("slow", Some(format!("{base}/slow")), 60), &base).unwrap();
        let err = runtime.execute(&sample_request(None)).await.unwrap_err();
        assert_eq!(err.kind, RuntimeErrorKind::Timeout);

        assert!(AcpWorkerRuntime::new(spec("  ", None, 100), &base).is_err());
        assert!(AcpWorkerRuntime::new(spec("opencode", None, 100), "off").is_err());
    }

    #[tokio::test]
    async fn registry_routes_hint_falls_back_and_aggregates_errors() {
        async fn execute(
            State(calls): State<Arc<AtomicUsize>>,
            headers: HeaderMap,
            Json(req): Json<ExecuteRequest>,
        ) -> Result<Json<ExecuteResponse>, (StatusCode, Json<Value>)> {
            calls.fetch_add(1, Ordering::SeqCst);
            let agent = headers
                .get("x-worker-agent")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if agent == "broken" {
                return Err((StatusCode::BAD_GATEWAY, Json(json!({"error": "bridge down"}))));
            }
            Ok(Json(ExecuteResponse {
                status: "done".into(),
                summary: format!("agent={agent} key={}", req.key),
                output: json!({}),
                artifacts: vec![],
                checks: vec![],
                usage: Usage {
                    tokens: 0,
                    wall_clock_ms: 1,
                    executor: format!("acp-worker:{agent}"),
                },
                error: None,
                trace: vec![],
            }))
        }
        async fn ok_health() -> Json<Value> {
            Json(json!({"status": "ok", "service": "acp-gateway"}))
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let app = Router::new()
            .route("/health", get(ok_health))
            .route("/api/worker/execute", post(execute))
            .with_state(calls.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let spec = |agent: &str| AcpRuntimeSpec {
            agent: agent.into(),
            name: None,
            description: None,
            model: None,
            base_url: None,
            timeout_ms: 5_000,
        };
        let mut registry = RuntimeRegistry::new();
        registry.register(Arc::new(AcpWorkerRuntime::new(spec("broken"), &base).unwrap()));
        registry.register(Arc::new(AcpWorkerRuntime::new(spec("codex"), &base).unwrap()));
        registry.set_default("acp:broken");
        registry.set_fallbacks(["acp:codex", "acp:codex", "missing"]);

        // explicit hint routing
        let hinted = registry
            .execute(&sample_request(Some("acp:codex")))
            .await
            .unwrap();
        assert_eq!(hinted.response.summary, "agent=codex key=build");
        assert_eq!(hinted.runtime_id(), "acp:codex");
        assert!(!hinted.did_fallback());

        // default fails -> fallback succeeds; attempts recorded in order
        let fallback = registry.execute(&sample_request(None)).await.unwrap();
        assert_eq!(fallback.runtime_id(), "acp:codex");
        assert!(fallback.did_fallback());
        let attempts: Vec<(&str, bool)> = fallback
            .attempts
            .iter()
            .map(|a| (a.runtime_id.as_str(), a.ok))
            .collect();
        assert_eq!(attempts, vec![("acp:broken", false), ("acp:codex", true)]);
        assert_eq!(fallback.attempts[0].error_kind.as_deref(), Some("unavailable"));
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // unknown hint fails without calling any runtime
        let err = registry
            .execute(&sample_request(Some("acp:missing")))
            .await
            .unwrap_err();
        assert_eq!(err.kind, RuntimeErrorKind::UnknownRuntime);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // all fail -> aggregate message
        let mut only_broken = RuntimeRegistry::new();
        only_broken.register(Arc::new(AcpWorkerRuntime::new(spec("broken"), &base).unwrap()));
        only_broken.set_default("acp:broken");
        let err = only_broken.execute(&sample_request(None)).await.unwrap_err();
        assert!(err.message.contains("all worker runtimes failed"), "err={err}");
        assert!(err.message.contains("acp:broken: HTTP 502"), "err={err}");
    }

    #[tokio::test]
    async fn runtimes_endpoint_lists_registry_and_health() {
        async fn health() -> Json<Value> {
            Json(json!({"status": "ok", "service": "acp-gateway", "bridge_ok": true}))
        }
        let app = Router::new().route("/health", get(health));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let mut config = base_config();
        config.acp_gateway_url = Some(format!("http://{addr}"));
        let data_dir = temp_dir("api-data");
        let state = crate::AppState::load(config, data_dir).await;
        let app = crate::app(state);
        use axum::body::Body;
        use axum::http::Request;
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let resp = app
            .oneshot(Request::get("/api/runtimes").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["spi"], "worker-runtime/v1");
        assert_eq!(json["default_runtime"], "acp:opencode");
        assert_eq!(json["fallbacks"], json!([]));
        let runtimes = json["runtimes"].as_array().unwrap();
        assert_eq!(runtimes.len(), 1);
        assert_eq!(runtimes[0]["id"], "acp:opencode");
        assert_eq!(runtimes[0]["kind"], "acp");
        assert_eq!(runtimes[0]["agent"], "opencode");
        assert_eq!(runtimes[0]["health"]["ok"], true);
    }
}
