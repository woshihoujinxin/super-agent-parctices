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
        DefaultBodyLimit, Path, State,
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
    Attachment, Card, ChatMessage, Conversation, ConversationKind, FeedbackAck, HistoryTurn,
    SenderKind, User, UserKind, new_id, now_iso,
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
    pub trigger_timeout_ms: u64,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            orchestrator_url: std::env::var("ORCHESTRATOR_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8082".into()),
            trigger_timeout_ms: std::env::var("IM_TRIGGER_TIMEOUT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(120_000),
        }
    }

    pub fn for_tests() -> Self {
        Self {
            orchestrator_url: "http://127.0.0.1:1".into(),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    users: Vec<User>,
    conversations: Vec<Conversation>,
    messages: Vec<ChatMessage>,
}

impl PersistedState {
    fn seeded() -> Self {
        let now = now_iso();
        let users = vec![
            User {
                id: "u_me".into(),
                name: "你".into(),
                kind: UserKind::Human,
                title: "需求人 · 提需求与验收".into(),
                color: "#d9d3c7".into(),
                acp_agent: None,
                instructions: None,
            },
            User {
                id: "u_lin".into(),
                name: "林晓".into(),
                kind: UserKind::Human,
                title: "产品经理".into(),
                color: "#f3c7a2".into(),
                acp_agent: None,
                instructions: None,
            },
            User {
                id: "u_chen".into(),
                name: "陈默".into(),
                kind: UserKind::Human,
                title: "后端工程师".into(),
                color: "#a7c7c2".into(),
                acp_agent: None,
                instructions: None,
            },
            User {
                id: AGENT_USER_ID.into(),
                name: AGENT_NAME.into(),
                kind: UserKind::Agent,
                title: "AI 协作助手 · 拆解 / 执行 / 交付".into(),
                color: "#f59e0b".into(),
                acp_agent: None,
                instructions: None,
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
        let state = Self::build(config, data_dir, state);
        if fresh_or_recovered {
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
    fn snapshot(&self) -> PersistedState {
        PersistedState {
            users: self.users.clone(),
            conversations: self.conversations.clone(),
            messages: self.messages.clone(),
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
        .route("/api/users", get(list_users).post(create_user))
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
        let user = User {
            id: new_id("u"),
            name,
            kind: UserKind::Human,
            title: clean_title(body.title.as_deref(), "团队成员"),
            color: pick_color(&UserKind::Human, &inner.users),
            acp_agent: None,
            instructions: None,
        };
        inner.users.push(user.clone());
        user
    };
    state
        .record(JournalEvent::User {
            user: user.clone(),
        })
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
    /// Optional persona / extra instructions for this Agent.
    #[serde(default)]
    instructions: Option<String>,
}

/// Register a custom Agent IM identity. Mentioning `@<name>` in a group (or
/// starting a direct chat) routes the request to `acp_agent` (or the default)
/// and injects `instructions` as the Agent persona.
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
        let user = User {
            id: new_id("u_agent"),
            name,
            kind: UserKind::Agent,
            title: clean_title(body.title.as_deref(), "AI 协作助手"),
            color: pick_color(&UserKind::Agent, &inner.users),
            acp_agent: binding,
            instructions,
        };
        inner.users.push(user.clone());
        user
    };
    state
        .record(JournalEvent::User {
            user: user.clone(),
        })
        .await;
    state.broadcast("user.created", json!(user));
    Ok(Json(user))
}

#[derive(Debug, Deserialize)]
struct UpdateAgentBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    acp_agent: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
}

/// Update an Agent identity: name, title, ACP binding and/or persona.
/// Only provided fields change; an empty `acp_agent`/`instructions` clears it.
async fn update_agent(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateAgentBody>,
) -> Result<Json<User>, (StatusCode, Json<Value>)> {
    let updated = {
        let mut inner = state.inner.write().await;
        let Some(index) = inner.users.iter().position(|u| u.id == id) else {
            return Err(not_found("agent not found"));
        };
        if inner.users[index].kind != UserKind::Agent {
            return Err(bad_request("user is not an agent"));
        }
        let mut user = inner.users[index].clone();
        if let Some(raw_name) = body.name.as_deref() {
            user.name = validate_member_name(raw_name, &inner.users, &UserKind::Agent, Some(&id))
                .map_err(bad_request)?;
        }
        if let Some(raw_title) = body.title.as_deref() {
            user.title = clean_title(Some(raw_title), "AI 协作助手");
        }
        if let Some(raw_binding) = body.acp_agent.as_deref() {
            user.acp_agent = clean_binding(Some(raw_binding)).map_err(bad_request)?;
        }
        if let Some(raw_instructions) = body.instructions.as_deref() {
            user.instructions = clean_instructions(Some(raw_instructions)).map_err(bad_request)?;
        }
        inner.users[index] = user.clone();
        user
    };
    state
        .record(JournalEvent::User {
            user: updated.clone(),
        })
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
                    let user = User {
                        id: new_id("u"),
                        name,
                        kind: UserKind::Human,
                        title: clean_title(row.title.as_deref(), "团队成员"),
                        color: pick_color(&UserKind::Human, &inner.users),
                        acp_agent: None,
                        instructions: None,
                    };
                    inner.users.push(user.clone());
                    Ok(user)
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
    push_unique(&mut member_ids, "u_me");
    for id in &body.member_ids {
        if inner.user(id).is_none() {
            return Err(bad_request(format!("unknown member: {id}")));
        }
        push_unique(&mut member_ids, id);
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

/// Resolve which Agent members should run for this message:
/// - direct chat with an Agent member: that Agent, without needing `@`;
/// - group chat: only Agent members explicitly mentioned (`@<name>`/aliases);
/// - Agent senders and human-only chats never trigger anything.
pub fn trigger_targets_for(
    conv: &Conversation,
    users: &[User],
    sender: &User,
    content: &str,
    cleaned_text: &str,
) -> Vec<TriggerTarget> {
    if sender.kind == UserKind::Agent {
        return Vec::new();
    }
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
            .filter(|u| u.kind == UserKind::Agent)
            .map(target)
            .collect(),
        ConversationKind::Group => {
            let mentioned = mentioned_member_ids(conv, users, content);
            mentioned
                .iter()
                .filter_map(|id| users.iter().find(|u| &u.id == id))
                .filter(|u| u.kind == UserKind::Agent && u.id != sender.id)
                .map(target)
                .collect()
        }
    }
}

async fn dispatch_trigger(state: AppState, trigger: AgentTrigger) {
    let url = format!(
        "{}/api/triggers",
        state.config.orchestrator_url.trim_end_matches('/')
    );
    let result = state
        .http
        .post(&url)
        .timeout(Duration::from_millis(
            state.config.trigger_timeout_ms.max(500),
        ))
        .json(&trigger)
        .send()
        .await;
    let error = match result {
        Ok(resp) if resp.status().is_success() => None,
        Ok(resp) => {
            let status = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            Some(format!("orchestrator returned HTTP {status}: {detail}"))
        }
        Err(err) => Some(format!("orchestrator unreachable: {err}")),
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

async fn agent_action(State(state): State<AppState>, Json(action): Json<AgentAction>) -> Response {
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
        });
        inner.users.push(User {
            id: "u_zhao".into(),
            name: "赵敏".into(),
            kind: UserKind::Human,
            title: "运营".into(),
            color: "#c4b5fd".into(),
            acp_agent: None,
            instructions: None,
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
        assert!(
            trigger_targets_for(&group, &inner.users, &doc_agent, "@超级助手 hi", "hi").is_empty()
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
}
