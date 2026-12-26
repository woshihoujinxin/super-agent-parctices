//! Shared wire contracts for the Super Agent IM microservices.
//!
//! Services only share these serializable DTOs; domain logic lives in each
//! service's own crate.

use serde::{Deserialize, Serialize};

pub const ME_USER_ID: &str = "u_me";
pub const AGENT_USER_ID: &str = "u_agent";
pub const AGENT_NAME: &str = "超级助手";
pub const AGENT_MENTIONS: [&str; 3] = ["@超级助手", "@agent", "@super-agent"];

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
    pub title: String,
    pub color: String,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptanceInfo {
    /// `auto` | `rule` | `human`
    pub policy: String,
    /// `accepted` | `pending` | `rejected`
    pub state: String,
    pub by: Option<String>,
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
}

// ---------------------------------------------------------------------------
// IM -> Orchestrator
// ---------------------------------------------------------------------------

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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TriggerResponse {
    pub accepted: bool,
    /// `reply` | `confirm` | `plan`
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackAck {
    pub message_id: String,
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
    pub content: String,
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
    pub request_text: String,
    pub conversation_kind: ConversationKind,
    pub dependency_results: Vec<DependencyResult>,
    /// Feedback added after a human rejection, used to improve the next attempt.
    pub revision_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeArtifact {
    pub name: String,
    pub media_type: String,
    pub content: String,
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
