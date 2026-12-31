//! Super Agent Admin Console (2.0): an independent professional web admin
//! service for the organization, departments, collaboration teams, members,
//! digital employees, ACP agent pool, tasks and system health.
//!
//! It serves the embedded SPA and proxies/normalizes requests to the existing
//! im-service (organization/members/teams) and agent-orchestrator (agents/tasks).
//! Auth/RBAC is intentionally left for the next productization step; optional
//! `ADMIN_CONSOLE_TOKEN` can gate the API with `X-Admin-Token` when configured.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use serde_json::{Value, json};
use tower_http::cors::{Any, CorsLayer};

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLES_CSS: &str = include_str!("../web/styles.css");

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub im_url: String,
    pub orchestrator_url: String,
    pub artifact_url: String,
    pub gateway_url: String,
    pub bridge_url: String,
    pub workitem_url: String,
    pub experience_url: String,
    pub v3_url: String,
    pub admin_token: String,
}

impl Config {
    pub fn from_env() -> Self {
        let trim = |key: &str, default: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().trim_end_matches('/').to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        Self {
            bind: std::env::var("ADMIN_CONSOLE_BIND")
                .unwrap_or_else(|_| "0.0.0.0:8088".into()),
            im_url: trim("IM_SERVICE_URL", "http://127.0.0.1:8081"),
            orchestrator_url: trim("ORCHESTRATOR_URL", "http://127.0.0.1:8082"),
            artifact_url: trim("ARTIFACT_URL", "http://127.0.0.1:8084"),
            gateway_url: trim("GATEWAY_URL", "http://127.0.0.1:8085"),
            bridge_url: trim("BRIDGE_URL", "http://127.0.0.1:8086"),
            workitem_url: trim("WORKITEM_URL", "http://127.0.0.1:8087"),
            experience_url: trim("EXPERIENCE_URL", "http://127.0.0.1:8089"),
            v3_url: trim("V3_URL", "http://127.0.0.1:8092"),
            admin_token: std::env::var("ADMIN_CONSOLE_TOKEN")
                .unwrap_or_default()
                .trim()
                .to_string(),
        }
    }

    pub fn for_tests() -> Self {
        Self {
            bind: "127.0.0.1:0".into(),
            im_url: "http://127.0.0.1:1".into(),
            orchestrator_url: "http://127.0.0.1:1".into(),
            artifact_url: "http://127.0.0.1:1".into(),
            gateway_url: "http://127.0.0.1:1".into(),
            bridge_url: "http://127.0.0.1:1".into(),
            workitem_url: "http://127.0.0.1:1".into(),
            experience_url: "http://127.0.0.1:1".into(),
            v3_url: "http://127.0.0.1:1".into(),
            admin_token: String::new(),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub http: reqwest::Client,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config: Arc::new(config),
            http,
        }
    }
}

pub fn app(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);
    let mut router = Router::new()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/app.js", get(app_js))
        .route("/styles.css", get(styles))
        .route("/favicon.ico", get(favicon))
        .route("/health", get(health))
        .route("/api/overview", get(overview))
        .route("/api/organization", get(proxy_organization).patch(proxy_patch_organization))
        .route("/api/departments", post(proxy_create_department))
        .route(
            "/api/departments/{id}",
            patch(proxy_update_department).delete(proxy_delete_department),
        )
        .route("/api/teams", get(proxy_teams).post(proxy_create_team))
        .route(
            "/api/teams/{id}",
            patch(proxy_update_team).delete(proxy_delete_team),
        )
        .route("/api/identities", get(proxy_identities).post(proxy_create_identity))
        .route(
            "/api/identities/{id}",
            patch(proxy_update_identity).delete(proxy_delete_identity),
        )
        .route("/api/projects", get(proxy_projects).post(proxy_create_project))
        .route(
            "/api/projects/{id}",
            patch(proxy_update_project).delete(proxy_delete_project),
        )
        .route(
            "/api/channel-bindings",
            get(proxy_channel_bindings).post(proxy_create_channel_binding),
        )
        .route(
            "/api/channel-bindings/{id}",
            patch(proxy_update_channel_binding).delete(proxy_delete_channel_binding),
        )
        .route("/api/members/human", post(proxy_create_human))
        .route("/api/members/digital", post(proxy_create_digital))
        .route("/api/members/{id}", patch(proxy_update_member))
        .route("/api/runtime/agents", get(proxy_runtime_agents))
        .route("/api/tasks", get(tasks))
        .route("/api/audit", get(proxy_audit))
        .route("/api/experience/items", get(proxy_experience_items))
        .route(
            "/api/experience/items/{id}",
            patch(proxy_update_experience_item),
        )
        .route(
            "/api/experience/items/{id}/feedback",
            post(proxy_experience_feedback),
        )
        .route("/api/experience/search", post(proxy_experience_search))
        .route("/api/v3/tasks", get(proxy_v3_tasks))
        .route("/api/v3/metrics", get(proxy_v3_metrics))
        .route("/api/v3/audit", get(proxy_v3_audit))
        .route("/api/v3/tasks/{id}/{action}", post(proxy_v3_task_action))
        .layer(cors);
    if !state.config.admin_token.is_empty() {
        router = router.layer(middleware::from_fn_with_state(state.clone(), auth_middleware));
    }
    router.with_state(state)
}

async fn auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path();
    if !path.starts_with("/api/") {
        return next.run(req).await;
    }
    let supplied = req
        .headers()
        .get("x-admin-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if supplied == state.config.admin_token {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, Json(json!({"error": "invalid admin token"}))).into_response()
    }
}

async fn index() -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        INDEX_HTML,
    )
        .into_response()
}

async fn app_js() -> Response {
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
        .into_response()
}

async fn styles() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLES_CSS,
    )
        .into_response()
}

async fn favicon() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "service": "admin-console", "version": "2.0"}))
}

async fn fetch_json(
    http: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    body: Option<&Value>,
) -> Result<(StatusCode, Value), String> {
    let mut req = http.request(method, url);
    if let Some(body) = body {
        req = req.json(body);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("upstream request failed: {e}"))?;
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let text = resp.text().await.unwrap_or_default();
    let value = serde_json::from_str::<Value>(&text)
        .unwrap_or_else(|_| json!({"raw": text.chars().take(800).collect::<String>()}));
    Ok((status, value))
}

async fn forward_json(
    state: &AppState,
    method: reqwest::Method,
    url: &str,
    body: Option<Value>,
) -> Response {
    let mut req = state.http.request(method, url);
    if let Some(body) = body.as_ref() {
        req = req.json(body);
    }
    match req.send().await {
        Ok(resp) => {
            let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let bytes = resp.bytes().await.unwrap_or_default();
            let mut response = (status, bytes).into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            response
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": format!("upstream unreachable: {err}")})),
        )
            .into_response(),
    }
}

async fn proxy_experience_items(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/experience/items?limit=500", state.config.experience_url),
        None,
    )
    .await
}

async fn proxy_update_experience_item(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/experience/items/{id}", state.config.experience_url),
        Some(body),
    )
    .await
}

async fn proxy_experience_feedback(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!(
            "{}/api/experience/items/{id}/feedback",
            state.config.experience_url
        ),
        Some(body),
    )
    .await
}


fn v3_query_suffix(params: &std::collections::HashMap<String, String>) -> String {
    let mut pairs: Vec<String> = params
        .iter()
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    pairs.sort();
    if pairs.is_empty() {
        String::new()
    } else {
        format!("?{}", pairs.join("&"))
    }
}

async fn proxy_v3_tasks(
    State(state): State<AppState>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let url = format!(
        "{}/api/v3/tasks{}",
        state.config.v3_url.trim_end_matches('/'),
        v3_query_suffix(&params)
    );
    forward_json(&state, reqwest::Method::GET, &url, None).await
}

async fn proxy_v3_metrics(State(state): State<AppState>) -> Response {
    let url = format!("{}/api/v3/metrics", state.config.v3_url.trim_end_matches('/'));
    forward_json(&state, reqwest::Method::GET, &url, None).await
}

async fn proxy_v3_audit(
    State(state): State<AppState>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let url = format!(
        "{}/api/v3/audit{}",
        state.config.v3_url.trim_end_matches('/'),
        v3_query_suffix(&params)
    );
    forward_json(&state, reqwest::Method::GET, &url, None).await
}

async fn proxy_v3_task_action(
    State(state): State<AppState>,
    Path((id, action)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    if !matches!(action.as_str(), "acceptance" | "control" | "permission" | "messages" | "direct") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("unsupported v3 task action `{action}`")})),
        )
            .into_response();
    }
    let url = format!(
        "{}/api/v3/tasks/{}/{action}",
        state.config.v3_url.trim_end_matches('/'),
        id
    );
    forward_json(&state, reqwest::Method::POST, &url, Some(body)).await
}

async fn proxy_experience_search(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/experience/search", state.config.experience_url),
        Some(body),
    )
    .await
}

async fn proxy_audit(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/audit?limit=500", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_organization(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/organization", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_patch_organization(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/organization", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_teams(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/teams", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_create_department(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/departments", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_update_department(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/departments/{id}", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_delete_department(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    forward_json(
        &state,
        reqwest::Method::DELETE,
        &format!("{}/api/departments/{id}", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_create_team(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/teams", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_update_team(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/teams/{id}", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_delete_team(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    forward_json(
        &state,
        reqwest::Method::DELETE,
        &format!("{}/api/teams/{id}", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_identities(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/identities", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_create_identity(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/identities", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_update_identity(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/identities/{id}", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_delete_identity(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    forward_json(
        &state,
        reqwest::Method::DELETE,
        &format!("{}/api/identities/{id}", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_projects(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/projects", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_create_project(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/projects", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_update_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/projects/{id}", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_delete_project(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    forward_json(
        &state,
        reqwest::Method::DELETE,
        &format!("{}/api/projects/{id}", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_channel_bindings(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/channel-bindings", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_create_channel_binding(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/channel-bindings", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_update_channel_binding(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/channel-bindings/{id}", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_delete_channel_binding(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    forward_json(
        &state,
        reqwest::Method::DELETE,
        &format!("{}/api/channel-bindings/{id}", state.config.im_url),
        None,
    )
    .await
}

async fn proxy_create_human(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/users", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_create_digital(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    forward_json(
        &state,
        reqwest::Method::POST,
        &format!("{}/api/agents", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_update_member(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    forward_json(
        &state,
        reqwest::Method::PATCH,
        &format!("{}/api/users/{id}", state.config.im_url),
        Some(body),
    )
    .await
}

async fn proxy_runtime_agents(State(state): State<AppState>) -> Response {
    forward_json(
        &state,
        reqwest::Method::GET,
        &format!("{}/api/agents", state.config.orchestrator_url),
        None,
    )
    .await
}

async fn probe(http: &reqwest::Client, url: String) -> Value {
    match http
        .get(&url)
        .timeout(Duration::from_secs(3))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => json!({"ok": true, "status": resp.status().as_u16()}),
        Ok(resp) => json!({"ok": false, "status": resp.status().as_u16()}),
        Err(err) => json!({"ok": false, "error": err.to_string()}),
    }
}

fn summarize_roots(runtime: &Value) -> (usize, Value, Vec<Value>) {
    let roots = runtime
        .get("roots")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total = roots.len();
    let mut counts = serde_json::Map::new();
    for root in &roots {
        let state = root
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let entry = counts.entry(state.to_string()).or_insert_with(|| json!(0));
        if let Some(n) = entry.as_u64() {
            *entry = json!(n + 1);
        }
    }
    let mut recent: Vec<Value> = roots
        .iter()
        .rev()
        .take(12)
        .map(|r| {
            json!({
                "id": r.get("id").cloned().unwrap_or(Value::Null),
                "title": r.get("title").cloned().unwrap_or(Value::Null),
                "state": r.get("state").cloned().unwrap_or(Value::Null),
                "ticket_code": r.get("ticket_code").cloned().unwrap_or(Value::Null),
                "conversation_id": r.get("conversation_id").cloned().unwrap_or(Value::Null),
                "plan_source": r.get("plan_source").cloned().unwrap_or(Value::Null),
                "created_at": r.get("created_at").cloned().unwrap_or(Value::Null),
                "updated_at": r.get("updated_at").cloned().unwrap_or(Value::Null),
                "node_count": r.get("nodes").and_then(Value::as_array).map(|n| n.len()).unwrap_or(0),
                "in_progress_nodes": r.get("nodes").and_then(Value::as_array).map(|nodes| nodes.iter().filter(|n| matches!(n.get("status").and_then(Value::as_str), Some("running") | Some("pending"))).count()).unwrap_or(0),
            })
        })
        .collect();
    // Prefer active tasks first in the recent list.
    recent.sort_by_key(|r| match r.get("state").and_then(Value::as_str) {
        Some("running") | Some("verifying") => 0,
        _ => 1,
    });
    (total, Value::Object(counts), recent)
}

async fn overview(State(state): State<AppState>) -> Json<Value> {
    let cfg = state.config.clone();
    let http = state.http.clone();
    let org_url = format!("{}/api/organization", cfg.im_url);
    let teams_url = format!("{}/api/teams", cfg.im_url);
    let identities_url = format!("{}/api/identities", cfg.im_url);
    let projects_url = format!("{}/api/projects", cfg.im_url);
    let bindings_url = format!("{}/api/channel-bindings", cfg.im_url);
    let agents_url = format!("{}/api/agents", cfg.orchestrator_url);
    let runtime_url = format!("{}/api/runtime", cfg.orchestrator_url);
    let (org_res, teams_res, identities_res, projects_res, bindings_res, agents_res, runtime_res) = tokio::join!(
        fetch_json(&http, reqwest::Method::GET, &org_url, None),
        fetch_json(&http, reqwest::Method::GET, &teams_url, None),
        fetch_json(&http, reqwest::Method::GET, &identities_url, None),
        fetch_json(&http, reqwest::Method::GET, &projects_url, None),
        fetch_json(&http, reqwest::Method::GET, &bindings_url, None),
        fetch_json(&http, reqwest::Method::GET, &agents_url, None),
        fetch_json(&http, reqwest::Method::GET, &runtime_url, None),
    );

    let (org_status, org) = match org_res {
        Ok((status, value)) if status.is_success() => (status, value),
        Ok((status, value)) => (status, value),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            json!({"error": err, "organization": {}, "departments": [], "members": []}),
        ),
    };
    let (_, teams) = match teams_res {
        Ok((_, value)) => (StatusCode::OK, value),
        Err(err) => (StatusCode::BAD_GATEWAY, json!({"error": err, "teams": []})),
    };
    let (_, identities) = match identities_res {
        Ok((_, value)) => (StatusCode::OK, value),
        Err(err) => (StatusCode::BAD_GATEWAY, json!({"error": err, "identities": []})),
    };
    let (_, projects) = match projects_res {
        Ok((_, value)) => (StatusCode::OK, value),
        Err(err) => (StatusCode::BAD_GATEWAY, json!({"error": err, "projects": []})),
    };
    let (_, bindings) = match bindings_res {
        Ok((_, value)) => (StatusCode::OK, value),
        Err(err) => (StatusCode::BAD_GATEWAY, json!({"error": err, "channel_bindings": []})),
    };
    let (agents_status, agents) = match agents_res {
        Ok((status, value)) => (status, value),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            json!({"error": err, "agents": [], "default_agent": null}),
        ),
    };
    let (runtime_status, runtime) = match runtime_res {
        Ok((status, value)) => (status, value),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            json!({"error": err, "roots": [], "live_runs": []}),
        ),
    };
    let (roots_total, state_counts, recent_tasks) = summarize_roots(&runtime);

    let services = vec![
        json!({"id":"im","name":"im-service","url":cfg.im_url,"role":"组织/成员/团队/会话","health": probe(&http, format!("{}/health", cfg.im_url)).await}),
        json!({"id":"orchestrator","name":"agent-orchestrator","url":cfg.orchestrator_url,"role":"任务编排/DAG/验收","health": probe(&http, format!("{}/health", cfg.orchestrator_url)).await}),
        json!({"id":"artifact","name":"artifact-service","url":cfg.artifact_url,"role":"产物存储/下载","health": probe(&http, format!("{}/health", cfg.artifact_url)).await}),
        json!({"id":"gateway","name":"acp-gateway","url":cfg.gateway_url,"role":"ACP driver / prompt / workspace","health": probe(&http, format!("{}/health", cfg.gateway_url)).await}),
        json!({"id":"bridge","name":"acp-bridge","url":cfg.bridge_url,"role":"ACP v1 client / adapters","health": probe(&http, format!("{}/health", cfg.bridge_url)).await}),
        json!({"id":"workitem","name":"workitem-service","url":cfg.workitem_url,"role":"工单/关系","health": probe(&http, format!("{}/health", cfg.workitem_url)).await}),
        json!({"id":"experience","name":"experience-service","url":cfg.experience_url,"role":"经验库/案例检索/反馈","health": probe(&http, format!("{}/health", cfg.experience_url)).await}),
    ];

    Json(json!({
        "at": super_agent_now(),
        "version": "2.0",
        "ok": org_status.is_success() && agents_status.is_success() && runtime_status.is_success(),
        "organization": org.get("organization").cloned().unwrap_or(Value::Null),
        "departments": org.get("departments").cloned().unwrap_or(json!([])),
        "members": org.get("members").cloned().unwrap_or(json!([])),
        "teams": teams.get("teams").cloned().unwrap_or(json!([])),
        "identities": identities.get("identities").cloned().unwrap_or(json!([])),
        "projects": projects.get("projects").cloned().unwrap_or(json!([])),
        "channel_bindings": bindings.get("channel_bindings").cloned().unwrap_or(json!([])),
        "agents": agents.get("agents").cloned().unwrap_or(json!([])),
        "default_agent": agents.get("default_agent").cloned().unwrap_or(Value::Null),
        "definitions": agents.get("definitions").cloned().unwrap_or(json!([])),
        "tasks": {
            "total": roots_total,
            "states": state_counts,
            "recent": recent_tasks,
        },
        "services": services,
        "errors": {
            "organization": org.get("error").cloned().unwrap_or(Value::Null),
            "agents": agents.get("error").cloned().unwrap_or(Value::Null),
            "runtime": runtime.get("error").cloned().unwrap_or(Value::Null),
        }
    }))
}

fn super_agent_now() -> String {
    // Keep dependency surface small: UTC seconds since epoch formatted as RFC3339-ish enough for UI refresh.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("epoch:{secs}")
}

async fn tasks(State(state): State<AppState>) -> Json<Value> {
    match fetch_json(
        &state.http,
        reqwest::Method::GET,
        &format!("{}/api/runtime", state.config.orchestrator_url),
        None,
    )
    .await
    {
        Ok((_, runtime)) => {
            let roots = runtime
                .get("roots")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let items: Vec<Value> = roots
                .iter()
                .rev()
                .map(|r| {
                    let nodes = r.get("nodes").and_then(Value::as_array);
                    let node_count = nodes.map(|n| n.len()).unwrap_or(0);
                    let in_progress_nodes = nodes
                        .map(|nodes| {
                            nodes
                                .iter()
                                .filter(|n| {
                                    matches!(
                                        n.get("status").and_then(Value::as_str),
                                        Some("running") | Some("pending")
                                    )
                                })
                                .count()
                        })
                        .unwrap_or(0);
                    json!({
                        "id": r.get("id").cloned().unwrap_or(Value::Null),
                        "title": r.get("title").cloned().unwrap_or(Value::Null),
                        "state": r.get("state").cloned().unwrap_or(Value::Null),
                        "ticket_code": r.get("ticket_code").cloned().unwrap_or(Value::Null),
                        "conversation_id": r.get("conversation_id").cloned().unwrap_or(Value::Null),
                        "plan_source": r.get("plan_source").cloned().unwrap_or(Value::Null),
                        "created_at": r.get("created_at").cloned().unwrap_or(Value::Null),
                        "updated_at": r.get("updated_at").cloned().unwrap_or(Value::Null),
                        "node_count": node_count,
                        "in_progress_nodes": in_progress_nodes,
                        "experience_refs": r.get("experience_refs").cloned().unwrap_or(json!([])),
                    })
                })
                .collect();
            Json(json!({"tasks": items, "total": items.len()}))
        }
        Err(err) => Json(json!({"tasks": [], "total": 0, "error": err})),
    }
}

pub async fn bind_and_serve(bind: &str, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("[admin-console] listening on http://{bind}");
    axum::serve(listener, app(state)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[tokio::test]
    async fn serves_health_and_embedded_spa() {
        let router = app(AppState::new(Config::for_tests()));
        let resp = router
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["service"], "admin-console");

        let resp = router
            .clone()
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let html = String::from_utf8_lossy(&bytes);
        assert!(html.contains("Super Agent Admin"));
        assert!(html.contains("app.js"));

        let resp = router
            .clone()
            .oneshot(Request::get("/styles.css").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = router
            .oneshot(Request::get("/favicon.ico").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn token_gate_protects_api_when_configured() {
        let mut cfg = Config::for_tests();
        cfg.admin_token = "secret".into();
        let router = app(AppState::new(cfg));
        let resp = router
            .clone()
            .oneshot(Request::get("/api/overview").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // Static assets remain available for the login/token UI.
        let resp = router
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
}
