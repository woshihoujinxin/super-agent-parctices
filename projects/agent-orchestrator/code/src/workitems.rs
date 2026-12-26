//! Client for the work item (工单) component (`workitem-service`).
//!
//! The orchestrator materializes each plan into work items + relations
//! (root ticket, one task ticket per DAG node, `parent` + `blocks` edges) and
//! mirrors execution/root state changes so the ticket component stays the
//! queryable source of truth for tickets and the DAG.

use std::time::Duration;

use serde_json::{Value, json};
use super_agent_contracts::{ArtifactMeta, CheckResult, WorkItemGraph};

use crate::domain::RootWork;
use crate::{AppState, record_event};

fn base_url(state: &AppState) -> Option<&str> {
    state
        .config
        .workitem_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
}

async fn post_json(state: &AppState, path: &str, body: &Value) -> Result<Value, String> {
    let Some(base) = base_url(state) else {
        return Ok(Value::Null);
    };
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let response = state
        .http
        .post(&url)
        .json(body)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("workitem-service unreachable: {e}"))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| text.chars().take(240).collect());
        return Err(format!("workitem-service HTTP {status}: {detail}"));
    }
    serde_json::from_str::<Value>(&text)
        .map_err(|e| format!("invalid workitem-service response: {e}"))
}

async fn sync_failed(state: &AppState, root_id: &str, op: &str, err: String) {
    eprintln!("[orchestrator] workitem sync failed ({op}) for {root_id}: {err}");
    record_event(
        state,
        "workitem.sync_failed",
        Some(root_id),
        json!({ "op": op, "error": err }),
    )
    .await;
}

/// Create root ticket + child task tickets + parent/blocks relations from the
/// planned DAG (idempotent by root id) and write ticket codes back onto the
/// in-memory root. This is mandatory: if the ticket component cannot
/// materialize the plan, the trigger fails instead of scheduling untracked work.
pub async fn materialize_plan(state: &AppState, root: &mut RootWork) -> Result<(), String> {
    if base_url(state).is_none() {
        return Ok(());
    }
    let nodes: Vec<Value> = root
        .nodes
        .iter()
        .map(|node| {
            json!({
                "id": node.id,
                "key": node.key,
                "title": node.title,
                "description": node.description,
                "instruction": node.instruction,
                "kind": node.kind,
                "deps": node.deps,
            })
        })
        .collect();
    let body = json!({
        "root": {
            "id": root.id,
            "title": root.title,
            "description": root.request_text,
            "instruction": root.request_text,
            "acceptance_policy": root.acceptance.as_str(),
            "max_parallel": root.max_parallel,
        },
        "nodes": nodes,
    });
    let value = post_json(state, "/api/workitems/plan", &body).await?;
    let graph: WorkItemGraph =
        serde_json::from_value(value).map_err(|e| format!("invalid work item graph: {e}"))?;
    root.ticket_code = Some(graph.root.code.clone());
    for node in &mut root.nodes {
        if let Some(item) = graph.items.iter().find(|item| item.id == node.id) {
            node.ticket_code = Some(item.code.clone());
        } else {
            return Err(format!(
                "workitem-service did not return a ticket for node {}",
                node.id
            ));
        }
    }
    Ok(())
}

/// Best-effort execution-state sync; failures are logged + recorded as events.
pub async fn apply_execution(
    state: &AppState,
    root_id: &str,
    node_id: &str,
    op: &str,
    body: Value,
) {
    if base_url(state).is_none() {
        return;
    }
    let path = format!("/api/workitems/{node_id}/execution");
    if let Err(err) = post_json(state, &path, &body).await {
        sync_failed(state, root_id, op, err).await;
    }
}

pub async fn mark_running(state: &AppState, root_id: &str, node_id: &str, attempt: u32) {
    apply_execution(
        state,
        root_id,
        node_id,
        "mark_running",
        json!({ "status": "running", "attempt": attempt }),
    )
    .await;
}

pub async fn mark_done(
    state: &AppState,
    root_id: &str,
    node_id: &str,
    attempt: u32,
    summary: &str,
    artifacts: &[ArtifactMeta],
    checks: &[CheckResult],
) {
    apply_execution(
        state,
        root_id,
        node_id,
        "mark_done",
        json!({
            "status": "done",
            "attempt": attempt,
            "result_summary": summary,
            "artifacts": artifacts,
            "checks": checks,
        }),
    )
    .await;
}

pub async fn mark_failed(
    state: &AppState,
    root_id: &str,
    node_id: &str,
    attempt: u32,
    error: &str,
) {
    apply_execution(
        state,
        root_id,
        node_id,
        "mark_failed",
        json!({ "status": "failed", "attempt": attempt, "error": error }),
    )
    .await;
}

pub async fn mark_retry(state: &AppState, root_id: &str, node_id: &str, attempt: u32, error: &str) {
    apply_execution(
        state,
        root_id,
        node_id,
        "mark_retry",
        json!({ "status": "idle", "attempt": attempt, "error": error }),
    )
    .await;
}

pub async fn mark_cancelled(
    state: &AppState,
    root_id: &str,
    node_id: &str,
    attempt: u32,
    error: Option<String>,
) {
    let mut body = json!({ "status": "cancelled", "attempt": attempt });
    if let Some(err) = error {
        body["error"] = json!(err);
    }
    apply_execution(state, root_id, node_id, "mark_cancelled", body).await;
}

pub async fn reset_node(state: &AppState, root_id: &str, node_id: &str) {
    apply_execution(
        state,
        root_id,
        node_id,
        "reset_node",
        json!({ "reset": true }),
    )
    .await;
}

/// Mirror the root workflow state / acceptance fields to the root work item.
pub async fn sync_root(state: &AppState, root_id: &str) {
    if base_url(state).is_none() {
        return;
    }
    let snapshot = { state.roots.read().await.get(root_id).cloned() };
    let Some(root) = snapshot else {
        return;
    };
    let body = json!({
        "root_state": root.state.as_str(),
        "acceptance_state": root.acceptance_state.as_str(),
        "acceptance_by": root.acceptance_by,
        "revision_note": root.revision_note,
    });
    let path = format!("/api/roots/{root_id}/state");
    if let Err(err) = post_json(state, &path, &body).await {
        sync_failed(state, root_id, "sync_root", err).await;
    }
}

/// Fetch the ticket graph (root + items + relations + ready ids) for API/UI.
pub async fn fetch_graph(state: &AppState, root_id: &str) -> Result<Value, String> {
    let Some(base) = base_url(state) else {
        return Err("workitem-service is not configured".into());
    };
    let url = format!("{}/api/roots/{}/graph", base.trim_end_matches('/'), root_id);
    let response = state
        .http
        .get(&url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("workitem-service unreachable: {e}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("read workitem graph failed: {e}"))?;
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| text.chars().take(240).collect());
        return Err(format!("HTTP {}: {detail}", status.as_u16()));
    }
    serde_json::from_str::<Value>(&text).map_err(|e| format!("invalid work item graph: {e}"))
}
