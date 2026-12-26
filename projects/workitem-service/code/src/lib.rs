//! workitem-service: the 工单 (Ticket/WorkItem) component.
//!
//! Source of truth for work items and their relations:
//! - A root task is one `root` work item (验收容器) plus N `task` work items
//!   (one per DAG node, 1:1 with `WorkNode`).
//! - The DAG is **derived** from work items + relations: `parent` edges
//!   (root -> task) and `blocks` edges (predecessor -> successor). `blocks`
//!   relations are validated acyclic when the plan is materialized.
//! - Execution status/attempt/results/artifacts/checks are synced by the
//!   orchestrator; ready task tickets are computed from `blocks` + status.
//! - Every change appends an audit event to `events.jsonl`; state persists in
//!   `state.json`.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super_agent_contracts::{
    ArtifactMeta, CheckResult, WorkItem, WorkItemGraph, WorkItemRelation, new_id, now_iso,
};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex, RwLock},
};
use tower_http::cors::{Any, CorsLayer};

// ---------------------------------------------------------------------------
// Persisted store
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    next_seq: u64,
    #[serde(default)]
    items: HashMap<String, WorkItem>,
    #[serde(default)]
    relations: Vec<WorkItemRelation>,
    /// Insertion order across all work items.
    #[serde(default)]
    order: Vec<String>,
}

#[derive(Clone)]
pub struct AppState {
    pub data_dir: PathBuf,
    store: Arc<RwLock<Store>>,
    write_lock: Arc<Mutex<()>>,
}

impl AppState {
    pub async fn load(data_dir: PathBuf) -> Self {
        tokio::fs::create_dir_all(&data_dir).await.ok();
        let store = match tokio::fs::read_to_string(data_dir.join("state.json")).await {
            Ok(text) => serde_json::from_str::<Store>(&text).unwrap_or_default(),
            Err(_) => Store::default(),
        };
        Self {
            data_dir,
            store: Arc::new(RwLock::new(store)),
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn empty(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            store: Arc::new(RwLock::new(Store::default())),
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    async fn persist(&self) {
        let snapshot = self.store.read().await.clone();
        let Ok(text) = serde_json::to_string_pretty(&snapshot) else {
            return;
        };
        tokio::fs::create_dir_all(&self.data_dir).await.ok();
        if let Err(err) = tokio::fs::write(self.data_dir.join("state.json"), text).await {
            eprintln!("[workitem-service] persist failed: {err}");
        }
    }

    async fn append_events(&self, events: &[Value]) {
        if events.is_empty() {
            return;
        }
        let _guard = self.write_lock.lock().await;
        tokio::fs::create_dir_all(&self.data_dir).await.ok();
        let mut text = String::new();
        for event in events {
            text.push_str(&event.to_string());
            text.push('\n');
        }
        match tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.data_dir.join("events.jsonl"))
            .await
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(text.as_bytes()).await {
                    eprintln!("[workitem-service] append events failed: {err}");
                }
            }
            Err(err) => eprintln!("[workitem-service] open events failed: {err}"),
        }
    }
}

fn event(kind: &str, root_id: &str, work_item_id: Option<&str>, data: Value) -> Value {
    json!({
        "at": now_iso(),
        "kind": kind,
        "root_id": root_id,
        "work_item_id": work_item_id,
        "data": data,
    })
}

fn next_code(seq: &mut u64) -> String {
    *seq += 1;
    format!("WO-{:04}", *seq)
}

fn build_graph(store: &Store, root_id: &str) -> Option<WorkItemGraph> {
    let root = store.items.get(root_id)?.clone();
    if root.kind != "root" {
        return None;
    }
    let items: Vec<WorkItem> = store
        .order
        .iter()
        .filter_map(|id| store.items.get(id))
        .filter(|item| item.root_id == root_id && item.kind == "task")
        .cloned()
        .collect();
    let relations: Vec<WorkItemRelation> = store
        .relations
        .iter()
        .filter(|rel| rel.root_id == root_id)
        .cloned()
        .collect();
    let ready_ids = items
        .iter()
        .filter(|item| {
            item.status == "idle"
                && item.blocks.iter().all(|dep| {
                    store
                        .items
                        .get(dep)
                        .map(|w| w.status == "done")
                        .unwrap_or(false)
                })
        })
        .map(|item| item.id.clone())
        .collect();
    Some(WorkItemGraph {
        root,
        items,
        relations,
        ready_ids,
    })
}

// ---------------------------------------------------------------------------
// Request shapes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct PlanRootInput {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub instruction: String,
    #[serde(default)]
    pub acceptance_policy: String,
    #[serde(default)]
    pub max_parallel: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanNodeInput {
    pub id: String,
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
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanRequest {
    pub root: PlanRootInput,
    pub nodes: Vec<PlanNodeInput>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExecutionUpdate {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub attempt: Option<u32>,
    #[serde(default)]
    pub result_summary: Option<String>,
    #[serde(default)]
    pub artifacts: Option<Vec<ArtifactMeta>>,
    #[serde(default)]
    pub checks: Option<Vec<CheckResult>>,
    #[serde(default)]
    pub error: Option<String>,
    /// Reset a ticket for rework (status=idle, attempt=0, clear result/error).
    #[serde(default)]
    pub reset: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RootStateUpdate {
    /// `running` | `verifying` | `closed` | `failed` | `cancelled`
    pub root_state: String,
    #[serde(default)]
    pub acceptance_state: Option<String>,
    #[serde(default)]
    pub acceptance_by: Option<String>,
    #[serde(default)]
    pub revision_note: Option<String>,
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
        .route("/health", get(health))
        .route("/api/workitems/plan", post(materialize_plan))
        .route("/api/workitems", get(list_workitems))
        .route("/api/workitems/{id}", get(get_workitem))
        .route("/api/workitems/{id}/execution", post(update_execution))
        .route("/api/roots/{root_id}/graph", get(get_graph))
        .route("/api/roots/{root_id}/state", post(update_root_state))
        .route("/api/events", get(list_events))
        .layer(cors)
        .with_state(state)
}

type ApiError = (StatusCode, Json<Value>);

fn api_error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({ "error": message.into() })))
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    let store = state.store.read().await;
    let roots = store
        .items
        .values()
        .filter(|item| item.kind == "root")
        .count();
    Json(json!({
        "status": "ok",
        "service": "workitem-service",
        "work_items": store.items.len(),
        "roots": roots,
        "relations": store.relations.len(),
        "next_seq": store.next_seq,
    }))
}

/// Validate plan nodes: ids/keys unique, deps known, no self-deps, DAG acyclic.
fn validate_plan_nodes(nodes: &[PlanNodeInput], root_id: &str) -> Result<(), String> {
    if nodes.is_empty() {
        return Err("plan must contain at least one node".into());
    }
    let mut ids: HashSet<&str> = HashSet::new();
    let mut keys: HashSet<&str> = HashSet::new();
    for node in nodes {
        if node.id.trim().is_empty() {
            return Err("node id is empty".into());
        }
        if node.id == root_id {
            return Err(format!("node id `{}` collides with root id", node.id));
        }
        if !ids.insert(node.id.as_str()) {
            return Err(format!("duplicate node id `{}`", node.id));
        }
        if node.key.trim().is_empty() {
            return Err(format!("node `{}` has an empty key", node.id));
        }
        if !keys.insert(node.key.as_str()) {
            return Err(format!("duplicate node key `{}`", node.key));
        }
    }
    let mut indegree: HashMap<&str, usize> = HashMap::new();
    for node in nodes {
        let mut seen_deps = HashSet::new();
        for dep in &node.deps {
            if dep == &node.key {
                return Err(format!("node `{}` depends on itself", node.key));
            }
            if !keys.contains(dep.as_str()) {
                return Err(format!(
                    "node `{}` depends on unknown node key `{dep}`",
                    node.key
                ));
            }
            if !seen_deps.insert(dep.as_str()) {
                return Err(format!(
                    "node `{}` lists dependency `{dep}` twice",
                    node.key
                ));
            }
        }
        indegree.insert(node.key.as_str(), node.deps.len());
    }
    // Kahn cycle check.
    let mut queue: Vec<&str> = nodes
        .iter()
        .filter(|n| n.deps.is_empty())
        .map(|n| n.key.as_str())
        .collect();
    let mut visited = 0usize;
    while let Some(key) = queue.pop() {
        visited += 1;
        for node in nodes {
            if node.deps.iter().any(|d| d == key)
                && let Some(entry) = indegree.get_mut(node.key.as_str())
            {
                *entry = entry.saturating_sub(1);
                if *entry == 0 {
                    queue.push(node.key.as_str());
                }
            }
        }
    }
    if visited != nodes.len() {
        return Err("plan DAG contains a cycle".into());
    }
    Ok(())
}

async fn materialize_plan(
    State(state): State<AppState>,
    Json(body): Json<PlanRequest>,
) -> Result<Json<WorkItemGraph>, ApiError> {
    if body.root.id.trim().is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "root id is empty"));
    }
    validate_plan_nodes(&body.nodes, &body.root.id)
        .map_err(|err| api_error(StatusCode::BAD_REQUEST, format!("invalid plan: {err}")))?;

    let mut new_events: Vec<Value> = Vec::new();
    let graph = {
        let mut store = state.store.write().await;
        // Idempotent: same root already materialized -> return existing graph.
        if let Some(existing) = store.items.get(&body.root.id) {
            if existing.kind == "root" {
                return build_graph(&store, &body.root.id).map(Json).ok_or_else(|| {
                    api_error(StatusCode::INTERNAL_SERVER_ERROR, "root graph missing")
                });
            }
            return Err(api_error(
                StatusCode::CONFLICT,
                format!("work item id `{}` already exists", body.root.id),
            ));
        }
        if body.nodes.iter().any(|n| store.items.contains_key(&n.id)) {
            return Err(api_error(
                StatusCode::CONFLICT,
                "one or more node ids already exist as work items",
            ));
        }

        let now = now_iso();
        let root_code = next_code(&mut store.next_seq);
        let acceptance_policy = if body.root.acceptance_policy.trim().is_empty() {
            "auto".to_string()
        } else {
            body.root.acceptance_policy.trim().to_lowercase()
        };
        let acceptance_state = if acceptance_policy == "human" {
            "pending"
        } else {
            "not_required"
        };
        let root_item = WorkItem {
            id: body.root.id.clone(),
            root_id: body.root.id.clone(),
            code: root_code.clone(),
            parent_id: None,
            node_key: None,
            kind: "root".into(),
            title: body.root.title.clone(),
            description: body.root.description.clone(),
            instruction: body.root.instruction.clone(),
            blocks: vec![],
            status: "running".into(),
            attempt: 0,
            result_summary: None,
            artifacts: vec![],
            checks: vec![],
            last_error: None,
            root_state: Some("running".into()),
            acceptance_policy: Some(acceptance_policy.clone()),
            acceptance_state: Some(acceptance_state.into()),
            acceptance_by: None,
            revision_note: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        store.order.push(root_item.id.clone());
        store.items.insert(root_item.id.clone(), root_item.clone());
        new_events.push(event(
            "workitem.created",
            &body.root.id,
            Some(&root_item.id),
            json!({
                "id": root_item.id, "code": root_code, "kind": "root",
                "title": root_item.title, "acceptance_policy": acceptance_policy,
            }),
        ));

        let key_to_id: HashMap<&str, &str> = body
            .nodes
            .iter()
            .map(|n| (n.key.as_str(), n.id.as_str()))
            .collect();
        let mut task_ids: Vec<String> = Vec::new();
        for node in &body.nodes {
            let code = next_code(&mut store.next_seq);
            let blocks: Vec<String> = node
                .deps
                .iter()
                .filter_map(|dep| key_to_id.get(dep.as_str()).map(|id| id.to_string()))
                .collect();
            let item = WorkItem {
                id: node.id.clone(),
                root_id: body.root.id.clone(),
                code: code.clone(),
                parent_id: Some(body.root.id.clone()),
                node_key: Some(node.key.clone()),
                kind: "task".into(),
                title: node.title.clone(),
                description: node.description.clone(),
                instruction: node.instruction.clone(),
                blocks,
                status: "idle".into(),
                attempt: 0,
                result_summary: None,
                artifacts: vec![],
                checks: vec![],
                last_error: None,
                root_state: None,
                acceptance_policy: None,
                acceptance_state: None,
                acceptance_by: None,
                revision_note: None,
                created_at: now.clone(),
                updated_at: now.clone(),
            };
            store.order.push(item.id.clone());
            store.items.insert(item.id.clone(), item.clone());
            task_ids.push(item.id.clone());
            new_events.push(event(
                "workitem.created",
                &body.root.id,
                Some(&item.id),
                json!({
                    "id": item.id, "code": code, "kind": "task", "node_key": item.node_key,
                    "title": item.title, "blocks": item.blocks,
                }),
            ));
            let parent_rel = WorkItemRelation {
                id: new_id("rel"),
                root_id: body.root.id.clone(),
                from_id: body.root.id.clone(),
                to_id: item.id.clone(),
                kind: "parent".into(),
                created_at: now.clone(),
            };
            store.relations.push(parent_rel.clone());
            new_events.push(event(
                "relation.created",
                &body.root.id,
                Some(&item.id),
                json!({"id": parent_rel.id, "from": parent_rel.from_id, "to": parent_rel.to_id, "kind": "parent"}),
            ));
            for dep in &node.deps {
                let Some(from_id) = key_to_id.get(dep.as_str()) else {
                    continue;
                };
                let blocks_rel = WorkItemRelation {
                    id: new_id("rel"),
                    root_id: body.root.id.clone(),
                    from_id: (*from_id).to_string(),
                    to_id: item.id.clone(),
                    kind: "blocks".into(),
                    created_at: now.clone(),
                };
                store.relations.push(blocks_rel.clone());
                new_events.push(event(
                    "relation.created",
                    &body.root.id,
                    Some(&item.id),
                    json!({"id": blocks_rel.id, "from": blocks_rel.from_id, "to": blocks_rel.to_id, "kind": "blocks"}),
                ));
            }
        }
        let _ = task_ids;
        build_graph(&store, &body.root.id)
            .ok_or_else(|| api_error(StatusCode::INTERNAL_SERVER_ERROR, "graph build failed"))?
    };

    state.persist().await;
    state.append_events(&new_events).await;
    Ok(Json(graph))
}

async fn get_graph(
    State(state): State<AppState>,
    Path(root_id): Path<String>,
) -> Result<Json<WorkItemGraph>, ApiError> {
    let store = state.store.read().await;
    build_graph(&store, &root_id)
        .map(Json)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, format!("root `{root_id}` not found")))
}

async fn list_workitems(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let store = state.store.read().await;
    let root_filter = params.get("root_id").map(String::as_str);
    let items: Vec<WorkItem> = store
        .order
        .iter()
        .filter_map(|id| store.items.get(id))
        .filter(|item| root_filter.is_none_or(|root_id| item.root_id == root_id))
        .cloned()
        .collect();
    Json(json!({ "items": items }))
}

async fn get_workitem(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<WorkItem>, ApiError> {
    let store = state.store.read().await;
    store
        .items
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, format!("work item `{id}` not found")))
}

const EXEC_STATUSES: [&str; 5] = ["idle", "running", "done", "failed", "cancelled"];

async fn update_execution(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ExecutionUpdate>,
) -> Result<Json<WorkItem>, ApiError> {
    let updated = {
        let mut store = state.store.write().await;
        let Some(item) = store.items.get_mut(&id) else {
            return Err(api_error(
                StatusCode::NOT_FOUND,
                format!("work item `{id}` not found"),
            ));
        };
        if item.kind != "task" {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "execution updates only apply to task work items",
            ));
        }
        let previous_status = item.status.clone();
        if body.reset {
            item.status = "idle".into();
            item.attempt = 0;
            item.result_summary = None;
            item.artifacts.clear();
            item.checks.clear();
            item.last_error = None;
        } else {
            if let Some(status) = body.status.as_deref() {
                let status = status.trim().to_lowercase();
                if !EXEC_STATUSES.contains(&status.as_str()) {
                    return Err(api_error(
                        StatusCode::BAD_REQUEST,
                        format!("invalid execution status `{status}`"),
                    ));
                }
                item.status = status.clone();
                if status == "idle" {
                    item.result_summary = None;
                    item.artifacts.clear();
                    item.checks.clear();
                }
                if status == "done" {
                    item.last_error = None;
                }
            }
            if let Some(attempt) = body.attempt {
                item.attempt = attempt;
            }
            if let Some(summary) = body.result_summary {
                item.result_summary = Some(summary);
            }
            if let Some(artifacts) = body.artifacts {
                item.artifacts = artifacts;
            }
            if let Some(checks) = body.checks {
                item.checks = checks;
            }
            if let Some(error) = body.error {
                item.last_error = Some(error);
            }
            if item.status == "failed" && item.last_error.is_none() {
                item.last_error = Some("worker failed without error detail".into());
            }
        }
        item.updated_at = now_iso();
        let snapshot = item.clone();
        drop(store);
        let event = event(
            "execution.updated",
            &snapshot.root_id,
            Some(&snapshot.id),
            json!({
                "code": snapshot.code,
                "previous_status": previous_status,
                "status": snapshot.status,
                "attempt": snapshot.attempt,
                "error": snapshot.last_error,
                "reset": body.reset,
                "artifacts": snapshot.artifacts.len(),
            }),
        );
        (snapshot, event)
    };

    state.persist().await;
    state.append_events(&[updated.1]).await;
    Ok(Json(updated.0))
}

async fn update_root_state(
    State(state): State<AppState>,
    Path(root_id): Path<String>,
    Json(body): Json<RootStateUpdate>,
) -> Result<Json<WorkItem>, ApiError> {
    let allowed = ["running", "verifying", "closed", "failed", "cancelled"];
    let state_key = body.root_state.trim().to_lowercase();
    if !allowed.contains(&state_key.as_str()) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("invalid root_state `{}`", body.root_state),
        ));
    }
    let (root_snapshot, event) = {
        let mut store = state.store.write().await;
        let Some(root) = store.items.get_mut(&root_id) else {
            return Err(api_error(
                StatusCode::NOT_FOUND,
                format!("root `{root_id}` not found"),
            ));
        };
        if root.kind != "root" {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "root state updates require a root work item",
            ));
        }
        root.root_state = Some(state_key.clone());
        root.status = match state_key.as_str() {
            "closed" => "done",
            "failed" => "failed",
            "cancelled" => "cancelled",
            _ => "running",
        }
        .into();
        if let Some(acceptance_state) = body.acceptance_state {
            root.acceptance_state = Some(acceptance_state);
        }
        if let Some(acceptance_by) = body.acceptance_by {
            root.acceptance_by = Some(acceptance_by);
        }
        if let Some(revision_note) = body.revision_note {
            root.revision_note = Some(revision_note);
        }
        root.updated_at = now_iso();
        let snapshot = root.clone();
        let event = event(
            "root.state_changed",
            &root_id,
            Some(&root_id),
            json!({
                "root_state": snapshot.root_state,
                "acceptance_state": snapshot.acceptance_state,
                "acceptance_by": snapshot.acceptance_by,
                "revision_note": snapshot.revision_note,
            }),
        );
        (snapshot, event)
    };
    state.persist().await;
    state.append_events(&[event]).await;
    Ok(Json(root_snapshot))
}

async fn list_events(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let root_filter = params.get("root_id").cloned();
    let path = state.data_dir.join("events.jsonl");
    let mut events: Vec<Value> = Vec::new();
    if let Ok(text) = tokio::fs::read_to_string(path).await {
        for line in text.lines() {
            if let Ok(value) = serde_json::from_str::<Value>(line) {
                if let Some(root_id) = root_filter.as_deref()
                    && value.get("root_id").and_then(Value::as_str) != Some(root_id)
                {
                    continue;
                }
                events.push(value);
            }
        }
    }
    if events.len() > 300 {
        events = events[events.len() - 300..].to_vec();
    }
    Json(json!({ "events": events }))
}

pub async fn bind_and_serve(bind: &str, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("[workitem-service] listening on http://{bind}");
    axum::serve(listener, app(state)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("workitem-{tag}-{}", new_id("t")))
    }

    fn plan_body(root_id: &str) -> Value {
        json!({
            "root": {
                "id": root_id,
                "title": "调研与报告：Rust Web 框架",
                "description": "帮我调研 Rust Web 框架并输出对比报告",
                "instruction": "帮我调研 Rust Web 框架并输出对比报告",
                "acceptance_policy": "auto",
                "max_parallel": 2
            },
            "nodes": [
                {"id": "wn_collect", "key": "collect", "title": "资料收集", "kind": "collect", "deps": [], "instruction": "收集资料"},
                {"id": "wn_compare", "key": "compare", "title": "方案对比", "kind": "compare", "deps": [], "instruction": "对比方案"},
                {"id": "wn_draft", "key": "draft", "title": "撰写文档", "kind": "draft", "deps": ["collect", "compare"], "instruction": "写报告"},
                {"id": "wn_verify", "key": "verify", "title": "质量校验", "kind": "verify", "deps": ["draft"], "instruction": "自检"}
            ]
        })
    }

    async fn body_json(resp: axum::response::Response) -> Value {
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn post(app: &Router, path: &str, body: Value) -> axum::response::Response {
        app.clone()
            .oneshot(
                Request::post(path)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn get(app: &Router, path: &str) -> axum::response::Response {
        app.clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn plan_creates_root_child_tickets_relations_and_is_idempotent() {
        let state = AppState::empty(temp_dir("plan"));
        let app = app(state);
        let resp = post(&app, "/api/workitems/plan", plan_body("wi_root_1")).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let graph: Value = body_json(resp).await;
        assert_eq!(graph["root"]["code"], "WO-0001");
        assert_eq!(graph["root"]["kind"], "root");
        assert_eq!(graph["root"]["root_state"], "running");
        assert_eq!(graph["root"]["acceptance_policy"], "auto");
        let items = graph["items"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        let codes: Vec<&str> = items.iter().map(|i| i["code"].as_str().unwrap()).collect();
        assert_eq!(codes, vec!["WO-0002", "WO-0003", "WO-0004", "WO-0005"]);
        let draft = items.iter().find(|i| i["node_key"] == "draft").unwrap();
        assert_eq!(draft["blocks"], json!(["wn_collect", "wn_compare"]));
        assert_eq!(graph["ready_ids"], json!(["wn_collect", "wn_compare"]));
        let relations = graph["relations"].as_array().unwrap();
        assert_eq!(relations.len(), 7); // 4 parent + 3 blocks
        assert_eq!(
            relations.iter().filter(|r| r["kind"] == "parent").count(),
            4
        );
        let block_edges: Vec<(&str, &str)> = relations
            .iter()
            .filter(|r| r["kind"] == "blocks")
            .map(|r| (r["from_id"].as_str().unwrap(), r["to_id"].as_str().unwrap()))
            .collect();
        assert!(block_edges.contains(&("wn_collect", "wn_draft")));
        assert!(block_edges.contains(&("wn_compare", "wn_draft")));
        assert!(block_edges.contains(&("wn_draft", "wn_verify")));

        // Idempotent materialization returns same graph without duplicating.
        let resp2 = post(&app, "/api/workitems/plan", plan_body("wi_root_1")).await;
        assert_eq!(resp2.status(), StatusCode::OK);
        let graph2: Value = body_json(resp2).await;
        assert_eq!(graph2["items"].as_array().unwrap().len(), 4);
        assert_eq!(graph2["relations"].as_array().unwrap().len(), 7);
        assert_eq!(graph2["root"]["code"], "WO-0001");
        assert_eq!(graph2["items"][0]["code"], "WO-0002");
    }

    #[tokio::test]
    async fn rejects_cycles_unknown_dependencies_and_duplicate_keys() {
        let state = AppState::empty(temp_dir("invalid"));
        let app = app(state);
        let cyclic = json!({
            "root": {"id": "wi_cyc", "title": "循环"},
            "nodes": [
                {"id": "wn_a", "key": "a", "title": "A", "deps": ["b"]},
                {"id": "wn_b", "key": "b", "title": "B", "deps": ["a"]}
            ]
        });
        let resp = post(&app, "/api/workitems/plan", cyclic).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(
            body_json(resp).await["error"]
                .as_str()
                .unwrap()
                .contains("cycle")
        );

        let unknown = json!({
            "root": {"id": "wi_unk", "title": "未知依赖"},
            "nodes": [{"id": "wn_a", "key": "a", "title": "A", "deps": ["missing"]}]
        });
        let resp = post(&app, "/api/workitems/plan", unknown).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(
            body_json(resp).await["error"]
                .as_str()
                .unwrap()
                .contains("unknown")
        );

        let dup = json!({
            "root": {"id": "wi_dup", "title": "重复"},
            "nodes": [
                {"id": "wn_a", "key": "a", "title": "A"},
                {"id": "wn_b", "key": "a", "title": "B"}
            ]
        });
        let resp = post(&app, "/api/workitems/plan", dup).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(
            body_json(resp).await["error"]
                .as_str()
                .unwrap()
                .contains("duplicate")
        );
    }

    #[tokio::test]
    async fn execution_updates_drive_ready_set_and_reset() {
        let data_dir = temp_dir("exec");
        let state = AppState::empty(data_dir.clone());
        let app = app(state);
        assert_eq!(
            post(&app, "/api/workitems/plan", plan_body("wi_exec"))
                .await
                .status(),
            StatusCode::OK
        );

        // collect done -> compare still ready, draft blocked by compare
        let resp = post(
            &app,
            "/api/workitems/wn_collect/execution",
            json!({"status": "running", "attempt": 1}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["status"], "running");
        let resp = post(
            &app,
            "/api/workitems/wn_collect/execution",
            json!({"status": "done", "attempt": 1, "result_summary": "收集完成",
                   "artifacts": [{"id": "art_1", "root_id": "wi_exec", "name": "notes.md", "media_type": "text/markdown", "size_bytes": 10, "digest": "abc", "url": "http://x/api/artifacts/art_1/download", "created_at": "2026-01-01T00:00:00Z"}],
                   "checks": [{"name": "资料充分", "passed": true, "detail": "ok"}]}),
        )
        .await;
        let collect = body_json(resp).await;
        assert_eq!(collect["status"], "done");
        assert_eq!(collect["result_summary"], "收集完成");
        assert_eq!(collect["artifacts"].as_array().unwrap().len(), 1);

        let graph: Value = body_json(get(&app, "/api/roots/wi_exec/graph").await).await;
        assert_eq!(graph["ready_ids"], json!(["wn_compare"]));
        assert_eq!(graph["items"][0]["code"], "WO-0002");

        // compare done -> draft ready
        post(
            &app,
            "/api/workitems/wn_compare/execution",
            json!({"status": "done", "attempt": 1}),
        )
        .await;
        let graph: Value = body_json(get(&app, "/api/roots/wi_exec/graph").await).await;
        assert_eq!(graph["ready_ids"], json!(["wn_draft"]));

        // draft failed -> not ready, verify blocked
        post(
            &app,
            "/api/workitems/wn_draft/execution",
            json!({"status": "failed", "attempt": 1, "error": "checks failed"}),
        )
        .await;
        let graph: Value = body_json(get(&app, "/api/roots/wi_exec/graph").await).await;
        assert!(graph["ready_ids"].as_array().unwrap().is_empty());
        let draft = graph["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "wn_draft")
            .unwrap();
        assert_eq!(draft["last_error"], "checks failed");

        // reset for retry (reject/retry) -> draft ready again with cleared result
        let resp = post(
            &app,
            "/api/workitems/wn_draft/execution",
            json!({"reset": true}),
        )
        .await;
        let draft = body_json(resp).await;
        assert_eq!(draft["status"], "idle");
        assert_eq!(draft["attempt"], 0);
        assert!(draft["last_error"].is_null());
        let graph: Value = body_json(get(&app, "/api/roots/wi_exec/graph").await).await;
        assert_eq!(graph["ready_ids"], json!(["wn_draft"]));

        // retry attempt 2 then done -> verify ready
        post(
            &app,
            "/api/workitems/wn_draft/execution",
            json!({"status": "running", "attempt": 2}),
        )
        .await;
        post(
            &app,
            "/api/workitems/wn_draft/execution",
            json!({"status": "done", "attempt": 2}),
        )
        .await;
        let graph: Value = body_json(get(&app, "/api/roots/wi_exec/graph").await).await;
        assert_eq!(graph["ready_ids"], json!(["wn_verify"]));
    }

    #[tokio::test]
    async fn root_state_events_and_persistence_survive_reload() {
        let data_dir = temp_dir("persist");
        {
            let state = AppState::empty(data_dir.clone());
            let app = app(state);
            post(&app, "/api/workitems/plan", plan_body("wi_persist")).await;
            let resp = post(
                &app,
                "/api/roots/wi_persist/state",
                json!({"root_state": "verifying", "acceptance_state": "pending", "acceptance_by": null}),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let root = body_json(resp).await;
            assert_eq!(root["root_state"], "verifying");
            assert_eq!(root["acceptance_state"], "pending");
            assert_eq!(root["status"], "running");

            let resp = post(
                &app,
                "/api/workitems/wn_collect/execution",
                json!({"status": "done", "attempt": 1}),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);

            let events: Value = body_json(get(&app, "/api/events?root_id=wi_persist").await).await;
            let kinds: Vec<&str> = events["events"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["kind"].as_str().unwrap())
                .collect();
            assert!(kinds.contains(&"workitem.created"));
            assert!(kinds.contains(&"relation.created"));
            assert!(kinds.contains(&"execution.updated"));
            assert!(kinds.contains(&"root.state_changed"));
            assert!(data_dir.join("events.jsonl").exists());
        }
        // Reload from disk.
        let state = AppState::load(data_dir).await;
        let app = app(state);
        let health: Value = body_json(get(&app, "/health").await).await;
        assert_eq!(health["work_items"], 5);
        assert_eq!(health["relations"], 7);
        let graph: Value = body_json(get(&app, "/api/roots/wi_persist/graph").await).await;
        assert_eq!(graph["root"]["root_state"], "verifying");
        assert_eq!(graph["items"].as_array().unwrap().len(), 4);
        let collect = graph["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "wn_collect")
            .unwrap();
        assert_eq!(collect["status"], "done");
        let list: Value = body_json(get(&app, "/api/workitems?root_id=wi_persist").await).await;
        assert_eq!(list["items"].as_array().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn rejects_invalid_updates() {
        let state = AppState::empty(temp_dir("badupd"));
        let app = app(state);
        post(&app, "/api/workitems/plan", plan_body("wi_bad")).await;
        let resp = post(
            &app,
            "/api/workitems/missing/execution",
            json!({"status": "done"}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let resp = post(
            &app,
            "/api/workitems/wi_bad/execution",
            json!({"status": "done"}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let resp = post(
            &app,
            "/api/workitems/wn_collect/execution",
            json!({"status": "weird"}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let resp = post(
            &app,
            "/api/roots/wi_bad/state",
            json!({"root_state": "bogus"}),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let resp = get(&app, "/api/roots/missing/graph").await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
}
