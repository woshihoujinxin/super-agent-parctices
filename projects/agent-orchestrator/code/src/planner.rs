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
//! - `plan`: ACP planner agent produced a request-specific DAG (1-8 nodes).

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use super_agent_contracts::{PlannerRequest, PlannerResponse};

use crate::domain::{
    AcceptancePolicy, Plan, PlannedNode, parse_acceptance, validate_plan,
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
// ACP gateway planner
// ---------------------------------------------------------------------------

/// Ask the ACP gateway planner agent for a decision. Any transport/HTTP error
/// or invalid agent output is returned as `Err` (no local planner fallback).
pub async fn decide_with_gateway(
    http: &reqwest::Client,
    gateway_url: Option<&str>,
    request: &PlannerRequest,
) -> Result<PlannerDecision, String> {
    let url = gateway_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| "ACP planner gateway is not configured (set ACP_GATEWAY_URL)".to_string())?;
    decide_via_gateway(http, url, request).await
}

async fn decide_via_gateway(
    http: &reqwest::Client,
    gateway_url: &str,
    request: &PlannerRequest,
) -> Result<PlannerDecision, String> {
    let url = format!("{}/api/planner/decide", gateway_url.trim_end_matches('/'));
    let response = http
        .post(&url)
        .json(request)
        .timeout(Duration::from_secs(300))
        .send()
        .await
        .map_err(|e| format!("ACP planner gateway unreachable: {e}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("read ACP planner gateway response failed: {e}"))?;
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| truncate(&text, 250));
        return Err(format!("ACP planner gateway HTTP {status}: {detail}"));
    }
    let resp: PlannerResponse =
        serde_json::from_str(&text).map_err(|e| format!("invalid ACP planner response: {e}"))?;
    decision_from_gateway_response(resp, &request.text)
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
        "collect" | "compare" | "analyze" | "design" | "build" | "test" | "draft" | "produce"
        | "doc" | "verify" => kind.as_str(),
        _ => "",
    };
    if !canonical.is_empty() {
        return canonical.to_string();
    }
    // Infer from the node title when the model omitted/typoed `kind`.
    let lower = title.to_lowercase();
    if lower.contains("测试") || lower.contains("验证") {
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
            let max_parallel = raw.max_parallel.unwrap_or(2).clamp(1, 4);
            let plan = Plan {
                title: plan_title,
                acceptance,
                max_parallel,
                nodes,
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
        other => Err(format!(
            "unknown decision `{other}` (expected reply|confirm|plan)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Json;
    use super_agent_contracts::PlannedNodeSpec;

    fn gateway_plan_response() -> PlannerResponse {
        PlannerResponse {
            decision: "plan".into(),
            reply: None,
            question: None,
            hints: vec![],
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
                },
                PlannedNodeSpec {
                    key: "doc".into(),
                    title: "写文档".into(),
                    description: "写 README".into(),
                    instruction: "写 README.md 并运行验证".into(),
                    kind: "doc".into(),
                    deps: vec!["Build Impl".into()],
                },
            ],
            source: "acp:opencode".into(),
            agent: Some("opencode".into()),
            acp_session_id: Some("ses_1".into()),
            trace: vec![],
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
    fn gateway_response_applies_human_override_and_rejects_cycles() {
        let auto = gateway_plan_response();
        let human =
            decision_from_gateway_response(auto, "人工验收：帮我写计算器").unwrap();
        match human {
            PlannerDecision::Plan { plan, .. } => assert_eq!(plan.acceptance, AcceptancePolicy::Human),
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

    #[tokio::test]
    async fn planner_requires_gateway_and_returns_gateway_errors() {
        let http = reqwest::Client::new();
        let req = PlannerRequest {
            conversation_id: "c_agent".into(),
            conversation_kind: super_agent_contracts::ConversationKind::Direct,
            trigger_id: "tg_1".into(),
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            text: "帮我调研 Rust Web 框架".into(),
            history: vec![],
        };
        let err = decide_with_gateway(&http, None, &req).await.unwrap_err();
        assert!(err.contains("not configured"), "err={err}");

        // Unreachable gateway -> Err (no local planner fallback).
        let err = decide_with_gateway(&http, Some("http://127.0.0.1:1"), &req)
            .await
            .unwrap_err();
        assert!(err.contains("ACP planner gateway"), "err={err}");
    }

    #[tokio::test]
    async fn planner_maps_real_gateway_http_response() {
        async fn decide(Json(req): Json<PlannerRequest>) -> Json<PlannerResponse> {
            let mut resp = gateway_plan_response();
            resp.title = Some(format!("计划：{}", req.text));
            Json(resp)
        }
        let app = axum::Router::new().route(
            "/api/planner/decide",
            axum::routing::post(decide),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let http = reqwest::Client::new();
        let req = PlannerRequest {
            conversation_id: "c_agent".into(),
            conversation_kind: super_agent_contracts::ConversationKind::Direct,
            trigger_id: "tg_2".into(),
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            text: "帮我写计算器".into(),
            history: vec![],
        };
        let decision = decide_with_gateway(&http, Some(&format!("http://{addr}")), &req)
            .await
            .unwrap();
        assert_eq!(decision.meta().source, "acp:opencode");
        match decision {
            PlannerDecision::Plan { plan, .. } => assert_eq!(plan.title, "计划：帮我写计算器"),
            other => panic!("expected plan, got {other:?}"),
        }
    }
}
