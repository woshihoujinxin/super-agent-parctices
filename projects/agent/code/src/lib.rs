//! Agent abstraction layer (no ACP, no HTTP, no filesystem details).
//!
//! Planner and Worker are **roles of a job**, not two different execution
//! abstractions. The central abstraction is [`Agent`]: something that can take
//! an [`AgentJob`] (planner job or worker job), execute it, and return an
//! [`AgentOutcome`].
//!
//! Concrete execution backends live outside this crate. The current backend is
//! `acp-agent`, which implements [`Agent`] on top of the ACP driver
//! (`acp-gateway` + `acp-bridge` + a local ACP agent process). This crate only
//! defines the semantics every backend must satisfy:
//!
//! - identity/description ([`AgentDescriptor`]) and health ([`AgentHealth`]);
//! - job/outcome role contracts ([`AgentJob`], [`AgentOutcome`]);
//! - failure classification ([`AgentError`]);
//! - selection and ordered fallback ([`AgentRegistry`]).

use std::{fmt, sync::Arc, time::Instant};

use futures_util::future::{BoxFuture, join_all};
use serde::{Deserialize, Serialize};
use super_agent_contracts::{
    AgentRole, ExecuteRequest, ExecuteResponse, PlannerRequest, PlannerResponse,
};

// ---------------------------------------------------------------------------
// Descriptor / health
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentDescriptor {
    /// Execution binding id, e.g. `acp:opencode` or `acp:mock`.
    pub id: String,
    /// Backend family; `acp` for the ACP implementation.
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Driver endpoint (informational, exposed by discovery APIs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// ACP agent / adapter id registered in the driver, e.g. `opencode`.
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentHealth {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AgentHealth {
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

/// Descriptor + live health returned by discovery APIs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentStatus {
    #[serde(flatten)]
    pub descriptor: AgentDescriptor,
    pub health: AgentHealth,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentErrorKind {
    /// Cannot connect to the backend / upstream (connection refused, 5xx).
    Unavailable,
    /// The backend did not answer within its timeout.
    Timeout,
    /// Transport failed after connecting (reset, read error, ...).
    Transport,
    /// The backend answered, but not with the outcome contract for the job role.
    Protocol,
    /// The backend rejected the request (4xx, e.g. unknown adapter).
    Rejected,
    /// The requested agent id is not registered.
    UnknownAgent,
    /// No default agent / agent chain configured.
    NotConfigured,
}

impl AgentErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentErrorKind::Unavailable => "unavailable",
            AgentErrorKind::Timeout => "timeout",
            AgentErrorKind::Transport => "transport",
            AgentErrorKind::Protocol => "protocol",
            AgentErrorKind::Rejected => "rejected",
            AgentErrorKind::UnknownAgent => "unknown_agent",
            AgentErrorKind::NotConfigured => "not_configured",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentError {
    pub agent_id: String,
    pub kind: AgentErrorKind,
    pub message: String,
}

impl AgentError {
    pub fn new(
        agent_id: impl Into<String>,
        kind: AgentErrorKind,
        message: impl Into<String>,
    ) -> Self {
        Self {
            agent_id: agent_id.into(),
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.agent_id.is_empty() {
            write!(f, "{}: {}", self.kind.as_str(), self.message)
        } else {
            write!(
                f,
                "[{}] {}: {}",
                self.agent_id,
                self.kind.as_str(),
                self.message
            )
        }
    }
}

impl std::error::Error for AgentError {}

// ---------------------------------------------------------------------------
// Jobs and outcomes
// ---------------------------------------------------------------------------

/// One job sent to an Agent. Planner and worker differ only in what the job
/// asks for and what result shape it returns.
#[derive(Debug, Clone)]
pub enum AgentJob {
    Planner(PlannerRequest),
    Worker(ExecuteRequest),
}

impl AgentJob {
    pub fn role(&self) -> AgentRole {
        match self {
            AgentJob::Planner(_) => AgentRole::Planner,
            AgentJob::Worker(_) => AgentRole::Worker,
        }
    }

    pub fn runtime_hint(&self) -> Option<&str> {
        match self {
            AgentJob::Planner(_) => None,
            AgentJob::Worker(req) => req.runtime.as_deref(),
        }
    }

    pub fn shared_context_len(&self) -> usize {
        match self {
            AgentJob::Planner(req) => req.shared_context.len(),
            AgentJob::Worker(req) => req.shared_context.len(),
        }
    }
}

/// Result returned by an Agent for one job. The variant must match the job role.
#[derive(Debug, Clone)]
pub enum AgentOutcome {
    Planner(PlannerResponse),
    Worker(ExecuteResponse),
}

impl AgentOutcome {
    pub fn role(&self) -> AgentRole {
        match self {
            AgentOutcome::Planner(_) => AgentRole::Planner,
            AgentOutcome::Worker(_) => AgentRole::Worker,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentAttempt {
    pub agent_id: String,
    pub ok: bool,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Result of a successful registry execution: which Agent answered plus every
/// attempt made before it (failed fallbacks first, successful last).
#[derive(Debug, Clone)]
pub struct AgentExecution {
    pub outcome: AgentOutcome,
    pub agent: AgentDescriptor,
    pub attempts: Vec<AgentAttempt>,
}

impl AgentExecution {
    pub fn agent_id(&self) -> &str {
        &self.agent.id
    }

    pub fn failed_attempts(&self) -> impl Iterator<Item = &AgentAttempt> {
        self.attempts.iter().filter(|a| !a.ok)
    }

    pub fn did_fallback(&self) -> bool {
        self.attempts.iter().any(|a| !a.ok)
    }
}

// ---------------------------------------------------------------------------
// Agent trait
// ---------------------------------------------------------------------------

/// A concrete Agent execution backend. Implementations adapt one transport
/// (e.g. ACP driver) into the uniform planner/worker job contract.
pub trait Agent: Send + Sync {
    fn descriptor(&self) -> AgentDescriptor;

    fn health<'a>(&'a self) -> BoxFuture<'a, AgentHealth>;

    /// Execute one planner or worker job. `Err` means the execution channel
    /// failed (the registry may fall back to the next Agent); a completed run
    /// with quality problems stays `Ok(...)` and is judged by the orchestrator.
    fn execute<'a>(&'a self, job: &'a AgentJob) -> BoxFuture<'a, Result<AgentOutcome, AgentError>>;
}

// ---------------------------------------------------------------------------
// Registry: selection, ordered fallback, discovery
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct AgentRegistry {
    agents: Vec<Arc<dyn Agent>>,
    default_agent: Option<String>,
    fallbacks: Vec<String>,
}

impl AgentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an Agent. Re-registering the same runtime id replaces it.
    pub fn register(&mut self, agent: Arc<dyn Agent>) -> &mut Self {
        let id = agent.descriptor().id;
        if let Some(pos) = self.agents.iter().position(|a| a.descriptor().id == id) {
            self.agents[pos] = agent;
        } else {
            self.agents.push(agent);
        }
        self
    }

    pub fn set_default(&mut self, id: impl Into<String>) -> &mut Self {
        let trimmed = id.into().trim().to_string();
        self.default_agent = (!trimmed.is_empty()).then_some(trimmed);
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

    pub fn default_agent(&self) -> Option<&str> {
        self.default_agent.as_deref()
    }

    pub fn fallbacks(&self) -> &[String] {
        &self.fallbacks
    }

    pub fn is_empty(&self) -> bool {
        self.agents.is_empty()
    }

    pub fn ids(&self) -> Vec<String> {
        self.agents.iter().map(|a| a.descriptor().id).collect()
    }

    pub fn has(&self, id: &str) -> bool {
        self.agents.iter().any(|a| a.descriptor().id == id)
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn Agent>> {
        self.agents
            .iter()
            .find(|a| a.descriptor().id == id)
            .cloned()
    }

    pub fn descriptors(&self) -> Vec<AgentDescriptor> {
        self.agents.iter().map(|a| a.descriptor()).collect()
    }

    /// Resolve the ordered execution chain for an optional hint.
    pub fn resolve_chain(&self, hint: Option<&str>) -> Result<Vec<String>, AgentError> {
        let hint = hint.map(str::trim).filter(|s| !s.is_empty());
        let primary = hint
            .or(self.default_agent.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AgentError::new(
                    "",
                    AgentErrorKind::NotConfigured,
                    "no agent configured (ACP gateway disabled or default agent missing)",
                )
            })?
            .to_string();
        if !self.has(&primary) {
            return Err(AgentError::new(
                &primary,
                AgentErrorKind::UnknownAgent,
                format!(
                    "agent `{primary}` is not registered (registered: {})",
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

    /// Execute `job` through the resolved chain. A transport/protocol failure
    /// advances to the next Agent; the first matching `Ok(outcome)` wins. If
    /// every Agent fails, an aggregate error naming each attempt is returned.
    pub async fn execute(
        &self,
        hint: Option<&str>,
        job: &AgentJob,
    ) -> Result<AgentExecution, AgentError> {
        let chain = self.resolve_chain(hint)?;
        let mut attempts = Vec::new();
        let mut last: Option<AgentError> = None;
        for id in &chain {
            let Some(agent) = self.get(id) else {
                continue;
            };
            let started = Instant::now();
            let result = match agent.execute(job).await {
                Ok(outcome) if outcome.role() == job.role() => Ok(outcome),
                Ok(outcome) => Err(AgentError::new(
                    id,
                    AgentErrorKind::Protocol,
                    format!(
                        "agent returned {} outcome for {} job",
                        outcome.role().as_str(),
                        job.role().as_str()
                    ),
                )),
                Err(err) => Err(err),
            };
            match result {
                Ok(outcome) => {
                    attempts.push(AgentAttempt {
                        agent_id: id.clone(),
                        ok: true,
                        duration_ms: started.elapsed().as_millis() as u64,
                        error_kind: None,
                        error: None,
                    });
                    return Ok(AgentExecution {
                        outcome,
                        agent: agent.descriptor(),
                        attempts,
                    });
                }
                Err(err) => {
                    attempts.push(AgentAttempt {
                        agent_id: id.clone(),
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
            .map(|a| format!("{}: {}", a.agent_id, a.error.as_deref().unwrap_or("failed")))
            .collect::<Vec<_>>()
            .join("; ");
        Err(AgentError {
            agent_id: last
                .as_ref()
                .map(|e| e.agent_id.clone())
                .unwrap_or_default(),
            kind: last.map(|e| e.kind).unwrap_or(AgentErrorKind::Unavailable),
            message: format!("all agents failed: {detail}"),
        })
    }

    /// Probe every registered Agent concurrently for discovery/ops.
    pub async fn statuses(&self) -> Vec<AgentStatus> {
        let probes = self.agents.iter().map(|agent| async move {
            let descriptor = agent.descriptor();
            let health = agent.health().await;
            AgentStatus { descriptor, health }
        });
        join_all(probes).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super_agent_contracts::{
        AgentRole, ConversationKind, ExecuteRequest, ExecuteResponse, PlannerRequest,
        PlannerResponse, Usage,
    };

    fn descriptor(id: &str) -> AgentDescriptor {
        AgentDescriptor {
            id: id.into(),
            kind: "fake".into(),
            name: id.into(),
            description: String::new(),
            endpoint: None,
            agent: id.strip_prefix("fake:").unwrap_or(id).into(),
            model: None,
        }
    }

    fn planner_response() -> PlannerResponse {
        PlannerResponse {
            decision: "reply".into(),
            reply: Some("hi".into()),
            question: None,
            hints: vec![],
            instruction: None,
            rationale: None,
            assumptions: vec![],
            title: None,
            acceptance: None,
            max_parallel: None,
            nodes: vec![],
            source: "fake".into(),
            agent: Some("fake".into()),
            acp_session_id: None,
            trace: vec![],
        }
    }

    fn worker_response() -> ExecuteResponse {
        ExecuteResponse {
            status: "done".into(),
            summary: "done".into(),
            output: serde_json::json!({}),
            artifacts: vec![],
            checks: vec![],
            usage: Usage {
                tokens: 0,
                wall_clock_ms: 1,
                executor: "fake".into(),
            },
            error: None,
            trace: vec![],
        }
    }

    fn planner_job() -> AgentJob {
        AgentJob::Planner(PlannerRequest {
            conversation_id: "c1".into(),
            conversation_kind: ConversationKind::Direct,
            trigger_id: "t1".into(),
            requester_id: "u1".into(),
            requester_name: "me".into(),
            text: "hello".into(),
            history: vec![],
            agent: None,
            model: None,
            instructions: None,
            shared_context: vec![],
            available_agents: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_context: None,
        })
    }

    fn worker_job(hint: Option<&str>) -> AgentJob {
        AgentJob::Worker(ExecuteRequest {
            work_item_id: "wn1".into(),
            root_work_item_id: "wi1".into(),
            attempt: 1,
            key: "build".into(),
            title: "Build".into(),
            kind: "build".into(),
            description: "desc".into(),
            instruction: "do".into(),
            request_text: "request".into(),
            conversation_kind: ConversationKind::Direct,
            dependency_results: vec![],
            revision_note: None,
            runtime: hint.map(str::to_string),
            instructions: None,
            shared_context: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_context: None,
        })
    }

    struct FakeAgent {
        id: String,
        fail: bool,
        wrong_role: bool,
        calls: Arc<AtomicUsize>,
    }

    impl Agent for FakeAgent {
        fn descriptor(&self) -> AgentDescriptor {
            descriptor(&self.id)
        }

        fn health<'a>(&'a self) -> BoxFuture<'a, AgentHealth> {
            Box::pin(async move { AgentHealth::ok("fake ok") })
        }

        fn execute<'a>(
            &'a self,
            job: &'a AgentJob,
        ) -> BoxFuture<'a, Result<AgentOutcome, AgentError>> {
            let id = self.id.clone();
            let fail = self.fail;
            let wrong_role = self.wrong_role;
            let calls = self.calls.clone();
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                if fail {
                    return Err(AgentError::new(
                        id,
                        AgentErrorKind::Unavailable,
                        "fake down",
                    ));
                }
                if job.role() == AgentRole::Planner {
                    if wrong_role {
                        Ok(AgentOutcome::Worker(worker_response()))
                    } else {
                        Ok(AgentOutcome::Planner(planner_response()))
                    }
                } else if wrong_role {
                    Ok(AgentOutcome::Planner(planner_response()))
                } else {
                    Ok(AgentOutcome::Worker(worker_response()))
                }
            })
        }
    }

    fn fake(id: &str, fail: bool, wrong_role: bool) -> (Arc<dyn Agent>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Arc::new(FakeAgent {
                id: id.into(),
                fail,
                wrong_role,
                calls: calls.clone(),
            }),
            calls,
        )
    }

    #[test]
    fn select_default_hint_and_fallbacks() {
        let mut registry = AgentRegistry::new();
        let (a, _) = fake("fake:a", false, false);
        let (b, _) = fake("fake:b", false, false);
        registry.register(a);
        registry.register(b);
        assert_eq!(
            registry.resolve_chain(Some("fake:x")).unwrap_err().kind,
            AgentErrorKind::UnknownAgent
        );
        assert_eq!(
            registry.resolve_chain(None).unwrap_err().kind,
            AgentErrorKind::NotConfigured
        );
        registry
            .set_default("fake:a")
            .set_fallbacks(["fake:b", "fake:a", "missing", " "]);
        assert_eq!(registry.resolve_chain(None).unwrap(), ["fake:a", "fake:b"]);
        assert_eq!(
            registry.resolve_chain(Some("fake:b")).unwrap(),
            ["fake:b", "fake:a"]
        );
        registry.set_fallbacks(Vec::<String>::new());
        assert_eq!(registry.resolve_chain(Some("fake:b")).unwrap(), ["fake:b"]);
    }

    #[tokio::test]
    async fn executes_planner_and_worker_jobs_on_default_agent() {
        let mut registry = AgentRegistry::new();
        let (a, calls) = fake("fake:a", false, false);
        registry.register(a);
        registry.set_default("fake:a");
        let exec = registry.execute(None, &planner_job()).await.unwrap();
        assert_eq!(exec.agent_id(), "fake:a");
        assert!(matches!(exec.outcome, AgentOutcome::Planner(_)));
        assert!(!exec.did_fallback());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let req = worker_job(None);
        let exec = registry.execute(None, &req).await.unwrap();
        assert!(matches!(exec.outcome, AgentOutcome::Worker(_)));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn falls_back_on_transport_error_and_wrong_role_outcome() {
        let mut registry = AgentRegistry::new();
        let (down, down_calls) = fake("fake:down", true, false);
        let (wrong, wrong_calls) = fake("fake:wrong", false, true);
        let (good, good_calls) = fake("fake:good", false, false);
        registry.register(down);
        registry.register(wrong);
        registry.register(good);
        registry
            .set_default("fake:down")
            .set_fallbacks(["fake:wrong", "fake:good"]);

        let exec = registry
            .execute(None, &worker_job(Some("fake:down")))
            .await
            .unwrap();
        assert_eq!(exec.agent_id(), "fake:good");
        assert!(exec.did_fallback());
        let failed: Vec<_> = exec.failed_attempts().collect();
        assert_eq!(failed.len(), 2);
        assert_eq!(failed[0].error_kind.as_deref(), Some("unavailable"));
        assert_eq!(failed[1].error_kind.as_deref(), Some("protocol"));
        assert_eq!(down_calls.load(Ordering::SeqCst), 1);
        assert_eq!(wrong_calls.load(Ordering::SeqCst), 1);
        assert_eq!(good_calls.load(Ordering::SeqCst), 1);
        assert!(matches!(exec.outcome, AgentOutcome::Worker(_)));
    }

    #[tokio::test]
    async fn aggregates_all_failures_and_probes_statuses() {
        let mut registry = AgentRegistry::new();
        let (a, _) = fake("fake:a", true, false);
        let (b, _) = fake("fake:b", true, false);
        registry.register(a);
        registry.register(b);
        registry.set_default("fake:a").set_fallbacks(["fake:b"]);
        let err = registry.execute(None, &planner_job()).await.unwrap_err();
        assert_eq!(err.kind, AgentErrorKind::Unavailable);
        assert!(err.message.contains("fake:a: fake down"));
        assert!(err.message.contains("fake:b: fake down"));

        let statuses = registry.statuses().await;
        assert_eq!(statuses.len(), 2);
        assert!(statuses.iter().all(|s| s.health.ok));
    }
}
