//! Shared wire contracts for the Super Agent IM microservices.
//!
//! Services only share these serializable DTOs; domain logic lives in each
//! service's own crate.

use serde::{Deserialize, Serialize};

pub const ME_USER_ID: &str = "u_me";
pub const AGENT_USER_ID: &str = "u_agent";
pub const AGENT_NAME: &str = "超级助手";
pub const AGENT_MENTIONS: [&str; 3] = ["@超级助手", "@agent", "@super-agent"];

/// Wire contract implemented by every Agent execution backend:
/// `AgentJob -> AgentOutcome` exposed by `acp-gateway` (`acp` driver) and
/// selected by the orchestrator's `AgentRegistry`.
pub const AGENT_SPI: &str = "agent/v1";

/// Short, human-readable identifier: `wi_ab12cd34ef56`.
pub fn new_id(prefix: &str) -> String {
    let raw = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}_{}", &raw[..12])
}

/// UTC timestamp in RFC 3339 (seconds precision).
pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

// ---------------------------------------------------------------------------
// IM domain
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UserKind {
    Human,
    Agent,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub name: String,
    pub kind: UserKind,
    /// Position / job title for humans and digital employees.
    pub title: String,
    pub color: String,
    /// For Agent (digital employee) users: optional ACP adapter binding
    /// (e.g. `opencode`, `mock`). `None` follows the default binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_agent: Option<String>,
    /// For Agent (digital employee) users: persona / extra instructions injected
    /// into the Planner and Worker prompts for tasks triggered by this Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Organization membership (2.0). Optional for 1.0 data compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub employee_no: Option<String>,
    /// Active/disabled member status; disabled members cannot be triggered.
    #[serde(default)]
    pub status: MemberStatus,
}

/// Member lifecycle status for humans and digital employees.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemberStatus {
    #[default]
    Active,
    Disabled,
}

impl MemberStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            MemberStatus::Active => "active",
            MemberStatus::Disabled => "disabled",
        }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "active" | "enabled" | "on" => Some(MemberStatus::Active),
            "disabled" | "inactive" | "off" => Some(MemberStatus::Disabled),
            _ => None,
        }
    }
}

/// Organization (tenant) root for the member directory (2.0).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Organization {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub created_at: String,
}

impl Default for Organization {
    fn default() -> Self {
        Self {
            id: "org_default".into(),
            name: "Super Agent 组织".into(),
            description: "人类成员与数字员工共同协作的默认组织".into(),
            created_at: String::new(),
        }
    }
}

/// Platform account mapping (2.0): one member (human or digital employee) maps
/// to one independent account per IM provider. One digital employee = one bot
/// account on Mattermost (never a shared bot masquerading as multiple members).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberIdentity {
    pub id: String,
    pub member_id: String,
    /// IM provider key: `mattermost` | `feishu` | `slack` | `teams` | `wecom` | `dingtalk` | ...
    pub provider: String,
    /// External account id on that platform (e.g. Mattermost bot user id / username).
    pub external_account_id: String,
    /// `bot` for digital employees; `user` for humans.
    #[serde(default = "default_identity_account_type")]
    pub account_type: String,
    /// Display handle / username shown in the admin console.
    #[serde(default)]
    pub display_name: String,
    /// `active` | `disabled`
    #[serde(default = "default_identity_status")]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

fn default_identity_account_type() -> String {
    "bot".into()
}

fn default_identity_status() -> String {
    "active".into()
}

impl Default for MemberIdentity {
    fn default() -> Self {
        Self {
            id: String::new(),
            member_id: String::new(),
            provider: String::new(),
            external_account_id: String::new(),
            account_type: default_identity_account_type(),
            display_name: String::new(),
            status: default_identity_status(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Experience library (2.0): cases -> playbooks -> skills, retrieval & feedback
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExperienceStep {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default)]
    pub instruction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExperienceLesson {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExperienceSource {
    #[serde(default)]
    pub root_ids: Vec<String>,
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default)]
    pub conversation_ids: Vec<String>,
    #[serde(default)]
    pub ticket_codes: Vec<String>,
    #[serde(default)]
    pub artifact_names: Vec<String>,
    #[serde(default)]
    pub root_state: String,
    #[serde(default)]
    pub acceptance_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExperienceQuality {
    /// accepted | failed | cancelled | closed_unaccepted | draft
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub checks_passed: u32,
    #[serde(default)]
    pub checks_total: u32,
    #[serde(default)]
    pub node_count: u32,
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub human_rating: Option<i32>,
    #[serde(default)]
    pub usefulness_up: u32,
    #[serde(default)]
    pub usefulness_down: u32,
    #[serde(default)]
    pub reuse_count: u32,
    #[serde(default)]
    pub success_after_reuse: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExperienceHistory {
    pub at: String,
    pub action: String,
    pub actor: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExperienceItem {
    pub id: String,
    /// case | playbook | skill | note | rule
    pub kind: String,
    /// draft | published | archived | rejected | negative
    pub status: String,
    #[serde(default)]
    pub org_id: String,
    #[serde(default)]
    pub department_id: Option<String>,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    /// org | project | team | private
    #[serde(default = "default_experience_visibility")]
    pub visibility: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub task_types: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub stacks: Vec<String>,
    #[serde(default)]
    pub applicability: Vec<String>,
    #[serde(default)]
    pub plan_outline: Vec<String>,
    #[serde(default)]
    pub steps: Vec<ExperienceStep>,
    #[serde(default)]
    pub worker_hints: Vec<String>,
    #[serde(default)]
    pub verification: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub lessons: Vec<ExperienceLesson>,
    #[serde(default)]
    pub source: ExperienceSource,
    #[serde(default)]
    pub derived_from: Vec<String>,
    #[serde(default)]
    pub content_hash: String,
    #[serde(default = "default_experience_version")]
    pub version: u32,
    #[serde(default)]
    pub supersedes: Option<String>,
    #[serde(default)]
    pub quality: ExperienceQuality,
    #[serde(default = "default_experience_created_by")]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub last_verified_at: Option<String>,
    #[serde(default)]
    pub history: Vec<ExperienceHistory>,
}

fn default_experience_visibility() -> String {
    "org".into()
}
fn default_experience_version() -> u32 {
    1
}
fn default_experience_created_by() -> String {
    "system".into()
}

impl Default for ExperienceItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: "case".into(),
            status: "draft".into(),
            org_id: "org_default".into(),
            department_id: None,
            team_id: None,
            project_id: None,
            visibility: default_experience_visibility(),
            title: String::new(),
            summary: String::new(),
            task_types: Vec::new(),
            keywords: Vec::new(),
            stacks: Vec::new(),
            applicability: Vec::new(),
            plan_outline: Vec::new(),
            steps: Vec::new(),
            worker_hints: Vec::new(),
            verification: Vec::new(),
            tools: Vec::new(),
            lessons: Vec::new(),
            source: ExperienceSource::default(),
            derived_from: Vec::new(),
            content_hash: String::new(),
            version: default_experience_version(),
            supersedes: None,
            quality: ExperienceQuality::default(),
            created_by: default_experience_created_by(),
            created_at: String::new(),
            updated_at: String::new(),
            last_verified_at: None,
            history: Vec::new(),
        }
    }
}

/// Reference to an experience item injected into a task (stored on RootWork for attribution).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExperienceRef {
    pub item_id: String,
    pub kind: String,
    pub title: String,
    /// planner | worker
    pub stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_key: Option<String>,
    #[serde(default)]
    pub rank: u32,
    #[serde(default)]
    pub score: f32,
}

/// Audit trail event (2.0): who changed which organization entity and when.
/// Actor is `admin` until Admin Console RBAC/SSO lands; records survive restarts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditEvent {
    pub id: String,
    pub at: String,
    #[serde(default)]
    pub actor: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    #[serde(default)]
    pub summary: String,
}

impl Default for AuditEvent {
    fn default() -> Self {
        Self {
            id: String::new(),
            at: String::new(),
            actor: "admin".into(),
            action: String::new(),
            target_type: String::new(),
            target_id: String::new(),
            summary: String::new(),
        }
    }
}

/// Project / repository registry (2.0): a software-factory project owned by an
/// organization, optionally attached to a collaboration team and department.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub org_id: String,
    #[serde(default)]
    pub team_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Local repo path or git URL (source of truth for task worktrees later).
    #[serde(default)]
    pub repo_path: String,
    #[serde(default = "default_project_branch")]
    pub default_branch: String,
    #[serde(default)]
    pub owner_department_id: Option<String>,
    /// `active` | `archived`
    #[serde(default = "default_project_status")]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

fn default_project_branch() -> String {
    "main".into()
}

fn default_project_status() -> String {
    "active".into()
}

impl Default for Project {
    fn default() -> Self {
        Self {
            id: String::new(),
            org_id: String::new(),
            team_id: None,
            name: String::new(),
            description: String::new(),
            repo_path: String::new(),
            default_branch: default_project_branch(),
            owner_department_id: None,
            status: default_project_status(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// Binding between an IM channel/thread and a Project (and optionally a Team).
/// One external channel/thread maps to at most one project.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelBinding {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub team_id: Option<String>,
    /// IM provider key: `mattermost` | `feishu` | `slack` | ...
    #[serde(default = "default_binding_provider")]
    pub provider: String,
    pub external_channel_id: String,
    #[serde(default)]
    pub external_thread_id: String,
    #[serde(default)]
    pub external_team_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub created_at: String,
}

fn default_binding_provider() -> String {
    "mattermost".into()
}

impl Default for ChannelBinding {
    fn default() -> Self {
        Self {
            id: String::new(),
            project_id: String::new(),
            team_id: None,
            provider: default_binding_provider(),
            external_channel_id: String::new(),
            external_thread_id: String::new(),
            external_team_id: String::new(),
            label: String::new(),
            created_at: String::new(),
        }
    }
}

/// Collaboration team (2.0): a temporary or standing squad/project team inside
/// an organization. Mattermost Teams map to this entity — NOT to Organization.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Team {
    pub id: String,
    pub org_id: String,
    pub name: String,
    #[serde(default)]
    pub purpose: String,
    /// `project` | `squad` | `temporary`
    #[serde(default = "default_team_kind")]
    pub kind: String,
    /// `active` | `archived`
    #[serde(default = "default_team_status")]
    pub status: String,
    /// External IM team id (e.g. Mattermost team id) when bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_team_id: Option<String>,
    /// Member ids (humans + digital employees) in this collaboration team.
    #[serde(default)]
    pub member_ids: Vec<String>,
    #[serde(default)]
    pub created_at: String,
}

fn default_team_kind() -> String {
    "squad".into()
}

fn default_team_status() -> String {
    "active".into()
}

impl Default for Team {
    fn default() -> Self {
        Self {
            id: String::new(),
            org_id: String::new(),
            name: String::new(),
            purpose: String::new(),
            kind: default_team_kind(),
            status: default_team_status(),
            external_team_id: None,
            member_ids: Vec::new(),
            created_at: String::new(),
        }
    }
}

/// Department / team node inside an organization. `parent_id` allows a tree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Department {
    pub id: String,
    #[serde(default)]
    pub org_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Direct,
    Group,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub kind: ConversationKind,
    pub title: String,
    pub member_ids: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SenderKind {
    Human,
    Agent,
    System,
}

/// One real tool step performed by a worker while executing a work item.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolTraceStep {
    pub tool: String,
    pub summary: String,
    pub ok: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NodeCard {
    pub id: String,
    pub key: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub depends_on: Vec<String>,
    pub attempt: u32,
    pub summary: Option<String>,
    /// Work item (工单) id backing this DAG node (1:1 with the node).
    #[serde(default)]
    pub ticket_id: Option<String>,
    /// Human-readable work item code (e.g. `WO-0002`).
    #[serde(default)]
    pub ticket_code: Option<String>,
    /// Number of tool steps the worker executed for this node.
    #[serde(default)]
    pub tool_steps: u32,
    /// Short trace of the latest execution attempt (tool name, summary, ok, ms).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trace: Vec<ToolTraceStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkCard {
    pub root_id: String,
    pub title: String,
    pub state: String,
    pub acceptance_policy: String,
    pub max_parallel: u32,
    pub nodes: Vec<NodeCard>,
    pub note: Option<String>,
    /// Root work item code (e.g. `WO-0001`).
    #[serde(default)]
    pub ticket_code: Option<String>,
    /// Who produced the plan: `acp:opencode`, `llm` or `heuristic`.
    #[serde(default)]
    pub plan_source: String,
    /// Planner's one-line rationale for this decomposition.
    #[serde(default)]
    pub plan_rationale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptanceInfo {
    /// `auto` | `rule` | `human`
    pub policy: String,
    /// `accepted` | `pending` | `rejected`
    pub state: String,
    pub by: Option<String>,
}

/// Deployed service summary extracted from a worker's `output.deployment`
/// (gateway `deploy.json` supervisor), surfaced on the delivery card so the
/// user gets a clickable access URL instead of only source artifacts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DeploymentInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeliveryCard {
    pub root_id: String,
    pub title: String,
    pub summary: String,
    pub artifacts: Vec<ArtifactMeta>,
    pub checks: Vec<CheckResult>,
    pub acceptance: AcceptanceInfo,
    pub node_count: usize,
    pub rejection_reason: Option<String>,
    /// Deployed service info when a node produced `deploy.json` and the gateway
    /// started it successfully.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment: Option<DeploymentInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfirmCard {
    pub question: String,
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Card {
    Work(WorkCard),
    Delivery(DeliveryCard),
    Confirm(ConfirmCard),
}

/// A user-provided attachment staged by the IM bridge (image/file/...).
/// `path` points to the downloaded local file; services copy it into the
/// workspace (`uploads/<name>`) before running an agent.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Attachment {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub media_type: String,
    /// Local filesystem path of the downloaded attachment.
    pub path: String,
    #[serde(default)]
    pub size_bytes: u64,
}

/// Safe relative path used inside a gateway workspace for an attachment.
pub fn attachment_rel_path(name: &str) -> String {
    let base = std::path::Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let clean: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ' | '(' | ')') { c } else { '_' })
        .collect();
    let clean = clean.trim().trim_matches('.').to_string();
    let clean = if clean.is_empty() { "attachment".to_string() } else { clean };
    format!("uploads/{clean}")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub sender_kind: SenderKind,
    pub content: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Card>,
    /// Ids of conversation members mentioned in `content` (humans or agents).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    /// Uploaded attachments sent with this message (WebUI / IM).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

// ---------------------------------------------------------------------------
// IM -> Orchestrator
// ---------------------------------------------------------------------------

/// One recent turn of the conversation, forwarded to the planner agent so it
/// can resolve references and keep continuity across messages.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryTurn {
    /// `human` | `agent` | `system`
    pub role: String,
    pub speaker: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentTrigger {
    pub trigger_id: String,
    pub source: String,
    pub conversation_id: String,
    pub conversation_kind: ConversationKind,
    pub message_id: String,
    pub requester_id: String,
    pub requester_name: String,
    pub text: String,
    pub created_at: String,
    /// Recent messages before this one (oldest first), for planner context.
    #[serde(default)]
    pub history: Vec<HistoryTurn>,
    /// Optional ACP agent pinned by the IM command (e.g. `/agent dsh ...`).
    /// When set the planner runs on this agent and nodes default to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// IM Agent user id (e.g. `u_agent` or a custom `u_agent_*`) that should
    /// own the feedback messages/cards produced for this trigger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_user_id: Option<String>,
    /// Optional IM Agent persona/instructions, injected as extra AgentDefinition
    /// instructions for the planner and all workers of this trigger's task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_instructions: Option<String>,
    /// User-provided image/file attachments downloaded by the IM bridge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TriggerResponse {
    pub accepted: bool,
    /// `reply` | `confirm` | `act` | `plan`
    pub intent: String,
    pub root_work_item_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentAction {
    pub root_work_item_id: String,
    /// `accept` | `reject` | `cancel`
    pub action: String,
    pub user_id: String,
    pub user_name: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionResult {
    pub ok: bool,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Orchestrator <-> ACP gateway (AgentJob planner + worker channels)
// ---------------------------------------------------------------------------

/// A DAG node as proposed by a planner agent (before orchestrator normalization).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlannedNodeSpec {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub instruction: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub deps: Vec<String>,
    /// Optional ACP worker adapter chosen by the planner (e.g. `dsh`,
    /// `codex`). `None` uses the orchestrator's default worker runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// Worker agent option exposed to the planner so it can route nodes to a
/// specific ACP adapter registered in acp-bridge.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentOption {
    /// ACP adapter id, e.g. `opencode`, `dsh`, `codex`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// Role of an Agent in one job. Planner and worker are both Agents; the role
/// only describes what the job asks the Agent to do.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Planner,
    Worker,
}

impl AgentRole {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentRole::Planner => "planner",
            AgentRole::Worker => "worker",
        }
    }
}

/// First-class Agent definition: a local ACP agent (opencode / dsh / codex
/// adapter / mock) plus a role profile (instructions, model, shared context).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentDefinition {
    /// Stable id, e.g. `planner:opencode` or `worker:opencode`.
    pub id: String,
    pub name: String,
    pub role: AgentRole,
    /// Execution binding (`acp:<agent>`), the abstraction-level runtime id.
    pub runtime: String,
    /// ACP adapter / agent id registered in acp-bridge, e.g. `opencode`.
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub description: String,
    /// Extra local instructions/persona appended to the role prompt.
    #[serde(default)]
    pub instructions: String,
    /// Whether this Agent reads/writes the shared context board.
    #[serde(default = "default_true")]
    pub shared_context: bool,
}

/// One entry on the shared context board used by planner, workers and humans.
/// Authoritative copy lives in the orchestrator (`contexts` + per-root
/// snapshots); gateway injects it into agent prompts and `AGENT_CONTEXT.md`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextEntry {
    pub at: String,
    /// `human` | `planner:<agent>` | `worker:<node_key>` | `system`
    pub author: String,
    /// `request` | `plan` | `reply` | `confirm` | `node_result` |
    /// `node_failed` | `rejection` | `acceptance` | `cancel`
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_key: Option<String>,
    pub text: String,
}

fn default_true() -> bool {
    true
}

/// Conversation-facing request sent to the planner agent through acp-gateway.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlannerRequest {
    pub conversation_id: String,
    pub conversation_kind: ConversationKind,
    pub trigger_id: String,
    pub requester_id: String,
    pub requester_name: String,
    pub text: String,
    #[serde(default)]
    pub history: Vec<HistoryTurn>,
    /// ACP agent id pinned by the planner `AgentDefinition` (optional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Optional model override for the planner agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Extra local agent instructions/persona from `AgentDefinition`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Shared context entries (human requests, prior plans, worker results).
    #[serde(default)]
    pub shared_context: Vec<ContextEntry>,
    /// Worker agents available for this plan; the planner may set `nodes[].agent`.
    #[serde(default)]
    pub available_agents: Vec<AgentOption>,
    /// Attachments sent with this user message (local paths + metadata).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Worker agent explicitly pinned by the user / conversation (natural
    /// language "用 codex ...", `/agent codex ...`, sticky selection, or a
    /// custom Agent binding). `None` means platform default (not pinned).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_agent: Option<String>,
    /// Retrieved experience hints (published cases/playbooks) formatted for prompt injection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experience_context: Option<String>,
}

/// Structured decision produced by a planner agent (or gateway error fallback).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlannerResponse {
    /// `reply` | `confirm` | `act` | `plan`
    pub decision: String,
    #[serde(default)]
    pub reply: Option<String>,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub hints: Vec<String>,
    /// Direct-execution instruction for `decision=act` (single worker session,
    /// no DAG split; the worker executes tools and answers with conclusion +
    /// evidence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
    #[serde(default)]
    pub assumptions: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub acceptance: Option<String>,
    #[serde(default)]
    pub max_parallel: Option<u32>,
    #[serde(default)]
    pub nodes: Vec<PlannedNodeSpec>,
    /// Provenance, e.g. `acp:opencode`.
    #[serde(default)]
    pub source: String,
    /// Agent adapter id, e.g. `opencode`.
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub acp_session_id: Option<String>,
    /// Agent tool calls observed by the ACP bridge.
    #[serde(default)]
    pub trace: Vec<ToolTraceStep>,
}

// ---------------------------------------------------------------------------
// Orchestrator -> IM
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentFeedback {
    pub conversation_id: String,
    /// When set, update this existing agent message instead of posting a new one.
    pub message_id: Option<String>,
    pub root_work_item_id: Option<String>,
    /// `reply` | `confirm` | `progress` | `verify_ready` | `delivery_bundle` | `error`
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Card>,
    /// IM Agent user id that should appear as the sender of this feedback.
    /// `None` keeps the built-in `u_agent` / 超级助手 identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_user_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackAck {
    pub message_id: String,
}

// ---------------------------------------------------------------------------
// WorkItem / Ticket component (工单组件)
// ---------------------------------------------------------------------------

/// A ticket/work item (工单). The DAG is derived from work items + relations:
/// each DAG node is one task work item; the root work item is the acceptance
/// container; `blocks` relations (predecessor -> successor) are the edges.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkItem {
    pub id: String,
    pub root_id: String,
    /// Human-readable ticket code, e.g. `WO-0001`.
    pub code: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    /// DAG node key (`collect`, `build`, ...); None for the root ticket.
    #[serde(default)]
    pub node_key: Option<String>,
    /// `root` (验收容器) or `task` (DAG 节点工单).
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub instruction: String,
    /// Predecessor work item ids (from `blocks` relations: predecessor -> this).
    #[serde(default)]
    pub blocks: Vec<String>,
    /// Execution status: `idle` | `running` | `done` | `failed` | `cancelled`.
    pub status: String,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub result_summary: Option<String>,
    #[serde(default)]
    pub artifacts: Vec<ArtifactMeta>,
    #[serde(default)]
    pub checks: Vec<CheckResult>,
    #[serde(default)]
    pub last_error: Option<String>,
    /// Root workflow fields (only meaningful on `kind = root`).
    #[serde(default)]
    pub root_state: Option<String>,
    #[serde(default)]
    pub acceptance_policy: Option<String>,
    #[serde(default)]
    pub acceptance_state: Option<String>,
    #[serde(default)]
    pub acceptance_by: Option<String>,
    #[serde(default)]
    pub revision_note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Relation between work items: `parent` (root -> child) or `blocks`
/// (predecessor -> successor). The DAG edges are the `blocks` relations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkItemRelation {
    pub id: String,
    pub root_id: String,
    pub from_id: String,
    pub to_id: String,
    /// `parent` | `blocks`
    pub kind: String,
    pub created_at: String,
}

/// Work item component view of a root task: root ticket, all tickets,
/// relations, and the currently ready task ticket ids (all blocks done).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkItemGraph {
    pub root: WorkItem,
    pub items: Vec<WorkItem>,
    pub relations: Vec<WorkItemRelation>,
    #[serde(default)]
    pub ready_ids: Vec<String>,
}

// ---------------------------------------------------------------------------
// Artifact service
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactMeta {
    pub id: String,
    pub root_id: Option<String>,
    pub name: String,
    pub media_type: String,
    pub size_bytes: u64,
    pub digest: String,
    pub url: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactUpload {
    pub root_id: Option<String>,
    pub name: String,
    pub media_type: String,
    /// Text content (UTF-8). Ignored when `content_base64` is set.
    #[serde(default)]
    pub content: String,
    /// Base64-encoded binary content (images/PDF/etc).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckResult {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

// ---------------------------------------------------------------------------
// Orchestrator -> Runtime
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DependencyResult {
    pub key: String,
    pub title: String,
    pub summary: String,
    pub output: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecuteRequest {
    pub work_item_id: String,
    pub root_work_item_id: String,
    pub attempt: u32,
    pub key: String,
    pub title: String,
    pub kind: String,
    pub description: String,
    /// Concrete, self-contained instruction produced by the planner for this node.
    #[serde(default)]
    pub instruction: String,
    pub request_text: String,
    pub conversation_kind: ConversationKind,
    pub dependency_results: Vec<DependencyResult>,
    /// Feedback added after a human rejection, used to improve the next attempt.
    pub revision_note: Option<String>,
    /// Selection hint for the Agent execution binding (`acp:opencode`,
    /// `acp:codex`, `acp:mock`). `None` uses the orchestrator's default Agent
    /// and ordered fallback chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// Extra worker-agent persona/instructions from `AgentDefinition`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Shared context snapshot (request, plan, prior node results, human
    /// rejection feedback) visible to this worker agent.
    #[serde(default)]
    pub shared_context: Vec<ContextEntry>,
    /// Attachments from the original user request (for this task).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Worker agent explicitly pinned for this task (if any).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_agent: Option<String>,
    /// Retrieved experience hints (published cases/playbooks) formatted for prompt injection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experience_context: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeArtifact {
    pub name: String,
    pub media_type: String,
    /// Text artifact content (empty for binary artifacts).
    #[serde(default)]
    pub content: String,
    /// Base64-encoded binary artifact content (images/PDF/etc).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub tokens: u64,
    pub wall_clock_ms: u64,
    pub executor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecuteResponse {
    pub status: String,
    pub summary: String,
    pub output: serde_json::Value,
    pub artifacts: Vec<RuntimeArtifact>,
    pub checks: Vec<CheckResult>,
    pub usage: Usage,
    pub error: Option<String>,
    /// Tool steps executed during this attempt (empty for pure text fallbacks).
    #[serde(default)]
    pub trace: Vec<ToolTraceStep>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_card_round_trips_with_flattened_type() {
        let card = Card::Work(WorkCard {
            root_id: "wi_1".into(),
            title: "Demo".into(),
            state: "running".into(),
            acceptance_policy: "auto".into(),
            max_parallel: 2,
            nodes: vec![],
            note: None,
            ticket_code: Some("WO-0001".into()),
            plan_source: "heuristic".into(),
            plan_rationale: Some("test".into()),
        });
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["type"], "work");
        let back: Card = serde_json::from_value(json).unwrap();
        assert_eq!(back, card);
    }

    #[test]
    fn ids_have_prefix() {
        let id = new_id("wi");
        assert!(id.starts_with("wi_"));
        assert_eq!(id.len(), 3 + 12);
    }
}
