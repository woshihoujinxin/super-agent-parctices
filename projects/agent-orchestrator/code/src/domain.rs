//! Pure domain logic: intent classification, planning, DAG validation and state
//! transitions. No I/O happens here, so every rule is unit-testable.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use super_agent_contracts::{
    AcceptanceInfo, ArtifactMeta, Card, CheckResult, DeliveryCard, NodeCard, WorkCard,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    Reply,
    Confirm,
    Plan,
}

impl Intent {
    pub fn as_str(self) -> &'static str {
        match self {
            Intent::Reply => "reply",
            Intent::Confirm => "confirm",
            Intent::Plan => "plan",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentDecision {
    Reply(String),
    Confirm {
        question: String,
        hints: Vec<String>,
    },
    Plan,
}

impl IntentDecision {
    pub fn intent(&self) -> Intent {
        match self {
            IntentDecision::Reply(_) => Intent::Reply,
            IntentDecision::Confirm { .. } => Intent::Confirm,
            IntentDecision::Plan => Intent::Plan,
        }
    }
}

/// Entry intent recognition (M9): reply / confirm / plan.
///
/// Keeps small talk and pure questions out of the DAG, asks one focused
/// clarifying question when a work request lacks an object, and plans the rest.
pub fn classify_intent(text: &str) -> IntentDecision {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();

    if trimmed.is_empty() {
        return IntentDecision::Confirm {
            question: "你想让我完成什么？可以告诉我最终想要的产出物。".into(),
            hints: vec!["输出一份调研报告".into(), "输出方案与实现步骤".into()],
        };
    }

    let greetings = [
        "你好",
        "您好",
        "hi",
        "hello",
        "hey",
        "在吗",
        "早上好",
        "晚上好",
    ];
    let thanks = [
        "谢谢",
        "感谢",
        "thanks",
        "thx",
        "辛苦了",
        "好的",
        "收到",
        "明白",
    ];
    let identity = [
        "你是谁",
        "你能做什么",
        "你会什么",
        "怎么用",
        "使用说明",
        "帮助",
    ];

    if identity.iter().any(|k| compact.contains(k)) {
        return IntentDecision::Reply(
            "我是 Super Agent IM 里的智能协作助手：理解需求 → 拆解 DAG → 调度 worker 执行 → 自检与验收 → 交付产出物。\n\n直接发消息即可，例如：\n• 帮我调研 Rust Web 框架并输出对比报告\n• 帮我设计一个待办事项 API 并给出实现步骤\n• 人工验收：整理一份项目周报模板\n\n闲聊或普通提问我会直接回复；明确要产出物时我才会创建任务。".into(),
        );
    }

    // Pure social messages / acknowledgements (avoid matching long work requests
    // that merely start with "好的，帮我...").
    if compact.chars().count() <= 12
        && (greetings
            .iter()
            .any(|k| compact == *k || compact.starts_with(k))
            || thanks
                .iter()
                .any(|k| compact == *k || compact.starts_with(k)))
    {
        let reply = if greetings.iter().any(|k| compact.starts_with(k)) {
            "你好，我是超级助手。直接告诉我你要完成什么：需要交付物的工作我会自动拆解、调度 worker 执行，并把产出物交给你。"
        } else {
            "不客气。还有需要交付的工作随时告诉我；需要产出物时我会自动拆解并执行。"
        };
        return IntentDecision::Reply(reply.into());
    }

    let work_verbs = [
        "帮我", "请", "生成", "写", "做", "实现", "开发", "调研", "研究", "分析", "对比", "输出",
        "整理", "设计", "修复", "重构", "总结", "起草", "规划", "制定", "制作", "完成", "给我",
        "产出", "报告", "方案", "周报", "代码",
    ];
    let vague_phrases = [
        "帮我处理一下",
        "帮我做一下",
        "帮我弄一下",
        "帮我看看",
        "处理一下",
        "做一下",
        "搞一下",
        "弄一下",
        "看看这个",
        "安排一下",
        "帮我搞定",
    ];
    let has_work_verb = work_verbs.iter().any(|k| lower.contains(k));

    if vague_phrases.contains(&compact.as_str()) || (compact.chars().count() <= 8 && has_work_verb)
    {
        return IntentDecision::Confirm {
            question: "可以，先确认一下：你希望最终拿到什么产出物？有没有范围、格式或时间要求？"
                .into(),
            hints: vec![
                "输出一份 Markdown 报告".into(),
                "输出方案并给出实现步骤".into(),
                "先帮我拆解任务".into(),
            ],
        };
    }

    let is_question = compact.ends_with('?')
        || compact.ends_with('？')
        || [
            "为什么",
            "怎么",
            "如何",
            "什么是",
            "谁是",
            "解释一下",
            "介绍一下",
            "什么时候",
            "哪个好",
        ]
        .iter()
        .any(|k| compact.starts_with(k));
    if is_question && !has_work_verb {
        return IntentDecision::Reply(
            "这是一个信息性问题，我直接在对话里回复，不创建任务（reply 通道）。\n\n当前演示环境的知识问答为固定回复；需要可交付成果时可以直接说「帮我调研/生成/设计 …」，我会进入 plan 通道拆解并执行。".into(),
        );
    }

    if has_work_verb || compact.chars().count() > 12 {
        return IntentDecision::Plan;
    }

    IntentDecision::Reply(
        "收到。需要我产出什么可以直接告诉我；需要交付物的任务我会自动拆解并执行。".into(),
    )
}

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sector {
    Research,
    Code,
    Generic,
}

fn sector_of(text: &str) -> Sector {
    let lower = text.to_lowercase();
    let research = [
        "调研", "研究", "对比", "报告", "分析", "方案", "选型", "总结", "周报", "模板",
    ];
    let code = [
        "代码", "实现", "开发", "接口", "api", "bug", "修复", "重构", "脚本", "程序", "rust",
        "服务",
    ];
    if research.iter().any(|k| lower.contains(k)) {
        Sector::Research
    } else if code.iter().any(|k| lower.contains(k)) {
        Sector::Code
    } else {
        Sector::Generic
    }
}

fn topic_of(text: &str) -> String {
    let cleaned = text
        .trim()
        .trim_start_matches(|c: char| c.is_whitespace() || "，,。.:：".contains(c));
    let topic: String = cleaned.chars().take(40).collect();
    if topic.is_empty() {
        "未命名任务".into()
    } else {
        topic
    }
}

/// Decompose a work request into a DAG. The plan is fixed once created; later
/// scope changes require aborting the root and submitting a new request.
pub fn build_plan(text: &str) -> Plan {
    let acceptance = parse_acceptance(text);
    let topic = topic_of(text);
    match sector_of(text) {
        Sector::Research => Plan {
            title: format!("调研与报告：{topic}"),
            acceptance,
            max_parallel: 2,
            nodes: vec![
                node(
                    "collect",
                    "资料收集与要点提取",
                    "检索并整理需求相关的一手信息、关键事实与约束。",
                    "collect",
                    &[],
                ),
                node(
                    "compare",
                    "方案对比与评估",
                    "按统一维度对比候选方案，形成推荐结论。",
                    "compare",
                    &[],
                ),
                node(
                    "draft",
                    "撰写交付文档",
                    "综合前置结果，生成可下载的交付报告与清单。",
                    "draft",
                    &["collect", "compare"],
                ),
                node(
                    "verify",
                    "质量校验",
                    "检查交付物完整性、结构与验收清单。",
                    "verify",
                    &["draft"],
                ),
            ],
        },
        Sector::Code => Plan {
            title: format!("实现与交付：{topic}"),
            acceptance,
            max_parallel: 2,
            nodes: vec![
                node(
                    "design",
                    "方案与接口设计",
                    "明确边界、接口契约与失败语义。",
                    "design",
                    &[],
                ),
                node(
                    "build",
                    "编码实现",
                    "按设计落地核心实现并处理边界情况。",
                    "build",
                    &["design"],
                ),
                node(
                    "test",
                    "测试与验证",
                    "覆盖核心路径与失败路径，给出验证结果。",
                    "test",
                    &["build"],
                ),
                node(
                    "doc",
                    "交付说明",
                    "生成可下载的实现与交付说明文档。",
                    "doc",
                    &["test"],
                ),
            ],
        },
        Sector::Generic => Plan {
            title: format!("任务交付：{topic}"),
            acceptance,
            max_parallel: 2,
            nodes: vec![
                node(
                    "analyze",
                    "需求分析与拆解",
                    "梳理目标、约束与交付边界。",
                    "analyze",
                    &[],
                ),
                node(
                    "produce",
                    "制作交付成果",
                    "按需求生成可下载的交付文档与清单。",
                    "produce",
                    &["analyze"],
                ),
                node(
                    "verify",
                    "检查与验收",
                    "检查交付物完整性与验收清单。",
                    "verify",
                    &["produce"],
                ),
            ],
        },
    }
}

fn node(key: &str, title: &str, description: &str, kind: &str, deps: &[&str]) -> PlannedNode {
    PlannedNode {
        key: key.into(),
        title: title.into(),
        description: description.into(),
        kind: kind.into(),
        deps: deps.iter().map(|s| s.to_string()).collect(),
    }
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkNode {
    pub id: String,
    pub key: String,
    pub title: String,
    pub description: String,
    pub kind: String,
    pub deps: Vec<String>,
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
    pub card_message_id: Option<String>,
    pub delivery_message_id: Option<String>,
    pub bundle: Option<DeliveryBundle>,
    pub revision_note: Option<String>,
    pub rejection_reason: Option<String>,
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
                })
                .collect(),
            note: build_note(self),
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
    use super_agent_contracts::{new_id, now_iso};

    #[test]
    fn intent_classification_covers_reply_confirm_plan() {
        assert!(matches!(classify_intent("你好"), IntentDecision::Reply(_)));
        assert!(matches!(classify_intent("谢谢"), IntentDecision::Reply(_)));
        assert!(matches!(
            classify_intent("你是谁"),
            IntentDecision::Reply(_)
        ));
        assert!(matches!(
            classify_intent("帮我处理一下"),
            IntentDecision::Confirm { .. }
        ));
        assert!(matches!(
            classify_intent("做一下"),
            IntentDecision::Confirm { .. }
        ));
        assert_eq!(
            classify_intent("帮我调研 Rust Web 框架并输出对比报告").intent(),
            Intent::Plan
        );
        assert_eq!(
            classify_intent("帮我设计一个待办事项 API 并给出实现步骤").intent(),
            Intent::Plan
        );
        assert_eq!(
            classify_intent("人工验收：整理一份项目周报模板").intent(),
            Intent::Plan
        );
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
    fn plans_are_valid_dags_with_expected_shapes() {
        let research = build_plan("帮我调研 Rust Web 框架并输出对比报告");
        assert_eq!(research.nodes.len(), 4);
        assert_eq!(research.nodes[0].deps, Vec::<String>::new());
        assert_eq!(research.nodes[1].deps, Vec::<String>::new());
        assert_eq!(research.nodes[2].deps, vec!["collect", "compare"]);
        assert!(validate_plan(&research).is_ok());

        let code = build_plan("帮我设计一个待办事项 API 并给出实现步骤");
        assert_eq!(
            code.nodes
                .iter()
                .map(|n| n.key.as_str())
                .collect::<Vec<_>>(),
            vec!["design", "build", "test", "doc"]
        );
        assert!(validate_plan(&code).is_ok());

        let generic = build_plan("人工验收：整理一份项目周报模板");
        assert_eq!(generic.acceptance, AcceptancePolicy::Human);
        assert!(validate_plan(&generic).is_ok());
    }

    #[test]
    fn validate_plan_rejects_cycles_and_unknown_deps() {
        let mut plan = build_plan("帮我写周报");
        plan.nodes[0].deps = vec![plan.nodes[1].key.clone()];
        plan.nodes[1].deps = vec![plan.nodes[0].key.clone()];
        assert!(validate_plan(&plan).unwrap_err().contains("cycle"));

        let mut plan2 = build_plan("帮我写周报");
        plan2.nodes[0].deps = vec!["missing".into()];
        assert!(validate_plan(&plan2).unwrap_err().contains("unknown"));
    }

    #[test]
    fn ready_nodes_respect_dependencies() {
        let plan = build_plan("帮我调研 Rust Web 框架并输出对比报告");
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
                    kind: n.kind.clone(),
                    deps: n.deps.clone(),
                    status: NodeStatus::Pending,
                    attempt: 0,
                    result: None,
                    last_error: None,
                })
                .collect(),
            card_message_id: None,
            delivery_message_id: None,
            bundle: None,
            revision_note: None,
            rejection_reason: None,
            created_at: now.clone(),
            updated_at: now,
        };
        assert_eq!(root.ready_node_keys(), vec!["collect", "compare"]);
        root.nodes[0].status = NodeStatus::Done;
        assert_eq!(root.ready_node_keys(), vec!["compare"]);
        root.nodes[1].status = NodeStatus::Done;
        assert_eq!(root.ready_node_keys(), vec!["draft"]);
        root.nodes[2].status = NodeStatus::Done;
        assert_eq!(root.ready_node_keys(), vec!["verify"]);
        let card = root.work_card();
        assert_eq!(card.nodes[3].status, "ready");
    }
}
