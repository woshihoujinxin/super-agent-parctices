//! Native context adapters for opencode, Codex, DSH and the deterministic mock
//! agent. Each adapter implements the [`ContextAdapter`] SPI and keeps all
//! format-specific details local to its agent kind.

use std::{
    fs,
    path::{Path, PathBuf},
};

use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    CanonicalMessage, CanonicalTranscript, ContextAdapter, ContextError, ContextErrorKind,
    EncodeTarget, EncodedFile, SessionHint, SessionRef, collect_files_newest, env_root, home_dir,
    ms_to_rfc3339, now_ms, read_maybe_compressed, truncate_chars, workspace_matches,
};

// ===========================================================================
// opencode: ~/.local/share/opencode/storage/{session,message,part}
// ===========================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
struct OpenCodeTime {
    #[serde(default)]
    created: Option<i64>,
    #[serde(default)]
    updated: Option<i64>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
struct OpenCodeSessionMeta {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    directory: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    time: OpenCodeTime,
}

pub struct OpenCodeAdapter {
    root: PathBuf,
}

impl OpenCodeAdapter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        Self::new(env_root("OPENCODE_STORAGE_DIR", || {
            home_dir().map(|h| h.join(".local/share/opencode/storage"))
        }))
    }

    fn read_meta(&self, path: &Path) -> Result<OpenCodeSessionMeta, ContextError> {
        let text = fs::read_to_string(path).map_err(|e| {
            ContextError::io(format!(
                "read opencode session {} failed: {e}",
                path.display()
            ))
        })?;
        serde_json::from_str(&text).map_err(|e| {
            ContextError::format(format!(
                "invalid opencode session meta {}: {e}",
                path.display()
            ))
        })
    }
}

impl ContextAdapter for OpenCodeAdapter {
    fn agent(&self) -> &'static str {
        "opencode"
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn locate(&self, hint: &SessionHint) -> Result<Option<SessionRef>, ContextError> {
        let files = collect_files_newest(&self.root.join("session"), 400);
        for path in files {
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(meta) = self.read_meta(&path) else {
                continue;
            };
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let id = meta.id.clone().unwrap_or_else(|| stem.to_string());
            if let Some(want_id) = hint.session_id.as_deref()
                && !want_id.is_empty()
                && id != want_id
                && stem != want_id
            {
                continue;
            }
            let directory = meta.directory.clone();
            if let Some(want_ws) = hint.workspace.as_deref()
                && !want_ws.is_empty()
                && !directory
                    .as_deref()
                    .is_some_and(|d| workspace_matches(d, want_ws))
            {
                continue;
            }
            return Ok(Some(SessionRef {
                agent: "opencode".into(),
                path,
                session_id: Some(id),
                workspace: directory,
            }));
        }
        Ok(None)
    }

    fn read(&self, session: &SessionRef) -> Result<CanonicalTranscript, ContextError> {
        let meta = self.read_meta(&session.path)?;
        let sid = session
            .session_id
            .clone()
            .or(meta.id.clone())
            .ok_or_else(|| ContextError::format("opencode session has no id"))?;
        let mut messages = Vec::new();
        let mut msg_files: Vec<(i64, String, PathBuf)> = Vec::new();
        let message_dir = self.root.join("message").join(&sid);
        if let Ok(entries) = fs::read_dir(&message_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                let created = value
                    .get("time")
                    .and_then(|t| t.get("created"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let id = value
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                msg_files.push((created, id, path));
            }
        }
        msg_files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (created, mid, path) in msg_files {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let mid = value
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or(mid);
            let role = value
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("assistant");
            let role = if role == "user" { "user" } else { "assistant" };
            let mut parts = Vec::new();
            let mut part_files: Vec<PathBuf> = Vec::new();
            if let Ok(entries) = fs::read_dir(self.root.join("part").join(&mid)) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("json") {
                        part_files.push(p);
                    }
                }
            }
            part_files.sort();
            for part in part_files {
                let Ok(text) = fs::read_to_string(&part) else {
                    continue;
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if value.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(chunk) = value.get("text").and_then(Value::as_str)
                    && !chunk.trim().is_empty()
                {
                    parts.push(chunk.trim().to_string());
                }
            }
            if parts.is_empty() {
                continue;
            }
            messages.push(CanonicalMessage {
                role: role.into(),
                author: if role == "user" {
                    "user".into()
                } else {
                    "opencode".into()
                },
                text: parts.join("\n"),
                at: ms_to_rfc3339(created),
            });
        }
        Ok(CanonicalTranscript {
            source_agent: "opencode".into(),
            session_id: sid,
            workspace: meta.directory.or_else(|| session.workspace.clone()),
            messages,
        })
    }

    fn encode(
        &self,
        transcript: &CanonicalTranscript,
        target: &EncodeTarget,
    ) -> Result<Vec<EncodedFile>, ContextError> {
        let sid = safe_component(&target.session_id);
        let base = now_ms();
        let workspace = target.workspace.clone().unwrap_or_else(|| ".".into());
        let mut files = Vec::new();
        let meta = json!({
            "id": sid,
            "slug": format!("imported-{sid}"),
            "projectID": "imported",
            "directory": workspace,
            "title": format!("Imported context ({})", transcript.source_agent),
            "time": {"created": base, "updated": base + transcript.messages.len() as i64},
            "summary": {"additions": 0, "deletions": 0, "files": 0}
        });
        files.push(EncodedFile {
            relative_path: PathBuf::from("session")
                .join("imported")
                .join(format!("{sid}.json")),
            content: serde_json::to_vec_pretty(&meta)
                .map_err(|e| ContextError::format(format!("encode opencode session: {e}")))?,
        });
        for (idx, msg) in transcript.messages.iter().enumerate() {
            let at = base + idx as i64;
            let mid = format!("msg_import_{}_{idx}", safe_component(&sid));
            let pid = format!("prt_import_{}_{idx}", safe_component(&sid));
            let role = if msg.role == "assistant" {
                "assistant"
            } else {
                "user"
            };
            let msg_json = json!({
                "id": mid,
                "sessionID": sid,
                "role": role,
                "time": {"created": at},
                "agent": "imported",
                "summary": {"title": truncate_chars(&msg.text.split_whitespace().collect::<Vec<_>>().join(" "), 60)}
            });
            let part_json = json!({
                "id": pid,
                "sessionID": sid,
                "messageID": mid,
                "type": "text",
                "text": msg.text
            });
            files.push(EncodedFile {
                relative_path: PathBuf::from("message")
                    .join(&sid)
                    .join(format!("{mid}.json")),
                content: serde_json::to_vec_pretty(&msg_json)
                    .map_err(|e| ContextError::format(format!("encode opencode message: {e}")))?,
            });
            files.push(EncodedFile {
                relative_path: PathBuf::from("part").join(&mid).join(format!("{pid}.json")),
                content: serde_json::to_vec_pretty(&part_json)
                    .map_err(|e| ContextError::format(format!("encode opencode part: {e}")))?,
            });
        }
        Ok(files)
    }
}

// ===========================================================================
// Codex: ~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl[.zst]
// ===========================================================================

pub struct CodexAdapter {
    root: PathBuf,
}

impl CodexAdapter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        Self::new(env_root("CODEX_SESSIONS_DIR", || {
            home_dir().map(|h| h.join(".codex/sessions"))
        }))
    }

    fn parse_meta(first_line: &str) -> Option<(Option<String>, Option<String>)> {
        let value: Value = serde_json::from_str(first_line).ok()?;
        if value.get("type").and_then(Value::as_str) == Some("session_meta") {
            let payload = value.get("payload")?;
            let id = payload
                .get("session_id")
                .or_else(|| payload.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let cwd = payload
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_string);
            return Some((id, cwd));
        }
        None
    }
}

impl ContextAdapter for CodexAdapter {
    fn agent(&self) -> &'static str {
        "codex"
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn locate(&self, hint: &SessionHint) -> Result<Option<SessionRef>, ContextError> {
        let files = collect_files_newest(&self.root, 60);
        for path in files {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !name.starts_with("rollout-")
                || !(name.ends_with(".jsonl")
                    || name.ends_with(".jsonl.zst")
                    || name.ends_with(".jsonl.zstd"))
            {
                continue;
            }
            if let Some(want) = hint.session_id.as_deref()
                && !want.is_empty()
                && !name.contains(want)
            {
                continue;
            }
            let Ok(text) = read_maybe_compressed(&path) else {
                continue;
            };
            let Some(first) = text.lines().next() else {
                continue;
            };
            let Some((id, cwd)) = Self::parse_meta(first) else {
                continue;
            };
            if let Some(want) = hint.session_id.as_deref()
                && !want.is_empty()
                && id.as_deref() != Some(want)
            {
                continue;
            }
            if let Some(want_ws) = hint.workspace.as_deref()
                && !want_ws.is_empty()
                && !cwd
                    .as_deref()
                    .is_some_and(|c| workspace_matches(c, want_ws))
            {
                continue;
            }
            return Ok(Some(SessionRef {
                agent: "codex".into(),
                path,
                session_id: id,
                workspace: cwd,
            }));
        }
        Ok(None)
    }

    fn read(&self, session: &SessionRef) -> Result<CanonicalTranscript, ContextError> {
        let text = read_maybe_compressed(&session.path)?;
        let mut sid = session.session_id.clone().unwrap_or_default();
        let mut workspace = session.workspace.clone();
        let mut messages = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if value.get("type").and_then(Value::as_str) == Some("session_meta") {
                if let Some((id, cwd)) = Self::parse_meta(line) {
                    if let Some(id) = id {
                        sid = id;
                    }
                    if let Some(cwd) = cwd {
                        workspace = Some(cwd);
                    }
                }
                continue;
            }
            let at = value
                .get("timestamp")
                .and_then(Value::as_str)
                .map(str::to_string);
            // Canonical Codex rollout: response_item payload.type == "message".
            if value.get("type").and_then(Value::as_str) == Some("response_item")
                && let Some(payload) = value.get("payload")
                && payload.get("type").and_then(Value::as_str) == Some("message")
            {
                let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                if role != "user" && role != "assistant" {
                    continue;
                }
                let content = payload
                    .get("content")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
                                if matches!(ty, "input_text" | "output_text" | "text") {
                                    item.get("text").and_then(Value::as_str)
                                } else {
                                    None
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                let content = content.trim();
                if content.is_empty() {
                    continue;
                }
                messages.push(CanonicalMessage {
                    role: role.into(),
                    author: if role == "user" {
                        "user".into()
                    } else {
                        "codex".into()
                    },
                    text: content.to_string(),
                    at,
                });
            }
        }
        Ok(CanonicalTranscript {
            source_agent: "codex".into(),
            session_id: sid,
            workspace,
            messages,
        })
    }

    fn encode(
        &self,
        transcript: &CanonicalTranscript,
        target: &EncodeTarget,
    ) -> Result<Vec<EncodedFile>, ContextError> {
        let sid = safe_component(&target.session_id);
        let now = Utc::now();
        let now_iso_str = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut lines = Vec::new();
        lines.push(
            json!({
                "timestamp": now_iso_str,
                "type": "session_meta",
                "payload": {
                    "session_id": sid,
                    "id": sid,
                    "timestamp": now_iso_str,
                    "cwd": target.workspace.clone().unwrap_or_else(|| ".".into()),
                    "originator": "super-agent-agent-context"
                }
            })
            .to_string(),
        );
        for (idx, msg) in transcript.messages.iter().enumerate() {
            let role = if msg.role == "assistant" {
                "assistant"
            } else {
                "user"
            };
            let text_type = if role == "user" {
                "input_text"
            } else {
                "output_text"
            };
            let at = (now + chrono::Duration::seconds(idx as i64))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            lines.push(
                json!({
                    "timestamp": at,
                    "type": "response_item",
                    "payload": {
                        "type": "message",
                        "role": role,
                        "content": [{"type": text_type, "text": msg.text}]
                    }
                })
                .to_string(),
            );
        }
        let stamp = now.format("%Y-%m-%dT%H-%M-%S").to_string();
        let rel = PathBuf::from(now.format("%Y").to_string())
            .join(now.format("%m").to_string())
            .join(now.format("%d").to_string())
            .join(format!("rollout-{stamp}-{sid}.jsonl"));
        let mut content = lines.join("\n");
        content.push('\n');
        Ok(vec![EncodedFile {
            relative_path: rel,
            content: content.into_bytes(),
        }])
    }
}

// ===========================================================================
// DSH: ~/.dsh/sessions/<encoded-cwd>/<session-id>/session.v4.jsonl[.zstd]
// ===========================================================================

pub struct DshAdapter {
    root: PathBuf,
}

impl DshAdapter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        Self::new(env_root("DSH_SESSIONS_DIR", || {
            home_dir().map(|h| h.join(".dsh/sessions"))
        }))
    }

    fn parse_header(line: &str) -> Option<(Option<String>, Option<String>)> {
        let value: Value = serde_json::from_str(line).ok()?;
        if value.get("type").and_then(Value::as_str) != Some("session") {
            return None;
        }
        Some((
            value.get("id").and_then(Value::as_str).map(str::to_string),
            value.get("cwd").and_then(Value::as_str).map(str::to_string),
        ))
    }

    fn candidate_files(&self, hint: &SessionHint) -> Vec<PathBuf> {
        if let Some(ws) = hint.workspace.as_deref()
            && !ws.trim().is_empty()
        {
            let dir = self.root.join(dsh_project_dir(ws));
            let files = collect_files_newest(&dir, 40);
            if !files.is_empty() {
                return files;
            }
        }
        collect_files_newest(&self.root, 40)
    }
}

impl ContextAdapter for DshAdapter {
    fn agent(&self) -> &'static str {
        "dsh"
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn locate(&self, hint: &SessionHint) -> Result<Option<SessionRef>, ContextError> {
        for path in self.candidate_files(hint) {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !(name == "session.v4.jsonl"
                || name == "session.v4.jsonl.zstd"
                || name == "session.v4.jsonl.zst")
            {
                continue;
            }
            let dir_name = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if let Some(want) = hint.session_id.as_deref()
                && !want.is_empty()
                && dir_name != want
                && !name.contains(want)
            {
                // The header may still carry the id; verify below before skipping.
                let Ok(text) = read_maybe_compressed(&path) else {
                    continue;
                };
                let Some(first) = text.lines().next() else {
                    continue;
                };
                if Self::parse_header(first).and_then(|(id, _)| id).as_deref() != Some(want) {
                    continue;
                }
            }
            let Ok(text) = read_maybe_compressed(&path) else {
                continue;
            };
            let Some(first) = text.lines().next() else {
                continue;
            };
            let Some((id, cwd)) = Self::parse_header(first) else {
                continue;
            };
            if let Some(want) = hint.session_id.as_deref()
                && !want.is_empty()
                && id.as_deref() != Some(want)
            {
                continue;
            }
            if let Some(want_ws) = hint.workspace.as_deref()
                && !want_ws.is_empty()
                && !cwd
                    .as_deref()
                    .is_some_and(|c| workspace_matches(c, want_ws))
            {
                continue;
            }
            return Ok(Some(SessionRef {
                agent: "dsh".into(),
                path,
                session_id: id,
                workspace: cwd,
            }));
        }
        Ok(None)
    }

    fn read(&self, session: &SessionRef) -> Result<CanonicalTranscript, ContextError> {
        let text = read_maybe_compressed(&session.path)?;
        let mut sid = session.session_id.clone().unwrap_or_default();
        let mut workspace = session.workspace.clone();
        let mut messages = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let ty = value.get("type").and_then(Value::as_str).unwrap_or("");
            let data = value.get("data");
            match ty {
                "session" => {
                    if let Some((id, cwd)) = Self::parse_header(line) {
                        if let Some(id) = id {
                            sid = id;
                        }
                        if let Some(cwd) = cwd {
                            workspace = Some(cwd);
                        }
                    }
                }
                "user/message" => {
                    let text = extract_dsh_content(data.and_then(|d| d.get("content")), false);
                    if !text.is_empty() {
                        messages.push(CanonicalMessage {
                            role: "user".into(),
                            author: "user".into(),
                            text,
                            at: None,
                        });
                    }
                }
                "assistant/message" => {
                    let content = data
                        .and_then(|d| d.get("message"))
                        .and_then(|m| m.get("content"));
                    let text = extract_dsh_content(content, true);
                    if !text.is_empty() {
                        messages.push(CanonicalMessage {
                            role: "assistant".into(),
                            author: "dsh".into(),
                            text,
                            at: None,
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(CanonicalTranscript {
            source_agent: "dsh".into(),
            session_id: sid,
            workspace,
            messages,
        })
    }

    fn encode(
        &self,
        transcript: &CanonicalTranscript,
        target: &EncodeTarget,
    ) -> Result<Vec<EncodedFile>, ContextError> {
        let sid = safe_component(&target.session_id);
        let workspace = target.workspace.clone().unwrap_or_else(|| ".".into());
        let mut lines = vec![
            json!({
                "type": "session",
                "version": 4,
                "id": sid,
                "createdAt": now_ms(),
                "cwd": workspace,
                "isSeeded": false,
                "delegationDepth": 0
            })
            .to_string(),
        ];
        for msg in &transcript.messages {
            if msg.role == "assistant" {
                lines.push(
                    json!({
                        "type": "assistant/message",
                        "data": {"message": {"role": "assistant", "content": [{"type": "text", "text": msg.text}]}}
                    })
                    .to_string(),
                );
            } else {
                lines.push(
                    json!({
                        "type": "user/message",
                        "data": {"content": [{"type": "text", "text": msg.text}]}
                    })
                    .to_string(),
                );
            }
        }
        let mut content = lines.join("\n");
        content.push('\n');
        let rel = PathBuf::from(dsh_project_dir(&workspace))
            .join(&sid)
            .join("session.v4.jsonl");
        Ok(vec![EncodedFile {
            relative_path: rel,
            content: content.into_bytes(),
        }])
    }
}

/// DSH encodes the project cwd into directory names such as
/// `--C-Users-woshi-workspace--` (drive colon dropped, path separators -> `-`).
pub fn dsh_project_dir(workspace: &str) -> String {
    let mut replaced = String::new();
    for c in workspace.trim().chars() {
        match c {
            ':' => {}
            '\\' | '/' => replaced.push('-'),
            other => replaced.push(other),
        }
    }
    let trimmed = replaced.trim_matches('-');
    if trimmed.is_empty() {
        "_no-cwd".into()
    } else {
        format!("--{trimmed}--")
    }
}

fn extract_dsh_content(content: Option<&Value>, assistant: bool) -> String {
    let Some(items) = content.and_then(Value::as_array) else {
        return String::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
            if ty == "text" || (!assistant && ty == "input_text") {
                item.get("text").and_then(Value::as_str)
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

// ===========================================================================
// Mock: canonical JSON under MOCK_CONTEXT_DIR (deterministic tests/E2E)
// ===========================================================================

pub struct MockAdapter {
    root: PathBuf,
}

#[derive(Debug, Deserialize, serde::Serialize)]
struct MockSessionFile {
    agent: String,
    session_id: String,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    messages: Vec<CanonicalMessage>,
}

impl MockAdapter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        Self::new(env_root("MOCK_CONTEXT_DIR", || {
            Some(std::env::temp_dir().join("super-agent-agent-context/mock"))
        }))
    }
}

impl ContextAdapter for MockAdapter {
    fn agent(&self) -> &'static str {
        "mock"
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn locate(&self, hint: &SessionHint) -> Result<Option<SessionRef>, ContextError> {
        if let Some(id) = hint.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
            let path = self.root.join(format!("{}.json", safe_component(id)));
            if path.is_file() {
                return Ok(Some(SessionRef {
                    agent: "mock".into(),
                    path,
                    session_id: Some(id.to_string()),
                    workspace: hint.workspace.clone(),
                }));
            }
        }
        for path in collect_files_newest(&self.root, 100) {
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(file) = serde_json::from_str::<MockSessionFile>(&text) else {
                continue;
            };
            if let Some(want) = hint.session_id.as_deref()
                && !want.is_empty()
                && file.session_id != want
            {
                continue;
            }
            if let Some(want_ws) = hint.workspace.as_deref()
                && !want_ws.is_empty()
                && !file
                    .workspace
                    .as_deref()
                    .is_some_and(|w| workspace_matches(w, want_ws))
            {
                continue;
            }
            return Ok(Some(SessionRef {
                agent: "mock".into(),
                path,
                session_id: Some(file.session_id),
                workspace: file.workspace,
            }));
        }
        Ok(None)
    }

    fn read(&self, session: &SessionRef) -> Result<CanonicalTranscript, ContextError> {
        let text = fs::read_to_string(&session.path).map_err(|e| {
            ContextError::io(format!(
                "read mock session {} failed: {e}",
                session.path.display()
            ))
        })?;
        let file: MockSessionFile = serde_json::from_str(&text)
            .map_err(|e| ContextError::format(format!("invalid mock session: {e}")))?;
        Ok(CanonicalTranscript {
            source_agent: "mock".into(),
            session_id: file.session_id,
            workspace: file.workspace,
            messages: file.messages,
        })
    }

    fn encode(
        &self,
        transcript: &CanonicalTranscript,
        target: &EncodeTarget,
    ) -> Result<Vec<EncodedFile>, ContextError> {
        let sid = safe_component(&target.session_id);
        let file = MockSessionFile {
            agent: "mock".into(),
            session_id: sid.clone(),
            workspace: target.workspace.clone(),
            messages: transcript.messages.clone(),
        };
        let content = serde_json::to_vec_pretty(&file)
            .map_err(|e| ContextError::format(format!("encode mock session: {e}")))?;
        Ok(vec![EncodedFile {
            relative_path: PathBuf::from(format!("{sid}.json")),
            content,
        }])
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub(crate) fn safe_component(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('.').to_string();
    if cleaned.is_empty() {
        format!("session_{}", now_ms())
    } else {
        cleaned
    }
}

/// Lookup helper for error messages / docs: list supported native formats.
pub fn supported_native_formats() -> &'static [(&'static str, &'static str)] {
    &[
        (
            "opencode",
            "storage/session + storage/message + storage/part JSON",
        ),
        (
            "codex",
            "~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl[.zst]",
        ),
        (
            "dsh",
            "~/.dsh/sessions/<encoded-cwd>/<id>/session.v4.jsonl[.zstd]",
        ),
        ("mock", "MOCK_CONTEXT_DIR/<session>.json"),
    ]
}

/// Return an error helper used by tests verifying unsupported inputs.
pub fn missing_session(agent: &str) -> ContextError {
    ContextError::new(
        ContextErrorKind::SessionNotFound,
        format!("no `{agent}` session found"),
    )
}
