//! IM hub microservice.
//!
//! Owns users, conversations and messages, serves the embedded web client,
//! broadcasts realtime events over WebSocket, forwards agent triggers to the
//! orchestrator and accepts agent feedback callbacks.
//!
//! Trigger rules:
//! - Direct chat with the agent: every message triggers the agent.
//! - Group chat that includes the agent: only messages mentioning the agent
//!   (`@超级助手` / `@agent` / `@super-agent`) trigger it.
//! - Any other conversation: plain chat, no agent involvement.

use std::{collections::HashSet, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::Body,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use base64::Engine as _;
use super_agent_contracts::{
    AGENT_MENTIONS, AGENT_NAME, AGENT_USER_ID, AgentAction, AgentFeedback, AgentTrigger,
    Attachment, AuditEvent, Card, ChannelBinding, ChatMessage, Conversation, ConversationKind, Department, FeedbackAck,
    HistoryTurn, MemberIdentity, MemberStatus, Organization, Project, SenderKind, Team, User, UserKind, new_id, now_iso,
};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, RwLock, broadcast};
use tower_http::cors::{Any, CorsLayer};

// ---------------------------------------------------------------------------
// Configuration / state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Config {
    pub orchestrator_url: String,
    /// When set, triggers and task actions are routed to Super Agent v3 (Router/Worker/Task Tree)
    /// instead of the v2 orchestrator (Planner/DAG).
    pub v3_url: Option<String>,
    pub trigger_timeout_ms: u64,
}

impl Config {
    pub fn from_env() -> Self {
        let engine_v3 = std::env::var("TRIGGER_ENGINE")
            .map(|v| v.trim().eq_ignore_ascii_case("v3"))
            .unwrap_or(false);
        let v3_url = std::env::var("V3_URL")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("off"))
            .or_else(|| engine_v3.then(|| "http://127.0.0.1:8092".to_string()));
        Self {
            orchestrator_url: std::env::var("ORCHESTRATOR_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8082".into()),
            v3_url,
            trigger_timeout_ms: std::env::var("IM_TRIGGER_TIMEOUT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(120_000),
        }
    }

    pub fn for_tests() -> Self {
        Self {
            orchestrator_url: "http://127.0.0.1:1".into(),
            v3_url: None,
            trigger_timeout_ms: 500,
        }
    }
}

const HUMAN_COLORS: [&str; 6] = ["#a7c7c2", "#f3c7a2", "#c4b5fd", "#93c5fd", "#f9a8d4", "#fcd34d"];
const AGENT_COLORS: [&str; 5] = ["#f59e0b", "#60a5fa", "#8b5cf6", "#34d399", "#f472b6"];
const RESERVED_AGENT_NAMES: [&str; 3] = ["agent", "super-agent", "超级助手"];

fn pick_color(kind: &UserKind, users: &[User]) -> String {
    let palette = match kind {
        UserKind::Human => &HUMAN_COLORS[..],
        UserKind::Agent => &AGENT_COLORS[..],
    };
    let count = users
        .iter()
        .filter(|u| &u.kind == kind)
        .count()
        .saturating_sub(1);
    palette[count % palette.len()].to_string()
}

fn validate_member_name(
    name: &str,
    users: &[User],
    _kind: &UserKind,
    except_id: Option<&str>,
) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("name is required".into());
    }
    if name.chars().count() > 24 {
        return Err("name is too long (max 24 chars)".into());
    }
    if name.contains('@') || name.chars().any(char::is_whitespace) {
        return Err("name cannot contain spaces or @".into());
    }
    if RESERVED_AGENT_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
    {
        return Err("name is reserved for the built-in agent alias".into());
    }
    if users
        .iter()
        .any(|u| except_id != Some(u.id.as_str()) && u.name.eq_ignore_ascii_case(name))
    {
        return Err(format!("name already exists: {name}"));
    }
    Ok(name.to_string())
}

fn clean_title(raw: Option<&str>, default_title: &str) -> String {
    let title = raw.unwrap_or("").trim();
    let title = if title.is_empty() { default_title } else { title };
    title.chars().take(80).collect()
}

fn clean_binding(raw: Option<&str>) -> Result<Option<String>, String> {
    let binding = raw
        .map(str::trim)
        .map(|v| v.strip_prefix("acp:").unwrap_or(v))
        .filter(|v| !v.is_empty())
        .map(|v| v.to_ascii_lowercase());
    if let Some(binding) = binding.as_deref()
        && (binding.len() > 40
            || !binding
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    {
        return Err("invalid acp_agent binding".into());
    }
    Ok(binding)
}

fn clean_instructions(raw: Option<&str>) -> Result<Option<String>, String> {
    let text = raw.unwrap_or("").trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > 8000 {
        return Err("instructions is too long (max 8000 chars)".into());
    }
    Ok(Some(text.to_string()))
}

fn clean_optional_text(raw: Option<&str>, max_chars: usize) -> Option<String> {
    let text = raw.unwrap_or("").trim();
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(max_chars).collect())
    }
}

fn resolve_department(
    inner: &PersistedState,
    raw: Option<&str>,
    default_department: &str,
) -> Result<String, String> {
    let id = raw.unwrap_or("").trim();
    if id.is_empty() {
        return Ok(default_department.to_string());
    }
    if inner.departments.iter().any(|d| d.id == id) {
        Ok(id.to_string())
    } else {
        Err(format!("unknown department: {id}"))
    }
}

fn resolve_manager(
    inner: &PersistedState,
    raw: Option<&str>,
    self_id: Option<&str>,
) -> Result<Option<String>, String> {
    let id = raw.unwrap_or("").trim();
    if id.is_empty() {
        return Ok(None);
    }
    if Some(id) == self_id {
        return Err("member cannot be their own manager".into());
    }
    if inner.users.iter().any(|u| u.id == id) {
        Ok(Some(id.to_string()))
    } else {
        Err(format!("unknown manager: {id}"))
    }
}

/// Shared update logic for humans and digital employees.
fn apply_member_update(
    inner: &mut PersistedState,
    id: &str,
    body: &UpdateMemberBody,
    require_kind: Option<&UserKind>,
) -> Result<User, String> {
    let Some(index) = inner.users.iter().position(|u| u.id == id) else {
        return Err("member not found".into());
    };
    if let Some(kind) = require_kind
        && &inner.users[index].kind != kind
    {
        return Err("user is not an agent".into());
    }
    let kind = inner.users[index].kind.clone();
    let mut user = inner.users[index].clone();
    if let Some(raw_name) = body.name.as_deref() {
        user.name = validate_member_name(raw_name, &inner.users, &kind, Some(id))?;
    }
    let default_title = if kind == UserKind::Agent { "AI 协作助手" } else { "团队成员" };
    if let Some(raw_title) = body.title.as_deref() {
        user.title = clean_title(Some(raw_title), default_title);
    }
    let org_id = inner.organization.id.clone();
    if let Some(raw_dept) = body.department_id.as_deref() {
        let default_dept = default_department_for(&kind, &user.title);
        user.department_id = Some(resolve_department(inner, Some(raw_dept), default_dept)?);
    }
    if user.department_id.is_none() {
        user.department_id = Some(default_department_for(&kind, &user.title).into());
    }
    if let Some(raw_manager) = body.manager_id.as_deref() {
        user.manager_id = resolve_manager(inner, Some(raw_manager), Some(id))?;
    }
    if let Some(raw_no) = body.employee_no.as_deref() {
        user.employee_no = clean_optional_text(Some(raw_no), 40);
    }
    if let Some(raw_status) = body.status.as_deref() {
        let status = MemberStatus::parse(raw_status)
            .ok_or_else(|| "invalid member status (expected active|disabled)".to_string())?;
        user.status = status;
    }
    if kind == UserKind::Agent {
        if let Some(raw_binding) = body.acp_agent.as_deref() {
            user.acp_agent = clean_binding(Some(raw_binding))?;
        }
        if let Some(raw_instructions) = body.instructions.as_deref() {
            user.instructions = clean_instructions(Some(raw_instructions))?;
        }
    } else if body.acp_agent.is_some() || body.instructions.is_some() {
        return Err("acp_agent/instructions are only valid for digital employees".into());
    }
    user.id = user.id.trim().to_string();
    user.org_id = Some(org_id);
    inner.users[index] = user.clone();
    Ok(user)
}

pub const DEFAULT_ORG_ID: &str = "org_default";
pub const DEPT_PRODUCT: &str = "dept_product";
pub const DEPT_ENGINEERING: &str = "dept_engineering";
pub const DEPT_OPS: &str = "dept_ops";
pub const DEPT_DIGITAL: &str = "dept_digital";

fn default_organization() -> Organization {
    Organization {
        id: DEFAULT_ORG_ID.into(),
        name: "Super Agent 组织".into(),
        description: "人类成员与数字员工共同协作的默认组织".into(),
        created_at: now_iso(),
    }
}

fn default_departments(org_id: &str) -> Vec<Department> {
    let now = now_iso();
    vec![
        Department {
            id: DEPT_PRODUCT.into(),
            org_id: org_id.into(),
            name: "产品部".into(),
            parent_id: None,
            description: "产品规划、需求与验收".into(),
            created_at: now.clone(),
        },
        Department {
            id: DEPT_ENGINEERING.into(),
            org_id: org_id.into(),
            name: "研发部".into(),
            parent_id: None,
            description: "研发、架构与交付".into(),
            created_at: now.clone(),
        },
        Department {
            id: DEPT_OPS.into(),
            org_id: org_id.into(),
            name: "运维部".into(),
            parent_id: None,
            description: "环境、部署与稳定性".into(),
            created_at: now.clone(),
        },
        Department {
            id: DEPT_DIGITAL.into(),
            org_id: org_id.into(),
            name: "数字员工部".into(),
            parent_id: None,
            description: "数字员工（ACP Agent）归属部门".into(),
            created_at: now,
        },
    ]
}

fn default_department_for(kind: &UserKind, title: &str) -> &'static str {
    match kind {
        UserKind::Agent => DEPT_DIGITAL,
        UserKind::Human => {
            let t = title.to_lowercase();
            if t.contains("产品") {
                DEPT_PRODUCT
            } else if t.contains("运维") || t.contains("ops") {
                DEPT_OPS
            } else {
                DEPT_ENGINEERING
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    users: Vec<User>,
    conversations: Vec<Conversation>,
    messages: Vec<ChatMessage>,
    #[serde(default)]
    organization: Organization,
    #[serde(default)]
    departments: Vec<Department>,
    #[serde(default)]
    teams: Vec<Team>,
    #[serde(default)]
    identities: Vec<MemberIdentity>,
    #[serde(default)]
    projects: Vec<Project>,
    #[serde(default)]
    channel_bindings: Vec<ChannelBinding>,
    #[serde(default)]
    audit: Vec<AuditEvent>,
}

impl PersistedState {
    fn seeded() -> Self {
        let now = now_iso();
        let org = default_organization();
        let departments = default_departments(&org.id);
        let users = vec![
            User {
                id: "u_me".into(),
                name: "你".into(),
                kind: UserKind::Human,
                title: "需求人 · 提需求与验收".into(),
                color: "#d9d3c7".into(),
                acp_agent: None,
                instructions: None,
                org_id: Some(DEFAULT_ORG_ID.into()), department_id: Some("dept_engineering".into()), manager_id: None, employee_no: Some("H001".into()), status: MemberStatus::Active,
            },
            User {
                id: "u_lin".into(),
                name: "林晓".into(),
                kind: UserKind::Human,
                title: "产品经理".into(),
                color: "#f3c7a2".into(),
                acp_agent: None,
                instructions: None,
                org_id: Some(DEFAULT_ORG_ID.into()), department_id: Some("dept_product".into()), manager_id: None, employee_no: Some("H002".into()), status: MemberStatus::Active,
            },
            User {
                id: "u_chen".into(),
                name: "陈默".into(),
                kind: UserKind::Human,
                title: "后端工程师".into(),
                color: "#a7c7c2".into(),
                acp_agent: None,
                instructions: None,
                org_id: Some(DEFAULT_ORG_ID.into()), department_id: Some("dept_engineering".into()), manager_id: None, employee_no: Some("H003".into()), status: MemberStatus::Active,
            },
            User {
                id: AGENT_USER_ID.into(),
                name: AGENT_NAME.into(),
                kind: UserKind::Agent,
                title: "AI 协作助手 · 拆解 / 执行 / 交付".into(),
                color: "#f59e0b".into(),
                acp_agent: None,
                instructions: None,
                org_id: Some(DEFAULT_ORG_ID.into()), department_id: Some("dept_digital".into()), manager_id: Some("u_me".to_string()), employee_no: Some("D001".into()), status: MemberStatus::Active,
            },
        ];
        let conversations = vec![
            Conversation {
                id: "c_agent".into(),
                kind: ConversationKind::Direct,
                title: String::new(),
                member_ids: vec!["u_me".into(), AGENT_USER_ID.into()],
                created_at: now.clone(),
            },
            Conversation {
                id: "c_group".into(),
                kind: ConversationKind::Group,
                title: "研发协作群".into(),
                member_ids: vec![
                    "u_me".into(),
                    "u_lin".into(),
                    "u_chen".into(),
                    AGENT_USER_ID.into(),
                ],
                created_at: now.clone(),
            },
            Conversation {
                id: "c_lin".into(),
                kind: ConversationKind::Direct,
                title: String::new(),
                member_ids: vec!["u_me".into(), "u_lin".into()],
                created_at: now.clone(),
            },
        ];
        let messages = vec![
            ChatMessage {
                id: "m_seed_agent".into(),
                conversation_id: "c_agent".into(),
                sender_id: AGENT_USER_ID.into(),
                sender_name: AGENT_NAME.into(),
                sender_kind: SenderKind::Agent,
                content: "你好，我是超级助手。\n\n直接告诉我你要完成的工作，我会：\n1. 判断这是闲聊/提问（直接回复）、需要澄清（先确认）还是可执行任务（拆解 DAG）；\n2. 拆解为可并行调度的步骤并交给 worker 执行；\n3. 自检后把可下载的交付物交给你，必要时由你人工验收或驳回返工。\n\n试试下方快捷指令，或在群里 @超级助手 召唤我。".into(),
                created_at: now.clone(),
                card: None,
                mentions: vec![],
                attachments: vec![],
            },
            ChatMessage {
                id: "m_seed_group_1".into(),
                conversation_id: "c_group".into(),
                sender_id: "u_lin".into(),
                sender_name: "林晓".into(),
                sender_kind: SenderKind::Human,
                content: "大家好，这个群用于同步需求与交付物。要直接让 Agent 干活时 @超级助手 即可。".into(),
                created_at: now.clone(),
                card: None,
                mentions: vec![],
                attachments: vec![],
            },
            ChatMessage {
                id: "m_seed_group_2".into(),
                conversation_id: "c_group".into(),
                sender_id: "u_chen".into(),
                sender_name: "陈默".into(),
                sender_kind: SenderKind::Human,
                content: "收到。接口和实现细节我来把关，产出物会同步到右侧工作台。".into(),
                created_at: now.clone(),
                card: None,
                mentions: vec![],
                attachments: vec![],
            },
        ];
        Self {
            users,
            conversations,
            messages,
            organization: org,
            departments,
            teams: Vec::new(),
            identities: Vec::new(),
            projects: Vec::new(),
            channel_bindings: Vec::new(),
            audit: Vec::new(),
        }
    }

    fn user(&self, id: &str) -> Option<&User> {
        self.users.iter().find(|u| u.id == id)
    }

    fn conversation(&self, id: &str) -> Option<&Conversation> {
        self.conversations.iter().find(|c| c.id == id)
    }
}

#[derive(Debug, Clone, Serialize)]
struct ServerEvent {
    #[serde(rename = "type")]
    kind: String,
    data: Value,
}

#[derive(Clone)]
pub struct AppState {
    inner: Arc<RwLock<PersistedState>>,
    persist_lock: Arc<Mutex<()>>,
    events: broadcast::Sender<ServerEvent>,
    http: reqwest::Client,
    config: Config,
    data_dir: PathBuf,
    /// Unique id of this server process; lets clients detect a backend restart
    /// / state reset and resync from `/api/bootstrap`.
    pub instance_id: String,
}

impl AppState {
    pub async fn load(config: Config, data_dir: PathBuf) -> Self {
        tokio::fs::create_dir_all(&data_dir).await.ok();
        let path = data_dir.join("state.json");
        let backup = data_dir.join("state.json.bak");
        let mut restored_from_backup = false;
        let mut state = match tokio::fs::read_to_string(&path).await {
            Ok(text) => match serde_json::from_str::<PersistedState>(&text) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!(
                        "[im-service] state.json is invalid ({err}); trying state.json.bak"
                    );
                    match tokio::fs::read_to_string(&backup).await {
                        Ok(backup_text) => match serde_json::from_str::<PersistedState>(&backup_text) {
                            Ok(parsed) => {
                                restored_from_backup = true;
                                parsed
                            }
                            Err(_) => PersistedState::seeded(),
                        },
                        Err(_) => PersistedState::seeded(),
                    }
                }
            },
            Err(_) => match tokio::fs::read_to_string(&backup).await {
                Ok(backup_text) => match serde_json::from_str::<PersistedState>(&backup_text) {
                    Ok(parsed) => {
                        restored_from_backup = true;
                        parsed
                    }
                    Err(_) => PersistedState::seeded(),
                },
                Err(_) => PersistedState::seeded(),
            },
        };
        // Make sure the built-in agent identity always exists even for old data.
        if state.user(AGENT_USER_ID).is_none() {
            state.users.push(User {
                id: AGENT_USER_ID.into(),
                name: AGENT_NAME.into(),
                kind: UserKind::Agent,
                title: "AI 协作助手 · 拆解 / 执行 / 交付".into(),
                color: "#f59e0b".into(),
                acp_agent: None,
                instructions: None,
                org_id: Some(DEFAULT_ORG_ID.into()),
                department_id: Some(DEPT_DIGITAL.into()),
                manager_id: None,
                employee_no: None,
                status: MemberStatus::Active,
            });
        }
        let fresh_or_recovered = state.conversations.is_empty() || restored_from_backup;
        // Replay the append-only write-ahead journal on top of the snapshot.
        // Even if state.json/state.json.bak were lost, committed conversation
        // records are recovered from journal.jsonl.
        if let Ok(text) = tokio::fs::read_to_string(data_dir.join("journal.jsonl")).await {
            let mut replayed = 0usize;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                match serde_json::from_str::<JournalEvent>(line) {
                    Ok(event) => {
                        state.apply_event(event);
                        replayed += 1;
                    }
                    Err(err) => eprintln!("[im-service] skipped invalid journal line: {err}"),
                }
            }
            if replayed > 0 {
                eprintln!("[im-service] replayed {replayed} journal event(s)");
            }
        }
        let org_filled = state.ensure_org_defaults();
        let state = Self::build(config, data_dir, state);
        if fresh_or_recovered || org_filled {
            state.persist().await;
        }
        state
    }

    /// Durably append one journal event (fsync) and refresh the JSON snapshot.
    async fn record(&self, event: JournalEvent) {
        let Ok(line) = serde_json::to_string(&event) else {
            return;
        };
        let _guard = self.persist_lock.lock().await;
        tokio::fs::create_dir_all(&self.data_dir).await.ok();
        let journal = self.data_dir.join("journal.jsonl");
        match tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&journal)
            .await
        {
            Ok(mut file) => {
                let mut bytes = line.into_bytes();
                bytes.push(b'\n');
                if let Err(err) = file.write_all(&bytes).await {
                    eprintln!("[im-service] journal append failed: {err}");
                } else if let Err(err) = file.sync_data().await {
                    eprintln!("[im-service] journal fsync failed: {err}");
                }
            }
            Err(err) => eprintln!("[im-service] journal open failed: {err}"),
        }
        self.persist_snapshot_locked().await;
    }

    fn build(config: Config, data_dir: PathBuf, persisted: PersistedState) -> Self {
        let (events, _) = broadcast::channel(256);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            inner: Arc::new(RwLock::new(persisted)),
            persist_lock: Arc::new(Mutex::new(())),
            events,
            http,
            config,
            data_dir,
            instance_id: new_id("im"),
        }
    }

    async fn persist(&self) {
        let _guard = self.persist_lock.lock().await;
        self.persist_snapshot_locked().await;
    }

    async fn persist_snapshot_locked(&self) {
        let snapshot = self.inner.read().await.snapshot();
        let Ok(json) = serde_json::to_string_pretty(&snapshot) else {
            return;
        };
        tokio::fs::create_dir_all(&self.data_dir).await.ok();
        let path = self.data_dir.join("state.json");
        let backup = self.data_dir.join("state.json.bak");
        let tmp = self.data_dir.join("state.json.tmp");
        let write_result: std::io::Result<()> = async {
            let mut file = tokio::fs::File::create(&tmp).await?;
            file.write_all(json.as_bytes()).await?;
            file.sync_all().await?;
            Ok(())
        }
        .await;
        if let Err(err) = write_result {
            eprintln!("[im-service] persist failed (write tmp): {err}");
            return;
        }
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            let _ = tokio::fs::copy(&path, &backup).await;
        }
        let _ = tokio::fs::remove_file(&path).await;
        if let Err(err) = tokio::fs::rename(&tmp, &path).await {
            eprintln!("[im-service] persist failed (rename): {err}");
        }
    }

    fn broadcast(&self, kind: &str, data: Value) {
        // Ignore send errors: no subscribers simply means nobody is listening.
        let _ = self.events.send(ServerEvent {
            kind: kind.into(),
            data,
        });
    }

    fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }
}

impl PersistedState {
    fn ensure_org_defaults(&mut self) -> bool {
        let mut changed = false;
        if self.organization.id.trim().is_empty() {
            self.organization = default_organization();
            changed = true;
        }
        if self.organization.name.trim().is_empty() {
            self.organization.name = "Super Agent 组织".into();
            changed = true;
        }
        if self.organization.created_at.trim().is_empty() {
            self.organization.created_at = now_iso();
            changed = true;
        }
        if self.departments.is_empty() {
            self.departments = default_departments(&self.organization.id);
            changed = true;
        }
        let org_id = self.organization.id.clone();
        for d in &mut self.departments {
            if d.org_id.trim().is_empty() {
                d.org_id = org_id.clone();
                changed = true;
            }
            if d.created_at.trim().is_empty() {
                d.created_at = now_iso();
                changed = true;
            }
        }
        for u in &mut self.users {
            if u.org_id.is_none() {
                u.org_id = Some(org_id.clone());
                changed = true;
            }
            if u.department_id.is_none() {
                u.department_id = Some(default_department_for(&u.kind, &u.title).into());
                changed = true;
            }
        }
        // Built-in 超级助手 always belongs to the digital-employee department.
        if let Some(agent) = self.users.iter_mut().find(|u| u.id == AGENT_USER_ID) {
            if agent.department_id.is_none() {
                agent.department_id = Some(DEPT_DIGITAL.into());
                changed = true;
            }
        }
        changed
    }

    fn snapshot(&self) -> PersistedState {
        PersistedState {
            users: self.users.clone(),
            conversations: self.conversations.clone(),
            messages: self.messages.clone(),
            organization: self.organization.clone(),
            departments: self.departments.clone(),
            teams: self.teams.clone(),
            identities: self.identities.clone(),
            projects: self.projects.clone(),
            channel_bindings: self.channel_bindings.clone(),
            audit: self.audit.clone(),
        }
    }

    /// Apply one append-only journal event idempotently (replay-safe).
    fn apply_event(&mut self, event: JournalEvent) {
        match event {
            JournalEvent::Message { message } => {
                if let Some(existing) = self.messages.iter_mut().find(|m| m.id == message.id) {
                    *existing = message;
                } else {
                    self.messages.push(message);
                }
            }
            JournalEvent::Conversation { conversation } => {
                if let Some(existing) = self
                    .conversations
                    .iter_mut()
                    .find(|c| c.id == conversation.id)
                {
                    *existing = conversation;
                } else {
                    self.conversations.push(conversation);
                }
            }
            JournalEvent::User { user } => {
                if let Some(existing) = self.users.iter_mut().find(|u| u.id == user.id) {
                    *existing = user;
                } else {
                    self.users.push(user);
                }
            }
            JournalEvent::Organization { organization } => {
                self.organization = organization;
            }
            JournalEvent::Department { department } => {
                if let Some(existing) = self
                    .departments
                    .iter_mut()
                    .find(|d| d.id == department.id)
                {
                    *existing = department;
                } else {
                    self.departments.push(department);
                }
            }
            JournalEvent::DepartmentRemoved { id } => {
                self.departments.retain(|d| d.id != id);
            }
            JournalEvent::Team { team } => {
                if let Some(existing) = self.teams.iter_mut().find(|t| t.id == team.id) {
                    *existing = team;
                } else {
                    self.teams.push(team);
                }
            }
            JournalEvent::TeamRemoved { id } => {
                self.teams.retain(|t| t.id != id);
            }
            JournalEvent::Identity { identity } => {
                if let Some(existing) = self.identities.iter_mut().find(|i| i.id == identity.id) {
                    *existing = identity;
                } else {
                    self.identities.push(identity);
                }
            }
            JournalEvent::IdentityRemoved { id } => {
                self.identities.retain(|i| i.id != id);
            }
            JournalEvent::Project { project } => {
                if let Some(existing) = self.projects.iter_mut().find(|p| p.id == project.id) {
                    *existing = project;
                } else {
                    self.projects.push(project);
                }
            }
            JournalEvent::ProjectRemoved { id } => {
                self.projects.retain(|p| p.id != id);
                self.channel_bindings.retain(|b| b.project_id != id);
            }
            JournalEvent::ChannelBinding { binding } => {
                if let Some(existing) = self.channel_bindings.iter_mut().find(|b| b.id == binding.id) {
                    *existing = binding;
                } else {
                    self.channel_bindings.push(binding);
                }
            }
            JournalEvent::ChannelBindingRemoved { id } => {
                self.channel_bindings.retain(|b| b.id != id);
            }
            JournalEvent::Audit { event } => {
                if !self.audit.iter().any(|e| e.id == event.id) {
                    self.audit.push(event);
                }
                if self.audit.len() > 2000 {
                    let drop = self.audit.len() - 2000;
                    self.audit.drain(0..drop);
                }
            }
        }
    }
}

/// Append-only write-ahead journal event for conversation records. Every
/// mutation is appended + fsync'd before the JSON snapshot is rewritten, so a
/// crash / snapshot loss can never drop already-committed chat history.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
enum JournalEvent {
    Message { message: ChatMessage },
    Conversation { conversation: Conversation },
    User { user: User },
    Organization { organization: Organization },
    Department { department: Department },
    DepartmentRemoved { id: String },
    Team { team: Team },
    TeamRemoved { id: String },
    Identity { identity: MemberIdentity },
    IdentityRemoved { id: String },
    Project { project: Project },
    ProjectRemoved { id: String },
    ChannelBinding { binding: ChannelBinding },
    ChannelBindingRemoved { id: String },
    Audit { event: AuditEvent },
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
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/styles.css", get(styles))
        .route("/app.js", get(app_js))
        .route("/favicon.ico", get(favicon))
        .route("/health", get(health))
        .route("/ws", get(ws_upgrade))
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/organization", get(get_organization).patch(update_organization))
        .route("/api/departments", post(create_department))
        .route(
            "/api/departments/{id}",
            patch(update_department).delete(delete_department),
        )
        .route("/api/teams", get(list_teams).post(create_team))
        .route(
            "/api/teams/{id}",
            patch(update_team).delete(delete_team),
        )
        .route("/api/identities", get(list_identities).post(create_identity))
        .route(
            "/api/identities/{id}",
            patch(update_identity).delete(delete_identity),
        )
        .route("/api/projects", get(list_projects).post(create_project))
        .route(
            "/api/projects/{id}",
            patch(update_project).delete(delete_project),
        )
        .route(
            "/api/channel-bindings",
            get(list_channel_bindings).post(create_channel_binding),
        )
        .route(
            "/api/channel-bindings/{id}",
            patch(update_channel_binding).delete(delete_channel_binding),
        )
        .route("/api/audit", get(list_audit))
        .route("/api/users", get(list_users).post(create_user))
        .route("/api/users/{id}", patch(update_member))
        .route("/api/users/import", post(import_users))
        .route("/api/agents", post(register_agent))
        .route("/api/agents/{id}", patch(update_agent))
        .route("/api/uploads", post(upload_attachment))
        .route("/api/conversations", post(create_conversation))
        .route(
            "/api/conversations/{id}/messages",
            get(list_messages).post(post_message),
        )
        .route("/api/conversations/{id}/members", post(add_members))
        .route(
            "/api/conversations/{id}/members/{user_id}",
            delete(remove_member),
        )
        .route("/api/agent/actions", post(agent_action))
        .route("/api/roots/{id}/tickets", get(root_tickets))
        .route("/api/roots/{id}/history", get(root_history_proxy))
        .route("/api/runtime", get(runtime_proxy))
        .route("/internal/agent/events", post(agent_feedback))
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .layer(cors)
        .with_state(state)
}

async fn index() -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        web_client::INDEX_HTML,
    )
        .into_response()
}

async fn styles() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        web_client::STYLES_CSS,
    )
        .into_response()
}

async fn app_js() -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        web_client::APP_JS,
    )
        .into_response()
}

async fn favicon() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({
        "status": "ok",
        "service": "im-service",
        "users": inner.users.len(),
        "conversations": inner.conversations.len(),
        "messages": inner.messages.len(),
        "subscribers": state.events.receiver_count(),
    }))
}

// ---------------------------------------------------------------------------
// Bootstrap / read APIs
// ---------------------------------------------------------------------------

async fn bootstrap(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    let mut recent = serde_json::Map::new();
    for conv in &inner.conversations {
        let msgs: Vec<ChatMessage> = inner
            .messages
            .iter()
            .filter(|m| m.conversation_id == conv.id)
            .cloned()
            .collect();
        let start = msgs.len().saturating_sub(80);
        recent.insert(conv.id.clone(), json!(msgs[start..]));
    }
    Json(json!({
        "me": "u_me",
        "agent_id": AGENT_USER_ID,
        "instance_id": state.instance_id,
        "organization": inner.organization,
        "departments": inner.departments,
        "teams": inner.teams,
        "identities": inner.identities,
        "projects": inner.projects,
        "channel_bindings": inner.channel_bindings,
        "users": inner.users,
        "conversations": inner.conversations,
        "recent_messages": recent,
    }))
}

async fn list_users(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({ "users": inner.users }))
}

#[derive(Debug, Deserialize)]
struct CreateUserBody {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    department_id: Option<String>,
    #[serde(default)]
    manager_id: Option<String>,
    #[serde(default)]
    employee_no: Option<String>,
}

/// Register a human IM member. The response is broadcast as `user.created`.
async fn create_user(
    State(state): State<AppState>,
    Json(body): Json<CreateUserBody>,
) -> Result<Json<User>, (StatusCode, Json<Value>)> {
    let user = {
        let mut inner = state.inner.write().await;
        let name =
            validate_member_name(&body.name, &inner.users, &UserKind::Human, None)
                .map_err(bad_request)?;
        let title = clean_title(body.title.as_deref(), "团队成员");
        let org_id = inner.organization.id.clone();
        let dept_default = default_department_for(&UserKind::Human, &title);
        let department_id = resolve_department(&inner, body.department_id.as_deref(), dept_default)
            .map_err(bad_request)?;
        let manager_id = resolve_manager(&inner, body.manager_id.as_deref(), None)
            .map_err(bad_request)?;
        let employee_no = clean_optional_text(body.employee_no.as_deref(), 40);
        let user = User {
            id: new_id("u"),
            name,
            kind: UserKind::Human,
            title,
            color: pick_color(&UserKind::Human, &inner.users),
            acp_agent: None,
            instructions: None,
            org_id: Some(org_id),
            department_id: Some(department_id),
            manager_id,
            employee_no,
            status: MemberStatus::Active,
        };
        inner.users.push(user.clone());
        user
    };
    state
        .record(JournalEvent::User {
            user: user.clone(),
        })
        .await;
    log_audit(
        &state,
        "member.created",
        "member",
        &user.id,
        format!("创建成员「{}」", user.name),
    )
    .await;
    state.broadcast("user.created", json!(user));
    Ok(Json(user))
}

#[derive(Debug, Deserialize)]
struct RegisterAgentBody {
    name: String,
    #[serde(default)]
    title: Option<String>,
    /// ACP adapter binding (`opencode`, `mock`, ...). Empty = default binding.
    #[serde(default)]
    acp_agent: Option<String>,
    /// Optional persona / extra instructions for this digital employee.
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    department_id: Option<String>,
    #[serde(default)]
    manager_id: Option<String>,
    #[serde(default)]
    employee_no: Option<String>,
}

/// Register a custom digital employee (IM Agent identity). Mentioning `@<name>`
/// in a group (or starting a direct chat) routes the request to `acp_agent` (or
/// the default) and injects `instructions` as the persona.
async fn register_agent(
    State(state): State<AppState>,
    Json(body): Json<RegisterAgentBody>,
) -> Result<Json<User>, (StatusCode, Json<Value>)> {
    let user = {
        let mut inner = state.inner.write().await;
        let name =
            validate_member_name(&body.name, &inner.users, &UserKind::Agent, None)
                .map_err(bad_request)?;
        let binding = clean_binding(body.acp_agent.as_deref()).map_err(bad_request)?;
        let instructions = clean_instructions(body.instructions.as_deref()).map_err(bad_request)?;
        let title = clean_title(body.title.as_deref(), "数字员工");
        let org_id = inner.organization.id.clone();
        let department_id = resolve_department(&inner, body.department_id.as_deref(), DEPT_DIGITAL)
            .map_err(bad_request)?;
        let manager_id = resolve_manager(&inner, body.manager_id.as_deref(), None)
            .map_err(bad_request)?;
        let employee_no = clean_optional_text(body.employee_no.as_deref(), 40);
        let user = User {
            id: new_id("u_agent"),
            name,
            kind: UserKind::Agent,
            title,
            color: pick_color(&UserKind::Agent, &inner.users),
            acp_agent: binding,
            instructions,
            org_id: Some(org_id),
            department_id: Some(department_id),
            manager_id,
            employee_no,
            status: MemberStatus::Active,
        };
        inner.users.push(user.clone());
        user
    };
    state
        .record(JournalEvent::User {
            user: user.clone(),
        })
        .await;
    log_audit(
        &state,
        "member.created",
        "member",
        &user.id,
        format!("创建成员「{}」", user.name),
    )
    .await;
    state.broadcast("user.created", json!(user));
    Ok(Json(user))
}

#[derive(Debug, Default, Deserialize)]
struct UpdateMemberBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    department_id: Option<String>,
    #[serde(default)]
    manager_id: Option<String>,
    #[serde(default)]
    employee_no: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    acp_agent: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
}

/// Update any member (human or digital employee): profile, org placement,
/// manager, status, and — for digital employees — ACP binding / persona.
async fn update_member(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateMemberBody>,
) -> Result<Json<User>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        match apply_member_update(&mut inner, &id, &body, None) {
            Ok(user) => user,
            Err(err) if err == "member not found" => return Err(not_found(err)),
            Err(err) => return Err(bad_request(err)),
        }
    };
    state
        .record(JournalEvent::User {
            user: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "member.updated",
        "member",
        &updated.id,
        format!("更新成员「{}」", updated.name),
    )
    .await;
    state.broadcast("user.updated", json!(updated));
    Ok(Json(updated))
}

/// Update a digital employee identity (kept as `/api/agents/{id}` for 1.0
/// compatibility; accepts profile/org fields as well).
async fn update_agent(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateMemberBody>,
) -> Result<Json<User>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        match apply_member_update(&mut inner, &id, &body, Some(&UserKind::Agent)) {
            Ok(user) => user,
            Err(err) if err == "member not found" => return Err(not_found("agent not found")),
            Err(err) => return Err(bad_request(err)),
        }
    };
    state
        .record(JournalEvent::User {
            user: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "member.updated",
        "member",
        &updated.id,
        format!("更新成员「{}」", updated.name),
    )
    .await;
    state.broadcast("user.updated", json!(updated));
    Ok(Json(updated))
}

#[derive(Debug, Deserialize)]
struct ImportUsersBody {
    users: Vec<ImportUserRow>,
}

#[derive(Debug, Deserialize)]
struct ImportUserRow {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    department_id: Option<String>,
    #[serde(default)]
    manager_id: Option<String>,
    #[serde(default)]
    employee_no: Option<String>,
}

/// Bulk-import human members (CSV/people directory import). Invalid or duplicate
/// rows are skipped and reported; valid rows are created and broadcast.
async fn import_users(
    State(state): State<AppState>,
    Json(body): Json<ImportUsersBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.users.len() > 500 {
        return Err(bad_request("too many users in one import (max 500)"));
    }
    let mut created: Vec<User> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for row in body.users {
        let raw_name = row.name.clone();
        let outcome = {
            let mut inner = state.inner.write().await;
            let parsed = validate_member_name(&row.name, &inner.users, &UserKind::Human, None)
                .map_err(|err| err.to_string());
            match parsed {
                Ok(name) => {
                    let title = clean_title(row.title.as_deref(), "团队成员");
                    let org_id = inner.organization.id.clone();
                    let dept_default = default_department_for(&UserKind::Human, &title);
                    let dept = resolve_department(&inner, row.department_id.as_deref(), dept_default);
                    let manager = resolve_manager(&inner, row.manager_id.as_deref(), None);
                    match (dept, manager) {
                        (Ok(department_id), Ok(manager_id)) => {
                            let user = User {
                                id: new_id("u"),
                                name,
                                kind: UserKind::Human,
                                title,
                                color: pick_color(&UserKind::Human, &inner.users),
                                acp_agent: None,
                                instructions: None,
                                org_id: Some(org_id),
                                department_id: Some(department_id),
                                manager_id,
                                employee_no: clean_optional_text(row.employee_no.as_deref(), 40),
                                status: MemberStatus::Active,
                            };
                            inner.users.push(user.clone());
                            Ok(user)
                        }
                        (Err(err), _) | (_, Err(err)) => Err(err),
                    }
                }
                Err(err) => Err(err),
            }
        };
        match outcome {
            Ok(user) => {
                state
                    .record(JournalEvent::User {
                        user: user.clone(),
                    })
                    .await;
                state.broadcast("user.created", json!(user));
                created.push(user);
            }
            Err(error) => skipped.push(json!({ "name": raw_name, "error": error })),
        }
    }
    Ok(Json(json!({ "created": created, "skipped": skipped })))
}

// ---------------------------------------------------------------------------
// Organization / departments (2.0)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct UpdateOrganizationBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

async fn get_organization(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({
        "organization": inner.organization,
        "departments": inner.departments,
        "members": inner.users,
    }))
}

async fn update_organization(
    State(state): State<AppState>,
    Json(body): Json<UpdateOrganizationBody>,
) -> Result<Json<Organization>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let mut org = inner.organization.clone();
        if let Some(raw_name) = body.name.as_deref() {
            let name = raw_name.trim();
            if name.is_empty() {
                return Err(bad_request("organization name is required"));
            }
            if name.chars().count() > 80 {
                return Err(bad_request("organization name is too long (max 80 chars)"));
            }
            org.name = name.to_string();
        }
        if let Some(raw_desc) = body.description.as_deref() {
            org.description = raw_desc.trim().chars().take(500).collect();
        }
        inner.organization = org.clone();
        org
    };
    state
        .record(JournalEvent::Organization {
            organization: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "organization.updated",
        "organization",
        &updated.id,
        format!("更新组织「{}」", updated.name),
    )
    .await;
    state.broadcast("organization.updated", json!(updated));
    Ok(Json(updated))
}

#[derive(Debug, Deserialize)]
struct DepartmentBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
}

fn validate_department_parent(
    inner: &PersistedState,
    department_id: Option<&str>,
    raw_parent: &str,
) -> Result<Option<String>, String> {
    let parent = raw_parent.trim();
    if parent.is_empty() {
        return Ok(None);
    }
    if Some(parent) == department_id {
        return Err("department cannot be its own parent".into());
    }
    if !inner.departments.iter().any(|d| d.id == parent) {
        return Err(format!("unknown parent department: {parent}"));
    }
    if let Some(id) = department_id {
        // Walk up from the proposed parent and reject cycles.
        let mut cursor = Some(parent.to_string());
        let mut hops = 0;
        while let Some(current) = cursor {
            if current == id {
                return Err("department hierarchy cycle detected".into());
            }
            hops += 1;
            if hops > 64 {
                break;
            }
            cursor = inner
                .departments
                .iter()
                .find(|d| d.id == current)
                .and_then(|d| d.parent_id.clone());
        }
    }
    Ok(Some(parent.to_string()))
}

async fn create_department(
    State(state): State<AppState>,
    Json(body): Json<DepartmentBody>,
) -> Result<Json<Department>, (StatusCode, Json<Value>)> {
    let created = {
        let mut inner = state.inner.write().await;
        let name = body.name.as_deref().unwrap_or("").trim().to_string();
        if name.is_empty() {
            return Err(bad_request("department name is required"));
        }
        if name.chars().count() > 60 {
            return Err(bad_request("department name is too long (max 60 chars)"));
        }
        if inner
            .departments
            .iter()
            .any(|d| d.name.eq_ignore_ascii_case(&name))
        {
            return Err(bad_request(format!("department already exists: {name}")));
        }
        let parent_id = validate_department_parent(
            &inner,
            None,
            body.parent_id.as_deref().unwrap_or(""),
        )
        .map_err(bad_request)?;
        let dept = Department {
            id: new_id("dept"),
            org_id: inner.organization.id.clone(),
            name,
            parent_id,
            description: body
                .description
                .as_deref()
                .unwrap_or("")
                .trim()
                .chars()
                .take(300)
                .collect(),
            created_at: now_iso(),
        };
        inner.departments.push(dept.clone());
        dept
    };
    state
        .record(JournalEvent::Department {
            department: created.clone(),
        })
        .await;
    log_audit(
        &state,
        "department.created",
        "department",
        &created.id,
        format!("创建部门「{}」", created.name),
    )
    .await;
    state.broadcast("department.created", json!(created));
    Ok(Json(created))
}

async fn update_department(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<DepartmentBody>,
) -> Result<Json<Department>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let Some(index) = inner.departments.iter().position(|d| d.id == id) else {
            return Err(not_found("department not found"));
        };
        let mut dept = inner.departments[index].clone();
        if let Some(raw_name) = body.name.as_deref() {
            let name = raw_name.trim();
            if name.is_empty() {
                return Err(bad_request("department name is required"));
            }
            if name.chars().count() > 60 {
                return Err(bad_request("department name is too long (max 60 chars)"));
            }
            if inner
                .departments
                .iter()
                .any(|d| d.id != id && d.name.eq_ignore_ascii_case(name))
            {
                return Err(bad_request(format!("department already exists: {name}")));
            }
            dept.name = name.to_string();
        }
        if let Some(raw_desc) = body.description.as_deref() {
            dept.description = raw_desc.trim().chars().take(300).collect();
        }
        if let Some(raw_parent) = body.parent_id.as_deref() {
            dept.parent_id =
                validate_department_parent(&inner, Some(&id), raw_parent).map_err(bad_request)?;
        }
        inner.departments[index] = dept.clone();
        dept
    };
    state
        .record(JournalEvent::Department {
            department: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "department.updated",
        "department",
        &updated.id,
        format!("更新部门「{}」", updated.name),
    )
    .await;
    state.broadcast("department.updated", json!(updated));
    Ok(Json(updated))
}

async fn delete_department(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    {
        let mut inner = state.inner.write().await;
        if !inner.departments.iter().any(|d| d.id == id) {
            return Err(not_found("department not found"));
        }
        let member_count = inner
            .users
            .iter()
            .filter(|u| u.department_id.as_deref() == Some(id.as_str()))
            .count();
        if member_count > 0 {
            return Err(bad_request(format!(
                "department still has {member_count} member(s); move them first"
            )));
        }
        if inner
            .departments
            .iter()
            .any(|d| d.parent_id.as_deref() == Some(id.as_str()))
        {
            return Err(bad_request("department has child departments"));
        }
        inner.departments.retain(|d| d.id != id);
    }
    state
        .record(JournalEvent::DepartmentRemoved { id: id.clone() })
        .await;
    log_audit(
        &state,
        "department.deleted",
        "department",
        &id,
        format!("删除部门 {id}"),
    )
    .await;
    state.broadcast("department.deleted", json!({ "id": id }));
    Ok(Json(json!({ "ok": true, "id": id })))
}

// ---------------------------------------------------------------------------
// Collaboration Teams (2.0): Organization 1:N Team; Mattermost Team maps here
// ---------------------------------------------------------------------------

async fn list_teams(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({ "teams": inner.teams }))
}

#[derive(Debug, Default, Deserialize)]
struct TeamBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    external_team_id: Option<String>,
    #[serde(default)]
    member_ids: Option<Vec<String>>,
}

fn validate_team_kind(raw: &str) -> Result<String, String> {
    let kind = raw.trim().to_ascii_lowercase();
    if kind.is_empty() {
        return Ok("squad".into());
    }
    match kind.as_str() {
        "project" | "squad" | "temporary" => Ok(kind),
        _ => Err("invalid team kind (expected project|squad|temporary)".into()),
    }
}

fn validate_team_status(raw: &str) -> Result<String, String> {
    let status = raw.trim().to_ascii_lowercase();
    if status.is_empty() {
        return Ok("active".into());
    }
    match status.as_str() {
        "active" | "archived" => Ok(status),
        _ => Err("invalid team status (expected active|archived)".into()),
    }
}

fn validate_team_members(inner: &PersistedState, ids: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() {
            continue;
        }
        if inner.user(id).is_none() {
            return Err(format!("unknown team member: {id}"));
        }
        if !out.iter().any(|v| v == id) {
            out.push(id.to_string());
        }
    }
    Ok(out)
}

async fn create_team(
    State(state): State<AppState>,
    Json(body): Json<TeamBody>,
) -> Result<Json<Team>, (StatusCode, Json<Value>)> {
    let created = {
        let mut inner = state.inner.write().await;
        let name = body.name.as_deref().unwrap_or("").trim().to_string();
        if name.is_empty() {
            return Err(bad_request("team name is required"));
        }
        if name.chars().count() > 80 {
            return Err(bad_request("team name is too long (max 80 chars)"));
        }
        if inner.teams.iter().any(|t| t.name.eq_ignore_ascii_case(&name)) {
            return Err(bad_request(format!("team already exists: {name}")));
        }
        let kind = validate_team_kind(body.kind.as_deref().unwrap_or("")).map_err(bad_request)?;
        let status = validate_team_status(body.status.as_deref().unwrap_or("")).map_err(bad_request)?;
        let members = validate_team_members(&inner, body.member_ids.as_deref().unwrap_or(&[]))
            .map_err(bad_request)?;
        let team = Team {
            id: new_id("team"),
            org_id: inner.organization.id.clone(),
            name,
            purpose: body.purpose.as_deref().unwrap_or("").trim().chars().take(500).collect(),
            kind,
            status,
            external_team_id: clean_optional_text(body.external_team_id.as_deref(), 120),
            member_ids: members,
            created_at: now_iso(),
        };
        inner.teams.push(team.clone());
        team
    };
    state
        .record(JournalEvent::Team {
            team: created.clone(),
        })
        .await;
    log_audit(
        &state,
        "team.created",
        "team",
        &created.id,
        format!("创建协作团队「{}」", created.name),
    )
    .await;
    state.broadcast("team.created", json!(created));
    Ok(Json(created))
}

async fn update_team(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<TeamBody>,
) -> Result<Json<Team>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let Some(index) = inner.teams.iter().position(|t| t.id == id) else {
            return Err(not_found("team not found"));
        };
        let mut team = inner.teams[index].clone();
        if let Some(raw_name) = body.name.as_deref() {
            let name = raw_name.trim();
            if name.is_empty() {
                return Err(bad_request("team name is required"));
            }
            if name.chars().count() > 80 {
                return Err(bad_request("team name is too long (max 80 chars)"));
            }
            if inner
                .teams
                .iter()
                .any(|t| t.id != id && t.name.eq_ignore_ascii_case(name))
            {
                return Err(bad_request(format!("team already exists: {name}")));
            }
            team.name = name.to_string();
        }
        if let Some(raw_purpose) = body.purpose.as_deref() {
            team.purpose = raw_purpose.trim().chars().take(500).collect();
        }
        if let Some(raw_kind) = body.kind.as_deref() {
            team.kind = validate_team_kind(raw_kind).map_err(bad_request)?;
        }
        if let Some(raw_status) = body.status.as_deref() {
            team.status = validate_team_status(raw_status).map_err(bad_request)?;
        }
        if let Some(raw_external) = body.external_team_id.as_deref() {
            team.external_team_id = clean_optional_text(Some(raw_external), 120);
        }
        if let Some(raw_members) = body.member_ids.as_deref() {
            team.member_ids = validate_team_members(&inner, raw_members).map_err(bad_request)?;
        }
        inner.teams[index] = team.clone();
        team
    };
    state
        .record(JournalEvent::Team {
            team: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "team.updated",
        "team",
        &updated.id,
        format!("更新协作团队「{}」", updated.name),
    )
    .await;
    state.broadcast("team.updated", json!(updated));
    Ok(Json(updated))
}

async fn delete_team(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    {
        let mut inner = state.inner.write().await;
        if !inner.teams.iter().any(|t| t.id == id) {
            return Err(not_found("team not found"));
        }
        inner.teams.retain(|t| t.id != id);
    }
    state.record(JournalEvent::TeamRemoved { id: id.clone() }).await;
    log_audit(
        &state,
        "team.deleted",
        "team",
        &id,
        format!("删除协作团队 {id}"),
    )
    .await;
    state.broadcast("team.deleted", json!({ "id": id }));
    Ok(Json(json!({ "ok": true, "id": id })))
}

// ---------------------------------------------------------------------------
// IM account mappings (2.0): one member -> one independent account per provider
// (one digital employee = one Mattermost Bot account; never shared).
// ---------------------------------------------------------------------------

async fn list_identities(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({ "identities": inner.identities }))
}

#[derive(Debug, Default, Deserialize)]
struct IdentityBody {
    #[serde(default)]
    member_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    external_account_id: Option<String>,
    #[serde(default)]
    account_type: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

fn validate_provider(raw: &str) -> Result<String, String> {
    let provider = raw.trim().to_ascii_lowercase();
    if provider.is_empty() {
        return Err("provider is required (mattermost|feishu|slack|teams|wecom|dingtalk)".into());
    }
    if provider.len() > 32 || !provider.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("invalid provider key".into());
    }
    Ok(provider)
}

fn validate_account_type(raw: &str, default_bot: bool) -> Result<String, String> {
    let account_type = raw.trim().to_ascii_lowercase();
    if account_type.is_empty() {
        return Ok(if default_bot { "bot".into() } else { "user".into() });
    }
    match account_type.as_str() {
        "bot" | "user" => Ok(account_type),
        _ => Err("invalid account_type (expected bot|user)".into()),
    }
}

fn validate_identity_status(raw: &str) -> Result<String, String> {
    let status = raw.trim().to_ascii_lowercase();
    if status.is_empty() {
        return Ok("active".into());
    }
    match status.as_str() {
        "active" | "disabled" => Ok(status),
        _ => Err("invalid identity status (expected active|disabled)".into()),
    }
}

fn validate_external_account_id(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if id.is_empty() {
        return Err("external_account_id is required".into());
    }
    if id.chars().count() > 120 {
        return Err("external_account_id is too long (max 120 chars)".into());
    }
    Ok(id.to_string())
}

async fn create_identity(
    State(state): State<AppState>,
    Json(body): Json<IdentityBody>,
) -> Result<Json<MemberIdentity>, (StatusCode, Json<Value>)> {
    let created = {
        let mut inner = state.inner.write().await;
        let member_id = body.member_id.as_deref().unwrap_or("").trim().to_string();
        let Some(member) = inner.user(&member_id).cloned() else {
            return Err(bad_request("unknown member_id"));
        };
        let provider = validate_provider(body.provider.as_deref().unwrap_or("")).map_err(bad_request)?;
        let external = validate_external_account_id(body.external_account_id.as_deref().unwrap_or(""))
            .map_err(bad_request)?;
        let is_agent = matches!(member.kind, UserKind::Agent);
        let account_type = validate_account_type(body.account_type.as_deref().unwrap_or(""), is_agent)
            .map_err(bad_request)?;
        let status = validate_identity_status(body.status.as_deref().unwrap_or("")).map_err(bad_request)?;
        if inner
            .identities
            .iter()
            .any(|i| i.member_id == member_id && i.provider == provider)
        {
            return Err(bad_request(format!(
                "member already has a {provider} account (one account per member per platform)"
            )));
        }
        if inner
            .identities
            .iter()
            .any(|i| i.provider == provider && i.external_account_id == external)
        {
            return Err(bad_request(format!(
                "external account {external} is already mapped on {provider}"
            )));
        }
        let now = now_iso();
        let identity = MemberIdentity {
            id: new_id("ident"),
            member_id,
            provider,
            external_account_id: external,
            account_type,
            display_name: body
                .display_name
                .as_deref()
                .unwrap_or("")
                .trim()
                .chars()
                .take(120)
                .collect(),
            status,
            created_at: now.clone(),
            updated_at: now,
        };
        inner.identities.push(identity.clone());
        identity
    };
    state
        .record(JournalEvent::Identity {
            identity: created.clone(),
        })
        .await;
    log_audit(
        &state,
        "identity.created",
        "identity",
        &created.id,
        format!("为成员 {} 添加 {} 账号 {}", created.member_id, created.provider, created.external_account_id),
    )
    .await;
    state.broadcast("identity.created", json!(created));
    Ok(Json(created))
}

async fn update_identity(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<IdentityBody>,
) -> Result<Json<MemberIdentity>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let Some(index) = inner.identities.iter().position(|i| i.id == id) else {
            return Err(not_found("identity not found"));
        };
        let mut identity = inner.identities[index].clone();
        if let Some(provider_raw) = body.provider.as_deref() {
            let provider = validate_provider(provider_raw).map_err(bad_request)?;
            if inner
                .identities
                .iter()
                .any(|i| i.id != id && i.member_id == identity.member_id && i.provider == provider)
            {
                return Err(bad_request(format!(
                    "member already has a {provider} account (one account per member per platform)"
                )));
            }
            identity.provider = provider;
        }
        if let Some(external_raw) = body.external_account_id.as_deref() {
            let external = validate_external_account_id(external_raw).map_err(bad_request)?;
            if inner
                .identities
                .iter()
                .any(|i| i.id != id && i.provider == identity.provider && i.external_account_id == external)
            {
                return Err(bad_request(format!(
                    "external account {external} is already mapped on {}",
                    identity.provider
                )));
            }
            identity.external_account_id = external;
        }
        if let Some(raw_type) = body.account_type.as_deref() {
            let is_agent = inner
                .user(&identity.member_id)
                .map(|m| matches!(m.kind, UserKind::Agent))
                .unwrap_or(true);
            identity.account_type = validate_account_type(raw_type, is_agent).map_err(bad_request)?;
        }
        if let Some(raw_display) = body.display_name.as_deref() {
            identity.display_name = raw_display.trim().chars().take(120).collect();
        }
        if let Some(raw_status) = body.status.as_deref() {
            identity.status = validate_identity_status(raw_status).map_err(bad_request)?;
        }
        identity.updated_at = now_iso();
        inner.identities[index] = identity.clone();
        identity
    };
    state
        .record(JournalEvent::Identity {
            identity: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "identity.updated",
        "identity",
        &updated.id,
        format!("更新成员 {} 的 {} 账号（{}）", updated.member_id, updated.provider, updated.status),
    )
    .await;
    state.broadcast("identity.updated", json!(updated));
    Ok(Json(updated))
}

async fn delete_identity(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    {
        let mut inner = state.inner.write().await;
        if !inner.identities.iter().any(|i| i.id == id) {
            return Err(not_found("identity not found"));
        }
        inner.identities.retain(|i| i.id != id);
    }
    state.record(JournalEvent::IdentityRemoved { id: id.clone() }).await;
    log_audit(
        &state,
        "identity.deleted",
        "identity",
        &id,
        format!("解除 IM 账号映射 {id}"),
    )
    .await;
    state.broadcast("identity.deleted", json!({ "id": id }));
    Ok(Json(json!({ "ok": true, "id": id })))
}

// ---------------------------------------------------------------------------
// Projects & Channel Bindings (2.0): software-factory project registry and
// IM channel/thread -> project bindings.
// ---------------------------------------------------------------------------

async fn list_projects(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({ "projects": inner.projects }))
}

#[derive(Debug, Default, Deserialize)]
struct ProjectBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    team_id: Option<String>,
    #[serde(default)]
    repo_path: Option<String>,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    owner_department_id: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

fn validate_project_status(raw: &str) -> Result<String, String> {
    let status = raw.trim().to_ascii_lowercase();
    if status.is_empty() {
        return Ok("active".into());
    }
    match status.as_str() {
        "active" | "archived" => Ok(status),
        _ => Err("invalid project status (expected active|archived)".into()),
    }
}

fn clean_optional_ref(raw: Option<&str>, max: usize) -> Option<String> {
    let trimmed = raw.unwrap_or("").trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(max).collect())
    }
}

fn validate_project_refs(
    inner: &PersistedState,
    team_id: &Option<String>,
    owner_department_id: &Option<String>,
) -> Result<(), String> {
    if let Some(team_id) = team_id {
        if !inner.teams.iter().any(|t| &t.id == team_id) {
            return Err(format!("unknown team: {team_id}"));
        }
    }
    if let Some(dept_id) = owner_department_id {
        if !inner.departments.iter().any(|d| &d.id == dept_id) {
            return Err(format!("unknown department: {dept_id}"));
        }
    }
    Ok(())
}

async fn create_project(
    State(state): State<AppState>,
    Json(body): Json<ProjectBody>,
) -> Result<Json<Project>, (StatusCode, Json<Value>)> {
    let created = {
        let inner = state.inner.write().await;
        let name = body.name.as_deref().unwrap_or("").trim().to_string();
        if name.is_empty() {
            return Err(bad_request("project name is required"));
        }
        if name.chars().count() > 80 {
            return Err(bad_request("project name is too long (max 80 chars)"));
        }
        if inner.projects.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            return Err(bad_request(format!("project already exists: {name}")));
        }
        let team_id = clean_optional_ref(body.team_id.as_deref(), 120);
        let owner_department_id = clean_optional_ref(body.owner_department_id.as_deref(), 120);
        validate_project_refs(&inner, &team_id, &owner_department_id).map_err(bad_request)?;
        let status = validate_project_status(body.status.as_deref().unwrap_or("")).map_err(bad_request)?;
        let now = now_iso();
        let project = Project {
            id: new_id("proj"),
            org_id: inner.organization.id.clone(),
            team_id,
            name,
            description: body.description.as_deref().unwrap_or("").trim().chars().take(500).collect(),
            repo_path: body.repo_path.as_deref().unwrap_or("").trim().chars().take(500).collect(),
            default_branch: {
                let b = body.default_branch.as_deref().unwrap_or("").trim();
                if b.is_empty() { "main".to_string() } else { b.chars().take(120).collect() }
            },
            owner_department_id,
            status,
            created_at: now.clone(),
            updated_at: now,
        };
        drop(inner);
        let mut inner = state.inner.write().await;
        inner.projects.push(project.clone());
        project
    };
    state
        .record(JournalEvent::Project {
            project: created.clone(),
        })
        .await;
    log_audit(
        &state,
        "project.created",
        "project",
        &created.id,
        format!("创建项目「{}」", created.name),
    )
    .await;
    state.broadcast("project.created", json!(created));
    Ok(Json(created))
}

async fn update_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ProjectBody>,
) -> Result<Json<Project>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let Some(index) = inner.projects.iter().position(|p| p.id == id) else {
            return Err(not_found("project not found"));
        };
        let mut project = inner.projects[index].clone();
        if let Some(raw_name) = body.name.as_deref() {
            let name = raw_name.trim();
            if name.is_empty() {
                return Err(bad_request("project name is required"));
            }
            if name.chars().count() > 80 {
                return Err(bad_request("project name is too long (max 80 chars)"));
            }
            if inner
                .projects
                .iter()
                .any(|p| p.id != id && p.name.eq_ignore_ascii_case(name))
            {
                return Err(bad_request(format!("project already exists: {name}")));
            }
            project.name = name.to_string();
        }
        if let Some(raw_description) = body.description.as_deref() {
            project.description = raw_description.trim().chars().take(500).collect();
        }
        if let Some(raw_team) = body.team_id.as_deref() {
            project.team_id = clean_optional_ref(Some(raw_team), 120);
        }
        if let Some(raw_repo) = body.repo_path.as_deref() {
            project.repo_path = raw_repo.trim().chars().take(500).collect();
        }
        if let Some(raw_branch) = body.default_branch.as_deref() {
            let b = raw_branch.trim();
            project.default_branch = if b.is_empty() { "main".to_string() } else { b.chars().take(120).collect() };
        }
        if let Some(raw_dept) = body.owner_department_id.as_deref() {
            project.owner_department_id = clean_optional_ref(Some(raw_dept), 120);
        }
        if let Some(raw_status) = body.status.as_deref() {
            project.status = validate_project_status(raw_status).map_err(bad_request)?;
        }
        validate_project_refs(&inner, &project.team_id, &project.owner_department_id).map_err(bad_request)?;
        project.updated_at = now_iso();
        inner.projects[index] = project.clone();
        project
    };
    state
        .record(JournalEvent::Project {
            project: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "project.updated",
        "project",
        &updated.id,
        format!("更新项目「{}」（{}）", updated.name, updated.status),
    )
    .await;
    state.broadcast("project.updated", json!(updated));
    Ok(Json(updated))
}

async fn delete_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let removed_bindings;
    {
        let mut inner = state.inner.write().await;
        if !inner.projects.iter().any(|p| p.id == id) {
            return Err(not_found("project not found"));
        }
        inner.projects.retain(|p| p.id != id);
        let before = inner.channel_bindings.len();
        inner.channel_bindings.retain(|b| b.project_id != id);
        removed_bindings = before - inner.channel_bindings.len();
    }
    state.record(JournalEvent::ProjectRemoved { id: id.clone() }).await;
    log_audit(
        &state,
        "project.deleted",
        "project",
        &id,
        format!("删除项目 {id}（同时解除 {removed_bindings} 个频道绑定）"),
    )
    .await;
    state.broadcast("project.deleted", json!({ "id": id }));
    Ok(Json(json!({ "ok": true, "id": id, "removed_bindings": removed_bindings })))
}

async fn list_channel_bindings(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({ "channel_bindings": inner.channel_bindings }))
}

#[derive(Debug, Default, Deserialize)]
struct ChannelBindingBody {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    team_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    external_channel_id: Option<String>,
    #[serde(default)]
    external_thread_id: Option<String>,
    #[serde(default)]
    external_team_id: Option<String>,
    #[serde(default)]
    label: Option<String>,
}

fn validate_external_channel_id(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if id.is_empty() {
        return Err("external_channel_id is required".into());
    }
    if id.chars().count() > 160 {
        return Err("external_channel_id is too long (max 160 chars)".into());
    }
    Ok(id.to_string())
}

async fn create_channel_binding(
    State(state): State<AppState>,
    Json(body): Json<ChannelBindingBody>,
) -> Result<Json<ChannelBinding>, (StatusCode, Json<Value>)> {
    let created = {
        let mut inner = state.inner.write().await;
        let project_id = body.project_id.as_deref().unwrap_or("").trim().to_string();
        let Some(project) = inner.projects.iter().find(|p| p.id == project_id).cloned() else {
            return Err(bad_request("unknown project_id"));
        };
        let team_id = clean_optional_ref(body.team_id.as_deref(), 120).or_else(|| project.team_id.clone());
        if let Some(team_id) = &team_id {
            if !inner.teams.iter().any(|t| &t.id == team_id) {
                return Err(bad_request(format!("unknown team: {team_id}")));
            }
        }
        let provider = validate_provider(body.provider.as_deref().unwrap_or("")).map_err(bad_request)?;
        let external_channel_id =
            validate_external_channel_id(body.external_channel_id.as_deref().unwrap_or("")).map_err(bad_request)?;
        let external_thread_id = body.external_thread_id.as_deref().unwrap_or("").trim().chars().take(160).collect::<String>();
        if inner.channel_bindings.iter().any(|b| {
            b.provider == provider
                && b.external_channel_id == external_channel_id
                && b.external_thread_id == external_thread_id
        }) {
            return Err(bad_request(format!(
                "channel {external_channel_id} is already bound on {provider}"
            )));
        }
        let binding = ChannelBinding {
            id: new_id("bind"),
            project_id,
            team_id,
            provider,
            external_channel_id,
            external_thread_id,
            external_team_id: body.external_team_id.as_deref().unwrap_or("").trim().chars().take(160).collect(),
            label: body.label.as_deref().unwrap_or("").trim().chars().take(160).collect(),
            created_at: now_iso(),
        };
        inner.channel_bindings.push(binding.clone());
        binding
    };
    state
        .record(JournalEvent::ChannelBinding {
            binding: created.clone(),
        })
        .await;
    log_audit(
        &state,
        "channel_binding.created",
        "channel_binding",
        &created.id,
        format!("绑定 {} 频道 {} 到项目 {}", created.provider, created.external_channel_id, created.project_id),
    )
    .await;
    state.broadcast("channel_binding.created", json!(created));
    Ok(Json(created))
}

async fn update_channel_binding(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ChannelBindingBody>,
) -> Result<Json<ChannelBinding>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let Some(index) = inner.channel_bindings.iter().position(|b| b.id == id) else {
            return Err(not_found("channel binding not found"));
        };
        let mut binding = inner.channel_bindings[index].clone();
        if let Some(raw_project) = body.project_id.as_deref() {
            let project_id = raw_project.trim().to_string();
            if !inner.projects.iter().any(|p| p.id == project_id) {
                return Err(bad_request("unknown project_id"));
            }
            binding.project_id = project_id;
        }
        if let Some(raw_team) = body.team_id.as_deref() {
            binding.team_id = clean_optional_ref(Some(raw_team), 120);
            if let Some(team_id) = &binding.team_id {
                if !inner.teams.iter().any(|t| &t.id == team_id) {
                    return Err(bad_request(format!("unknown team: {team_id}")));
                }
            }
        }
        if let Some(raw_provider) = body.provider.as_deref() {
            binding.provider = validate_provider(raw_provider).map_err(bad_request)?;
        }
        if let Some(raw_channel) = body.external_channel_id.as_deref() {
            binding.external_channel_id = validate_external_channel_id(raw_channel).map_err(bad_request)?;
        }
        if let Some(raw_thread) = body.external_thread_id.as_deref() {
            binding.external_thread_id = raw_thread.trim().chars().take(160).collect();
        }
        if let Some(raw_external_team) = body.external_team_id.as_deref() {
            binding.external_team_id = raw_external_team.trim().chars().take(160).collect();
        }
        if let Some(raw_label) = body.label.as_deref() {
            binding.label = raw_label.trim().chars().take(160).collect();
        }
        if inner.channel_bindings.iter().any(|b| {
            b.id != id
                && b.provider == binding.provider
                && b.external_channel_id == binding.external_channel_id
                && b.external_thread_id == binding.external_thread_id
        }) {
            return Err(bad_request(format!(
                "channel {} is already bound on {}",
                binding.external_channel_id, binding.provider
            )));
        }
        inner.channel_bindings[index] = binding.clone();
        binding
    };
    state
        .record(JournalEvent::ChannelBinding {
            binding: updated.clone(),
        })
        .await;
    log_audit(
        &state,
        "channel_binding.updated",
        "channel_binding",
        &updated.id,
        format!("更新频道绑定 {}（{}）", updated.external_channel_id, updated.project_id),
    )
    .await;
    state.broadcast("channel_binding.updated", json!(updated));
    Ok(Json(updated))
}

async fn delete_channel_binding(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    {
        let mut inner = state.inner.write().await;
        if !inner.channel_bindings.iter().any(|b| b.id == id) {
            return Err(not_found("channel binding not found"));
        }
        inner.channel_bindings.retain(|b| b.id != id);
    }
    state
        .record(JournalEvent::ChannelBindingRemoved { id: id.clone() })
        .await;
    log_audit(
        &state,
        "channel_binding.deleted",
        "channel_binding",
        &id,
        format!("解除频道绑定 {id}"),
    )
    .await;
    state.broadcast("channel_binding.deleted", json!({ "id": id }));
    Ok(Json(json!({ "ok": true, "id": id })))
}

// ---------------------------------------------------------------------------
// Audit trail (2.0): organization/team/project/identity/member mutations
// ---------------------------------------------------------------------------

async fn log_audit(
    state: &AppState,
    action: &str,
    target_type: &str,
    target_id: &str,
    summary: impl Into<String>,
) {
    let event = AuditEvent {
        id: new_id("aud"),
        at: now_iso(),
        actor: "admin".into(),
        action: action.to_string(),
        target_type: target_type.to_string(),
        target_id: target_id.to_string(),
        summary: summary.into(),
    };
    {
        let mut inner = state.inner.write().await;
        if !inner.audit.iter().any(|e| e.id == event.id) {
            inner.audit.push(event.clone());
        }
        if inner.audit.len() > 2000 {
            let drop = inner.audit.len() - 2000;
            inner.audit.drain(0..drop);
        }
    }
    state.record(JournalEvent::Audit { event: event.clone() }).await;
    state.broadcast("audit.created", json!(event));
}

#[derive(Debug, Default, Deserialize)]
struct AuditQuery {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    target_type: Option<String>,
}

async fn list_audit(
    State(state): State<AppState>,
    Query(q): Query<AuditQuery>,
) -> Json<Value> {
    let inner = state.inner.read().await;
    let action = q.action.as_deref().unwrap_or("").trim();
    let target_type = q.target_type.as_deref().unwrap_or("").trim();
    let mut events: Vec<&AuditEvent> = inner
        .audit
        .iter()
        .rev()
        .filter(|e| action.is_empty() || e.action == action)
        .filter(|e| target_type.is_empty() || e.target_type == target_type)
        .collect();
    let limit = q.limit.unwrap_or(200).clamp(1, 1000);
    events.truncate(limit);
    Json(json!({
        "events": events,
        "total": inner.audit.len(),
        "limit": limit
    }))
}

async fn list_messages(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let inner = state.inner.read().await;
    if inner.conversation(&id).is_none() {
        return Err(not_found("conversation not found"));
    }
    let msgs: Vec<ChatMessage> = inner
        .messages
        .iter()
        .filter(|m| m.conversation_id == id)
        .cloned()
        .collect();
    Ok(Json(json!({ "messages": msgs })))
}

// ---------------------------------------------------------------------------
// Conversations
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateConversationBody {
    kind: ConversationKind,
    #[serde(default)]
    title: String,
    member_ids: Vec<String>,
}

async fn create_conversation(
    State(state): State<AppState>,
    Json(body): Json<CreateConversationBody>,
) -> Result<Json<Conversation>, (StatusCode, Json<Value>)> {
    let mut inner = state.inner.write().await;
    let mut member_ids: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, id: &str| {
        if !list.iter().any(|v| v == id) {
            list.push(id.to_string());
        }
    };
    for id in &body.member_ids {
        if inner.user(id).is_none() {
            return Err(bad_request(format!("unknown member: {id}")));
        }
        push_unique(&mut member_ids, id);
    }
    match body.kind {
        ConversationKind::Group => {
            // Groups always include the built-in human owner `u_me`.
            if !member_ids.iter().any(|v| v == "u_me") {
                member_ids.insert(0, "u_me".into());
            }
        }
        ConversationKind::Direct => {
            // 1.0 compatibility: a single target (human or digital employee)
            // means DM with `u_me`. 2.0: any two explicit members can DM
            // (human↔human, human↔digital employee, digital employee↔digital employee).
            if member_ids.is_empty() {
                member_ids.push("u_me".into());
            } else if member_ids.len() == 1 && member_ids[0] != "u_me" {
                member_ids.insert(0, "u_me".into());
            }
        }
    }
    if member_ids.len() < 2 {
        return Err(bad_request("conversation needs at least one other member"));
    }
    if body.kind == ConversationKind::Direct && member_ids.len() != 2 {
        return Err(bad_request(
            "direct conversation must have exactly 2 members",
        ));
    }

    let title = body.title.trim().to_string();
    if body.kind == ConversationKind::Direct {
        // Reuse an existing 1:1 conversation regardless of member order.
        let wanted: HashSet<&String> = member_ids.iter().collect();
        if let Some(existing) = inner
            .conversations
            .iter()
            .find(|c| {
                c.kind == ConversationKind::Direct
                    && c.member_ids.len() == 2
                    && c.member_ids.iter().collect::<HashSet<_>>() == wanted
            })
            .cloned()
        {
            return Ok(Json(existing));
        }
    }

    let is_group = body.kind == ConversationKind::Group;
    let conv = Conversation {
        id: new_id("c"),
        kind: body.kind,
        title: if is_group {
            if title.is_empty() {
                "新群聊".into()
            } else {
                title
            }
        } else {
            String::new()
        },
        member_ids,
        created_at: now_iso(),
    };
    inner.conversations.push(conv.clone());
    drop(inner);
    state
        .record(JournalEvent::Conversation {
            conversation: conv.clone(),
        })
        .await;
    state.broadcast("conversation.created", json!(conv));
    Ok(Json(conv))
}

#[derive(Debug, Deserialize)]
struct AddMembersBody {
    user_ids: Vec<String>,
}

async fn add_members(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<AddMembersBody>,
) -> Result<Json<Conversation>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let conv = inner
            .conversation(&id)
            .cloned()
            .ok_or_else(|| not_found("conversation not found"))?;
        if conv.kind != ConversationKind::Group {
            return Err(bad_request(
                "only group conversations support adding members",
            ));
        }
        if body.user_ids.is_empty() {
            return Err(bad_request("user_ids is empty"));
        }
        let mut updated = conv;
        for user_id in &body.user_ids {
            if inner.user(user_id).is_none() {
                return Err(bad_request(format!("unknown member: {user_id}")));
            }
            if !updated.member_ids.iter().any(|m| m == user_id) {
                updated.member_ids.push(user_id.clone());
            }
        }
        if let Some(existing) = inner.conversations.iter_mut().find(|c| c.id == id) {
            *existing = updated.clone();
        }
        updated
    };
    state
        .record(JournalEvent::Conversation {
            conversation: updated.clone(),
        })
        .await;
    state.broadcast("conversation.updated", json!(updated));
    Ok(Json(updated))
}

async fn remove_member(
    State(state): State<AppState>,
    Path((id, user_id)): Path<(String, String)>,
) -> Result<Json<Conversation>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let conv = inner
            .conversation(&id)
            .cloned()
            .ok_or_else(|| not_found("conversation not found"))?;
        if conv.kind != ConversationKind::Group {
            return Err(bad_request(
                "only group conversations support removing members",
            ));
        }
        if user_id == "u_me" {
            return Err(bad_request("cannot remove yourself from the conversation"));
        }
        if !conv.member_ids.iter().any(|m| m == &user_id) {
            return Err(bad_request("user is not a member of this conversation"));
        }
        if conv.member_ids.len() <= 2 {
            return Err(bad_request("group needs at least 2 members"));
        }
        let mut updated = conv;
        updated.member_ids.retain(|m| m != &user_id);
        if let Some(existing) = inner.conversations.iter_mut().find(|c| c.id == id) {
            *existing = updated.clone();
        }
        updated
    };
    state
        .record(JournalEvent::Conversation {
            conversation: updated.clone(),
        })
        .await;
    state.broadcast("conversation.updated", json!(updated));
    Ok(Json(updated))
}

// ---------------------------------------------------------------------------
// Messages + agent triggering
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct UploadBody {
    name: String,
    #[serde(default)]
    media_type: String,
    content_base64: String,
}

fn sanitize_upload_name(name: &str) -> String {
    let base = std::path::Path::new(name.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ' | '(' | ')') || !c.is_ascii() {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim().trim_matches('.').to_string();
    if clean.is_empty() { "attachment".to_string() } else { clean }
}

/// Store a WebUI-uploaded image/file under `<data_dir>/uploads/<id>/<name>`
/// and return the canonical Attachment metadata (local path + mime + size).
async fn upload_attachment(
    State(state): State<AppState>,
    Json(body): Json<UploadBody>,
) -> Result<Json<Attachment>, (StatusCode, Json<Value>)> {
    const MAX_UPLOAD_BYTES: usize = 20 * 1024 * 1024;
    let name = sanitize_upload_name(&body.name);
    if body.content_base64.trim().is_empty() {
        return Err(bad_request("upload content is empty"));
    }
    let b64 = body.content_base64.split(',').last().unwrap_or("").trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| bad_request("upload content is not valid base64"))?;
    if bytes.is_empty() {
        return Err(bad_request("upload content is empty"));
    }
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err(bad_request("upload too large (max 20MB)"));
    }
    let id = new_id("upl");
    let dir = state.data_dir.join("uploads").join(&id);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| internal_error(format!("create upload dir failed: {e}")))?;
    let path = std::path::absolute(dir.join(&name)).unwrap_or_else(|_| dir.join(&name));
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| internal_error(format!("write upload failed: {e}")))?;
    let media_type = if body.media_type.trim().is_empty() {
        guess_media_type(&name)
    } else {
        body.media_type.trim().to_string()
    };
    Ok(Json(Attachment {
        name,
        media_type,
        path: path.to_string_lossy().into_owned(),
        size_bytes: bytes.len() as u64,
    }))
}

fn guess_media_type(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".png") { "image/png" }
    else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") { "image/jpeg" }
    else if lower.ends_with(".gif") { "image/gif" }
    else if lower.ends_with(".webp") { "image/webp" }
    else if lower.ends_with(".svg") { "image/svg+xml" }
    else if lower.ends_with(".pdf") { "application/pdf" }
    else if lower.ends_with(".md") { "text/markdown; charset=utf-8" }
    else if lower.ends_with(".txt") { "text/plain; charset=utf-8" }
    else if lower.ends_with(".json") { "application/json" }
    else if lower.ends_with(".csv") { "text/csv; charset=utf-8" }
    else if lower.ends_with(".html") { "text/html; charset=utf-8" }
    else { "application/octet-stream" }
    .to_string()
}

#[derive(Debug, Deserialize)]
struct SendMessageBody {
    sender_id: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    attachments: Vec<Attachment>,
}

async fn post_message(
    State(state): State<AppState>,
    Path(conversation_id): Path<String>,
    Json(body): Json<SendMessageBody>,
) -> Result<Json<ChatMessage>, (StatusCode, Json<Value>)> {
    let raw_content = body.content.trim().to_string();
    let attachments = body.attachments.clone();
    if raw_content.is_empty() && attachments.is_empty() {
        return Err(bad_request("message content is empty"));
    }
    if attachments.len() > 4 {
        return Err(bad_request("too many attachments (max 4)"));
    }
    let content = if raw_content.is_empty() {
        let names = attachments
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!("请看附件：{names}")
    } else {
        raw_content
    };
    if content.chars().count() > 8000 {
        return Err(bad_request("message is too long (max 8000 chars)"));
    }

    let (message, conv, sender, targets, history) = {
        let mut inner = state.inner.write().await;
        let Some(conv) = inner.conversation(&conversation_id).cloned() else {
            return Err(not_found("conversation not found"));
        };
        let Some(sender) = inner.user(&body.sender_id).cloned() else {
            return Err(bad_request("unknown sender"));
        };
        if !conv.member_ids.iter().any(|id| id == &sender.id) {
            return Err(bad_request("sender is not a member of this conversation"));
        }
        if sender.status == MemberStatus::Disabled {
            return Err(bad_request("member is disabled"));
        }
        let sender_kind = match sender.kind {
            UserKind::Human => SenderKind::Human,
            UserKind::Agent => SenderKind::Agent,
        };
        let mentions = mentioned_member_ids(&conv, &inner.users, &content);
        let cleaned_text = strip_member_mentions(&conv, &inner.users, &content);
        let targets = trigger_targets_for(&conv, &inner.users, &sender, &content, &cleaned_text);
        let message = ChatMessage {
            id: new_id("m"),
            conversation_id: conversation_id.clone(),
            sender_id: sender.id.clone(),
            sender_name: sender.name.clone(),
            sender_kind,
            content: content.clone(),
            created_at: now_iso(),
            card: None,
            mentions,
            attachments: attachments.clone(),
        };
        // Recent conversation turns before this message, oldest first. Keep a
        // wider window (30 messages) and render card details (Confirm question
        // + hints, Work node states, Delivery summary) so planner context is
        // not lost when a turn was delivered as a card.
        let history: Vec<HistoryTurn> = inner
            .messages
            .iter()
            .filter(|m| m.conversation_id == conversation_id)
            .rev()
            .take(30)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| HistoryTurn {
                role: match m.sender_kind {
                    SenderKind::Human => "human",
                    SenderKind::Agent => "agent",
                    SenderKind::System => "system",
                }
                .into(),
                speaker: m.sender_name.clone(),
                text: history_text_for(m),
            })
            .collect();
        inner.messages.push(message.clone());
        (message, conv, sender, targets, history)
    };

    state
        .record(JournalEvent::Message {
            message: message.clone(),
        })
        .await;
    state.broadcast("message.created", json!(message));

    for target in targets {
        let state = state.clone();
        let trigger = AgentTrigger {
            trigger_id: new_id("tg"),
            source: "im".into(),
            conversation_id: conv.id.clone(),
            conversation_kind: conv.kind.clone(),
            message_id: message.id.clone(),
            requester_id: sender.id.clone(),
            requester_name: sender.name.clone(),
            text: target.text.clone(),
            created_at: now_iso(),
            history: history.clone(),
            agent: target.acp_agent.clone(),
            agent_user_id: Some(target.agent_user_id.clone()),
            agent_instructions: target.instructions.clone(),
            attachments: message.attachments.clone(),
        };
        tokio::spawn(async move {
            dispatch_trigger(state, trigger).await;
        });
    }

    Ok(Json(message))
}

/// Render one persisted chat message (including card details) for planner history.
fn history_text_for(m: &ChatMessage) -> String {
    let raw = match m.card.as_ref() {
        Some(Card::Work(card)) => {
            let nodes = card
                .nodes
                .iter()
                .map(|n| format!("{}={}", n.key, n.status))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "[卡片·任务] {}（ticket {}，状态 {}）节点：[{}]；{}",
                card.title,
                card.ticket_code.clone().unwrap_or_default(),
                card.state,
                nodes,
                m.content
            )
        }
        Some(Card::Delivery(card)) => format!(
            "[卡片·交付] {}：{}（验收 {} / {}）",
            card.title, card.summary, card.acceptance.policy, card.acceptance.state
        ),
        Some(Card::Confirm(card)) => format!(
            "[卡片·确认] 问题：{}；可点击建议：{}",
            card.question,
            card.hints.join(" | ")
        ),
        None => m.content.clone(),
    };
    let raw = if m.attachments.is_empty() {
        raw
    } else {
        let names = m.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
        format!("{raw} [附件: {names}]")
    };
    let cleaned = raw.trim().to_string();
    if cleaned.chars().count() > 1500 {
        cleaned.chars().take(1500).collect::<String>() + "…"
    } else {
        cleaned
    }
}

/// Decide whether a message should invoke the agent. Returns the cleaned request
/// text (mentions stripped) when it should.
pub fn trigger_text_for(conv: &Conversation, sender: &User, content: &str) -> Option<String> {
    if sender.kind == UserKind::Agent {
        return None;
    }
    if !conv.member_ids.iter().any(|id| id == AGENT_USER_ID) {
        return None;
    }
    match conv.kind {
        ConversationKind::Direct => Some(strip_mentions(content)),
        ConversationKind::Group => {
            let mentioned = AGENT_MENTIONS.iter().any(|m| content.contains(m));
            if mentioned {
                Some(strip_mentions(content))
            } else {
                None
            }
        }
    }
}

pub fn strip_mentions(content: &str) -> String {
    let mut text = content.to_string();
    for mention in AGENT_MENTIONS {
        text = text.replace(mention, " ");
    }
    text.trim().to_string()
}

/// One Agent conversation member that should receive a trigger for a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerTarget {
    pub agent_user_id: String,
    pub acp_agent: Option<String>,
    pub instructions: Option<String>,
    pub text: String,
}

/// Mention tokens that address `user`: `@<name>`, plus the legacy built-in
/// aliases (`@agent`, `@super-agent`) for `u_agent`.
pub fn mention_tokens(user: &User) -> Vec<String> {
    let mut tokens = vec![format!("@{}", user.name)];
    if user.id == AGENT_USER_ID {
        for alias in AGENT_MENTIONS {
            let alias = alias.to_string();
            if !tokens.contains(&alias) {
                tokens.push(alias);
            }
        }
    }
    tokens
}

fn conversation_mention_tokens(conv: &Conversation, users: &[User]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for member_id in &conv.member_ids {
        let Some(user) = users.iter().find(|u| &u.id == member_id) else {
            continue;
        };
        let mut tokens = mention_tokens(user);
        // Longest first so `@超级助手` wins over shorter aliases when stripping.
        tokens.sort_by_key(|t| std::cmp::Reverse(t.chars().count()));
        out.push((user.id.clone(), tokens));
    }
    out
}

/// Member ids mentioned in `content` (humans and agents), in conversation order.
pub fn mentioned_member_ids(conv: &Conversation, users: &[User], content: &str) -> Vec<String> {
    conversation_mention_tokens(conv, users)
        .into_iter()
        .filter(|(_, tokens)| tokens.iter().any(|token| content.contains(token.as_str())))
        .map(|(id, _)| id)
        .collect()
}

/// Remove every conversation-member mention token from `content`.
pub fn strip_member_mentions(conv: &Conversation, users: &[User], content: &str) -> String {
    let mut tokens: Vec<String> = conversation_mention_tokens(conv, users)
        .into_iter()
        .flat_map(|(_, tokens)| tokens)
        .collect();
    tokens.sort_by_key(|t| std::cmp::Reverse(t.chars().count()));
    let mut text = content.to_string();
    for token in tokens {
        text = text.replace(&token, " ");
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Resolve which digital employees should run for this message:
/// - direct chat: the other member if it is an active digital employee;
/// - group chat: only active digital employees explicitly mentioned
///   (`@<name>`/aliases), never the sender itself;
/// - humans and digital employees can both be senders (2.0: DE↔DE IM
///   communication works by explicitly @mentioning / DMing another DE);
/// - disabled members are never triggered.
pub fn trigger_targets_for(
    conv: &Conversation,
    users: &[User],
    sender: &User,
    content: &str,
    cleaned_text: &str,
) -> Vec<TriggerTarget> {
    let target = |user: &User| TriggerTarget {
        agent_user_id: user.id.clone(),
        acp_agent: user.acp_agent.clone(),
        instructions: user.instructions.clone(),
        text: cleaned_text.to_string(),
    };
    match conv.kind {
        ConversationKind::Direct => conv
            .member_ids
            .iter()
            .filter(|id| *id != &sender.id)
            .filter_map(|id| users.iter().find(|u| &u.id == id))
            .filter(|u| u.kind == UserKind::Agent && u.status == MemberStatus::Active)
            .map(target)
            .collect(),
        ConversationKind::Group => {
            let mentioned = mentioned_member_ids(conv, users, content);
            mentioned
                .iter()
                .filter_map(|id| users.iter().find(|u| &u.id == id))
                .filter(|u| {
                    u.kind == UserKind::Agent
                        && u.status == MemberStatus::Active
                        && u.id != sender.id
                })
                .map(target)
                .collect()
        }
    }
}

async fn dispatch_trigger(state: AppState, trigger: AgentTrigger) {
    let v3_mode = state.config.v3_url.is_some();
    let (url, payload) = if let Some(v3) = state.config.v3_url.as_deref() {
        (
            format!("{}/api/v3/triggers", v3.trim_end_matches('/')),
            json!({
                "text": trigger.text,
                "conversation_id": trigger.conversation_id,
                "requester_id": trigger.requester_id,
                "requester_name": trigger.requester_name,
                "member_id": trigger.requester_id,
                "message_id": trigger.message_id,
                "source": "im",
                "agent_user_id": trigger.agent_user_id,
            }),
        )
    } else {
        (
            format!(
                "{}/api/triggers",
                state.config.orchestrator_url.trim_end_matches('/')
            ),
            serde_json::to_value(&trigger).unwrap_or(json!({})),
        )
    };
    let result = state
        .http
        .post(&url)
        .timeout(Duration::from_millis(
            state.config.trigger_timeout_ms.max(500),
        ))
        .json(&payload)
        .send()
        .await;
    let error = match result {
        Ok(resp) if resp.status().is_success() => None,
        Ok(resp) => {
            let status = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            Some(format!(
                "{} returned HTTP {status}: {detail}",
                if v3_mode { "agent-v3" } else { "orchestrator" }
            ))
        }
        Err(err) => Some(format!(
            "{} unreachable: {err}",
            if v3_mode { "agent-v3" } else { "orchestrator" }
        )),
    };
    if let Some(reason) = error {
        eprintln!(
            "[im-service] trigger {} failed: {reason}",
            trigger.trigger_id
        );
        let feedback = AgentFeedback {
            conversation_id: trigger.conversation_id.clone(),
            message_id: None,
            root_work_item_id: None,
            kind: "error".into(),
            text: format!(
                "抱歉，任务调度服务暂时不可用，没能处理这条消息。\n原因：{reason}\n请确认 agent-orchestrator 已启动后重试。"
            ),
            card: None,
            agent_user_id: trigger.agent_user_id.clone(),
        };
        let state_clone = state.clone();
        tokio::spawn(async move {
            let _ = deliver_feedback(&state_clone, feedback).await;
        });
    }
}

// ---------------------------------------------------------------------------
// Orchestrator feedback + actions
// ---------------------------------------------------------------------------

async fn agent_feedback(
    State(state): State<AppState>,
    Json(feedback): Json<AgentFeedback>,
) -> Result<Json<FeedbackAck>, (StatusCode, Json<Value>)> {
    let message_id = deliver_feedback(&state, feedback)
        .await
        .map_err(bad_request)?;
    Ok(Json(FeedbackAck { message_id }))
}

async fn deliver_feedback(state: &AppState, feedback: AgentFeedback) -> Result<String, String> {
    let (ack_id, event_kind, payload) = {
        let mut inner = state.inner.write().await;
        if inner.conversation(&feedback.conversation_id).is_none() {
            return Err(format!(
                "conversation not found: {}",
                feedback.conversation_id
            ));
        }
        let existing = feedback.message_id.as_deref().and_then(|id| {
            inner
                .messages
                .iter()
                .position(|m| m.id == id && m.conversation_id == feedback.conversation_id)
        });
        if let Some(idx) = existing {
            let msg = &mut inner.messages[idx];
            msg.content = feedback.text;
            if let Some(card) = feedback.card {
                msg.card = Some(card);
            }
            let updated = msg.clone();
            (updated.id.clone(), "message.updated", json!(updated))
        } else {
            let sender = feedback
                .agent_user_id
                .as_deref()
                .and_then(|id| inner.user(id))
                .filter(|u| u.kind == UserKind::Agent)
                .map(|u| (u.id.clone(), u.name.clone()))
                .unwrap_or_else(|| (AGENT_USER_ID.into(), AGENT_NAME.into()));
            let msg = ChatMessage {
                id: new_id("m"),
                conversation_id: feedback.conversation_id.clone(),
                sender_id: sender.0,
                sender_name: sender.1,
                sender_kind: SenderKind::Agent,
                content: feedback.text,
                created_at: now_iso(),
                card: feedback.card,
                mentions: Vec::new(),
                attachments: Vec::new(),
            };
            inner.messages.push(msg.clone());
            (msg.id.clone(), "message.created", json!(msg))
        }
    };
    match serde_json::from_value::<ChatMessage>(payload.clone()) {
        Ok(message) => state.record(JournalEvent::Message { message }).await,
        Err(_) => state.persist().await,
    }
    state.broadcast(event_kind, payload);
    Ok(ack_id)
}

async fn v3_task_action(state: &AppState, action: &AgentAction) -> Response {
    let Some(v3) = state.config.v3_url.as_deref() else {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": "agent-v3 is not enabled (V3_URL / TRIGGER_ENGINE=v3)"})),
        )
            .into_response();
    };
    let base = format!("{}/api/v3/tasks/{}", v3.trim_end_matches('/'), action.root_work_item_id);
    let (path, body) = match action.action.as_str() {
        "accept" | "reject" => (
            format!("{base}/acceptance"),
            json!({
                "action": action.action,
                "reason": action.text,
                "actor": action.user_name,
            }),
        ),
        "cancel" => (format!("{base}/control"), json!({"action": "cancel"})),
        "approve" | "deny" => (
            format!("{base}/permission"),
            json!({
                "decision": if action.action == "approve" { "approve" } else { "deny" },
                "detail": action.text,
            }),
        ),
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "message": format!("unknown action `{other}`")})),
            )
                .into_response();
        }
    };
    match state.http.post(&path).json(&body).send().await {
        Ok(resp) => {
            let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let value: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if status.is_success() {
                let message = value
                    .get("reply")
                    .and_then(Value::as_str)
                    .unwrap_or("操作已受理")
                    .to_string();
                (
                    StatusCode::OK,
                    Json(json!({
                        "ok": value.get("changed").and_then(Value::as_bool).unwrap_or(true),
                        "message": message,
                    })),
                )
                    .into_response()
            } else {
                let message = value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("agent-v3 action failed")
                    .to_string();
                (status, Json(json!({"ok": false, "message": message}))).into_response()
            }
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"ok": false, "message": format!("agent-v3 unreachable: {err}")})),
        )
            .into_response(),
    }
}

async fn agent_action(State(state): State<AppState>, Json(action): Json<AgentAction>) -> Response {
    if action.root_work_item_id.starts_with("v3t_") {
        return v3_task_action(&state, &action).await;
    }
    let url = format!(
        "{}/api/actions",
        state.config.orchestrator_url.trim_end_matches('/')
    );
    match state.http.post(&url).json(&action).send().await {
        Ok(resp) => {
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let bytes = resp.bytes().await.unwrap_or_default();
            (
                status,
                [(header::CONTENT_TYPE, "application/json")],
                Body::from(bytes),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("orchestrator unreachable: {err}") })),
        )
            .into_response(),
    }
}

/// Proxy the 工单组件 graph for one root task (consumed by the workbench UI).
async fn root_tickets(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let url = format!(
        "{}/api/roots/{}/tickets",
        state.config.orchestrator_url.trim_end_matches('/'),
        id
    );
    match state.http.get(&url).send().await {
        Ok(resp) => {
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let bytes = resp.bytes().await.unwrap_or_default();
            (
                status,
                [(header::CONTENT_TYPE, "application/json")],
                Body::from(bytes),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("orchestrator unreachable: {err}") })),
        )
            .into_response(),
    }
}

/// Proxy per-root execution history (events + gateway runs) for DAG replay.
async fn root_history_proxy(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let url = format!(
        "{}/api/roots/{}/history",
        state.config.orchestrator_url.trim_end_matches('/'),
        id
    );
    match state.http.get(&url).send().await {
        Ok(resp) => {
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let bytes = resp.bytes().await.unwrap_or_default();
            (
                status,
                [(header::CONTENT_TYPE, "application/json")],
                Body::from(bytes),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("orchestrator unreachable: {err}") })),
        )
            .into_response(),
    }
}

/// Proxy the orchestrator's aggregated live runtime snapshot for the web UI.
async fn runtime_proxy(State(state): State<AppState>) -> Response {
    let url = format!(
        "{}/api/runtime",
        state.config.orchestrator_url.trim_end_matches('/')
    );
    match state.http.get(&url).send().await {
        Ok(resp) => {
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let bytes = resp.bytes().await.unwrap_or_default();
            (
                status,
                [(header::CONTENT_TYPE, "application/json")],
                Body::from(bytes),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("orchestrator unreachable: {err}") })),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// WebSocket
// ---------------------------------------------------------------------------

async fn ws_upgrade(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| ws_loop(socket, state))
}

async fn ws_loop(socket: WebSocket, state: AppState) {
    let mut rx = state.subscribe();
    let (mut sink, mut stream) = socket.split();
    let hello = json!({
        "type": "hello",
        "data": { "at": now_iso(), "instance_id": state.instance_id }
    });
    if sink
        .send(Message::Text(hello.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(event) => {
                        let Ok(text) = serde_json::to_string(&event) else { continue };
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(data))) => {
                        let _ = sink.send(Message::Pong(data)).await;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Error helpers + server bootstrap
// ---------------------------------------------------------------------------

fn bad_request(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

fn not_found(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": message.into() })),
    )
}

fn internal_error(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": message.into() })),
    )
}

pub async fn bind_and_serve(bind: &str, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("[im-service] listening on http://{bind}");
    axum::serve(listener, app(state)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_state() -> AppState {
        AppState::build(
            Config::for_tests(),
            std::env::temp_dir().join(format!("im-test-{}", new_id("t"))),
            PersistedState::seeded(),
        )
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn bootstrap_has_seed_data_and_assets_are_served() {
        let state = test_state();
        let app = app(state);
        let resp = app
            .clone()
            .oneshot(Request::get("/api/bootstrap").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json = body_json(resp).await;
        assert_eq!(json["me"], "u_me");
        assert!(json["users"].as_array().unwrap().len() >= 4);
        assert!(
            !json["recent_messages"]["c_agent"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        let index = app
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(index.status(), StatusCode::OK);
        let bytes = index.into_body().collect().await.unwrap().to_bytes();
        let html = String::from_utf8_lossy(&bytes);
        assert!(html.contains("Super Agent"));
    }

    #[test]
    fn history_text_includes_card_details() {
        let confirm = ChatMessage {
            id: "m_c".into(),
            conversation_id: "c_agent".into(),
            sender_id: AGENT_USER_ID.into(),
            sender_name: AGENT_NAME.into(),
            sender_kind: SenderKind::Agent,
            content: "需要补充信息".into(),
            created_at: now_iso(),
            card: Some(Card::Confirm(super_agent_contracts::ConfirmCard {
                question: "你是想问侯哥的生日吗？".into(),
                hints: vec!["我想告诉你侯哥的生日".into(), "我在问你侯哥生日是哪天".into()],
            })),
            mentions: vec![],
            attachments: vec![],
        };
        let text = history_text_for(&confirm);
        assert!(text.contains("侯哥的生日"));
        assert!(text.contains("我想告诉你侯哥的生日"));

        let plain = ChatMessage {
            id: "m_u".into(),
            conversation_id: "c_agent".into(),
            sender_id: "u_me".into(),
            sender_name: "你".into(),
            sender_kind: SenderKind::Human,
            content: "生日19901010".into(),
            created_at: now_iso(),
            card: None,
            mentions: vec![],
            attachments: vec![],
        };
        assert_eq!(history_text_for(&plain), "生日19901010");
    }

    #[tokio::test]
    async fn state_persists_reloads_and_falls_back_to_backup() {
        let dir = std::env::temp_dir().join(format!("im-persist-{}", new_id("t")));
        let state = AppState::load(Config::for_tests(), dir.clone()).await;
        let remembered = ChatMessage {
            id: new_id("m"),
            conversation_id: "c_agent".into(),
            sender_id: "u_me".into(),
            sender_name: "你".into(),
            sender_kind: SenderKind::Human,
            content: "侯哥生日19901010".into(),
            created_at: now_iso(),
            card: None,
            mentions: vec![],
            attachments: vec![],
        };
        state
            .inner
            .write()
            .await
            .messages
            .push(remembered.clone());
        // Durable journal append + fsync + snapshot.
        state
            .record(JournalEvent::Message {
                message: remembered.clone(),
            })
            .await;
        // Persist once more so `state.json.bak` also contains the new message.
        state.persist().await;
        let reloaded = AppState::load(Config::for_tests(), dir.clone()).await;
        assert!(
            reloaded
                .inner
                .read()
                .await
                .messages
                .iter()
                .any(|m| m.content.contains("19901010"))
        );
        assert_ne!(state.instance_id, reloaded.instance_id);

        // Corrupt primary state file -> load from backup instead of seeding.
        tokio::fs::write(dir.join("state.json"), "{not-json").await.unwrap();
        let from_backup = AppState::load(Config::for_tests(), dir.clone()).await;
        assert!(
            from_backup
                .inner
                .read()
                .await
                .messages
                .iter()
                .any(|m| m.content.contains("19901010")),
            "corrupt state.json should fall back to state.json.bak"
        );

        // Delete BOTH snapshot and backup -> replay journal.jsonl (anti-loss).
        tokio::fs::remove_file(dir.join("state.json")).await.unwrap();
        tokio::fs::remove_file(dir.join("state.json.bak")).await.unwrap();
        let from_journal = AppState::load(Config::for_tests(), dir.clone()).await;
        assert!(
            from_journal
                .inner
                .read()
                .await
                .messages
                .iter()
                .any(|m| m.content.contains("19901010")),
            "journal replay must recover committed messages even without snapshots"
        );
    }

    #[test]
    fn trigger_rules_direct_group_and_plain_chat() {
        let inner = PersistedState::seeded();
        let me = inner.user("u_me").unwrap().clone();
        let agent_conv = inner.conversation("c_agent").unwrap();
        let group = inner.conversation("c_group").unwrap();
        let human_dm = inner.conversation("c_lin").unwrap();

        assert_eq!(
            trigger_text_for(agent_conv, &me, "帮我调研 Rust 框架"),
            Some("帮我调研 Rust 框架".into())
        );
        assert_eq!(trigger_text_for(human_dm, &me, "帮我调研 Rust 框架"), None);
        assert_eq!(trigger_text_for(group, &me, "大家好"), None);
        assert_eq!(
            trigger_text_for(group, &me, "@超级助手 帮我写周报"),
            Some("帮我写周报".into())
        );
        assert_eq!(
            trigger_text_for(group, &me, "@agent 生成对比报告"),
            Some("生成对比报告".into())
        );
        let agent_user = inner.user(AGENT_USER_ID).unwrap().clone();
        assert_eq!(trigger_text_for(agent_conv, &agent_user, "hi"), None);
    }

    #[tokio::test]
    async fn feedback_creates_and_updates_card_message() {
        let state = test_state();
        let app = app(state.clone());
        let feedback = AgentFeedback {
            conversation_id: "c_agent".into(),
            message_id: None,
            root_work_item_id: Some("wi_test".into()),
            kind: "progress".into(),
            text: "执行中".into(),
            card: None,
            agent_user_id: None,
        };
        let resp = app
            .clone()
            .oneshot(
                Request::post("/internal/agent/events")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&feedback).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ack = body_json(resp).await;
        let msg_id = ack["message_id"].as_str().unwrap().to_string();

        let update = AgentFeedback {
            conversation_id: "c_agent".into(),
            message_id: Some(msg_id.clone()),
            root_work_item_id: Some("wi_test".into()),
            kind: "progress".into(),
            text: "执行完成".into(),
            card: None,
            agent_user_id: None,
        };
        let resp = app
            .oneshot(
                Request::post("/internal/agent/events")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&update).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let ack2 = body_json(resp).await;
        assert_eq!(ack2["message_id"], msg_id);
        let inner = state.inner.read().await;
        let msg = inner.messages.iter().find(|m| m.id == msg_id).unwrap();
        assert_eq!(msg.content, "执行完成");
        assert_eq!(msg.sender_id, AGENT_USER_ID);
    }

    #[tokio::test]
    async fn direct_conversations_are_deduplicated() {
        let app = app(test_state());
        let payload = json!({"kind": "direct", "title": "", "member_ids": ["u_agent"]});
        let resp = app
            .oneshot(
                Request::post("/api/conversations")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let conv = body_json(resp).await;
        assert_eq!(conv["id"], "c_agent");
    }

    #[tokio::test]
    async fn members_can_be_added_removed_and_agents_registered() {
        let state = test_state();
        let app = app(state.clone());
        let post_json = |uri: &str, payload: Value| {
            Request::post(uri)
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap()
        };

        let resp = app
            .clone()
            .oneshot(post_json(
                "/api/users",
                json!({"name": "赵敏", "title": "运营"}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let human = body_json(resp).await;
        assert_eq!(human["kind"], "human");
        let human_id = human["id"].as_str().unwrap().to_string();

        let resp = app
            .clone()
            .oneshot(post_json(
                "/api/users",
                json!({"name": "赵敏", "title": "重复"}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let resp = app
            .clone()
            .oneshot(post_json(
                "/api/agents",
                json!({"name": "文档助手", "title": "文档整理", "acp_agent": "acp:mock"}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let agent = body_json(resp).await;
        assert_eq!(agent["kind"], "agent");
        assert_eq!(agent["acp_agent"], "mock");
        let agent_id = agent["id"].as_str().unwrap().to_string();

        let resp = app
            .clone()
            .oneshot(post_json("/api/agents", json!({"name": "agent"})))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let resp = app
            .clone()
            .oneshot(post_json(
                "/api/conversations/c_group/members",
                json!({"user_ids": [human_id, agent_id]}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let conv = body_json(resp).await;
        let members = conv["member_ids"].as_array().unwrap();
        assert!(members.iter().any(|v| v == &human_id));
        assert!(members.iter().any(|v| v == &agent_id));

        let resp = app
            .clone()
            .oneshot(post_json(
                "/api/conversations/c_agent/members",
                json!({"user_ids": [human_id]}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/conversations/c_group/members/u_chen")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let conv = body_json(resp).await;
        assert!(!conv["member_ids"].as_array().unwrap().contains(&json!("u_chen")));

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/conversations/c_group/members/u_me")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let feedback = AgentFeedback {
            conversation_id: "c_group".into(),
            message_id: None,
            root_work_item_id: None,
            kind: "reply".into(),
            text: "文档助手已收到".into(),
            card: None,
            agent_user_id: Some(agent_id.clone()),
        };
        let resp = app
            .clone()
            .oneshot(post_json("/internal/agent/events", json!(feedback)))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ack = body_json(resp).await;
        let msg_id = ack["message_id"].as_str().unwrap();
        let inner = state.inner.read().await;
        let msg = inner.messages.iter().find(|m| m.id == msg_id).unwrap();
        assert_eq!(msg.sender_id, agent_id);
        assert_eq!(msg.sender_name, "文档助手");
        assert!(inner.users.iter().any(|u| u.name == "赵敏" && u.kind == UserKind::Human));
    }

    #[test]
    fn multi_agent_mentions_and_direct_agent_routing() {
        let mut inner = PersistedState::seeded();
        inner.users.push(User {
            id: "u_doc_agent".into(),
            name: "文档助手".into(),
            kind: UserKind::Agent,
            title: "文档".into(),
            color: "#60a5fa".into(),
            acp_agent: Some("mock".into()),
            instructions: Some("你是严谨的文档工程师，先给结论。".into()),
            org_id: Some(DEFAULT_ORG_ID.into()),
            department_id: Some(DEPT_DIGITAL.into()),
            manager_id: None,
            employee_no: None,
            status: MemberStatus::Active,
        });
        inner.users.push(User {
            id: "u_zhao".into(),
            name: "赵敏".into(),
            kind: UserKind::Human,
            title: "运营".into(),
            color: "#c4b5fd".into(),
            acp_agent: None,
            instructions: None,
            org_id: Some(DEFAULT_ORG_ID.into()),
            department_id: Some(DEPT_ENGINEERING.into()),
            manager_id: None,
            employee_no: None,
            status: MemberStatus::Active,
        });
        {
            let group = inner
                .conversations
                .iter_mut()
                .find(|c| c.id == "c_group")
                .unwrap();
            group.member_ids.push("u_doc_agent".into());
            group.member_ids.push("u_zhao".into());
        }
        let group = inner
            .conversations
            .iter()
            .find(|c| c.id == "c_group")
            .unwrap()
            .clone();
        let me = inner.users.iter().find(|u| u.id == "u_me").unwrap().clone();
        let content = "@文档助手 整理文档 @超级助手 帮我调研 @赵敏 看一下";
        let mentions = mentioned_member_ids(&group, &inner.users, content);
        assert!(mentions.contains(&"u_doc_agent".to_string()));
        assert!(mentions.contains(&AGENT_USER_ID.to_string()));
        assert!(mentions.contains(&"u_zhao".to_string()));
        let cleaned = strip_member_mentions(&group, &inner.users, content);
        assert_eq!(cleaned, "整理文档 帮我调研 看一下");
        let targets = trigger_targets_for(&group, &inner.users, &me, content, &cleaned);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].agent_user_id, AGENT_USER_ID);
        assert_eq!(targets[0].acp_agent, None);
        assert_eq!(targets[1].agent_user_id, "u_doc_agent");
        assert_eq!(targets[1].acp_agent.as_deref(), Some("mock"));
        assert_eq!(
            targets[1].instructions.as_deref(),
            Some("你是严谨的文档工程师，先给结论。")
        );
        assert!(targets.iter().all(|t| t.text == cleaned));

        let human_only = "@赵敏 看一下这个";
        let human_cleaned = strip_member_mentions(&group, &inner.users, human_only);
        assert_eq!(human_cleaned, "看一下这个");
        assert!(
            trigger_targets_for(&group, &inner.users, &me, human_only, &human_cleaned).is_empty()
        );

        let dm = Conversation {
            id: "c_doc_dm".into(),
            kind: ConversationKind::Direct,
            title: String::new(),
            member_ids: vec!["u_me".into(), "u_doc_agent".into()],
            created_at: now_iso(),
        };
        let dm_targets = trigger_targets_for(&dm, &inner.users, &me, "写一份 README", "写一份 README");
        assert_eq!(dm_targets.len(), 1);
        assert_eq!(dm_targets[0].agent_user_id, "u_doc_agent");
        assert_eq!(dm_targets[0].acp_agent.as_deref(), Some("mock"));

        let alias = "@agent 生成周报";
        let alias_cleaned = strip_member_mentions(&group, &inner.users, alias);
        let alias_targets = trigger_targets_for(&group, &inner.users, &me, alias, &alias_cleaned);
        assert_eq!(alias_targets.len(), 1);
        assert_eq!(alias_targets[0].agent_user_id, AGENT_USER_ID);
        assert_eq!(alias_targets[0].text, "生成周报");

        let doc_agent = inner
            .users
            .iter()
            .find(|u| u.id == "u_doc_agent")
            .unwrap()
            .clone();
        // 2.0: a digital employee may @mention another digital employee in IM.
        let agent_to_agent =
            trigger_targets_for(&group, &inner.users, &doc_agent, "@超级助手 hi", "hi");
        assert_eq!(agent_to_agent.len(), 1);
        assert_eq!(agent_to_agent[0].agent_user_id, AGENT_USER_ID);
        // ...but never triggers itself on a self-mention.
        assert!(
            trigger_targets_for(&group, &inner.users, &doc_agent, "@文档助手 hi", "hi").is_empty()
        );
    }

    #[tokio::test]
    async fn agent_settings_persona_and_people_import() {
        let state = test_state();
        let app = app(state.clone());
        let post_json = |uri: &str, payload: Value| {
            Request::post(uri)
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap()
        };
        let patch_json = |uri: &str, payload: Value| {
            Request::builder()
                .method("PATCH")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap()
        };

        let resp = app
            .clone()
            .oneshot(post_json(
                "/api/agents",
                json!({"name": "文档助手", "title": "文档整理", "acp_agent": "mock", "instructions": "初始人设"}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let agent = body_json(resp).await;
        assert_eq!(agent["instructions"], "初始人设");
        let agent_id = agent["id"].as_str().unwrap().to_string();

        let resp = app
            .clone()
            .oneshot(patch_json(
                &format!("/api/agents/{agent_id}"),
                json!({"title": "文档与规范", "acp_agent": "", "instructions": "先列目录，再写正文；结论先行。"}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let updated = body_json(resp).await;
        assert_eq!(updated["title"], "文档与规范");
        assert!(updated["acp_agent"].is_null());
        assert_eq!(updated["instructions"], "先列目录，再写正文；结论先行。");

        let resp = app
            .clone()
            .oneshot(patch_json(
                "/api/agents/u_agent",
                json!({"instructions": "你是一个耐心的超级助手。"}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let builtin = body_json(resp).await;
        assert_eq!(builtin["instructions"], "你是一个耐心的超级助手。");

        let resp = app
            .clone()
            .oneshot(patch_json(
                &format!("/api/agents/{agent_id}"),
                json!({"name": "林晓"}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let resp = app
            .clone()
            .oneshot(patch_json("/api/agents/u_lin", json!({"title": "x"})))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let resp = app
            .clone()
            .oneshot(patch_json(
                &format!("/api/agents/{agent_id}"),
                json!({"instructions": ""}),
            ))
            .await
            .unwrap();
        let cleared = body_json(resp).await;
        assert!(cleared["instructions"].is_null());

        let resp = app
            .clone()
            .oneshot(post_json(
                "/api/users/import",
                json!({"users": [
                    {"name": "李雷", "title": "测试工程师"},
                    {"name": "林晓", "title": "产品经理"},
                    {"name": "", "title": "无效"},
                    {"name": "韩梅梅", "title": "UI 设计师"}
                ]}),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let report = body_json(resp).await;
        assert_eq!(report["created"].as_array().unwrap().len(), 2);
        assert_eq!(report["skipped"].as_array().unwrap().len(), 2);
        let inner = state.inner.read().await;
        assert!(inner.users.iter().any(|u| u.name == "李雷" && u.kind == UserKind::Human));
        assert!(inner.users.iter().any(|u| u.name == "韩梅梅" && u.kind == UserKind::Human));
        let stored = inner.users.iter().find(|u| u.id == agent_id).unwrap();
        assert!(stored.instructions.is_none());
    }

    async fn request_json(
        app: &Router,
        method: &str,
        uri: &str,
        payload: Option<Value>,
    ) -> (StatusCode, Value) {
        let builder = Request::builder().method(method).uri(uri).header("content-type", "application/json");
        let req = match payload {
            Some(v) => builder.body(Body::from(v.to_string())).unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let body = body_json(resp).await;
        (status, body)
    }

    #[tokio::test]
    async fn organization_departments_and_digital_employee_lifecycle() {
        let dir = std::env::temp_dir().join(format!("im-org-{}", new_id("t")));
        let state = AppState::load(Config::for_tests(), dir.clone()).await;
        let router = app(state.clone());

        // Bootstrap exposes organization, departments and member placement.
        let (status, boot) = request_json(&router, "GET", "/api/bootstrap", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(boot["organization"]["id"], DEFAULT_ORG_ID);
        assert_eq!(boot["organization"]["name"], "Super Agent 组织");
        assert_eq!(boot["departments"].as_array().unwrap().len(), 4);
        let seeded_agent = boot["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["id"] == AGENT_USER_ID)
            .unwrap();
        assert_eq!(seeded_agent["department_id"], DEPT_DIGITAL);
        let seeded_lin = boot["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["id"] == "u_lin")
            .unwrap();
        assert_eq!(seeded_lin["department_id"], DEPT_PRODUCT);
        assert_eq!(seeded_lin["status"], "active");

        // Organization rename.
        let (status, org) = request_json(
            &router,
            "PATCH",
            "/api/organization",
            Some(json!({"name": "示例科技", "description": "2.0 组织"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(org["name"], "示例科技");

        // Create/update a department.
        let (status, dept) = request_json(
            &router,
            "POST",
            "/api/departments",
            Some(json!({"name": "体验设计部", "description": "设计与体验"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let dept_id = dept["id"].as_str().unwrap().to_string();
        assert_eq!(dept["org_id"], DEFAULT_ORG_ID);
        let (status, dept) = request_json(
            &router,
            "PATCH",
            &format!("/api/departments/{dept_id}"),
            Some(json!({"name": "体验设计中心"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(dept["name"], "体验设计中心");

        // Register a digital employee like a real member (department/manager/no).
        let (status, agent) = request_json(
            &router,
            "POST",
            "/api/agents",
            Some(json!({
                "name": "小艺",
                "title": "视觉设计数字员工",
                "department_id": dept_id,
                "manager_id": "u_me",
                "employee_no": "D900",
                "acp_agent": "claudecode",
                "instructions": "负责视觉设计"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let agent_id = agent["id"].as_str().unwrap().to_string();
        assert_eq!(agent["kind"], "agent");
        assert_eq!(agent["department_id"], dept_id);
        assert_eq!(agent["manager_id"], "u_me");
        assert_eq!(agent["employee_no"], "D900");
        assert_eq!(agent["acp_agent"], "claudecode");
        assert_eq!(agent["status"], "active");

        // Department with members cannot be deleted.
        let (status, err) = request_json(&router, "DELETE", &format!("/api/departments/{dept_id}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(err["error"].as_str().unwrap().contains("member"));

        // Update member profile + org placement + disable.
        let (status, updated) = request_json(
            &router,
            "PATCH",
            &format!("/api/users/{agent_id}"),
            Some(json!({
                "title": "体验设计数字员工",
                "department_id": DEPT_ENGINEERING,
                "employee_no": "D901",
                "status": "disabled"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(updated["department_id"], DEPT_ENGINEERING);
        assert_eq!(updated["employee_no"], "D901");
        assert_eq!(updated["status"], "disabled");

        // Empty department can be deleted now.
        let (status, deleted) = request_json(&router, "DELETE", &format!("/api/departments/{dept_id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["ok"], true);

        // Persistence: reload from disk and verify org/dept/member data survives.
        let reloaded = AppState::load(Config::for_tests(), dir.clone()).await;
        let app2 = app(reloaded);
        let (status, org) = request_json(&app2, "GET", "/api/organization", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(org["organization"]["name"], "示例科技");
        assert!(org["departments"].as_array().unwrap().iter().all(|d| d["id"] != dept_id.as_str()));
        let member = org["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["id"] == agent_id.as_str())
            .unwrap();
        assert_eq!(member["employee_no"], "D901");
        assert_eq!(member["status"], "disabled");
    }

    fn make_agent(id: &str, name: &str, status: MemberStatus) -> User {
        User {
            id: id.into(),
            name: name.into(),
            kind: UserKind::Agent,
            title: "数字员工".into(),
            color: "#60a5fa".into(),
            acp_agent: Some("mock".into()),
            instructions: None,
            org_id: Some(DEFAULT_ORG_ID.into()),
            department_id: Some(DEPT_DIGITAL.into()),
            manager_id: None,
            employee_no: None,
            status,
        }
    }

    #[test]
    fn digital_employees_can_trigger_each_other_via_im_mentions_and_dm() {
        let mut inner = PersistedState::seeded();
        inner.users.push(make_agent("u_a", "甲助理", MemberStatus::Active));
        inner.users.push(make_agent("u_b", "乙助理", MemberStatus::Active));
        inner.users.push(make_agent("u_c", "丙助理", MemberStatus::Disabled));
        let group = Conversation {
            id: "c_team".into(),
            kind: ConversationKind::Group,
            title: "数字员工协作".into(),
            member_ids: vec!["u_me".into(), "u_a".into(), "u_b".into(), "u_c".into()],
            created_at: now_iso(),
        };
        let sender = inner.users.iter().find(|u| u.id == "u_a").unwrap().clone();
        let content = "@乙助理 请把设计稿同步给 @丙助理";
        let cleaned = strip_member_mentions(&group, &inner.users, content);
        assert_eq!(cleaned, "请把设计稿同步给");
        // Active B is triggered; sender A and disabled C are not.
        let targets = trigger_targets_for(&group, &inner.users, &sender, content, &cleaned);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].agent_user_id, "u_b");
        assert_eq!(targets[0].text, "请把设计稿同步给");

        // Digital employee self-mention never triggers itself.
        let self_content = "@甲助理 自己记录一下";
        let self_cleaned = strip_member_mentions(&group, &inner.users, self_content);
        assert!(trigger_targets_for(&group, &inner.users, &sender, self_content, &self_cleaned).is_empty());

        // Disabled digital employee is never triggered.
        let disabled_content = "@丙助理 继续";
        let disabled_cleaned = strip_member_mentions(&group, &inner.users, disabled_content);
        assert!(trigger_targets_for(&group, &inner.users, &sender, disabled_content, &disabled_cleaned).is_empty());

        // Direct chat between two digital employees: the other member is triggered.
        let dm = Conversation {
            id: "c_dm_ab".into(),
            kind: ConversationKind::Direct,
            title: String::new(),
            member_ids: vec!["u_a".into(), "u_b".into()],
            created_at: now_iso(),
        };
        let dm_targets = trigger_targets_for(&dm, &inner.users, &sender, "同步一下进度", "同步一下进度");
        assert_eq!(dm_targets.len(), 1);
        assert_eq!(dm_targets[0].agent_user_id, "u_b");
    }

    #[tokio::test]
    async fn im_api_allows_agent_agent_dm_and_message_but_blocks_disabled_sender() {
        let state = test_state();
        let app = app(state.clone());
        // Seed two digital employees through the public API.
        let (status, a) = request_json(
            &app,
            "POST",
            "/api/agents",
            Some(json!({"name": "甲助理", "title": "调研数字员工", "acp_agent": "dsh"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, b) = request_json(
            &app,
            "POST",
            "/api/agents",
            Some(json!({"name": "乙助理", "title": "写作数字员工", "acp_agent": "claudecode"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let a_id = a["id"].as_str().unwrap().to_string();
        let b_id = b["id"].as_str().unwrap().to_string();

        // Explicit two-member direct chat between digital employees does not auto-add u_me.
        let (status, conv) = request_json(
            &app,
            "POST",
            "/api/conversations",
            Some(json!({"kind": "direct", "member_ids": [a_id, b_id]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let conv_id = conv["id"].as_str().unwrap().to_string();
        let members: Vec<&str> = conv["member_ids"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(members.len(), 2);
        assert!(members.contains(&a_id.as_str()) && members.contains(&b_id.as_str()));

        // Digital employee A sends a message in the DM -> B is an active target; message is persisted as A.
        let (status, msg) = request_json(
            &app,
            "POST",
            &format!("/api/conversations/{conv_id}/messages"),
            Some(json!({"sender_id": a_id, "content": "乙助理，请把这份调研整理成周报"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(msg["sender_id"], a_id.as_str());
        assert_eq!(msg["sender_kind"], "agent");
        let stored = state.inner.read().await.messages.iter().find(|m| m.id == msg["id"].as_str().unwrap()).cloned().unwrap();
        assert_eq!(stored.sender_name, "甲助理");

        // Disable B, then B cannot send messages.
        let (status, _) = request_json(
            &app,
            "PATCH",
            &format!("/api/users/{b_id}"),
            Some(json!({"status": "disabled"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, err) = request_json(
            &app,
            "POST",
            &format!("/api/conversations/{conv_id}/messages"),
            Some(json!({"sender_id": b_id, "content": "收到"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(err["error"].as_str().unwrap().contains("disabled"));
    }

    #[tokio::test]
    async fn teams_belong_to_organization_and_support_members_archive_delete() {
        let dir = std::env::temp_dir().join(format!("im-team-{}", new_id("t")));
        let state = AppState::load(Config::for_tests(), dir.clone()).await;
        let router = app(state.clone());

        // Create a digital employee to include in a team.
        let (status, agent) = request_json(
            &router,
            "POST",
            "/api/agents",
            Some(json!({"name": "策划助手", "title": "临时项目策划", "acp_agent": "dsh"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let agent_id = agent["id"].as_str().unwrap().to_string();

        let (status, team) = request_json(
            &router,
            "POST",
            "/api/teams",
            Some(json!({
                "name": "双十一临时项目组",
                "purpose": "大促活动策划与交付",
                "kind": "temporary",
                "external_team_id": "mm_team_abc",
                "member_ids": ["u_me", "u_lin", agent_id]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(team["org_id"], DEFAULT_ORG_ID);
        assert_eq!(team["kind"], "temporary");
        assert_eq!(team["status"], "active");
        assert_eq!(team["external_team_id"], "mm_team_abc");
        assert_eq!(team["member_ids"].as_array().unwrap().len(), 3);
        let team_id = team["id"].as_str().unwrap().to_string();

        // Invalid kind / unknown member rejected.
        let (status, _) = request_json(&router, "POST", "/api/teams", Some(json!({"name": "坏团队", "kind": "weird"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = request_json(
            &router,
            "POST",
            "/api/teams",
            Some(json!({"name": "坏成员团队", "member_ids": ["u_missing"]})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Rename + archive + change members.
        let (status, updated) = request_json(
            &router,
            "PATCH",
            &format!("/api/teams/{team_id}"),
            Some(json!({"name": "双十一项目组（归档）", "status": "archived", "member_ids": ["u_me", agent_id]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(updated["status"], "archived");
        assert_eq!(updated["member_ids"].as_array().unwrap().len(), 2);

        // Reload from disk and confirm persistence.
        let reloaded = AppState::load(Config::for_tests(), dir.clone()).await;
        let router2 = app(reloaded);
        let (status, teams) = request_json(&router2, "GET", "/api/teams", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(teams["teams"].as_array().unwrap().len(), 1);
        assert_eq!(teams["teams"][0]["name"], "双十一项目组（归档）");

        // Delete team.
        let (status, deleted) = request_json(&router2, "DELETE", &format!("/api/teams/{team_id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["ok"], true);
        let (status, teams) = request_json(&router2, "GET", "/api/teams", None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(teams["teams"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn member_identities_enforce_one_account_per_platform_and_persist() {
        let dir = std::env::temp_dir().join(format!("im-ident-{}", new_id("t")));
        let state = AppState::load(Config::for_tests(), dir.clone()).await;
        let router = app(state.clone());

        // Agent identity (bot account) for existing digital employee.
        let (status, ident) = request_json(
            &router,
            "POST",
            "/api/identities",
            Some(json!({
                "member_id": AGENT_USER_ID,
                "provider": "mattermost",
                "external_account_id": "mmbot_superassistant",
                "display_name": "超级助手 (bot)"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ident["account_type"], "bot");
        assert_eq!(ident["status"], "active");
        let ident_id = ident["id"].as_str().unwrap().to_string();

        // Second account for the same member + provider is rejected (one digital employee = one account).
        let (status, _) = request_json(
            &router,
            "POST",
            "/api/identities",
            Some(json!({
                "member_id": AGENT_USER_ID,
                "provider": "mattermost",
                "external_account_id": "mmbot_second"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Duplicate external account on same provider rejected.
        let (status, _) = request_json(
            &router,
            "POST",
            "/api/identities",
            Some(json!({
                "member_id": "u_me",
                "provider": "mattermost",
                "external_account_id": "mmbot_superassistant"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Human user account mapping defaults to account_type=user; another provider is allowed.
        let (status, user_ident) = request_json(
            &router,
            "POST",
            "/api/identities",
            Some(json!({
                "member_id": "u_me",
                "provider": "mattermost",
                "external_account_id": "mmuser_me",
                "display_name": "@me"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(user_ident["account_type"], "user");

        // Unknown member rejected.
        let (status, _) = request_json(
            &router,
            "POST",
            "/api/identities",
            Some(json!({"member_id": "u_missing", "provider": "feishu", "external_account_id": "x"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Disable identity + update display name.
        let (status, updated) = request_json(
            &router,
            "PATCH",
            &format!("/api/identities/{ident_id}"),
            Some(json!({"status": "disabled", "display_name": "超级助手 (停用)"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(updated["status"], "disabled");

        // Persistence across reload.
        let reloaded = AppState::load(Config::for_tests(), dir.clone()).await;
        let router2 = app(reloaded);
        let (status, listed) = request_json(&router2, "GET", "/api/identities", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed["identities"].as_array().unwrap().len(), 2);

        // Delete and confirm.
        let (status, deleted) = request_json(&router2, "DELETE", &format!("/api/identities/{ident_id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["ok"], true);
        let (_, listed) = request_json(&router2, "GET", "/api/identities", None).await;
        assert_eq!(listed["identities"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn projects_and_channel_bindings_lifecycle_and_persistence() {
        let dir = std::env::temp_dir().join(format!("im-proj-{}", new_id("t")));
        let state = AppState::load(Config::for_tests(), dir.clone()).await;
        let router = app(state.clone());

        // Need a team to attach the project to.
        let (status, team) = request_json(
            &router,
            "POST",
            "/api/teams",
            Some(json!({"name": "平台交付组", "kind": "project"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let team_id = team["id"].as_str().unwrap().to_string();

        // Create project with repo path, branch, team and department.
        let (status, project) = request_json(
            &router,
            "POST",
            "/api/projects",
            Some(json!({
                "name": "Super Agent 2.0",
                "description": "组织 + 数字员工 + 软件工厂",
                "team_id": team_id,
                "repo_path": "C:/Users/woshi/RustroverProjects/super-agent-parctices",
                "default_branch": "master",
                "owner_department_id": "dept_engineering"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(project["org_id"], DEFAULT_ORG_ID);
        assert_eq!(project["status"], "active");
        assert_eq!(project["default_branch"], "master");
        assert_eq!(project["team_id"], team_id);
        let project_id = project["id"].as_str().unwrap().to_string();

        // Duplicate name / unknown team / unknown department / invalid status rejected.
        let (status, _) = request_json(&router, "POST", "/api/projects", Some(json!({"name": "super agent 2.0"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = request_json(&router, "POST", "/api/projects", Some(json!({"name": "坏项目", "team_id": "team_missing"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = request_json(&router, "POST", "/api/projects", Some(json!({"name": "坏部门项目", "owner_department_id": "dept_missing"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = request_json(&router, "POST", "/api/projects", Some(json!({"name": "坏状态项目", "status": "weird"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Update: archive + clear team via empty string + default branch blank resets to main.
        let (status, updated) = request_json(
            &router,
            "PATCH",
            &format!("/api/projects/{project_id}"),
            Some(json!({"status": "archived", "team_id": "", "default_branch": ""})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(updated["status"], "archived");
        assert!(updated["team_id"].is_null());
        assert_eq!(updated["default_branch"], "main");

        // Channel binding: inherits project team when team_id is omitted.
        let (status, binding) = request_json(
            &router,
            "POST",
            "/api/channel-bindings",
            Some(json!({
                "project_id": project_id,
                "provider": "mattermost",
                "external_channel_id": "chan_demo_1",
                "external_team_id": "mm_team_demo",
                "label": "#super-agent-dev"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(binding["provider"], "mattermost");
        assert_eq!(binding["project_id"], project_id);
        let binding_id = binding["id"].as_str().unwrap().to_string();

        // Duplicate channel binding / unknown project rejected.
        let (status, _) = request_json(
            &router,
            "POST",
            "/api/channel-bindings",
            Some(json!({"project_id": project_id, "provider": "mattermost", "external_channel_id": "chan_demo_1"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = request_json(
            &router,
            "POST",
            "/api/channel-bindings",
            Some(json!({"project_id": "proj_missing", "provider": "mattermost", "external_channel_id": "chan_demo_2"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Thread-specific binding on same channel is allowed.
        let (status, thread_binding) = request_json(
            &router,
            "POST",
            "/api/channel-bindings",
            Some(json!({
                "project_id": project_id,
                "provider": "feishu",
                "external_channel_id": "oc_demo",
                "external_thread_id": "om_thread_1",
                "label": "飞书项目群 / 话题"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // Update binding label / thread.
        let (status, patched) = request_json(
            &router,
            "PATCH",
            &format!("/api/channel-bindings/{binding_id}"),
            Some(json!({"label": "#sa-dev", "external_thread_id": "root_1"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(patched["label"], "#sa-dev");
        assert_eq!(patched["external_thread_id"], "root_1");

        // Persistence across reload.
        let reloaded = AppState::load(Config::for_tests(), dir.clone()).await;
        let router2 = app(reloaded);
        let (_, projects) = request_json(&router2, "GET", "/api/projects", None).await;
        assert_eq!(projects["projects"].as_array().unwrap().len(), 1);
        let (_, bindings) = request_json(&router2, "GET", "/api/channel-bindings", None).await;
        assert_eq!(bindings["channel_bindings"].as_array().unwrap().len(), 2);

        // Delete single binding.
        let (status, deleted) = request_json(&router2, "DELETE", &format!("/api/channel-bindings/{binding_id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["ok"], true);
        let (_, bindings) = request_json(&router2, "GET", "/api/channel-bindings", None).await;
        assert_eq!(bindings["channel_bindings"].as_array().unwrap().len(), 1);

        // Deleting the project cascades remaining bindings.
        let (status, deleted) = request_json(&router2, "DELETE", &format!("/api/projects/{project_id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["removed_bindings"], 1);
        let (_, bindings) = request_json(&router2, "GET", "/api/channel-bindings", None).await;
        assert!(bindings["channel_bindings"].as_array().unwrap().is_empty());
        let _ = thread_binding;
    }

    #[tokio::test]
    async fn audit_trail_records_org_changes_filters_and_persists() {
        let dir = std::env::temp_dir().join(format!("im-audit-{}", new_id("t")));
        let state = AppState::load(Config::for_tests(), dir.clone()).await;
        let router = app(state.clone());

        // Create a department, team, project and identity mapping -> each should be audited.
        let (status, dept) = request_json(
            &router,
            "POST",
            "/api/departments",
            Some(json!({"name": "质量保障部", "description": "QA"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, team) = request_json(
            &router,
            "POST",
            "/api/teams",
            Some(json!({"name": "审计测试组", "kind": "temporary"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, project) = request_json(
            &router,
            "POST",
            "/api/projects",
            Some(json!({"name": "审计测试项目", "repo_path": "C:/tmp/audit"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = request_json(
            &router,
            "POST",
            "/api/identities",
            Some(json!({"member_id": AGENT_USER_ID, "provider": "mattermost", "external_account_id": "mmbot_audit"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, audit) = request_json(&router, "GET", "/api/audit?limit=50", None).await;
        assert_eq!(status, StatusCode::OK);
        let events = audit["events"].as_array().unwrap();
        assert!(audit["total"].as_u64().unwrap() >= 4);
        assert_eq!(events[0]["action"], "identity.created");
        assert_eq!(events[0]["target_type"], "identity");
        assert_eq!(events[0]["actor"], "admin");
        assert!(events.iter().any(|e| e["action"] == "department.created" && e["target_id"] == dept["id"]));
        assert!(events.iter().any(|e| e["action"] == "team.created" && e["target_id"] == team["id"]));
        assert!(events.iter().any(|e| e["action"] == "project.created" && e["target_id"] == project["id"]));

        // Filter by action + limit works; newest first.
        let (status, filtered) = request_json(&router, "GET", "/api/audit?action=team.created&limit=1", None).await;
        assert_eq!(status, StatusCode::OK);
        let ev = filtered["events"].as_array().unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0]["action"], "team.created");

        let (_, limited) = request_json(&router, "GET", "/api/audit?limit=2", None).await;
        assert_eq!(limited["events"].as_array().unwrap().len(), 2);

        // Reload from disk: audit trail persisted.
        let reloaded = AppState::load(Config::for_tests(), dir.clone()).await;
        let router2 = app(reloaded);
        let (_, audit2) = request_json(&router2, "GET", "/api/audit?limit=50", None).await;
        assert!(audit2["events"].as_array().unwrap().iter().any(|e| e["action"] == "project.created"));
    }

    #[tokio::test]
    async fn v3_engine_routes_triggers_and_card_actions_to_agent_v3() {
        use std::sync::{Arc, Mutex as StdMutex};
        let captured: Arc<StdMutex<Vec<Value>>> = Arc::new(StdMutex::new(Vec::new()));
        let actions: Arc<StdMutex<Vec<Value>>> = Arc::new(StdMutex::new(Vec::new()));
        let (cap, act) = (captured.clone(), actions.clone());
        let mock = Router::new()
            .route("/api/v3/triggers", post(move |Json(body): Json<Value>| {
                let cap = cap.clone();
                async move {
                    cap.lock().unwrap().push(body);
                    Json(json!({"decision": "dispatch", "task_id": "v3t_demo", "reply": "已创建任务"}))
                }
            }))
            .route("/api/v3/tasks/{id}/acceptance", post(move |Path(id): Path<String>, Json(body): Json<Value>| {
                let act = act.clone();
                async move {
                    act.lock().unwrap().push(json!({"endpoint": "acceptance", "id": id, "body": body}));
                    Json(json!({"changed": true, "reply": "已验收通过任务"}))
                }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { let _ = axum::serve(listener, mock).await; });
        let mut cfg = Config::for_tests();
        cfg.v3_url = Some(format!("http://{addr}"));
        let state = AppState::build(
            cfg,
            std::env::temp_dir().join(format!("im-test-v3-{}", new_id("t"))),
            PersistedState::seeded(),
        );

        let trigger = AgentTrigger {
            trigger_id: new_id("tg"),
            source: "im".into(),
            conversation_id: "c_agent".into(),
            conversation_kind: ConversationKind::Direct,
            message_id: "m_v3_1".into(),
            requester_id: "u_me".into(),
            requester_name: "你".into(),
            text: "写一份项目周报".into(),
            created_at: now_iso(),
            history: vec![],
            agent: None,
            agent_user_id: Some("u_agent".into()),
            agent_instructions: None,
            attachments: vec![],
        };
        dispatch_trigger(state.clone(), trigger).await;
        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["text"], "写一份项目周报");
        assert_eq!(sent[0]["conversation_id"], "c_agent");
        assert_eq!(sent[0]["message_id"], "m_v3_1");
        assert_eq!(sent[0]["requester_id"], "u_me");
        assert_eq!(sent[0]["agent_user_id"], "u_agent");
        assert_eq!(sent[0]["source"], "im");

        let router = app(state);
        let (status, resp) = request_json(
            &router,
            "POST",
            "/api/agent/actions",
            Some(json!({
                "root_work_item_id": "v3t_demo",
                "action": "accept",
                "user_id": "u_me",
                "user_name": "你",
                "text": null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "resp={resp}");
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["message"], "已验收通过任务");
        let logged = actions.lock().unwrap().clone();
        assert_eq!(logged.len(), 1);
        assert_eq!(logged[0]["endpoint"], "acceptance");
        assert_eq!(logged[0]["id"], "v3t_demo");
        assert_eq!(logged[0]["body"]["action"], "accept");
        assert_eq!(logged[0]["body"]["actor"], "你");
    }
}
