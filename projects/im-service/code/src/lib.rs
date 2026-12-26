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
        Path, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super_agent_contracts::{
    AGENT_MENTIONS, AGENT_NAME, AGENT_USER_ID, AgentAction, AgentFeedback, AgentTrigger,
    ChatMessage, Conversation, ConversationKind, FeedbackAck, HistoryTurn, SenderKind, User,
    UserKind, new_id, now_iso,
};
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
            },
            User {
                id: "u_lin".into(),
                name: "林晓".into(),
                kind: UserKind::Human,
                title: "产品经理".into(),
                color: "#f3c7a2".into(),
            },
            User {
                id: "u_chen".into(),
                name: "陈默".into(),
                kind: UserKind::Human,
                title: "后端工程师".into(),
                color: "#a7c7c2".into(),
            },
            User {
                id: AGENT_USER_ID.into(),
                name: AGENT_NAME.into(),
                kind: UserKind::Agent,
                title: "AI 协作助手 · 拆解 / 执行 / 交付".into(),
                color: "#f59e0b".into(),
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
}

impl AppState {
    pub async fn load(config: Config, data_dir: PathBuf) -> Self {
        tokio::fs::create_dir_all(&data_dir).await.ok();
        let path = data_dir.join("state.json");
        let mut state = match tokio::fs::read_to_string(&path).await {
            Ok(text) => serde_json::from_str::<PersistedState>(&text)
                .unwrap_or_else(|_| PersistedState::seeded()),
            Err(_) => PersistedState::seeded(),
        };
        // Make sure the built-in agent identity always exists even for old data.
        if state.user(AGENT_USER_ID).is_none() {
            state.users.push(User {
                id: AGENT_USER_ID.into(),
                name: AGENT_NAME.into(),
                kind: UserKind::Agent,
                title: "AI 协作助手 · 拆解 / 执行 / 交付".into(),
                color: "#f59e0b".into(),
            });
        }
        let fresh = state.conversations.is_empty();
        let state = Self::build(config, data_dir, state);
        if fresh {
            state.persist().await;
        }
        state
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
        }
    }

    async fn persist(&self) {
        let _guard = self.persist_lock.lock().await;
        let snapshot = self.inner.read().await.snapshot();
        let Ok(json) = serde_json::to_string_pretty(&snapshot) else {
            return;
        };
        tokio::fs::create_dir_all(&self.data_dir).await.ok();
        if let Err(err) = tokio::fs::write(self.data_dir.join("state.json"), json).await {
            eprintln!("[im-service] persist failed: {err}");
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
        .route("/api/users", get(list_users))
        .route("/api/conversations", post(create_conversation))
        .route(
            "/api/conversations/{id}/messages",
            get(list_messages).post(post_message),
        )
        .route("/api/agent/actions", post(agent_action))
        .route("/api/roots/{id}/tickets", get(root_tickets))
        .route("/internal/agent/events", post(agent_feedback))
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
        "users": inner.users,
        "conversations": inner.conversations,
        "recent_messages": recent,
    }))
}

async fn list_users(State(state): State<AppState>) -> Json<Value> {
    let inner = state.inner.read().await;
    Json(json!({ "users": inner.users }))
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
    state.persist().await;
    state.broadcast("conversation.created", json!(conv));
    Ok(Json(conv))
}

// ---------------------------------------------------------------------------
// Messages + agent triggering
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct SendMessageBody {
    sender_id: String,
    content: String,
}

async fn post_message(
    State(state): State<AppState>,
    Path(conversation_id): Path<String>,
    Json(body): Json<SendMessageBody>,
) -> Result<Json<ChatMessage>, (StatusCode, Json<Value>)> {
    let content = body.content.trim().to_string();
    if content.is_empty() {
        return Err(bad_request("message content is empty"));
    }
    if content.chars().count() > 8000 {
        return Err(bad_request("message is too long (max 8000 chars)"));
    }

    let (message, conv, sender, trigger_text, history) = {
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
        let message = ChatMessage {
            id: new_id("m"),
            conversation_id: conversation_id.clone(),
            sender_id: sender.id.clone(),
            sender_name: sender.name.clone(),
            sender_kind,
            content: content.clone(),
            created_at: now_iso(),
            card: None,
        };
        // Recent conversation turns before this message, oldest first.
        let history: Vec<HistoryTurn> = inner
            .messages
            .iter()
            .filter(|m| m.conversation_id == conversation_id)
            .rev()
            .take(10)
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
                text: if m.card.is_some() {
                    format!("[卡片消息] {}", m.content)
                } else {
                    m.content.clone()
                },
            })
            .collect();
        inner.messages.push(message.clone());
        let trigger_text = trigger_text_for(&conv, &sender, &content);
        (message, conv, sender, trigger_text, history)
    };

    state.persist().await;
    state.broadcast("message.created", json!(message));

    if let Some(text) = trigger_text {
        let state = state.clone();
        let trigger = AgentTrigger {
            trigger_id: new_id("tg"),
            source: "im".into(),
            conversation_id: conv.id.clone(),
            conversation_kind: conv.kind.clone(),
            message_id: message.id.clone(),
            requester_id: sender.id.clone(),
            requester_name: sender.name.clone(),
            text,
            created_at: now_iso(),
            history,
        };
        tokio::spawn(async move {
            dispatch_trigger(state, trigger).await;
        });
    }

    Ok(Json(message))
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
            let msg = ChatMessage {
                id: new_id("m"),
                conversation_id: feedback.conversation_id.clone(),
                sender_id: AGENT_USER_ID.into(),
                sender_name: AGENT_NAME.into(),
                sender_kind: SenderKind::Agent,
                content: feedback.text,
                created_at: now_iso(),
                card: feedback.card,
            };
            inner.messages.push(msg.clone());
            (msg.id.clone(), "message.created", json!(msg))
        }
    };
    state.persist().await;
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

// ---------------------------------------------------------------------------
// WebSocket
// ---------------------------------------------------------------------------

async fn ws_upgrade(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| ws_loop(socket, state))
}

async fn ws_loop(socket: WebSocket, state: AppState) {
    let mut rx = state.subscribe();
    let (mut sink, mut stream) = socket.split();
    let hello = json!({ "type": "hello", "data": { "at": now_iso() } });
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
}
