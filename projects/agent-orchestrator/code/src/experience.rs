//! Experience library integration for agent-orchestrator (2.0).
//!
//! - Retrieval: best-effort search before Planner / Worker execution; returns a
//!   prompt-ready context string + attribution refs (recorded on RootWork).
//! - Capture: background sweeper posts terminal roots to experience-service so
//!   completed tasks become reviewable draft cases / negative lessons.
//!
//! Everything degrades gracefully: if experience-service is unset or slow, the
//! task proceeds without hints and capture retries on the next sweep.

use std::{collections::HashMap, time::Duration};

use serde_json::{Value, json};
use super_agent_contracts::ExperienceRef;
use crate::domain::{RootState, RootWork};
use crate::AppState;

fn base_url(state: &AppState) -> Option<String> {
    state
        .config
        .experience_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_string())
}

/// Search published experience and return (prompt context, attribution refs).
pub async fn retrieve(
    state: &AppState,
    query: &str,
    stage: &str,
    node_key: Option<&str>,
) -> (Option<String>, Vec<ExperienceRef>) {
    let Some(base) = base_url(state) else {
        return (None, Vec::new());
    };
    let query = query.trim();
    if query.is_empty() {
        return (None, Vec::new());
    }
    let url = format!("{base}/api/experience/search");
    let timeout = Duration::from_millis(state.config.experience_timeout_ms.clamp(50, 5_000));
    let body = json!({
        "query": query.chars().take(2000).collect::<String>(),
        "top_k": state.config.experience_top_k.clamp(1, 10),
        "org_id": "org_default",
    });
    let Ok(resp) = state.http.post(&url).json(&body).timeout(timeout).send().await else {
        return (None, Vec::new());
    };
    if !resp.status().is_success() {
        return (None, Vec::new());
    }
    let Ok(value) = resp.json::<Value>().await else {
        return (None, Vec::new());
    };
    let context = value
        .get("context")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if context.is_empty() {
        return (None, Vec::new());
    }
    let refs = value
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| {
                    let id = item.get("id")?.as_str()?.to_string();
                    Some(ExperienceRef {
                        item_id: id,
                        kind: item
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or("case")
                            .to_string(),
                        title: item
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        stage: stage.to_string(),
                        node_key: node_key.map(str::to_string),
                        rank: (idx + 1) as u32,
                        score: item.get("score").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    (Some(context), refs)
}

/// Best-effort POST of one terminal root to experience-service. Returns true
/// when the service accepted it (captured / duplicate / updated).
pub async fn capture_root(state: &AppState, root: &RootWork) -> bool {
    let Some(base) = base_url(state) else {
        return false;
    };
    let url = format!("{base}/api/experience/capture");
    let Ok(root_json) = serde_json::to_value(root) else {
        return false;
    };
    let body = json!({ "root": root_json });
    match state
        .http
        .post(&url)
        .json(&body)
        .timeout(Duration::from_millis(1500))
        .send()
        .await
    {
        Ok(resp) => resp.status().is_success(),
        Err(_) => false,
    }
}

/// Capture terminal roots not yet acknowledged (retried on each sweep). Also
/// acts as a backfill for roots that finished before the service existed.
pub async fn sync_terminal_roots(state: &AppState, seen: &mut HashMap<String, String>) {
    if base_url(state).is_none() {
        return;
    }
    let candidates: Vec<RootWork> = {
        let roots = state.roots.read().await;
        roots
            .values()
            .filter(|r| {
                matches!(
                    r.state,
                    RootState::Closed | RootState::Failed | RootState::Cancelled
                )
            })
            .filter(|r| seen.get(&r.id).map(String::as_str) != Some(r.updated_at.as_str()))
            .cloned()
            .collect()
    };
    for root in candidates {
        if capture_root(state, &root).await {
            seen.insert(root.id.clone(), root.updated_at.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, routing::post};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MockExp {
        last_query: Arc<Mutex<String>>,
        last_body: Arc<Mutex<Value>>,
    }

    async fn mock_search(State(mock): State<MockExp>, Json(body): Json<Value>) -> Json<Value> {
        *mock.last_query.lock().unwrap() = body["query"].as_str().unwrap_or("").to_string();
        *mock.last_body.lock().unwrap() = body.clone();
        Json(json!({
            "query": body["query"],
            "total": 1,
            "items": [{
                "id": "exp_demo",
                "kind": "case",
                "title": "Rust Web 框架对比调研报告",
                "score": 4.2
            }],
            "context": "## 相关历史经验\n- 摘要：先并行调研再写对比报告"
        }))
    }

    async fn mock_capture(Json(body): Json<Value>) -> Json<Value> {
        Json(json!({"status": "captured", "root_id": body["root"]["id"]}))
    }

    #[tokio::test]
    async fn retrieve_returns_context_and_refs_and_disabled_is_noop() {
        let mock = MockExp::default();
        let app = Router::new()
            .route("/api/experience/search", post(mock_search))
            .route("/api/experience/capture", post(mock_capture))
            .with_state(mock.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let dir = std::env::temp_dir().join(format!("orch-exp-{}", super_agent_contracts::new_id("t")));
        let state = crate::AppState::load(
            crate::Config::for_tests("http://127.0.0.1:1".into(), "http://127.0.0.1:1".into()),
            dir.clone(),
        )
        .await;
        // Disabled by default -> no context, no refs.
        let (ctx, refs) = retrieve(&state, "调研 Rust Web 框架", "planner", None).await;
        assert!(ctx.is_none());
        assert!(refs.is_empty());

        let mut config = crate::Config::for_tests("http://127.0.0.1:1".into(), "http://127.0.0.1:1".into());
        config.experience_url = Some(format!("http://{addr}"));
        config.experience_top_k = 3;
        config.experience_timeout_ms = 500;
        let state = crate::AppState::load(config, dir).await;

        let (ctx, refs) = retrieve(&state, "调研 Rust Web 框架", "planner", None).await;
        let ctx = ctx.expect("context returned");
        assert!(ctx.contains("相关历史经验"));
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].item_id, "exp_demo");
        assert_eq!(refs[0].stage, "planner");
        assert_eq!(refs[0].rank, 1);
        assert_eq!(mock.last_body.lock().unwrap().clone()["top_k"], json!(3));

        let (ctx, refs) = retrieve(&state, "节点任务", "worker", Some("collect")).await;
        assert!(ctx.is_some());
        assert_eq!(refs[0].node_key.as_deref(), Some("collect"));
        assert_eq!(refs[0].stage, "worker");
        assert_eq!(*mock.last_query.lock().unwrap(), "节点任务");
    }
}
