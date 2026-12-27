//! Shared context board helpers: planner, workers and humans write entries
//! that are persisted by the orchestrator (`contexts.json` + per-root
//! snapshots) and injected by the gateway into agent prompts and
//! `AGENT_CONTEXT.md` (via the `agent-context` abstraction layer).

use std::collections::HashMap;

use super_agent_contracts::{ArtifactMeta, CheckResult, ContextEntry, now_iso};

use crate::domain::{RootWork, NodeStatus};

/// Maximum entries kept per conversation and per root snapshot. Prompts stay
/// bounded while preserving recent decisions, results and human feedback.
pub const MAX_CONTEXT_ENTRIES: usize = 40;

pub fn make_entry(
    author: impl Into<String>,
    kind: &str,
    node_key: Option<&str>,
    text: impl Into<String>,
) -> ContextEntry {
    ContextEntry {
        at: now_iso(),
        author: author.into(),
        kind: kind.into(),
        node_key: node_key.map(str::to_string),
        text: text.into(),
    }
}

/// Append an entry and keep only the newest `MAX_CONTEXT_ENTRIES`.
pub fn push_limited(list: &mut Vec<ContextEntry>, entry: ContextEntry) {
    list.push(entry);
    if list.len() > MAX_CONTEXT_ENTRIES {
        let excess = list.len() - MAX_CONTEXT_ENTRIES;
        list.drain(0..excess);
    }
}

/// Human-readable plan summary stored in the shared context board.
pub fn plan_summary(
    title: &str,
    rationale: &str,
    acceptance: &str,
    max_parallel: u32,
    assumptions: &[String],
    nodes: &[(String, Vec<String>)],
) -> String {
    let nodes_text = nodes
        .iter()
        .map(|(key, deps)| {
            if deps.is_empty() {
                key.clone()
            } else {
                format!("{key}<-{}", deps.join("+"))
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "plan: {title} | acceptance: {acceptance} | max_parallel: {max_parallel} | rationale: {rationale} | assumptions: {} | nodes: [{nodes_text}]",
        if assumptions.is_empty() {
            "无".to_string()
        } else {
            assumptions.join("; ")
        }
    )
}

pub fn node_result_text(
    attempt: u32,
    summary: &str,
    artifacts: &[ArtifactMeta],
    checks: &[CheckResult],
) -> String {
    let files = artifacts
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let passed = checks.iter().filter(|c| c.passed).count();
    format!(
        "attempt {attempt}: {summary} | artifacts: [{}] | checks: {passed}/{} passed",
        if files.is_empty() {
            "无".into()
        } else {
            files
        },
        checks.len()
    )
}

pub fn node_failed_text(attempt: u32, final_failure: bool, error: &str) -> String {
    if final_failure {
        format!("attempt {attempt} failed permanently: {error}")
    } else {
        format!("attempt {attempt} failed, retry scheduled: {error}")
    }
}

/// Reconstruct shared-context entries of one task from its persisted `RootWork`
/// record (`roots.json`), used when `contexts.json` is missing or incomplete.
pub fn recovered_entries_for_root(root: &RootWork) -> Vec<ContextEntry> {
    let mut out: Vec<ContextEntry> = root.shared_context.clone();
    let push_missing = |entry: ContextEntry, out: &mut Vec<ContextEntry>| {
        if !out
            .iter()
            .any(|existing| existing.kind == entry.kind && existing.text == entry.text)
        {
            out.push(entry);
        }
    };
    let request_text = format!("{}: {}", root.requester_name, root.request_text);
    push_missing(
        ContextEntry {
            at: root.created_at.clone(),
            author: "human".into(),
            kind: "request".into(),
            node_key: None,
            text: truncate(&request_text, 1200),
        },
        &mut out,
    );
    let agent = root
        .plan_source
        .strip_prefix("acp:")
        .unwrap_or("opencode");
    let rationale = root.plan_rationale.clone().unwrap_or_default();
    let plan_text = plan_summary(
        &root.title,
        &rationale,
        root.acceptance.as_str(),
        root.max_parallel.max(1),
        &root.plan_assumptions,
        &root
            .nodes
            .iter()
            .map(|node| (node.key.clone(), node.deps.clone()))
            .collect::<Vec<_>>(),
    );
    push_missing(
        ContextEntry {
            at: root.created_at.clone(),
            author: format!("planner:{agent}"),
            kind: "plan".into(),
            node_key: None,
            text: plan_text,
        },
        &mut out,
    );
    for node in &root.nodes {
        if let Some(result) = &node.result {
            push_missing(
                ContextEntry {
                    at: node
                        .finished_at
                        .clone()
                        .unwrap_or_else(|| root.updated_at.clone()),
                    author: format!("worker:{}", node.key),
                    kind: "node_result".into(),
                    node_key: Some(node.key.clone()),
                    text: node_result_text(
                        node.attempt,
                        &result.summary,
                        &result.artifacts,
                        &result.checks,
                    ),
                },
                &mut out,
            );
        } else if node.status == NodeStatus::Failed {
            let err = node
                .last_error
                .clone()
                .unwrap_or_else(|| "failed".to_string());
            push_missing(
                ContextEntry {
                    at: node
                        .finished_at
                        .clone()
                        .unwrap_or_else(|| root.updated_at.clone()),
                    author: format!("worker:{}", node.key),
                    kind: "node_failed".into(),
                    node_key: Some(node.key.clone()),
                    text: node_failed_text(node.attempt, true, &err),
                },
                &mut out,
            );
        }
    }
    out
}

/// Merge task-record entries recovered from `roots.json` into the per-conversation
/// context boards; dedupe by `(kind, text)`, keep chronological order and the
/// newest `MAX_CONTEXT_ENTRIES`. Returns true when any board changed.
pub fn merge_recovered_context(
    roots: &[RootWork],
    contexts: &mut HashMap<String, Vec<ContextEntry>>,
) -> bool {
    let mut changed = false;
    for root in roots {
        let recovered = recovered_entries_for_root(root);
        let list = contexts.entry(root.conversation_id.clone()).or_default();
        let mut root_changed = false;
        for entry in recovered {
            if !list
                .iter()
                .any(|existing| existing.kind == entry.kind && existing.text == entry.text)
            {
                list.push(entry);
                root_changed = true;
                changed = true;
            }
        }
        if root_changed {
            list.sort_by(|a, b| a.at.cmp(&b.at));
            if list.len() > MAX_CONTEXT_ENTRIES {
                let excess = list.len() - MAX_CONTEXT_ENTRIES;
                list.drain(0..excess);
            }
        }
    }
    changed
}

pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_helpers_build_plan_result_and_limited_context() {
        let entry = make_entry("human", "request", None, "build a todo app");
        assert_eq!(entry.author, "human");
        assert_eq!(entry.kind, "request");
        assert!(entry.node_key.is_none());
        assert!(!entry.at.is_empty());

        let summary = plan_summary(
            "TodoList",
            "full stack",
            "auto",
            2,
            &["Node.js".into()],
            &[
                ("build".into(), vec![]),
                ("verify".into(), vec!["build".into()]),
            ],
        );
        assert!(summary.contains("acceptance: auto"));
        assert!(summary.contains("build, verify<-build"));
        assert!(summary.contains("assumptions: Node.js"));

        let text = node_result_text(1, "done", &[], &[]);
        assert!(text.contains("artifacts: [无]"));
        assert!(text.contains("checks: 0/0"));
        assert!(node_failed_text(1, false, "timeout").contains("retry scheduled"));
        assert!(node_failed_text(2, true, "bad").contains("permanently"));

        let mut list = Vec::new();
        for i in 0..(MAX_CONTEXT_ENTRIES + 3) {
            push_limited(
                &mut list,
                make_entry("system", "request", None, format!("e{i}")),
            );
        }
        assert_eq!(list.len(), MAX_CONTEXT_ENTRIES);
        assert!(list.first().unwrap().text.ends_with("e3"));
        assert_eq!(
            list.last().unwrap().text,
            format!("e{}", MAX_CONTEXT_ENTRIES + 2)
        );
        assert_eq!(truncate("abcdef", 3), "abc…");
        assert_eq!(truncate("abc", 3), "abc");
    }
}
