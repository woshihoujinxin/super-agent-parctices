//! Pure domain logic: acceptance policy, DAG validation, ready set and state
//! transitions. No I/O happens here, so every rule is unit-testable.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use super_agent_contracts::{
    AcceptanceInfo, ArtifactMeta, Card, CheckResult, DeliveryCard, NodeCard, ToolTraceStep,
    WorkCard,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceptancePolicy {
    Auto,
    Rule,
    Human,
}

impl AcceptancePolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            AcceptancePolicy::Auto => "auto",
            AcceptancePolicy::Rule => "rule",
            AcceptancePolicy::Human => "human",
        }
    }
}

/// Parse an explicit acceptance request from the user's message. Default is
/// `auto` (no human review) to protect attention.
pub fn parse_acceptance(text: &str) -> AcceptancePolicy {
    if [
        "人工验收",
        "我来验收",
        "需要我验收",
        "待我验收",
        "人工确认",
        "我确认后再交付",
    ]
    .iter()
    .any(|k| text.contains(k))
    {
        AcceptancePolicy::Human
    } else if ["规则验收", "测试通过即通过", "全部检查通过即交付"]
        .iter()
        .any(|k| text.contains(k))
    {
        AcceptancePolicy::Rule
    } else {
        AcceptancePolicy::Auto
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlannedNode {
    pub key: String,
    pub title: String,
    pub description: String,
    /// Concrete, self-contained instruction for the worker of this node.
    #[serde(default)]
    pub instruction: String,
    /// Worker capability hint: collect / compare / draft / verify / design / build / test / doc / analyze / produce.
    pub kind: String,
    /// Dependency keys within the same DAG. Empty means ready at start.
    pub deps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    pub title: String,
    pub acceptance: AcceptancePolicy,
    pub max_parallel: u32,
    pub nodes: Vec<PlannedNode>,
    /// How the plan was produced: `llm` or `heuristic`.
    #[serde(default)]
    pub source: String,
    /// Planner's one-line rationale for the decomposition.
    #[serde(default)]
    pub rationale: String,
    /// Assumptions the planner made (recorded for audit / later review).
    #[serde(default)]
    pub assumptions: Vec<String>,
}

/// Validate DAG structure: unique keys, known dependencies, no cycles.
pub fn validate_plan(plan: &Plan) -> Result<(), String> {
    if plan.nodes.is_empty() {
        return Err("DAG must contain at least one node".into());
    }
    let keys: HashSet<&str> = plan.nodes.iter().map(|n| n.key.as_str()).collect();
    if keys.len() != plan.nodes.len() {
        return Err("duplicate node key".into());
    }
    for n in &plan.nodes {
        for dep in &n.deps {
            if dep == &n.key {
                return Err(format!("node {} depends on itself", n.key));
            }
            if !keys.contains(dep.as_str()) {
                return Err(format!("node {} depends on unknown node {}", n.key, dep));
            }
        }
    }
    // Kahn's algorithm for cycle detection.
    let mut indegree: HashMap<&str, usize> = plan
        .nodes
        .iter()
        .map(|n| (n.key.as_str(), n.deps.len()))
        .collect();
    let mut queue: Vec<&str> = plan
        .nodes
        .iter()
        .filter(|n| n.deps.is_empty())
        .map(|n| n.key.as_str())
        .collect();
    let mut visited = 0;
    while let Some(key) = queue.pop() {
        visited += 1;
        for n in &plan.nodes {
            if n.deps.iter().any(|d| d == key) {
                let entry = indegree.get_mut(n.key.as_str()).unwrap();
                *entry -= 1;
                if *entry == 0 {
                    queue.push(n.key.as_str());
                }
            }
        }
    }
    if visited != plan.nodes.len() {
        return Err("DAG contains a cycle".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Runtime state persisted by the orchestrator
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootState {
    Running,
    Verifying,
    Closed,
    Failed,
    Cancelled,
}

impl RootState {
    pub fn as_str(self) -> &'static str {
        match self {
            RootState::Running => "running",
            RootState::Verifying => "verifying",
            RootState::Closed => "closed",
            RootState::Failed => "failed",
            RootState::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceptanceState {
    NotRequired,
    Pending,
    Accepted,
    Rejected,
}

impl AcceptanceState {
    pub fn as_str(self) -> &'static str {
        match self {
            AcceptanceState::NotRequired => "not_required",
            AcceptanceState::Pending => "pending",
            AcceptanceState::Accepted => "accepted",
            AcceptanceState::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    Pending,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeResult {
    pub summary: String,
    pub output: Value,
    pub artifacts: Vec<ArtifactMeta>,
    pub checks: Vec<CheckResult>,
    /// Tool steps executed by the worker during the latest successful attempt.
    #[serde(default)]
    pub trace: Vec<ToolTraceStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkNode {
    pub id: String,
    pub key: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub instruction: String,
    pub kind: String,
    pub deps: Vec<String>,
    /// Human-readable work item (工单) code from workitem-service, e.g. `WO-0002`.
    #[serde(default)]
    pub ticket_code: Option<String>,
    pub status: NodeStatus,
    pub attempt: u32,
    pub result: Option<NodeResult>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryBundle {
    pub summary: String,
    pub artifacts: Vec<ArtifactMeta>,
    pub checks: Vec<CheckResult>,
    pub node_summaries: Vec<NodeSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeSummary {
    pub key: String,
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootWork {
    pub id: String,
    pub title: String,
    pub request_text: String,
    pub conversation_id: String,
    pub conversation_kind: super_agent_contracts::ConversationKind,
    pub requester_id: String,
    pub requester_name: String,
    pub trigger_message_id: String,
    pub state: RootState,
    pub acceptance: AcceptancePolicy,
    pub acceptance_state: AcceptanceState,
    pub acceptance_by: Option<String>,
    pub max_parallel: u32,
    pub nodes: Vec<WorkNode>,
    /// Planner provenance: `llm` or `heuristic`.
    #[serde(default)]
    pub plan_source: String,
    /// Planner's one-line rationale for the DAG (audit trail).
    #[serde(default)]
    pub plan_rationale: Option<String>,
    /// Assumptions the planner recorded for this plan.
    #[serde(default)]
    pub plan_assumptions: Vec<String>,
    /// Root work item code from workitem-service, e.g. `WO-0001`.
    #[serde(default)]
    pub ticket_code: Option<String>,
    pub card_message_id: Option<String>,
    pub delivery_message_id: Option<String>,
    pub bundle: Option<DeliveryBundle>,
    pub revision_note: Option<String>,
    pub rejection_reason: Option<String>,
    /// Shared context snapshot visible to workers of this root (request,
    /// plan, prior node results/failures, human rejection feedback).
    #[serde(default)]
    pub shared_context: Vec<super_agent_contracts::ContextEntry>,
    pub created_at: String,
    pub updated_at: String,
}

impl RootWork {
    pub fn node(&self, key: &str) -> Option<&WorkNode> {
        self.nodes.iter().find(|n| n.key == key)
    }

    pub fn all_done(&self) -> bool {
        self.nodes.iter().all(|n| n.status == NodeStatus::Done)
    }

    pub fn any_failed(&self) -> bool {
        self.nodes.iter().any(|n| n.status == NodeStatus::Failed)
    }

    /// Nodes with no unfinished dependencies, in plan order.
    pub fn ready_node_keys(&self) -> Vec<String> {
        let done: HashSet<&str> = self
            .nodes
            .iter()
            .filter(|n| n.status == NodeStatus::Done)
            .map(|n| n.key.as_str())
            .collect();
        self.nodes
            .iter()
            .filter(|n| {
                n.status == NodeStatus::Pending && n.deps.iter().all(|d| done.contains(d.as_str()))
            })
            .map(|n| n.key.clone())
            .collect()
    }

    pub fn node_card_status(&self, node: &WorkNode) -> String {
        match node.status {
            NodeStatus::Running => "running".into(),
            NodeStatus::Done => "done".into(),
            NodeStatus::Failed => "failed".into(),
            NodeStatus::Cancelled => "cancelled".into(),
            NodeStatus::Pending => {
                let done: HashSet<&str> = self
                    .nodes
                    .iter()
                    .filter(|n| n.status == NodeStatus::Done)
                    .map(|n| n.key.as_str())
                    .collect();
                if node.deps.iter().all(|d| done.contains(d.as_str())) {
                    "ready".into()
                } else {
                    "blocked".into()
                }
            }
        }
    }

    pub fn work_card(&self) -> WorkCard {
        WorkCard {
            root_id: self.id.clone(),
            title: self.title.clone(),
            state: self.state.as_str().into(),
            acceptance_policy: self.acceptance.as_str().into(),
            max_parallel: self.max_parallel,
            nodes: self
                .nodes
                .iter()
                .map(|n| NodeCard {
                    id: n.id.clone(),
                    key: n.key.clone(),
                    title: n.title.clone(),
                    description: n.description.clone(),
                    status: self.node_card_status(n),
                    depends_on: n.deps.clone(),
                    attempt: n.attempt,
                    summary: n.result.as_ref().map(|r| r.summary.clone()),
                    ticket_id: Some(n.id.clone()),
                    ticket_code: n.ticket_code.clone(),
                    tool_steps: n.result.as_ref().map(|r| r.trace.len() as u32).unwrap_or(0),
                    trace: n
                        .result
                        .as_ref()
                        .map(|r| r.trace.clone())
                        .unwrap_or_default(),
                })
                .collect(),
            note: build_note(self),
            ticket_code: self.ticket_code.clone(),
            plan_source: self.plan_source.clone(),
            plan_rationale: self.plan_rationale.clone(),
        }
    }

    pub fn delivery_card(&self) -> Option<DeliveryCard> {
        let bundle = self.bundle.as_ref()?;
        Some(DeliveryCard {
            root_id: self.id.clone(),
            title: self.title.clone(),
            summary: bundle.summary.clone(),
            artifacts: bundle.artifacts.clone(),
            checks: bundle.checks.clone(),
            acceptance: AcceptanceInfo {
                policy: self.acceptance.as_str().into(),
                state: self.acceptance_state.as_str().into(),
                by: self.acceptance_by.clone(),
            },
            node_count: self.nodes.len(),
            rejection_reason: self.rejection_reason.clone(),
        })
    }

    pub fn delivery_summary(&self) -> String {
        match self.state {
            RootState::Verifying => {
                "任务已执行完成并通过自检，当前等待你人工验收。确认接受后交付才会关闭；如有意见可驳回，我会带着修订意见返工。".into()
            }
            RootState::Closed => "任务已完成，产出物已归档，可点击下载。".into(),
            RootState::Failed => "任务执行失败，请查看节点信息后重新发起或联系管理员。".into(),
            RootState::Cancelled => "任务已取消，当前 DAG 归档为只读。需要变更需求请重新发起新任务。".into(),
            RootState::Running => "任务正在执行中。".into(),
        }
    }

    pub fn delivery_card_message(&self) -> Option<Card> {
        self.delivery_card().map(Card::Delivery)
    }
}

fn build_note(root: &RootWork) -> Option<String> {
    match root.state {
        RootState::Running => {
            let done = root
                .nodes
                .iter()
                .filter(|n| n.status == NodeStatus::Done)
                .count();
            Some(format!(
                "执行中：{done}/{} 个节点完成（并行上限 {}）",
                root.nodes.len(),
                root.max_parallel
            ))
        }
        RootState::Verifying => Some("等待人工验收：接受或驳回".into()),
        RootState::Closed => Some("已交付关闭".into()),
        RootState::Failed => {
            let err = root
                .nodes
                .iter()
                .find(|n| n.status == NodeStatus::Failed)
                .and_then(|n| n.last_error.clone())
                .unwrap_or_else(|| "未知错误".into());
            Some(format!("执行失败：{err}"))
        }
        RootState::Cancelled => Some("任务已取消".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use super_agent_contracts::{new_id, now_iso};

    fn node(key: &str, title: &str, kind: &str, deps: &[&str]) -> PlannedNode {
        PlannedNode {
            key: key.into(),
            title: title.into(),
            description: format!("{title} desc"),
            instruction: format!("完成 {key}"),
            kind: kind.into(),
            deps: deps.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn sample_plan() -> Plan {
        Plan {
            title: "调研与报告".into(),
            acceptance: AcceptancePolicy::Auto,
            max_parallel: 2,
            nodes: vec![
                node("collect", "资料收集", "collect", &[]),
                node("compare", "方案对比", "compare", &[]),
                node("draft", "撰写交付", "draft", &["collect", "compare"]),
                node("verify", "质量校验", "verify", &["draft"]),
            ],
            source: "acp:mock".into(),
            rationale: "mock ACP planner".into(),
            assumptions: vec!["由 mock ACP agent 生成".into()],
        }
    }

    #[test]
    fn acceptance_policy_parsing() {
        assert_eq!(parse_acceptance("帮我写周报"), AcceptancePolicy::Auto);
        assert_eq!(
            parse_acceptance("人工验收：帮我写周报"),
            AcceptancePolicy::Human
        );
        assert_eq!(
            parse_acceptance("我来验收，生成报告"),
            AcceptancePolicy::Human
        );
        assert_eq!(
            parse_acceptance("规则验收：生成报告"),
            AcceptancePolicy::Rule
        );
    }

    #[test]
    fn validate_plan_accepts_acp_plans_and_rejects_cycles_and_unknown_deps() {
        let research = sample_plan();
        assert_eq!(research.nodes.len(), 4);
        assert_eq!(research.nodes[0].deps, Vec::<String>::new());
        assert_eq!(research.nodes[1].deps, Vec::<String>::new());
        assert_eq!(research.nodes[2].deps, vec!["collect", "compare"]);
        assert!(validate_plan(&research).is_ok());

        let mut cyclic = sample_plan();
        cyclic.nodes[0].deps = vec!["verify".into()];
        assert!(validate_plan(&cyclic).unwrap_err().contains("cycle"));

        let mut unknown = sample_plan();
        unknown.nodes[0].deps = vec!["missing".into()];
        assert!(validate_plan(&unknown).unwrap_err().contains("unknown"));
    }

    #[test]
    fn ready_nodes_respect_dependencies() {
        let plan = sample_plan();
        let now = now_iso();
        let mut root = RootWork {
            id: "wi_test".into(),
            title: plan.title,
            request_text: "x".into(),
            conversation_id: "c_agent".into(),
            conversation_kind: super_agent_contracts::ConversationKind::Direct,
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            trigger_message_id: "m1".into(),
            state: RootState::Running,
            acceptance: plan.acceptance,
            acceptance_state: AcceptanceState::NotRequired,
            acceptance_by: None,
            max_parallel: plan.max_parallel,
            nodes: plan
                .nodes
                .iter()
                .map(|n| WorkNode {
                    id: new_id("wn"),
                    key: n.key.clone(),
                    title: n.title.clone(),
                    description: n.description.clone(),
                    instruction: n.instruction.clone(),
                    kind: n.kind.clone(),
                    deps: n.deps.clone(),
                    ticket_code: None,
                    status: NodeStatus::Pending,
                    attempt: 0,
                    result: None,
                    last_error: None,
                })
                .collect(),
            plan_source: plan.source.clone(),
            plan_rationale: Some(plan.rationale.clone()),
            plan_assumptions: plan.assumptions.clone(),
            ticket_code: None,
            card_message_id: None,
            delivery_message_id: None,
            bundle: None,
            revision_note: None,
            rejection_reason: None,
            shared_context: vec![],
            created_at: now.clone(),
            updated_at: now,
        };
        assert_eq!(root.ready_node_keys(), vec!["collect", "compare"]);
        root.nodes[0].status = NodeStatus::Done;
        assert_eq!(root.ready_node_keys(), vec!["compare"]);
        root.nodes[1].status = NodeStatus::Done;
        assert_eq!(root.ready_node_keys(), vec!["draft"]);
        root.nodes[2].status = NodeStatus::Done;
        root.nodes[3].result = Some(NodeResult {
            summary: "校验通过".into(),
            output: json!({}),
            artifacts: vec![],
            checks: vec![],
            trace: vec![ToolTraceStep {
                tool: "read_file".into(),
                summary: "check report".into(),
                ok: true,
                duration_ms: 3,
            }],
        });
        assert_eq!(root.ready_node_keys(), vec!["verify"]);
        let card = root.work_card();
        assert_eq!(card.nodes[3].status, "ready");
        assert_eq!(card.plan_source, "acp:mock");
        assert!(card.plan_rationale.is_some());
        assert_eq!(card.nodes[3].tool_steps, 1);
        assert_eq!(card.nodes[3].trace[0].tool, "read_file");
    }
}
