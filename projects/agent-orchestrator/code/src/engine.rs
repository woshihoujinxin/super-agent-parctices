//! Async orchestration engine: intake, scheduler loop, Agent job dispatch
//! (Planner / Worker), shared context board, human acceptance and delivery.
//! External systems are reached over HTTP ports: Agent execution through
//! `AgentRegistry` + `AcpAgent` (ACP driver), artifact service and IM service.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Value, json};
use super_agent_agent::{AgentAttempt, AgentJob, AgentOutcome};
use super_agent_contracts::{
    AcceptanceInfo, ActionResult, AgentAction, AgentFeedback, AgentTrigger, ArtifactMeta,
    ArtifactUpload, Card, CheckResult, ContextEntry, DependencyResult, ExecuteRequest,
    PlannerRequest, ToolTraceStep, TriggerResponse, new_id, now_iso,
};

use crate::AppState;
use crate::context_board;
use crate::domain::{
    AcceptancePolicy, AcceptanceState, DeliveryBundle, NodeResult, NodeStatus, NodeSummary,
    RootState, RootWork, WorkNode, validate_plan,
};
use crate::planner::{self, PlannerDecision};
use crate::record_event;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Merge base AgentDefinition instructions with an IM Agent persona. Empty
/// parts are ignored; the persona is appended under a clear heading.
pub fn combine_instructions(base: Option<&str>, persona: Option<&str>) -> Option<String> {
    let base = base.map(str::trim).filter(|s| !s.is_empty());
    let persona = persona.map(str::trim).filter(|s| !s.is_empty());
    match (base, persona) {
        (Some(base), Some(persona)) => Some(format!("{base}\n\n## IM Agent 人设\n{persona}")),
        (Some(base), None) => Some(base.to_string()),
        (None, Some(persona)) => Some(persona.to_string()),
        (None, None) => None,
    }
}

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
    // IM Agent user that owns feedback for this trigger (custom Agent identity
    // or None for the built-in 超级助手).
    let agent_user_id = trigger.agent_user_id.clone();
    // Optional persona of the IM Agent; appended to planner/worker instructions.
    let agent_instructions = trigger
        .agent_instructions
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    // Make sure task records (roots.json) are reflected in the planner context
    // board before building this turn's PlannerRequest.
    state.recover_contexts().await;
    // Snapshot the durable context journal BEFORE appending this request, so
    // planner history can be rebuilt from it even if IM history was lost.
    let journal_entries = state.conversation_journal(&trigger.conversation_id).await;
    // Record the human request on the shared context board before asking the
    // planner Agent, so the planner sees this request and earlier decisions /
    // worker results in prior turns.
    let request_text = format!("{}: {}", trigger.requester_name, text);
    state
        .append_conversation_context(
            &trigger.conversation_id,
            context_board::make_entry(
                "human",
                "request",
                None,
                context_board::truncate(&request_text, 1200),
            ),
        )
        .await;
    let requested_agent = trigger
        .agent
        .as_deref()
        .map(|a| a.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty());
    let pinned_agent = requested_agent.as_deref().and_then(|want| {
        state
            .catalog
            .workers()
            .iter()
            .find(|w| w.agent.eq_ignore_ascii_case(want))
            .map(|w| w.agent.clone())
    });
    if let Some(want) = requested_agent.as_deref()
        && pinned_agent.is_none()
    {
        eprintln!("[orchestrator] unknown trigger agent `{want}`; using default planner/worker");
    }
    let mut planner_def = state.catalog.planner().clone();
    if let Some(agent) = pinned_agent.as_deref() {
        if let Some(worker_def) = state
            .catalog
            .workers()
            .iter()
            .find(|w| w.agent.eq_ignore_ascii_case(agent))
        {
            planner_def.id = format!("planner:{agent}");
            planner_def.name = format!("{} Planner Agent", worker_def.name.split(" Worker").next().unwrap_or(agent));
            planner_def.runtime = format!("acp:{agent}");
            planner_def.agent = agent.to_string();
            planner_def.model = worker_def.model.clone();
        }
    }
    let available_agents: Vec<super_agent_contracts::AgentOption> = state
        .catalog
        .workers()
        .iter()
        .filter(|w| {
            pinned_agent
                .as_deref()
                .map(|p| w.agent.eq_ignore_ascii_case(p))
                .unwrap_or(true)
        })
        .map(|w| super_agent_contracts::AgentOption {
            id: w.agent.clone(),
            name: w.name.clone(),
            description: w.description.clone(),
        })
        .collect();
    let shared_context = state.conversation_context(&trigger.conversation_id).await;
    // Merge IM history with the durable planner context journal: entries that
    // are missing from IM history (e.g. after an IM data reset) are recovered
    // from the orchestrator-owned journal.
    let mut merged_history = trigger.history.clone();
    let mut added_from_journal = 0usize;
    let recent_journal: Vec<&super_agent_contracts::ContextEntry> =
        journal_entries.iter().rev().take(40).collect();
    for entry in recent_journal.into_iter().rev() {
        let entry_text = entry.text.trim();
        if entry_text.is_empty() {
            continue;
        }
        let is_human = entry.author.starts_with("human");
        let already = merged_history.iter().any(|turn| {
            turn.text == entry_text
                || turn.text.contains(entry_text)
                || entry_text.contains(&turn.text)
        });
        if already {
            continue;
        }
        merged_history.push(super_agent_contracts::HistoryTurn {
            role: if is_human { "human" } else { "agent" }.into(),
            speaker: if is_human {
                trigger.requester_name.clone()
            } else {
                entry.author.clone()
            },
            text: entry_text.to_string(),
        });
        added_from_journal += 1;
        if added_from_journal >= 15 {
            break;
        }
    }
    if merged_history.len() > 45 {
        let excess = merged_history.len() - 45;
        merged_history.drain(0..excess);
    }
    let (planner_experience_context, planner_experience_refs) =
        crate::experience::retrieve(state, &text, "planner", None).await;
    let planner_request = PlannerRequest {
        conversation_id: trigger.conversation_id.clone(),
        conversation_kind: trigger.conversation_kind.clone(),
        trigger_id: trigger.trigger_id.clone(),
        requester_id: trigger.requester_id.clone(),
        requester_name: trigger.requester_name.clone(),
        text: text.clone(),
        history: merged_history,
        agent: Some(planner_def.agent.clone()),
        model: planner_def.model.clone(),
        instructions: combine_instructions(
            Some(planner_def.instructions.as_str()),
            agent_instructions.as_deref(),
        ),
        shared_context: shared_context.clone(),
        available_agents,
        attachments: trigger.attachments.clone(),
        pinned_agent: pinned_agent.clone(),
        experience_context: planner_experience_context,
    };
    let call =
        match planner::decide_with_agent(&state.agents, &planner_def.runtime, &planner_request)
            .await
        {
            Ok(call) => call,
            Err(err) => {
                let message = if err.starts_with("planner agent failed") {
                    err
                } else {
                    format!("planner agent failed: {err}")
                };
                record_event(
                    state,
                    "plan.failed",
                    None,
                    json!({"trigger_id": trigger.trigger_id, "error": message}),
                )
                .await;
                return Err(message);
            }
        };
    let planner::PlannerCall {
        decision,
        runtime_id: planner_runtime,
        agent: planner_agent,
        attempts: planner_attempts,
        acp_session_id: planner_session,
        trace: planner_trace,
    } = call;
    let planner_author = format!("planner:{planner_agent}");
    let planner_attempts_json =
        serde_json::to_value(&planner_attempts).unwrap_or_else(|_| json!([]));
    let response = match decision {
        PlannerDecision::Reply { text: reply, meta } => {
            record_event(
                state,
                "plan.decided",
                None,
                json!({
                    "decision": "reply",
                    "source": meta.source,
                    "agent_runtime": planner_runtime,
                    "agent": planner_agent,
                    "attempts": planner_attempts_json,
                    "acp_session_id": planner_session,
                    "trace_steps": planner_trace.len(),
                    "rationale": meta.rationale,
                    "assumptions": meta.assumptions,
                }),
            )
            .await;
            state
                .append_conversation_context(
                    &trigger.conversation_id,
                    context_board::make_entry(
                        &planner_author,
                        "reply",
                        None,
                        context_board::truncate(&reply, 1200),
                    ),
                )
                .await;
            send_new_feedback(
                state,
                &trigger.conversation_id,
                None,
                "reply",
                &reply,
                None,
                agent_user_id.as_deref(),
            )
            .await?;
            record_event(state, "trigger.reply", None, json!({"text": text})).await;
            TriggerResponse {
                accepted: true,
                intent: "reply".into(),
                root_work_item_id: None,
            }
        }
        PlannerDecision::Confirm {
            question,
            hints,
            meta,
        } => {
            record_event(
                state,
                "plan.decided",
                None,
                json!({
                    "decision": "confirm",
                    "source": meta.source,
                    "agent_runtime": planner_runtime,
                    "agent": planner_agent,
                    "attempts": planner_attempts_json,
                    "acp_session_id": planner_session,
                    "trace_steps": planner_trace.len(),
                    "rationale": meta.rationale,
                    "question": question,
                }),
            )
            .await;
            state
                .append_conversation_context(
                    &trigger.conversation_id,
                    context_board::make_entry(
                        &planner_author,
                        "confirm",
                        None,
                        context_board::truncate(
                            &format!("{question}（选项：{}）", hints.join(" / ")),
                            1200,
                        ),
                    ),
                )
                .await;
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
                agent_user_id.as_deref(),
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
        PlannerDecision::Plan { plan, meta } => {
            validate_plan(&plan).map_err(|e| format!("invalid plan: {e}"))?;
            // Fast path: planner decision=act is mapped to a single direct node
            // (`kind=act`, no DAG split) but keeps the same RootWork/ticket/audit flow.
            let direct_mode = plan.nodes.len() == 1 && plan.nodes[0].kind == "act";
            let plan_source = if plan.source.trim().is_empty() {
                meta.source.clone()
            } else {
                plan.source.clone()
            };
            let plan_rationale = if plan.rationale.trim().is_empty() {
                meta.rationale.clone()
            } else {
                plan.rationale.clone()
            };
            let plan_assumptions = if plan.assumptions.is_empty() {
                meta.assumptions.clone()
            } else {
                plan.assumptions.clone()
            };
            let plan_entry = context_board::make_entry(
                &planner_author,
                "plan",
                None,
                context_board::plan_summary(
                    &plan.title,
                    &plan_rationale,
                    plan.acceptance.as_str(),
                    plan.max_parallel,
                    &plan_assumptions,
                    &plan
                        .nodes
                        .iter()
                        .map(|n| (n.key.clone(), n.deps.clone()))
                        .collect::<Vec<_>>(),
                ),
            );

            record_event(
                state,
                "plan.decided",
                None,
                json!({
                    "decision": if direct_mode { "act" } else { "plan" },
                    "execution_mode": if direct_mode { "act" } else { "dag" },
                    "source": plan_source,
                    "agent_runtime": planner_runtime,
                    "agent": planner_agent,
                    "attempts": planner_attempts_json,
                    "acp_session_id": planner_session,
                    "trace_steps": planner_trace.len(),
                    "rationale": plan_rationale,
                    "assumptions": plan_assumptions,
                    "title": plan.title,
                    "acceptance": plan.acceptance.as_str(),
                    "max_parallel": plan.max_parallel,
                    "nodes": plan.nodes.iter().map(|n| json!({
                        "key": n.key,
                        "title": n.title,
                        "kind": n.kind,
                        "deps": n.deps,
                        "instruction_chars": n.instruction.chars().count(),
                    })).collect::<Vec<_>>(),
                }),
            )
            .await;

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
                    instruction: n.instruction.clone(),
                    kind: n.kind.clone(),
                    deps: n.deps.clone(),
                    agent: if let Some(agent) = pinned_agent.as_deref() {
                        Some(agent.to_string())
                    } else {
                        n.agent
                            .as_deref()
                            .filter(|a| {
                                state
                                    .catalog
                                    .workers()
                                    .iter()
                                    .any(|w| w.agent.eq_ignore_ascii_case(a))
                            })
                            .map(|a| a.to_ascii_lowercase())
                    },
                    ticket_code: None,
                    status: NodeStatus::Pending,
                    attempt: 0,
                    result: None,
                    last_error: None,
                    started_at: None,
                    finished_at: None,
                    duration_ms: None,
                })
                .collect();
            let node_count = nodes.len();
            let mut root = RootWork {
                id: root_id.clone(),
                title: plan.title.clone(),
                request_text: text.clone(),
                conversation_id: trigger.conversation_id.clone(),
                conversation_kind: trigger.conversation_kind.clone(),
                requester_id: trigger.requester_id.clone(),
                requester_name: trigger.requester_name.clone(),
                agent_user_id: agent_user_id.clone(),
                agent_instructions: agent_instructions.clone(),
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
                plan_source: plan_source.clone(),
                plan_rationale: Some(plan_rationale.clone()),
                plan_assumptions: plan_assumptions.clone(),
                ticket_code: None,
                card_message_id: None,
                delivery_message_id: None,
                bundle: None,
                revision_note: None,
                rejection_reason: None,
                shared_context: shared_context.clone(),
                attachments: trigger.attachments.clone(),
                pinned_agent: pinned_agent.clone(),
                experience_refs: planner_experience_refs.clone(),
                started_at: Some(now.clone()),
                finished_at: None,
                duration_ms: None,
                created_at: now.clone(),
                updated_at: now,
            };
            root.mark_started();
            // Root snapshot keeps the whole shared context, including this plan.
            context_board::push_limited(&mut root.shared_context, plan_entry.clone());
            // Materialize the DAG into the 工单 component (root ticket + child
            // task tickets + parent/blocks relations). Mandatory: untracked DAGs
            // are not scheduled.
            crate::workitems::materialize_plan(state, &mut root).await?;
            let root_ticket_code = root.ticket_code.clone();
            let work_card = root.work_card();
            {
                let mut roots = state.roots.write().await;
                roots.insert(root_id.clone(), root);
            }
            // Mirror the plan entry to the conversation board for the next
            // planner turns / human review.
            state
                .append_conversation_context(&trigger.conversation_id, plan_entry)
                .await;
            record_event(
                state,
                "root.created",
                Some(&root_id),
                json!({
                    "trigger_id": trigger.trigger_id,
                    "title": plan.title,
                    "acceptance": plan.acceptance.as_str(),
                    "nodes": node_count,
                    "execution_mode": if direct_mode { "act" } else { "dag" },
                    "plan_source": plan_source,
                    "ticket_code": root_ticket_code,
                }),
            )
            .await;

            let planner_label = format!("acp:{planner_agent}");
            let initial_text = if direct_mode {
                format!(
                    "收到需求，已由 planner agent（{planner_label}）判定为可直接执行（快速通道 act），正在调用 Agent worker 直接完成并回报结论（不拆 DAG；验收策略：{}）。",
                    plan.acceptance.as_str()
                )
            } else {
                format!(
                    "收到需求，已由 planner agent（{planner_label}）动态拆解为 {node_count} 个步骤并开始调度 Agent worker 执行（验收策略：{}，并行上限：{}）。",
                    plan.acceptance.as_str(),
                    plan.max_parallel
                )
            };
            let initial_text = match root_ticket_code.as_deref() {
                Some(code) if direct_mode => format!("{initial_text}\n已在工单组件创建工单 {code}。"),
                Some(code) => format!(
                    "{initial_text}\n已在工单组件创建根工单 {code} 与 {node_count} 个子工单（blocks 依赖边构成 DAG）。"
                ),
                None => initial_text,
            };
            let created_id = send_new_feedback(
                state,
                &trigger.conversation_id,
                Some(&root_id),
                "progress",
                &initial_text,
                Some(Card::Work(work_card)),
                agent_user_id.as_deref(),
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
                intent: if direct_mode { "act".into() } else { "plan".into() },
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
        "retry" => retry_failed_root(state, action).await,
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
        let mut captured_roots: HashMap<String, String> = HashMap::new();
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
            // Best-effort experience capture for terminal roots (also backfills
            // roots that finished before experience-service was available).
            crate::experience::sync_terminal_roots(&state, &mut captured_roots).await;
        }
    });
}

async fn run_root(state: &AppState, root_id: &str) -> Result<(), String> {
    let default_worker_instructions = state
        .catalog
        .default_worker_instructions(state.agents.default_agent());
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
        // Retrieve experience hints before taking the roots write lock (HTTP
        // retrieval must never block other roots).
        let dispatch_queries: Vec<(String, String)> = {
            let roots = state.roots.read().await;
            let Some(root) = roots.get(root_id) else {
                return Ok(());
            };
            dispatch
                .iter()
                .filter_map(|key| {
                    root.node(key).map(|n| {
                        (
                            key.clone(),
                            format!(
                                "{} {} {} {}",
                                n.title, n.kind, n.description, n.instruction
                            ),
                        )
                    })
                })
                .collect()
        };
        let mut node_experience: HashMap<String, (Option<String>, Vec<super_agent_contracts::ExperienceRef>)> =
            HashMap::new();
        for (key, query) in &dispatch_queries {
            let result = crate::experience::retrieve(state, query, "worker", Some(key.as_str())).await;
            node_experience.insert(key.clone(), result);
        }
        let worker_experience_refs: Vec<super_agent_contracts::ExperienceRef> = node_experience
            .values()
            .flat_map(|(_, refs)| refs.iter().cloned())
            .collect();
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
            let root_agent_instructions = root.agent_instructions.clone();
            root.ensure_lifecycle_timestamps();
            for key in &dispatch {
                let node = root
                    .nodes
                    .iter_mut()
                    .find(|n| &n.key == key)
                    .ok_or_else(|| format!("node {key} not found"))?;
                node.begin_attempt();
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
                let node_agent = node.agent.clone();
                let node_runtime = node_agent.as_deref().map(|a| format!("acp:{a}"));
                let node_instructions = node_runtime
                    .as_deref()
                    .and_then(|rt| state.catalog.worker_for_runtime(rt))
                    .and_then(|w| (!w.instructions.trim().is_empty()).then(|| w.instructions.clone()))
                    .or_else(|| default_worker_instructions.clone());
                let node_instructions = combine_instructions(
                    node_instructions.as_deref(),
                    root_agent_instructions.as_deref(),
                );
                requests.push(ExecuteRequest {
                    work_item_id: node.id.clone(),
                    root_work_item_id: root.id.clone(),
                    attempt: node.attempt,
                    key: node.key.clone(),
                    title: node.title.clone(),
                    kind: node.kind.clone(),
                    description: node.description.clone(),
                    instruction: node.instruction.clone(),
                    request_text: root.request_text.clone(),
                    conversation_kind: root.conversation_kind.clone(),
                    dependency_results: deps,
                    revision_note: root.revision_note.clone(),
                    runtime: node_runtime,
                    instructions: node_instructions,
                    shared_context: root.shared_context.clone(),
                    attachments: root.attachments.clone(),
                    pinned_agent: root.pinned_agent.clone(),
                    experience_context: node_experience
                        .get(key.as_str())
                        .and_then(|(ctx, _)| ctx.clone()),
                });
            }
            root.experience_refs.extend(worker_experience_refs.iter().cloned());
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
        for (_, node_id, attempt) in &started_events {
            crate::workitems::mark_running(state, root_id, node_id, *attempt).await;
        }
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
        let mut ticket_updates: Vec<(String, &'static str, Value)> = Vec::new();
        let mut context_updates: Vec<ContextEntry> = Vec::new();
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
                        context_updates.push(context_board::make_entry(
                            format!("worker:{key}"),
                            "node_result",
                            Some(&key),
                            context_board::node_result_text(
                                node.attempt,
                                &result.summary,
                                &result.artifacts,
                                &result.checks,
                            ),
                        ));
                        outcome_events.push(json!({
                            "kind": "node.completed",
                            "node_key": key,
                            "summary": result.summary,
                            "artifacts": result.artifacts.len(),
                        }));
                        ticket_updates.push((
                            node.id.clone(),
                            "mark_done",
                            json!({
                                "status": "done",
                                "attempt": node.attempt,
                                "result_summary": result.summary.clone(),
                                "artifacts": result.artifacts.clone(),
                                "checks": result.checks.clone(),
                            }),
                        ));
                        node.last_error = None;
                        node.finish_attempt(NodeStatus::Done);
                        node.result = Some(result);
                    }
                    Err(err) => {
                        let final_failure = node.attempt >= state.config.max_attempts;
                        context_updates.push(context_board::make_entry(
                            format!("worker:{key}"),
                            "node_failed",
                            Some(&key),
                            context_board::node_failed_text(node.attempt, final_failure, &err),
                        ));
                        node.last_error = Some(err.clone());
                        node.finish_attempt(if final_failure {
                            NodeStatus::Failed
                        } else {
                            NodeStatus::Pending
                        });
                        if final_failure {
                            ticket_updates.push((
                                node.id.clone(),
                                "mark_failed",
                                json!({
                                    "status": "failed",
                                    "attempt": node.attempt,
                                    "error": err.clone(),
                                }),
                            ));
                            outcome_events.push(json!({
                                "kind": "node.failed",
                                "node_key": key,
                                "attempt": node.attempt,
                                "error": err,
                            }));
                        } else {
                            retries_scheduled = true;
                            ticket_updates.push((
                                node.id.clone(),
                                "mark_retry",
                                json!({
                                    "status": "idle",
                                    "attempt": node.attempt,
                                    "error": err.clone(),
                                }),
                            ));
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
        for entry in context_updates {
            state.append_root_context(root_id, entry).await;
        }
        for (node_id, op, body) in ticket_updates {
            crate::workitems::apply_execution(state, root_id, &node_id, op, body).await;
        }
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

/// Execute one node through the Agent abstraction (`AgentJob::Worker`). Agent
/// selection/fallback is owned by `AgentRegistry`; this function records
/// fallback evidence and applies the work-quality gates (status / checks).
async fn execute_node(state: &AppState, req: ExecuteRequest) -> Result<NodeResult, String> {
    let job = AgentJob::Worker(req.clone());
    let execution = state
        .agents
        .execute(req.runtime.as_deref(), &job)
        .await
        .map_err(|err| err.to_string())?;
    let runtime_id = execution.agent.id.clone();
    let failed_attempts: Vec<AgentAttempt> = execution.failed_attempts().cloned().collect();
    let mut body = match execution.outcome {
        AgentOutcome::Worker(response) => response,
        AgentOutcome::Planner(_) => {
            return Err("agent returned a planner outcome for a worker job".into());
        }
    };

    // An Agent that failed before the one that answered is recorded as a
    // fallback: one event per failed Agent + leading trace steps.
    for failed in &failed_attempts {
        record_event(
            state,
            "agent.fallback",
            Some(&req.root_work_item_id),
            json!({
                "node_key": req.key,
                "attempt": req.attempt,
                "from": failed.agent_id,
                "to": runtime_id,
                "kind": failed.error_kind,
                "error": failed.error,
                "duration_ms": failed.duration_ms,
            }),
        )
        .await;
    }
    if !failed_attempts.is_empty() {
        let mut steps: Vec<ToolTraceStep> = failed_attempts
            .iter()
            .map(|failed| {
                let detail: String = failed
                    .error
                    .as_deref()
                    .unwrap_or("agent failed")
                    .chars()
                    .take(160)
                    .collect();
                ToolTraceStep {
                    tool: "agent.fallback".into(),
                    summary: format!(
                        "{} failed: {}; fell back to {runtime_id}",
                        failed.agent_id, detail
                    ),
                    ok: false,
                    duration_ms: failed.duration_ms,
                }
            })
            .collect();
        steps.append(&mut body.trace);
        body.trace = steps;
        body.usage.executor = format!("{}+fallback", body.usage.executor);
    }

    if body.status != "done" {
        return Err(body
            .error
            .unwrap_or_else(|| format!("worker agent returned status {}", body.status)));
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
                content_base64: artifact.content_base64,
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
        trace: body.trace,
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
    let mut acceptance_entry: Option<ContextEntry> = None;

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
            let direct_mode = root.nodes.len() == 1 && root.nodes[0].kind == "act";
            let mut artifacts: Vec<ArtifactMeta> = Vec::new();
            let mut checks: Vec<CheckResult> = Vec::new();
            let mut node_summaries: Vec<NodeSummary> = Vec::new();
            let mut deliverable_summary: Option<String> = None;
            for node in &root.nodes {
                if let Some(result) = &node.result {
                    // Same-named artifacts from a later (reworked) node replace earlier ones.
                    for artifact in &result.artifacts {
                        if let Some(pos) = artifacts.iter().position(|a| a.name == artifact.name) {
                            artifacts[pos] = artifact.clone();
                        } else {
                            artifacts.push(artifact.clone());
                        }
                    }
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
            if deliverable_summary.is_none() {
                // Custom LLM-planned DAGs may not use the conventional `doc` kind;
                // fall back to the last node that actually produced files, then to
                // the last node's summary (e.g. fast-path `act` nodes without files).
                deliverable_summary = root.nodes.iter().rev().find_map(|node| {
                    node.result.as_ref().and_then(|result| {
                        (!result.artifacts.is_empty() || direct_mode).then(|| result.summary.clone())
                    })
                });
            }
            if checks.is_empty() {
                checks.push(CheckResult {
                    name: "全部节点完成".into(),
                    passed: true,
                    detail: format!("{} 个节点均已完成并提交结果", root.nodes.len()),
                });
            }
            let summary = if direct_mode {
                deliverable_summary
                    .clone()
                    .unwrap_or_else(|| root.title.clone())
            } else {
                format!(
                    "{}{}共完成 {} 个节点，产出 {} 个交付产物。",
                    deliverable_summary.unwrap_or_else(|| root.title.clone()),
                    if root.revision_note.is_some() {
                        "（已按驳回意见修订）"
                    } else {
                        ""
                    },
                    root.nodes.len(),
                    artifacts.len()
                )
            };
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
                    root.mark_finished();
                    acceptance_entry = Some(context_board::make_entry(
                        "system",
                        "acceptance",
                        None,
                        format!(
                            "验收策略 auto：{} 个节点完成，系统自动接受交付并关闭任务。",
                            root.nodes.len()
                        ),
                    ));
                }
                AcceptancePolicy::Rule => {
                    root.state = RootState::Closed;
                    root.acceptance_state = AcceptanceState::Accepted;
                    root.acceptance_by = Some("bfa:rule:checks-passed".into());
                    root.mark_finished();
                    acceptance_entry = Some(context_board::make_entry(
                        "system",
                        "acceptance",
                        None,
                        format!(
                            "验收策略 rule：{} 个节点完成且全部检查通过，系统按规则接受交付并关闭任务。",
                            root.nodes.len()
                        ),
                    ));
                }
            }
            root.updated_at = now_iso();
            let kind = if root.state == RootState::Verifying {
                "verify_ready"
            } else {
                "delivery_bundle"
            };
            let text = if direct_mode && root.state == RootState::Closed {
                summary.clone()
            } else {
                root.delivery_summary()
            };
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
    crate::workitems::sync_root(state, root_id).await;
    if let Some(entry) = acceptance_entry {
        state.append_root_context(root_id, entry).await;
    }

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
            let agent_user_id = agent_user_for_root(state, root_id).await;
            let _ = send_new_feedback(
                state,
                &conversation_id,
                Some(root_id),
                "error",
                &format!("任务「{title}」执行失败：{reason}。\n你可以调整需求后重新发起；旧任务记录保留为只读。"),
                None,
                agent_user_id.as_deref(),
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
        root.mark_finished();
        (
            root.conversation_id.clone(),
            root.card_message_id.clone(),
            root.work_card(),
            root.title.clone(),
        )
    };
    state.persist_roots().await;
    crate::workitems::sync_root(state, root_id).await;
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
    let agent_user_id = agent_user_for_root(state, root_id).await;
    let _ = send_new_feedback(
        state,
        &conversation_id,
        Some(root_id),
        "error",
        &format!("任务「{title}」执行失败：{reason}"),
        None,
        agent_user_id.as_deref(),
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
        root.mark_finished();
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
    crate::workitems::sync_root(state, &root_id).await;
    state
        .append_root_context(
            &root_id,
            context_board::make_entry(
                format!("human:{}", action.user_id),
                "acceptance",
                None,
                format!("{} 人工接受交付，任务关闭。", action.user_name),
            ),
        )
        .await;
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
        let agent_user_id = agent_user_for_root(state, &root_id).await;
        let text = "已接受交付，任务关闭，产物已归档可下载。";
        if let Some(msg_id) = delivery_msg.as_deref() {
            let fb = AgentFeedback {
                conversation_id: conv.clone(),
                message_id: Some(msg_id.to_string()),
                root_work_item_id: Some(root_id.clone()),
                kind: "delivery_bundle".into(),
                text: text.into(),
                card: Some(card.clone()),
                agent_user_id,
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
    let (
        conv,
        work_msg,
        delivery_msg,
        work_card,
        rejected_delivery_card,
        root_id,
        reset_ticket_ids,
    ) = {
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
        root.mark_started();
        // Re-run every node that produced artifacts, every verification node,
        // and all their descendants. Pure analysis/research nodes without
        // artifacts stay valid because the DAG edges never change.
        let mut reset: std::collections::HashSet<String> = root
            .nodes
            .iter()
            .filter(|n| {
                matches!(
                    n.kind.as_str(),
                    "draft" | "produce" | "doc" | "verify" | "test" | "review"
                ) || n.result.as_ref().is_some_and(|r| !r.artifacts.is_empty())
            })
            .map(|n| n.key.clone())
            .collect();
        loop {
            let mut changed = false;
            for node in &root.nodes {
                if !reset.contains(&node.key) && node.deps.iter().any(|dep| reset.contains(dep)) {
                    reset.insert(node.key.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut reset_ticket_ids: Vec<String> = Vec::new();
        for node in &mut root.nodes {
            if reset.contains(&node.key) {
                reset_ticket_ids.push(node.id.clone());
                node.status = NodeStatus::Pending;
                node.result = None;
                node.attempt = 0;
                node.last_error = None;
                node.started_at = None;
                node.finished_at = None;
                node.duration_ms = None;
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
            reset_ticket_ids,
        )
    };
    state.persist_roots().await;
    crate::workitems::sync_root(state, &root_id).await;
    state
        .append_root_context(
            &root_id,
            context_board::make_entry(
                format!("human:{}", action.user_id),
                "rejection",
                None,
                format!("{} 驳回交付并要求返工：{reason}", action.user_name),
            ),
        )
        .await;
    for ticket_id in &reset_ticket_ids {
        crate::workitems::reset_node(state, &root_id, ticket_id).await;
    }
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
            agent_user_id: agent_user_for_root(state, &root_id).await,
        };
        let _ = send_feedback(state, &fb).await;
    }
    ensure_root_running(state, &root_id).await;
    Ok(ActionResult {
        ok: true,
        message: "已驳回并开始返工".into(),
    })
}

/// Manually retry a failed root: reset failed nodes to pending (attempt=0) and
/// let the scheduler re-run them. Automatic node retries (`ORCH_MAX_ATTEMPTS`)
/// happen before a root ever reaches `failed`.
async fn retry_failed_root(state: &AppState, action: AgentAction) -> Result<ActionResult, String> {
    let (conv, work_msg, work_card, root_id, reset_ticket_ids) = {
        let mut roots = state.roots.write().await;
        let root = roots
            .get_mut(&action.root_work_item_id)
            .ok_or_else(|| "task not found".to_string())?;
        if root.state != RootState::Failed {
            return Err("只有失败的任务可以重试".into());
        }
        root.state = RootState::Running;
        root.acceptance_state = AcceptanceState::NotRequired;
        root.mark_started();
        let mut reset_ids = Vec::new();
        for node in &mut root.nodes {
            if node.status == NodeStatus::Failed {
                reset_ids.push(node.id.clone());
                node.status = NodeStatus::Pending;
                node.result = None;
                node.attempt = 0;
                node.last_error = None;
                node.started_at = None;
                node.finished_at = None;
                node.duration_ms = None;
            }
        }
        (
            root.conversation_id.clone(),
            root.card_message_id.clone(),
            root.work_card(),
            root.id.clone(),
            reset_ids,
        )
    };
    state.persist_roots().await;
    crate::workitems::sync_root(state, &root_id).await;
    state
        .append_root_context(
            &root_id,
            context_board::make_entry(
                format!("human:{}", action.user_id),
                "retry",
                None,
                format!("{} 触发失败任务重试。", action.user_name),
            ),
        )
        .await;
    for ticket_id in &reset_ticket_ids {
        crate::workitems::reset_node(state, &root_id, ticket_id).await;
    }
    record_event(
        state,
        "root.retried",
        Some(&root_id),
        json!({
            "user_id": action.user_id,
            "user_name": action.user_name,
            "reset_nodes": reset_ticket_ids.len()
        }),
    )
    .await;
    push_progress(
        state,
        &root_id,
        &conv,
        work_msg.as_deref(),
        "已触发重试，重新调度失败节点。",
        Card::Work(work_card),
    )
    .await;
    ensure_root_running(state, &root_id).await;
    Ok(ActionResult {
        ok: true,
        message: "已触发重试".into(),
    })
}

async fn cancel_root(state: &AppState, action: AgentAction) -> Result<ActionResult, String> {
    let (conv, work_msg, work_card, title, root_id, cancelled_tickets) = {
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
        root.mark_finished();
        let now = now_iso();
        let mut cancelled_tickets: Vec<(String, u32)> = Vec::new();
        for node in &mut root.nodes {
            if matches!(node.status, NodeStatus::Pending | NodeStatus::Running) {
                node.status = NodeStatus::Cancelled;
                node.finished_at = Some(now.clone());
                if node.duration_ms.is_none() {
                    node.duration_ms = Some(crate::domain::duration_between_ms(
                        node.started_at.as_deref(),
                        Some(now.as_str()),
                    ));
                }
                cancelled_tickets.push((node.id.clone(), node.attempt));
            }
        }
        (
            root.conversation_id.clone(),
            root.card_message_id.clone(),
            root.work_card(),
            root.title.clone(),
            root.id.clone(),
            cancelled_tickets,
        )
    };
    state.persist_roots().await;
    crate::workitems::sync_root(state, &root_id).await;
    state
        .append_root_context(
            &root_id,
            context_board::make_entry(
                format!("human:{}", action.user_id),
                "cancel",
                None,
                format!("{} 取消任务。", action.user_name),
            ),
        )
        .await;
    for (ticket_id, attempt) in &cancelled_tickets {
        crate::workitems::mark_cancelled(
            state,
            &root_id,
            ticket_id,
            *attempt,
            Some("root cancelled".into()),
        )
        .await;
    }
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
    let agent_user_id = agent_user_for_root(state, &root_id).await;
    let _ = send_new_feedback(
        state,
        &conv,
        Some(&root_id),
        "error",
        &format!(
            "任务「{title}」已取消。旧 DAG 只读归档；如需调整范围或验收标准，请重新发起新任务。"
        ),
        None,
        agent_user_id.as_deref(),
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

async fn agent_user_for_root(state: &AppState, root_id: &str) -> Option<String> {
    state
        .roots
        .read()
        .await
        .get(root_id)
        .and_then(|r| r.agent_user_id.clone())
}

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
    agent_user_id: Option<&str>,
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
            agent_user_id: agent_user_id.map(str::to_string),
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
    let agent_user_id = agent_user_for_root(state, root_id).await;
    let fb = AgentFeedback {
        conversation_id: conversation_id.to_string(),
        message_id: card_message_id.map(str::to_string),
        root_work_item_id: Some(root_id.to_string()),
        kind: "progress".into(),
        text: text.into(),
        card: Some(card.clone()),
        agent_user_id,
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
    let agent_user_id = agent_user_for_root(state, root_id).await;
    let message_id = if let Some(existing) = delivery_message_id {
        let fb = AgentFeedback {
            conversation_id: conversation_id.to_string(),
            message_id: Some(existing),
            root_work_item_id: Some(root_id.to_string()),
            kind: kind.into(),
            text: text.into(),
            card: delivery_card.clone(),
            agent_user_id: agent_user_id.clone(),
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
                    agent_user_id.as_deref(),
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
            agent_user_id.as_deref(),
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

#[cfg(test)]
mod persona_tests {
    use super::combine_instructions;

    #[test]
    fn combines_base_instructions_and_im_agent_persona() {
        assert_eq!(combine_instructions(None, None), None);
        assert_eq!(combine_instructions(Some("  "), Some("")), None);
        assert_eq!(
            combine_instructions(Some("基础规则"), None).as_deref(),
            Some("基础规则")
        );
        assert_eq!(
            combine_instructions(None, Some("先给结论")).as_deref(),
            Some("先给结论")
        );
        assert_eq!(
            combine_instructions(Some("基础规则"), Some("先给结论")).as_deref(),
            Some("基础规则\n\n## IM Agent 人设\n先给结论")
        );
    }
}
