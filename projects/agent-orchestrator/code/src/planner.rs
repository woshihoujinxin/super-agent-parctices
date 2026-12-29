//! Planner role: turns one user message into a decision through the **ACP
//! planner agent** (`acp-gateway /api/planner/decide`).
//!
//! There is no hand-rolled local LLM or heuristic planner. The gateway owns
//! the planner prompt and output parsing/retry; orchestrator maps the returned
//! `PlannerResponse` into the domain decision (key normalization, kind
//! normalization, DAG validation, human-acceptance override) and preserves the
//! agent provenance (`source = acp:<agent>`).
//!
//! - `reply`: small talk / pure question, answered directly (no WorkItem).
//! - `confirm`: a work request lacking key information, asks one focused question.
//! - `act`: fast path — one direct worker session, no DAG split (mapped to a
//!   1-node `kind=act` Plan so audit/工单/验收/持久化 stay uniform).
//! - `plan`: ACP planner agent produced a request-specific DAG (1-8 nodes).

use std::collections::HashMap;

use serde::Deserialize;
use super_agent_agent::{AgentAttempt, AgentJob, AgentOutcome, AgentRegistry};
use super_agent_contracts::{PlannerRequest, PlannerResponse, ToolTraceStep};

use crate::domain::{
    AcceptancePolicy, Plan, PlannedNode, parse_acceptance, plan_parallel_width, validate_plan,
};

pub const MAX_PLAN_NODES: usize = 8;

#[derive(Debug, Clone)]
pub struct DecisionMeta {
    /// Agent provenance, e.g. `acp:opencode` / `acp:mock`.
    pub source: String,
    pub rationale: String,
    pub assumptions: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum PlannerDecision {
    Reply {
        text: String,
        meta: DecisionMeta,
    },
    Confirm {
        question: String,
        hints: Vec<String>,
        meta: DecisionMeta,
    },
    Plan {
        plan: Plan,
        meta: DecisionMeta,
    },
}

impl PlannerDecision {
    pub fn intent(&self) -> &'static str {
        match self {
            PlannerDecision::Reply { .. } => "reply",
            PlannerDecision::Confirm { .. } => "confirm",
            PlannerDecision::Plan { .. } => "plan",
        }
    }

    pub fn meta(&self) -> &DecisionMeta {
        match self {
            PlannerDecision::Reply { meta, .. }
            | PlannerDecision::Confirm { meta, .. }
            | PlannerDecision::Plan { meta, .. } => meta,
        }
    }
}

// ---------------------------------------------------------------------------
// Planner job through the Agent abstraction
// ---------------------------------------------------------------------------

/// Result of invoking the planner Agent for one trigger.
#[derive(Debug, Clone)]
pub struct PlannerCall {
    pub decision: PlannerDecision,
    /// Agent execution binding that answered, e.g. `acp:opencode`.
    pub runtime_id: String,
    /// ACP adapter id that answered, e.g. `opencode`.
    pub agent: String,
    /// Every Agent attempt (failed fallbacks first, successful last).
    pub attempts: Vec<AgentAttempt>,
    pub acp_session_id: Option<String>,
    pub trace: Vec<ToolTraceStep>,
}

/// Ask the planner Agent (`role=planner`) for a decision through the
/// [`AgentRegistry`] abstraction. Any transport/protocol error or invalid
/// agent output is returned as `Err` (no local planner fallback).
pub async fn decide_with_agent(
    registry: &AgentRegistry,
    runtime_hint: &str,
    request: &PlannerRequest,
) -> Result<PlannerCall, String> {
    let job = AgentJob::Planner(request.clone());
    let execution = registry
        .execute(Some(runtime_hint), &job)
        .await
        .map_err(|err| format!("planner agent failed: {err}"))?;
    let runtime_id = execution.agent.id.clone();
    let agent = execution.agent.agent.clone();
    let attempts = execution.attempts.clone();
    match execution.outcome {
        AgentOutcome::Planner(response) => {
            let acp_session_id = response.acp_session_id.clone();
            let trace = response.trace.clone();
            let decision = decision_from_gateway_response(response, &request.text)?;
            Ok(PlannerCall {
                decision,
                runtime_id,
                agent,
                attempts,
                acp_session_id,
                trace,
            })
        }
        AgentOutcome::Worker(_) => Err("agent returned a worker outcome for a planner job".into()),
    }
}

/// Convert a gateway `PlannerResponse` into a domain decision, applying key
/// sanitation, DAG validation and the human-acceptance override, while
/// preserving the agent provenance in `source`.
pub fn decision_from_gateway_response(
    resp: PlannerResponse,
    user_text: &str,
) -> Result<PlannerDecision, String> {
    let source = if resp.source.trim().is_empty() {
        "acp".to_string()
    } else {
        resp.source.trim().to_string()
    };
    let nodes = resp
        .nodes
        .into_iter()
        .map(|n| RawPlannerNode {
            key: n.key,
            title: n.title,
            description: n.description,
            instruction: n.instruction,
            kind: n.kind,
            deps: n.deps,
            agent: n.agent,
        })
        .collect();
    let raw = RawPlannerOutput {
        decision: resp.decision,
        reply: resp.reply,
        question: resp.question,
        hints: resp.hints,
        rationale: resp.rationale,
        assumptions: resp.assumptions,
        title: resp.title,
        acceptance: resp.acceptance,
        max_parallel: resp.max_parallel,
        instruction: resp.instruction,
        nodes,
    };
    let mut decision = build_decision(&raw, user_text)?;
    match &mut decision {
        PlannerDecision::Reply { meta, .. } | PlannerDecision::Confirm { meta, .. } => {
            meta.source = source;
        }
        PlannerDecision::Plan { plan, meta } => {
            meta.source = source.clone();
            plan.source = source;
        }
    }
    Ok(decision)
}

#[derive(Debug, Clone, Deserialize)]
struct RawPlannerOutput {
    #[serde(default)]
    decision: String,
    #[serde(default)]
    reply: Option<String>,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    hints: Vec<String>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    assumptions: Vec<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    acceptance: Option<String>,
    #[serde(default)]
    max_parallel: Option<u32>,
    #[serde(default)]
    instruction: Option<String>,
    #[serde(default)]
    nodes: Vec<RawPlannerNode>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawPlannerNode {
    #[serde(default)]
    key: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    instruction: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    deps: Vec<String>,
    #[serde(default)]
    agent: Option<String>,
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

fn clean_keys(nodes: &[RawPlannerNode]) -> Result<Vec<String>, String> {
    let mut raw_to_clean: HashMap<String, String> = HashMap::new();
    let mut used: HashMap<String, String> = HashMap::new();
    for (idx, node) in nodes.iter().enumerate() {
        let raw_key = node.key.trim();
        if raw_key.is_empty() {
            return Err(format!("node #{} has an empty key", idx + 1));
        }
        if raw_to_clean.contains_key(raw_key) {
            return Err(format!("duplicate node key `{raw_key}`"));
        }
        let clean = sanitize_key(raw_key, idx + 1);
        if let Some(previous) = used.insert(clean.clone(), raw_key.to_string()) {
            return Err(format!(
                "node keys `{previous}` and `{raw_key}` collide to `{clean}`"
            ));
        }
        raw_to_clean.insert(raw_key.to_string(), clean);
    }
    Ok(nodes
        .iter()
        .map(|node| raw_to_clean[node.key.trim()].clone())
        .collect())
}

fn sanitize_key(raw: &str, index: usize) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        return format!("node_{index}");
    }
    if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("node_{trimmed}")
    } else {
        trimmed
    }
}

fn normalize_kind(raw_kind: &str, title: &str) -> String {
    let kind = raw_kind.trim().to_lowercase();
    let canonical = match kind.as_str() {
        "research" => "collect",
        "code" => "build",
        "review" => "verify",
        "direct" | "quick" => "act",
        "collect" | "compare" | "analyze" | "design" | "build" | "test" | "draft" | "produce"
        | "doc" | "verify" | "act" => kind.as_str(),
        _ => "",
    };
    if !canonical.is_empty() {
        return canonical.to_string();
    }
    // Infer from the node title when the model omitted/typoed `kind`.
    let lower = title.to_lowercase();
    if lower.contains("直接执行") || lower.contains("快速通道") {
        "act".into()
    } else if lower.contains("测试") || lower.contains("验证") {
        "test".into()
    } else if lower.contains("文档") || lower.contains("说明") || lower.contains("报告") {
        "doc".into()
    } else if lower.contains("设计") {
        "design".into()
    } else if lower.contains("实现") || lower.contains("编码") || lower.contains("开发") {
        "build".into()
    } else if lower.contains("收集") || lower.contains("调研") {
        "collect".into()
    } else if lower.contains("对比") {
        "compare".into()
    } else if lower.contains("检查") || lower.contains("校验") {
        "verify".into()
    } else {
        "analyze".into()
    }
}

fn parse_planner_acceptance(raw: Option<&str>, user_text: &str) -> AcceptancePolicy {
    // An explicit user request for human acceptance always wins.
    if parse_acceptance(user_text) == AcceptancePolicy::Human {
        return AcceptancePolicy::Human;
    }
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("human") => AcceptancePolicy::Human,
        Some("rule") => AcceptancePolicy::Rule,
        Some("auto") => AcceptancePolicy::Auto,
        _ => parse_acceptance(user_text),
    }
}

fn build_decision(raw: &RawPlannerOutput, user_text: &str) -> Result<PlannerDecision, String> {
    let decision = raw.decision.trim().to_lowercase();
    let rationale = raw
        .rationale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("ACP planner 决策")
        .to_string();
    let assumptions: Vec<String> = raw
        .assumptions
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(6)
        .collect();

    match decision.as_str() {
        "reply" => {
            let text = raw
                .reply
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "decision=reply requires non-empty `reply`".to_string())?;
            Ok(PlannerDecision::Reply {
                text: text.to_string(),
                meta: DecisionMeta {
                    source: "acp".into(),
                    rationale,
                    assumptions,
                },
            })
        }
        "confirm" => {
            let question = raw
                .question
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "decision=confirm requires non-empty `question`".to_string())?;
            let mut hints: Vec<String> = raw
                .hints
                .iter()
                .map(|s| truncate(s.trim(), 80))
                .filter(|s| !s.is_empty())
                .take(4)
                .collect();
            if hints.is_empty() {
                hints = vec![
                    "输出一份 Markdown 报告".into(),
                    "输出方案与实现步骤".into(),
                    "先帮我拆解任务".into(),
                ];
            }
            Ok(PlannerDecision::Confirm {
                question: question.to_string(),
                hints,
                meta: DecisionMeta {
                    source: "acp".into(),
                    rationale,
                    assumptions,
                },
            })
        }
        "act" => {
            // Fast path: one direct worker session, no planner DAG split.
            // Still runs as a 1-node RootWork so audit/工单/验收/持久化 stay uniform.
            let instruction = raw
                .instruction
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate(s, 4000))
                .unwrap_or_else(|| {
                    format!(
                        "直接使用可用工具完成用户需求，并给出结论与证据。\n用户需求：{}",
                        truncate(user_text.trim(), 3000)
                    )
                });
            let plan_title = raw
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate(s, 80))
                .unwrap_or_else(|| format!("直接执行：{}", truncate(user_text.trim(), 40)));
            let acceptance = parse_planner_acceptance(raw.acceptance.as_deref(), user_text);
            let plan = Plan {
                title: plan_title,
                acceptance,
                max_parallel: 1,
                nodes: vec![PlannedNode {
                    key: "direct".into(),
                    title: "直接执行".into(),
                    description: "快速通道 act：单 Agent 直接执行，不拆 DAG".into(),
                    instruction,
                    kind: "act".into(),
                    deps: vec![],
                    agent: None,
                }],
                source: "acp".into(),
                rationale: rationale.clone(),
                assumptions: assumptions.clone(),
            };
            validate_plan(&plan).map_err(|e| format!("plan DAG invalid: {e}"))?;
            Ok(PlannerDecision::Plan {
                plan,
                meta: DecisionMeta {
                    source: "acp".into(),
                    rationale,
                    assumptions,
                },
            })
        }
        "plan" => {
            if raw.nodes.is_empty() {
                return Err("decision=plan requires at least one node".into());
            }
            if raw.nodes.len() > MAX_PLAN_NODES {
                return Err(format!(
                    "plan has {} nodes (max {MAX_PLAN_NODES})",
                    raw.nodes.len()
                ));
            }
            let clean_keys = clean_keys(&raw.nodes)?;
            let raw_by_key: HashMap<String, String> = raw
                .nodes
                .iter()
                .enumerate()
                .map(|(i, n)| (n.key.trim().to_string(), clean_keys[i].clone()))
                .collect();
            let mut nodes = Vec::with_capacity(raw.nodes.len());
            for (idx, raw_node) in raw.nodes.iter().enumerate() {
                let key = clean_keys[idx].clone();
                let title = {
                    let t = raw_node.title.trim();
                    if t.is_empty() {
                        format!("步骤 {key}")
                    } else {
                        truncate(t, 60)
                    }
                };
                let description = {
                    let d = raw_node.description.trim();
                    if d.is_empty() {
                        title.clone()
                    } else {
                        truncate(d, 300)
                    }
                };
                let instruction = {
                    let explicit = raw_node.instruction.trim();
                    if !explicit.is_empty() {
                        truncate(explicit, 4000)
                    } else if !raw_node.description.trim().is_empty() {
                        format!(
                            "{} 请把结果写成工作区文件并真实运行必要的验证命令。",
                            truncate(raw_node.description.trim(), 1000)
                        )
                    } else {
                        format!("完成节点「{title}」，把交付物写成工作区文件并给出可核对的结果。")
                    }
                };
                let mut deps = Vec::new();
                for dep in &raw_node.deps {
                    let dep = dep.trim();
                    if dep.is_empty() {
                        continue;
                    }
                    let clean = raw_by_key
                        .get(dep)
                        .cloned()
                        .unwrap_or_else(|| sanitize_key(dep, 1));
                    if !deps.contains(&clean) {
                        deps.push(clean);
                    }
                }
                nodes.push(PlannedNode {
                    key,
                    title,
                    description,
                    instruction,
                    kind: normalize_kind(&raw_node.kind, &raw_node.title),
                    deps,
                    agent: raw_node
                        .agent
                        .as_deref()
                        .map(|a| a.trim().to_ascii_lowercase())
                        .filter(|a| !a.is_empty()),
                });
            }
            let plan_title = raw
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate(s, 80))
                .unwrap_or_else(|| format!("任务执行：{}", truncate(user_text.trim(), 40)));
            let acceptance = parse_planner_acceptance(raw.acceptance.as_deref(), user_text);
            // Default 4; never let a low planner value serialize a DAG that has
            // genuinely parallel ready nodes (lift to the DAG's parallel width).
            let requested_parallel = raw.max_parallel.unwrap_or(4).clamp(1, 4);
            let mut plan = Plan {
                title: plan_title,
                acceptance,
                max_parallel: requested_parallel,
                nodes,
                source: "acp".into(),
                rationale: rationale.clone(),
                assumptions: assumptions.clone(),
            };
            validate_plan(&plan).map_err(|e| format!("plan DAG invalid: {e}"))?;
            let width = plan_parallel_width(&plan.nodes, 4);
            plan.max_parallel = requested_parallel.max(width).clamp(1, 4);
            Ok(PlannerDecision::Plan {
                plan,
                meta: DecisionMeta {
                    source: "acp".into(),
                    rationale,
                    assumptions,
                },
            })
        }
        other => Err(format!(
            "unknown decision `{other}` (expected reply|confirm|act|plan)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use acp_agent::{AcpAgent, AcpAgentSpec};
    use super_agent_agent::AgentRegistry;

    use super::*;
    use axum::Json;
    use super_agent_contracts::PlannedNodeSpec;

    fn gateway_plan_response() -> PlannerResponse {
        PlannerResponse {
            decision: "plan".into(),
            reply: None,
            question: None,
            hints: vec![],
            instruction: None,
            rationale: Some("拆成实现与文档两步".into()),
            assumptions: vec!["使用 Node.js".into()],
            title: Some("实现 Node 计算器".into()),
            acceptance: Some("rule".into()),
            max_parallel: Some(1),
            nodes: vec![
                PlannedNodeSpec {
                    key: "Build Impl".into(),
                    title: "实现计算器".into(),
                    description: "写实现与测试".into(),
                    instruction: "写 calculator.js 与 test.js 并运行 node test.js".into(),
                    kind: "code".into(),
                    deps: vec![],
                    agent: None,
                },
                PlannedNodeSpec {
                    key: "doc".into(),
                    title: "写文档".into(),
                    description: "写 README".into(),
                    instruction: "写 README.md 并运行验证".into(),
                    kind: "doc".into(),
                    deps: vec!["Build Impl".into()],
                    agent: None,
                },
            ],
            source: "acp:opencode".into(),
            agent: Some("opencode".into()),
            acp_session_id: Some("ses_1".into()),
            trace: vec![],
        }
    }

    fn gateway_act_response() -> PlannerResponse {
        PlannerResponse {
            decision: "act".into(),
            reply: None,
            question: None,
            hints: vec![],
            instruction: Some("检查 ~/.ssh/config，对 ali/ten 执行非交互 ssh 试连并给出结论".into()),
            rationale: Some("只读探测，单会话可完成".into()),
            assumptions: vec![],
            title: Some("SSH 连通性探测".into()),
            acceptance: Some("auto".into()),
            max_parallel: None,
            nodes: vec![],
            source: "acp:opencode".into(),
            agent: Some("opencode".into()),
            acp_session_id: Some("ses_act".into()),
            trace: vec![],
        }
    }

    #[test]
    fn gateway_act_response_maps_to_single_direct_node() {
        let decision = decision_from_gateway_response(gateway_act_response(), "能连上服务器吗")
            .unwrap();
        assert_eq!(decision.intent(), "plan"); // fast path executes as a 1-node Plan
        match decision {
            PlannerDecision::Plan { plan, meta } => {
                assert_eq!(meta.source, "acp:opencode");
                assert_eq!(plan.title, "SSH 连通性探测");
                assert_eq!(plan.max_parallel, 1);
                assert_eq!(plan.acceptance, AcceptancePolicy::Auto);
                assert_eq!(plan.nodes.len(), 1);
                assert_eq!(plan.nodes[0].key, "direct");
                assert_eq!(plan.nodes[0].kind, "act");
                assert_eq!(plan.nodes[0].deps, Vec::<String>::new());
                assert!(plan.nodes[0].instruction.contains("ssh 试连"));
            }
            other => panic!("expected plan, got {other:?}"),
        }

        // Missing instruction falls back to the user's request text.
        let mut sparse = gateway_act_response();
        sparse.instruction = None;
        sparse.title = None;
        let decision = decision_from_gateway_response(sparse, "看看本机能不能连上").unwrap();
        match decision {
            PlannerDecision::Plan { plan, .. } => {
                assert!(plan.nodes[0].instruction.contains("看看本机能不能连上"));
                assert!(plan.title.starts_with("直接执行："));
            }
            other => panic!("expected plan, got {other:?}"),
        }
    }

    #[test]
    fn gateway_response_maps_plan_and_preserves_agent_source() {
        let decision =
            decision_from_gateway_response(gateway_plan_response(), "帮我写计算器").unwrap();
        assert_eq!(decision.intent(), "plan");
        let meta = decision.meta();
        assert_eq!(meta.source, "acp:opencode");
        assert_eq!(meta.rationale, "拆成实现与文档两步");
        assert_eq!(meta.assumptions, vec!["使用 Node.js"]);
        match decision {
            PlannerDecision::Plan { plan, .. } => {
                assert_eq!(plan.source, "acp:opencode");
                assert_eq!(plan.acceptance, AcceptancePolicy::Rule);
                assert_eq!(plan.nodes[0].key, "build_impl");
                assert_eq!(plan.nodes[0].kind, "build");
                assert_eq!(plan.nodes[1].deps, vec!["build_impl"]);
            }
            other => panic!("expected plan, got {other:?}"),
        }
    }

    #[test]
    fn plan_max_parallel_defaults_to_four_and_lifts_to_dag_width() {
        // Planner omitted max_parallel -> default 4.
        let mut omitted = gateway_plan_response();
        omitted.max_parallel = None;
        match decision_from_gateway_response(omitted, "x").unwrap() {
            PlannerDecision::Plan { plan, .. } => assert_eq!(plan.max_parallel, 4),
            other => panic!("expected plan, got {other:?}"),
        }

        // Planner asked for 1, but two roots are parallel -> lifted to DAG width 2.
        let mut parallel = gateway_plan_response();
        parallel.max_parallel = Some(1);
        parallel.nodes = vec![
            PlannedNodeSpec {
                key: "build_backend".into(),
                title: "后端".into(),
                description: "".into(),
                instruction: "写 server.js".into(),
                kind: "build".into(),
                deps: vec![],
                agent: None,
            },
            PlannedNodeSpec {
                key: "build_frontend".into(),
                title: "前端".into(),
                description: "".into(),
                instruction: "写 public/index.html".into(),
                kind: "build".into(),
                deps: vec![],
                agent: None,
            },
            PlannedNodeSpec {
                key: "write_tests".into(),
                title: "测试".into(),
                description: "".into(),
                instruction: "写 tests 并运行".into(),
                kind: "test".into(),
                deps: vec!["build_backend".into()],
                agent: None,
            },
            PlannedNodeSpec {
                key: "deploy_config".into(),
                title: "部署配置".into(),
                description: "".into(),
                instruction: "创建 deploy.json 并校验".into(),
                kind: "verify".into(),
                deps: vec!["build_backend".into(), "build_frontend".into()],
                agent: None,
            },
            PlannedNodeSpec {
                key: "write_readme".into(),
                title: "文档".into(),
                description: "".into(),
                instruction: "写 README.md".into(),
                kind: "doc".into(),
                deps: vec!["deploy_config".into(), "write_tests".into()],
                agent: None,
            },
        ];
        match decision_from_gateway_response(parallel, "x").unwrap() {
            PlannerDecision::Plan { plan, .. } => {
                assert_eq!(plan_parallel_width(&plan.nodes, 4), 2);
                assert_eq!(plan.max_parallel, 2);
                assert_eq!(
                    plan.nodes[3].deps,
                    vec!["build_backend", "build_frontend"]
                );
            }
            other => panic!("expected plan, got {other:?}"),
        }
    }

    #[test]
    fn gateway_response_applies_human_override_and_rejects_cycles() {
        let auto = gateway_plan_response();
        let human = decision_from_gateway_response(auto, "人工验收：帮我写计算器").unwrap();
        match human {
            PlannerDecision::Plan { plan, .. } => {
                assert_eq!(plan.acceptance, AcceptancePolicy::Human)
            }
            other => panic!("expected plan, got {other:?}"),
        }

        let mut cyclic = gateway_plan_response();
        cyclic.nodes[1].deps = vec!["doc".into()];
        let err = decision_from_gateway_response(cyclic, "x").unwrap_err();
        assert!(err.contains("plan DAG invalid"), "err={err}");

        let mut empty = gateway_plan_response();
        empty.decision = "reply".into();
        empty.reply = Some("   ".into());
        assert!(decision_from_gateway_response(empty, "x").is_err());
    }

    fn planner_request(text: &str) -> PlannerRequest {
        PlannerRequest {
            conversation_id: "c_agent".into(),
            conversation_kind: super_agent_contracts::ConversationKind::Direct,
            trigger_id: "tg_1".into(),
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            text: text.into(),
            history: vec![],
            agent: Some("mock".into()),
            model: Some("mock-model".into()),
            instructions: Some("planner persona".into()),
            shared_context: vec![
                super_agent_contracts::ContextEntry {
                    at: "2026-12-26T00:00:00Z".into(),
                    author: "human".into(),
                    kind: "request".into(),
                    node_key: None,
                    text: "上一轮请求".into(),
                },
                super_agent_contracts::ContextEntry {
                    at: "2026-12-26T00:00:01Z".into(),
                    author: "worker:build".into(),
                    kind: "node_result".into(),
                    node_key: Some("build".into()),
                    text: "build done".into(),
                },
            ],
            available_agents: vec![],
            attachments: vec![],
            pinned_agent: None,
            experience_context: None,
        }
    }

    fn registry_with(agent: AcpAgent) -> AgentRegistry {
        let mut registry = AgentRegistry::new();
        registry.register(Arc::new(agent));
        registry.set_default("acp:mock");
        registry
    }

    #[tokio::test]
    async fn planner_job_requires_a_registered_agent_and_never_falls_back_locally() {
        let req = planner_request("帮我调研 Rust Web 框架");
        let empty = AgentRegistry::new();
        let err = decide_with_agent(&empty, "acp:mock", &req)
            .await
            .unwrap_err();
        assert!(
            err.contains("planner agent failed") && err.contains("not registered"),
            "err={err}"
        );

        // Registered Agent whose ACP gateway is unreachable -> Err (no local planner).
        let dead = AcpAgent::new(AcpAgentSpec::for_agent("mock"), "http://127.0.0.1:1").unwrap();
        let registry = registry_with(dead);
        let err = decide_with_agent(&registry, "acp:mock", &req)
            .await
            .unwrap_err();
        assert!(
            err.contains("planner agent failed") && err.contains("unavailable"),
            "err={err}"
        );
    }

    #[tokio::test]
    async fn planner_job_flows_through_agent_registry_acp_agent_and_gateway() {
        async fn decide(Json(req): Json<PlannerRequest>) -> Json<PlannerResponse> {
            let mut resp = gateway_plan_response();
            resp.source = format!("acp:{}", req.agent.clone().unwrap_or_default());
            resp.title = Some(format!(
                "计划：{} / ctx={} / inst={} / model={}",
                req.text,
                req.shared_context.len(),
                req.instructions.clone().unwrap_or_default(),
                req.model.clone().unwrap_or_default()
            ));
            Json(resp)
        }
        let app = axum::Router::new().route("/api/planner/decide", axum::routing::post(decide));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let agent =
            AcpAgent::new(AcpAgentSpec::for_agent("mock"), &format!("http://{addr}")).unwrap();
        let registry = registry_with(agent);
        let req = planner_request("帮我写计算器");
        let call = decide_with_agent(&registry, "acp:mock", &req)
            .await
            .unwrap();
        assert_eq!(call.runtime_id, "acp:mock");
        assert_eq!(call.agent, "mock");
        assert_eq!(call.attempts.len(), 1);
        assert!(call.attempts[0].ok);
        assert_eq!(call.decision.meta().source, "acp:mock");
        assert!(call.trace.is_empty());
        match call.decision {
            PlannerDecision::Plan { plan, .. } => {
                assert_eq!(
                    plan.title,
                    "计划：帮我写计算器 / ctx=2 / inst=planner persona / model=mock-model"
                );
            }
            other => panic!("expected plan, got {other:?}"),
        }
    }
}
