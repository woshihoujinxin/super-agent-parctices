//! Async orchestration engine: intake, scheduler loop, worker dispatch, human
//! acceptance and delivery. External systems are reached over HTTP ports:
//! runtime, artifact service and IM service.

use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Value, json};
use super_agent_contracts::{
    AcceptanceInfo, ActionResult, AgentAction, AgentFeedback, AgentTrigger, ArtifactMeta,
    ArtifactUpload, Card, CheckResult, DependencyResult, ExecuteRequest, ExecuteResponse,
    TriggerResponse, new_id, now_iso,
};

use crate::AppState;
use crate::domain::{
    AcceptancePolicy, AcceptanceState, DeliveryBundle, IntentDecision, NodeResult, NodeStatus,
    NodeSummary, RootState, RootWork, WorkNode, build_plan, classify_intent, validate_plan,
};
use crate::record_event;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

pub async fn on_trigger(
    state: &AppState,
    trigger: AgentTrigger,
) -> Result<TriggerResponse, String> {
    {
        let triggers = state.triggers.lock().await;
        if let Some(existing) = triggers.get(&trigger.trigger_id) {
            return Ok(existing.clone());
        }
    }
    let text = trigger.text.trim().to_string();
    let decision = classify_intent(&text);
    let response = match decision {
        IntentDecision::Reply(reply) => {
            send_new_feedback(state, &trigger.conversation_id, None, "reply", &reply, None).await?;
            record_event(state, "trigger.reply", None, json!({"text": text})).await;
            TriggerResponse {
                accepted: true,
                intent: "reply".into(),
                root_work_item_id: None,
            }
        }
        IntentDecision::Confirm { question, hints } => {
            let card = Card::Confirm(super_agent_contracts::ConfirmCard {
                question: question.clone(),
                hints: hints.clone(),
            });
            send_new_feedback(
                state,
                &trigger.conversation_id,
                None,
                "confirm",
                &question,
                Some(card),
            )
            .await?;
            record_event(
                state,
                "trigger.confirm",
                None,
                json!({"question": question}),
            )
            .await;
            TriggerResponse {
                accepted: true,
                intent: "confirm".into(),
                root_work_item_id: None,
            }
        }
        IntentDecision::Plan => {
            let plan = build_plan(&text);
            validate_plan(&plan).map_err(|e| format!("invalid plan: {e}"))?;
            let root_id = new_id("wi");
            let now = now_iso();
            let nodes: Vec<WorkNode> = plan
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
                .collect();
            let root = RootWork {
                id: root_id.clone(),
                title: plan.title.clone(),
                request_text: text.clone(),
                conversation_id: trigger.conversation_id.clone(),
                conversation_kind: trigger.conversation_kind.clone(),
                requester_id: trigger.requester_id.clone(),
                requester_name: trigger.requester_name.clone(),
                trigger_message_id: trigger.message_id.clone(),
                state: RootState::Running,
                acceptance: plan.acceptance,
                acceptance_state: if plan.acceptance == AcceptancePolicy::Human {
                    AcceptanceState::Pending
                } else {
                    AcceptanceState::NotRequired
                },
                acceptance_by: None,
                max_parallel: plan.max_parallel.max(1),
                nodes,
                card_message_id: None,
                delivery_message_id: None,
                bundle: None,
                revision_note: None,
                rejection_reason: None,
                created_at: now.clone(),
                updated_at: now,
            };
            let node_count = root.nodes.len();
            let work_card = root.work_card();
            {
                let mut roots = state.roots.write().await;
                roots.insert(root_id.clone(), root);
            }
            record_event(
                state,
                "root.created",
                Some(&root_id),
                json!({
                    "trigger_id": trigger.trigger_id,
                    "title": plan.title,
                    "acceptance": plan.acceptance.as_str(),
                    "nodes": node_count,
                }),
            )
            .await;

            let initial_text = format!(
                "收到需求，已拆解为 {node_count} 个步骤并开始调度 worker 执行（验收策略：{}，并行上限：{}）。",
                plan.acceptance.as_str(),
                plan.max_parallel
            );
            let created_id = send_new_feedback(
                state,
                &trigger.conversation_id,
                Some(&root_id),
                "progress",
                &initial_text,
                Some(Card::Work(work_card)),
            )
            .await?;
            {
                let mut roots = state.roots.write().await;
                if let Some(root) = roots.get_mut(&root_id) {
                    root.card_message_id = Some(created_id);
                    root.updated_at = now_iso();
                }
            }
            state.persist_roots().await;
            ensure_root_running(state, &root_id).await;
            TriggerResponse {
                accepted: true,
                intent: "plan".into(),
                root_work_item_id: Some(root_id),
            }
        }
    };
    state
        .triggers
        .lock()
        .await
        .insert(trigger.trigger_id.clone(), response.clone());
    Ok(response)
}

pub async fn on_action(state: &AppState, action: AgentAction) -> Result<ActionResult, String> {
    match action.action.as_str() {
        "accept" => accept_delivery(state, action).await,
        "reject" => reject_delivery(state, action).await,
        "cancel" => cancel_root(state, action).await,
        other => Err(format!("unsupported action: {other}")),
    }
}

// ---------------------------------------------------------------------------
// Scheduler / worker loop
// ---------------------------------------------------------------------------

pub async fn ensure_root_running(state: &AppState, root_id: &str) {
    {
        let mut active = state.active_roots.lock().await;
        if !active.insert(root_id.to_string()) {
            return;
        }
    }
    let state = state.clone();
    let root_id = root_id.to_string();
    tokio::spawn(async move {
        if let Err(err) = run_root(&state, &root_id).await {
            eprintln!("[orchestrator] root {root_id} loop error: {err}");
            // Fail-safe: never leave a root silently stuck.
            fail_root(&state, &root_id, &err).await;
        }
        state.active_roots.lock().await.remove(&root_id);
    });
}

/// Safety-net waker loop: every sweep it re-checks non-terminal roots and
/// resumes any running root that is not currently scheduled.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let interval = Duration::from_millis(state.config.sweep_interval_ms.max(200));
        loop {
            tokio::time::sleep(interval).await;
            let running: Vec<String> = {
                let roots = state.roots.read().await;
                roots
                    .values()
                    .filter(|r| r.state == RootState::Running)
                    .map(|r| r.id.clone())
                    .collect()
            };
            for root_id in running {
                ensure_root_running(&state, &root_id).await;
            }
        }
    });
}

async fn run_root(state: &AppState, root_id: &str) -> Result<(), String> {
    loop {
        let (ready_keys, max_parallel) = {
            let roots = state.roots.read().await;
            let root = roots
                .get(root_id)
                .ok_or_else(|| "root not found".to_string())?;
            if root.state != RootState::Running {
                return Ok(());
            }
            if root.all_done() || root.any_failed() {
                break;
            }
            (root.ready_node_keys(), root.max_parallel.max(1) as usize)
        };
        if ready_keys.is_empty() {
            // Dependencies cannot be satisfied (or a node is permanently failed).
            break;
        }
        let dispatch: Vec<String> = ready_keys.into_iter().take(max_parallel).collect();
        let mut requests: Vec<ExecuteRequest> = Vec::new();
        let mut started_events: Vec<(String, String, u32)> = Vec::new();
        let (conversation_id, card_message_id, work_card, progress_text) = {
            let mut roots = state.roots.write().await;
            let root = roots
                .get_mut(root_id)
                .ok_or_else(|| "root not found".to_string())?;
            if root.state != RootState::Running {
                return Ok(());
            }
            for key in &dispatch {
                let node = root
                    .nodes
                    .iter_mut()
                    .find(|n| &n.key == key)
                    .ok_or_else(|| format!("node {key} not found"))?;
                node.status = NodeStatus::Running;
                node.attempt += 1;
                node.last_error = None;
                started_events.push((node.key.clone(), node.id.clone(), node.attempt));
            }
            for key in &dispatch {
                let node = root.node(key).unwrap().clone();
                let deps: Vec<DependencyResult> = node
                    .deps
                    .iter()
                    .filter_map(|dep| root.node(dep))
                    .filter_map(|dep| {
                        dep.result.as_ref().map(|r| DependencyResult {
                            key: dep.key.clone(),
                            title: dep.title.clone(),
                            summary: r.summary.clone(),
                            output: r.output.clone(),
                        })
                    })
                    .collect();
                requests.push(ExecuteRequest {
                    work_item_id: node.id.clone(),
                    root_work_item_id: root.id.clone(),
                    attempt: node.attempt,
                    key: node.key.clone(),
                    title: node.title.clone(),
                    kind: node.kind.clone(),
                    description: node.description.clone(),
                    request_text: root.request_text.clone(),
                    conversation_kind: root.conversation_kind.clone(),
                    dependency_results: deps,
                    revision_note: root.revision_note.clone(),
                });
            }
            root.updated_at = now_iso();
            let titles: Vec<String> = dispatch
                .iter()
                .filter_map(|k| root.node(k).map(|n| n.title.clone()))
                .collect();
            let progress = if titles.len() > 1 {
                format!("正在并行执行：{}", titles.join("、"))
            } else {
                format!("正在执行：{}", titles.join("、"))
            };
            (
                root.conversation_id.clone(),
                root.card_message_id.clone(),
                root.work_card(),
                progress,
            )
        };
        state.persist_roots().await;
        for (key, node_id, attempt) in &started_events {
            record_event(
                state,
                "node.started",
                Some(root_id),
                json!({"node_key": key, "work_item_id": node_id, "attempt": attempt}),
            )
            .await;
        }
        push_progress(
            state,
            root_id,
            &conversation_id,
            card_message_id.as_deref(),
            &progress_text,
            Card::Work(work_card),
        )
        .await;

        // Execute the whole ready batch concurrently (bounded by max_parallel).
        let results = join_all(requests.into_iter().map(|req| {
            let state = state.clone();
            async move {
                let key = req.key.clone();
                let outcome = execute_node(&state, req).await;
                (key, outcome)
            }
        }))
        .await;

        let mut retries_scheduled = false;
        let mut outcome_events: Vec<Value> = Vec::new();
        let (conversation_id, card_message_id, work_card, progress_text) = {
            let mut roots = state.roots.write().await;
            let root = roots
                .get_mut(root_id)
                .ok_or_else(|| "root not found".to_string())?;
            if root.state != RootState::Running {
                return Ok(());
            }
            for (key, outcome) in results {
                let Some(node) = root.nodes.iter_mut().find(|n| n.key == key) else {
                    continue;
                };
                match outcome {
                    Ok(result) => {
                        outcome_events.push(json!({
                            "kind": "node.completed",
                            "node_key": key,
                            "summary": result.summary,
                            "artifacts": result.artifacts.len(),
                        }));
                        node.status = NodeStatus::Done;
                        node.last_error = None;
                        node.result = Some(result);
                    }
                    Err(err) => {
                        node.last_error = Some(err.clone());
                        if node.attempt >= state.config.max_attempts {
                            node.status = NodeStatus::Failed;
                            outcome_events.push(json!({
                                "kind": "node.failed",
                                "node_key": key,
                                "attempt": node.attempt,
                                "error": err,
                            }));
                        } else {
                            node.status = NodeStatus::Pending;
                            retries_scheduled = true;
                            outcome_events.push(json!({
                                "kind": "node.retry_scheduled",
                                "node_key": key,
                                "attempt": node.attempt,
                                "error": err,
                            }));
                        }
                    }
                }
            }
            root.updated_at = now_iso();
            let done = root
                .nodes
                .iter()
                .filter(|n| n.status == NodeStatus::Done)
                .count();
            let text = if retries_scheduled {
                format!(
                    "执行进展：{done}/{} 个节点完成，存在失败节点将按退避重试。",
                    root.nodes.len()
                )
            } else {
                format!("执行进展：{done}/{} 个节点完成。", root.nodes.len())
            };
            (
                root.conversation_id.clone(),
                root.card_message_id.clone(),
                root.work_card(),
                text,
            )
        };
        state.persist_roots().await;
        for event in outcome_events {
            let kind = event["kind"].as_str().unwrap_or("node.event").to_string();
            record_event(state, &kind, Some(root_id), event).await;
        }
        push_progress(
            state,
            root_id,
            &conversation_id,
            card_message_id.as_deref(),
            &progress_text,
            Card::Work(work_card),
        )
        .await;
        if retries_scheduled {
            tokio::time::sleep(Duration::from_millis(state.config.retry_delay_ms.max(100))).await;
        }
    }
    finalize_root(state, root_id).await
}

async fn execute_node(state: &AppState, req: ExecuteRequest) -> Result<NodeResult, String> {
    let url = format!(
        "{}/api/execute",
        state.config.runtime_url.trim_end_matches('/')
    );
    let response = state
        .http
        .post(&url)
        .json(&req)
        .send()
        .await
        .map_err(|e| format!("runtime unreachable: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("runtime returned HTTP {}", response.status()));
    }
    let body: ExecuteResponse = response
        .json()
        .await
        .map_err(|e| format!("runtime response invalid: {e}"))?;
    if body.status != "done" {
        return Err(body
            .error
            .unwrap_or_else(|| format!("worker returned status {}", body.status)));
    }
    let failed_checks: Vec<&CheckResult> = body.checks.iter().filter(|c| !c.passed).collect();
    if !failed_checks.is_empty() {
        let detail = failed_checks
            .iter()
            .map(|c| format!("{}：{}", c.name, c.detail))
            .collect::<Vec<_>>()
            .join("；");
        return Err(format!("质量校验未通过：{detail}"));
    }
    let mut artifacts = Vec::new();
    for artifact in body.artifacts {
        let uploaded = upload_artifact(
            state,
            ArtifactUpload {
                root_id: Some(req.root_work_item_id.clone()),
                name: artifact.name,
                media_type: artifact.media_type,
                content: artifact.content,
            },
        )
        .await?;
        artifacts.push(uploaded);
    }
    Ok(NodeResult {
        summary: body.summary,
        output: body.output,
        artifacts,
        checks: body.checks,
    })
}

async fn upload_artifact(state: &AppState, upload: ArtifactUpload) -> Result<ArtifactMeta, String> {
    let url = format!(
        "{}/api/artifacts",
        state.config.artifact_url.trim_end_matches('/')
    );
    let response = state
        .http
        .post(&url)
        .json(&upload)
        .send()
        .await
        .map_err(|e| format!("artifact service unreachable: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "artifact service returned HTTP {}",
            response.status()
        ));
    }
    response
        .json::<ArtifactMeta>()
        .await
        .map_err(|e| format!("artifact response invalid: {e}"))
}

// ---------------------------------------------------------------------------
// Finalization + delivery
// ---------------------------------------------------------------------------

async fn finalize_root(state: &AppState, root_id: &str) -> Result<(), String> {
    let delivery_plan: Option<DeliveryDispatch>;

    {
        let mut roots = state.roots.write().await;
        let Some(root) = roots.get_mut(root_id) else {
            return Ok(());
        };
        if root.state != RootState::Running {
            return Ok(());
        }
        if root.any_failed() || !root.all_done() {
            let reason = root
                .nodes
                .iter()
                .find(|n| n.status == NodeStatus::Failed)
                .and_then(|n| n.last_error.clone())
                .unwrap_or_else(|| "存在无法满足的依赖，DAG 无法继续推进".into());
            root.state = RootState::Failed;
            root.updated_at = now_iso();
            let conv = root.conversation_id.clone();
            let card_msg = root.card_message_id.clone();
            let work_card = root.work_card();
            let title = root.title.clone();
            delivery_plan = Some(DeliveryDispatch::Failure {
                conversation_id: conv,
                card_message_id: card_msg,
                work_card,
                title,
                reason,
            });
        } else {
            let mut artifacts: Vec<ArtifactMeta> = Vec::new();
            let mut checks: Vec<CheckResult> = Vec::new();
            let mut node_summaries: Vec<NodeSummary> = Vec::new();
            let mut deliverable_summary: Option<String> = None;
            for node in &root.nodes {
                if let Some(result) = &node.result {
                    artifacts.extend(result.artifacts.clone());
                    checks.extend(result.checks.clone());
                    node_summaries.push(NodeSummary {
                        key: node.key.clone(),
                        title: node.title.clone(),
                        summary: result.summary.clone(),
                    });
                    if matches!(node.kind.as_str(), "draft" | "produce" | "doc") {
                        deliverable_summary = Some(result.summary.clone());
                    }
                }
            }
            if checks.is_empty() {
                checks.push(CheckResult {
                    name: "全部节点完成".into(),
                    passed: true,
                    detail: format!("{} 个节点均已完成并提交结果", root.nodes.len()),
                });
            }
            let summary = format!(
                "{}{}共完成 {} 个节点，产出 {} 个交付产物。",
                deliverable_summary.unwrap_or_else(|| root.title.clone()),
                if root.revision_note.is_some() {
                    "（已按驳回意见修订）"
                } else {
                    ""
                },
                root.nodes.len(),
                artifacts.len()
            );
            root.bundle = Some(DeliveryBundle {
                summary: summary.clone(),
                artifacts,
                checks,
                node_summaries,
            });
            match root.acceptance {
                AcceptancePolicy::Human => {
                    root.state = RootState::Verifying;
                    root.acceptance_state = AcceptanceState::Pending;
                    root.acceptance_by = None;
                }
                AcceptancePolicy::Auto => {
                    root.state = RootState::Closed;
                    root.acceptance_state = AcceptanceState::Accepted;
                    root.acceptance_by = Some("bfa:auto".into());
                }
                AcceptancePolicy::Rule => {
                    root.state = RootState::Closed;
                    root.acceptance_state = AcceptanceState::Accepted;
                    root.acceptance_by = Some("bfa:rule:checks-passed".into());
                }
            }
            root.updated_at = now_iso();
            let kind = if root.state == RootState::Verifying {
                "verify_ready"
            } else {
                "delivery_bundle"
            };
            let text = root.delivery_summary();
            let delivery_card = root.delivery_card_message();
            delivery_plan = Some(DeliveryDispatch::Delivery {
                root_id: root.id.clone(),
                conversation_id: root.conversation_id.clone(),
                card_message_id: root.card_message_id.clone(),
                delivery_message_id: root.delivery_message_id.clone(),
                work_card: root.work_card(),
                delivery_card,
                kind: kind.into(),
                text,
            });
        }
    }
    state.persist_roots().await;

    match delivery_plan {
        Some(DeliveryDispatch::Failure {
            conversation_id,
            card_message_id,
            work_card,
            title,
            reason,
        }) => {
            record_event(
                state,
                "root.failed",
                Some(root_id),
                json!({"reason": reason}),
            )
            .await;
            push_progress(
                state,
                root_id,
                &conversation_id,
                card_message_id.as_deref(),
                "任务执行失败，以下为最后一次进展。",
                Card::Work(work_card),
            )
            .await;
            let _ = send_new_feedback(
                state,
                &conversation_id,
                Some(root_id),
                "error",
                &format!("任务「{title}」执行失败：{reason}。\n你可以调整需求后重新发起；旧任务记录保留为只读。"),
                None,
            )
            .await;
        }
        Some(DeliveryDispatch::Delivery {
            root_id,
            conversation_id,
            card_message_id,
            delivery_message_id,
            work_card,
            delivery_card,
            kind,
            text,
        }) => {
            record_event(
                state,
                if kind == "verify_ready" { "root.verify_ready" } else { "root.closed" },
                Some(&root_id),
                json!({"acceptance": delivery_card.as_ref().map(|c| match c {
                    Card::Delivery(d) => d.acceptance.clone(),
                    _ => AcceptanceInfo { policy: "unknown".into(), state: "unknown".into(), by: None },
                })}),
            )
            .await;
            push_progress(
                state,
                &root_id,
                &conversation_id,
                card_message_id.as_deref(),
                "节点执行完成，正在汇总交付物。",
                Card::Work(work_card),
            )
            .await;
            let _ = send_delivery(
                state,
                &root_id,
                &conversation_id,
                delivery_message_id,
                &kind,
                &text,
                delivery_card,
            )
            .await;
        }
        None => {}
    }
    Ok(())
}

#[allow(clippy::large_enum_variant)]
enum DeliveryDispatch {
    Failure {
        conversation_id: String,
        card_message_id: Option<String>,
        work_card: super_agent_contracts::WorkCard,
        title: String,
        reason: String,
    },
    Delivery {
        root_id: String,
        conversation_id: String,
        card_message_id: Option<String>,
        delivery_message_id: Option<String>,
        work_card: super_agent_contracts::WorkCard,
        delivery_card: Option<Card>,
        kind: String,
        text: String,
    },
}

async fn fail_root(state: &AppState, root_id: &str, reason: &str) {
    // Last-resort fail-safe if the scheduler loop itself errored.
    let (conversation_id, card_message_id, work_card, title) = {
        let mut roots = state.roots.write().await;
        let Some(root) = roots.get_mut(root_id) else {
            return;
        };
        if matches!(
            root.state,
            RootState::Closed | RootState::Cancelled | RootState::Failed
        ) {
            return;
        }
        root.state = RootState::Failed;
        root.updated_at = now_iso();
        (
            root.conversation_id.clone(),
            root.card_message_id.clone(),
            root.work_card(),
            root.title.clone(),
        )
    };
    state.persist_roots().await;
    record_event(
        state,
        "root.failed",
        Some(root_id),
        json!({"reason": reason}),
    )
    .await;
    push_progress(
        state,
        root_id,
        &conversation_id,
        card_message_id.as_deref(),
        "任务执行失败。",
        Card::Work(work_card),
    )
    .await;
    let _ = send_new_feedback(
        state,
        &conversation_id,
        Some(root_id),
        "error",
        &format!("任务「{title}」执行失败：{reason}"),
        None,
    )
    .await;
}

// ---------------------------------------------------------------------------
// Human acceptance actions
// ---------------------------------------------------------------------------

async fn accept_delivery(state: &AppState, action: AgentAction) -> Result<ActionResult, String> {
    let (conv, work_msg, delivery_msg, work_card, delivery_card, root_id) = {
        let mut roots = state.roots.write().await;
        let root = roots
            .get_mut(&action.root_work_item_id)
            .ok_or_else(|| "task not found".to_string())?;
        if root.state != RootState::Verifying {
            return Err("任务当前不在待验收状态".into());
        }
        root.state = RootState::Closed;
        root.acceptance_state = AcceptanceState::Accepted;
        root.acceptance_by = Some(format!("user:{}", action.user_name));
        root.updated_at = now_iso();
        (
            root.conversation_id.clone(),
            root.card_message_id.clone(),
            root.delivery_message_id.clone(),
            root.work_card(),
            root.delivery_card_message(),
            root.id.clone(),
        )
    };
    state.persist_roots().await;
    record_event(
        state,
        "acceptance.accepted",
        Some(&root_id),
        json!({"user_id": action.user_id, "user_name": action.user_name}),
    )
    .await;
    push_progress(
        state,
        &root_id,
        &conv,
        work_msg.as_deref(),
        "已接受交付，任务关闭。",
        Card::Work(work_card),
    )
    .await;
    if let Some(card) = delivery_card {
        let text = "已接受交付，任务关闭，产物已归档可下载。";
        if let Some(msg_id) = delivery_msg.as_deref() {
            let fb = AgentFeedback {
                conversation_id: conv.clone(),
                message_id: Some(msg_id.to_string()),
                root_work_item_id: Some(root_id.clone()),
                kind: "delivery_bundle".into(),
                text: text.into(),
                card: Some(card.clone()),
            };
            if send_feedback(state, &fb).await.is_err() {
                send_delivery(
                    state,
                    &root_id,
                    &conv,
                    None,
                    "delivery_bundle",
                    text,
                    Some(card),
                )
                .await?;
            }
        } else {
            send_delivery(
                state,
                &root_id,
                &conv,
                None,
                "delivery_bundle",
                text,
                Some(card),
            )
            .await?;
        }
    }
    Ok(ActionResult {
        ok: true,
        message: "已接受交付".into(),
    })
}

async fn reject_delivery(state: &AppState, action: AgentAction) -> Result<ActionResult, String> {
    let reason = action
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("人工驳回，请修订交付物")
        .to_string();
    let (conv, work_msg, delivery_msg, work_card, rejected_delivery_card, root_id) = {
        let mut roots = state.roots.write().await;
        let root = roots
            .get_mut(&action.root_work_item_id)
            .ok_or_else(|| "task not found".to_string())?;
        if root.state != RootState::Verifying {
            return Err("任务当前不在待验收状态".into());
        }
        // Capture the rejected card before the bundle is cleared for rework.
        let rejected_card = root.delivery_card_message().map(|mut card| {
            if let Card::Delivery(ref mut d) = card {
                d.acceptance = AcceptanceInfo {
                    policy: d.acceptance.policy.clone(),
                    state: "rejected".into(),
                    by: Some(format!("user:{}", action.user_name)),
                };
                d.rejection_reason = Some(reason.clone());
            }
            card
        });
        root.state = RootState::Running;
        root.acceptance_state = AcceptanceState::Rejected;
        root.acceptance_by = Some(format!("user:{}", action.user_name));
        root.rejection_reason = Some(reason.clone());
        root.revision_note = Some(reason.clone());
        root.bundle = None;
        // Re-run the deliverable + verification nodes; upstream research/build
        // results stay valid because the DAG edges never change.
        for node in &mut root.nodes {
            if matches!(
                node.kind.as_str(),
                "draft" | "produce" | "doc" | "verify" | "test"
            ) {
                node.status = NodeStatus::Pending;
                node.result = None;
                node.attempt = 0;
                node.last_error = None;
            }
        }
        root.updated_at = now_iso();
        (
            root.conversation_id.clone(),
            root.card_message_id.clone(),
            root.delivery_message_id.clone(),
            root.work_card(),
            rejected_card,
            root.id.clone(),
        )
    };
    state.persist_roots().await;
    record_event(
        state,
        "acceptance.rejected",
        Some(&root_id),
        json!({"user_id": action.user_id, "reason": reason}),
    )
    .await;
    push_progress(
        state,
        &root_id,
        &conv,
        work_msg.as_deref(),
        &format!("已收到驳回意见，开始返工：{reason}"),
        Card::Work(work_card),
    )
    .await;
    if let (Some(msg_id), Some(card)) = (delivery_msg.as_deref(), rejected_delivery_card) {
        let fb = AgentFeedback {
            conversation_id: conv.clone(),
            message_id: Some(msg_id.to_string()),
            root_work_item_id: Some(root_id.clone()),
            kind: "delivery_bundle".into(),
            text: format!("交付被驳回，已按意见返工：{reason}"),
            card: Some(card),
        };
        let _ = send_feedback(state, &fb).await;
    }
    ensure_root_running(state, &root_id).await;
    Ok(ActionResult {
        ok: true,
        message: "已驳回并开始返工".into(),
    })
}

async fn cancel_root(state: &AppState, action: AgentAction) -> Result<ActionResult, String> {
    let (conv, work_msg, work_card, title, root_id) = {
        let mut roots = state.roots.write().await;
        let root = roots
            .get_mut(&action.root_work_item_id)
            .ok_or_else(|| "task not found".to_string())?;
        if matches!(
            root.state,
            RootState::Closed | RootState::Cancelled | RootState::Failed
        ) {
            return Err("任务已结束，无法取消".into());
        }
        root.state = RootState::Cancelled;
        root.acceptance_state = AcceptanceState::NotRequired;
        root.updated_at = now_iso();
        for node in &mut root.nodes {
            if matches!(node.status, NodeStatus::Pending | NodeStatus::Running) {
                node.status = NodeStatus::Cancelled;
            }
        }
        (
            root.conversation_id.clone(),
            root.card_message_id.clone(),
            root.work_card(),
            root.title.clone(),
            root.id.clone(),
        )
    };
    state.persist_roots().await;
    record_event(
        state,
        "root.cancelled",
        Some(&root_id),
        json!({"user_id": action.user_id, "user_name": action.user_name}),
    )
    .await;
    push_progress(
        state,
        &root_id,
        &conv,
        work_msg.as_deref(),
        "任务已取消，旧任务归档为只读。",
        Card::Work(work_card),
    )
    .await;
    let _ = send_new_feedback(
        state,
        &conv,
        Some(&root_id),
        "error",
        &format!(
            "任务「{title}」已取消。旧 DAG 只读归档；如需调整范围或验收标准，请重新发起新任务。"
        ),
        None,
    )
    .await;
    Ok(ActionResult {
        ok: true,
        message: "任务已取消".into(),
    })
}

// ---------------------------------------------------------------------------
// Feedback / event helpers
// ---------------------------------------------------------------------------

async fn send_feedback(state: &AppState, feedback: &AgentFeedback) -> Result<String, String> {
    let url = format!(
        "{}/internal/agent/events",
        state.config.im_url.trim_end_matches('/')
    );
    let response = state
        .http
        .post(&url)
        .json(feedback)
        .send()
        .await
        .map_err(|e| format!("im service unreachable: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("im service returned HTTP {}", response.status()));
    }
    let ack: super_agent_contracts::FeedbackAck = response
        .json()
        .await
        .map_err(|e| format!("im response invalid: {e}"))?;
    Ok(ack.message_id)
}

async fn send_new_feedback(
    state: &AppState,
    conversation_id: &str,
    root_work_item_id: Option<&str>,
    kind: &str,
    text: &str,
    card: Option<Card>,
) -> Result<String, String> {
    send_feedback(
        state,
        &AgentFeedback {
            conversation_id: conversation_id.to_string(),
            message_id: None,
            root_work_item_id: root_work_item_id.map(str::to_string),
            kind: kind.into(),
            text: text.into(),
            card,
        },
    )
    .await
}

async fn push_progress(
    state: &AppState,
    root_id: &str,
    conversation_id: &str,
    card_message_id: Option<&str>,
    text: &str,
    card: Card,
) {
    let fb = AgentFeedback {
        conversation_id: conversation_id.to_string(),
        message_id: card_message_id.map(str::to_string),
        root_work_item_id: Some(root_id.to_string()),
        kind: "progress".into(),
        text: text.into(),
        card: Some(card.clone()),
    };
    match send_feedback(state, &fb).await {
        Ok(_) => {}
        Err(err) => {
            eprintln!("[orchestrator] progress update failed for {root_id}: {err}");
            // Fallback: post a fresh card so the user still sees progress.
            let fresh = AgentFeedback {
                message_id: None,
                ..fb
            };
            if let Ok(new_id) = send_feedback(state, &fresh).await {
                let mut roots = state.roots.write().await;
                if let Some(root) = roots.get_mut(root_id) {
                    root.card_message_id = Some(new_id);
                    root.updated_at = now_iso();
                }
                state.persist_roots().await;
            }
        }
    }
}

async fn send_delivery(
    state: &AppState,
    root_id: &str,
    conversation_id: &str,
    delivery_message_id: Option<String>,
    kind: &str,
    text: &str,
    delivery_card: Option<Card>,
) -> Result<(), String> {
    let message_id = if let Some(existing) = delivery_message_id {
        let fb = AgentFeedback {
            conversation_id: conversation_id.to_string(),
            message_id: Some(existing),
            root_work_item_id: Some(root_id.to_string()),
            kind: kind.into(),
            text: text.into(),
            card: delivery_card.clone(),
        };
        match send_feedback(state, &fb).await {
            Ok(id) => id,
            Err(_) => {
                send_new_feedback(
                    state,
                    conversation_id,
                    Some(root_id),
                    kind,
                    text,
                    delivery_card,
                )
                .await?
            }
        }
    } else {
        send_new_feedback(
            state,
            conversation_id,
            Some(root_id),
            kind,
            text,
            delivery_card,
        )
        .await?
    };
    let mut roots = state.roots.write().await;
    if let Some(root) = roots.get_mut(root_id) {
        root.delivery_message_id = Some(message_id);
        root.updated_at = now_iso();
    }
    drop(roots);
    state.persist_roots().await;
    Ok(())
}

/// Public helper used by tests / debugging if needed.
pub async fn root_snapshot(state: &AppState, root_id: &str) -> Option<RootWork> {
    let roots = state.roots.read().await;
    roots.get(root_id).cloned()
}
