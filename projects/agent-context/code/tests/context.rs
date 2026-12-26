use std::{
    fs,
    path::{Path, PathBuf},
};

use agent_context::{
    CanonicalMessage, CodexAdapter, ContextAdapter, ContextBridge, ContextErrorKind, DshAdapter,
    MockAdapter, OpenCodeAdapter, SessionHint, WORKSPACE_CONTEXT_FILE, adapters::dsh_project_dir,
    install_encoded_files, render_context_markdown, render_shared_context,
};
use super_agent_contracts::ContextEntry;

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "agent-context-{tag}-{}",
        super_agent_contracts::new_id("t")
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, content: &str) -> PathBuf {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    path
}

const WORKSPACE: &str = r"C:\work\demo";

fn opencode_root(tag: &str) -> PathBuf {
    let root = temp_root(tag);
    write(
        &root,
        "session/global/ses_demo.json",
        &serde_json::json!({
            "id": "ses_demo",
            "directory": WORKSPACE,
            "title": "Demo",
            "time": {"created": 1000, "updated": 2000}
        })
        .to_string(),
    );
    write(
        &root,
        "message/ses_demo/msg_1.json",
        &serde_json::json!({"id": "msg_1", "sessionID": "ses_demo", "role": "user", "time": {"created": 1000}}).to_string(),
    );
    write(
        &root,
        "part/msg_1/prt_1.json",
        &serde_json::json!({"id": "prt_1", "messageID": "msg_1", "type": "text", "text": "hello from opencode user"}).to_string(),
    );
    write(
        &root,
        "message/ses_demo/msg_2.json",
        &serde_json::json!({"id": "msg_2", "sessionID": "ses_demo", "role": "assistant", "time": {"created": 2000}}).to_string(),
    );
    write(
        &root,
        "part/msg_2/prt_2.json",
        &serde_json::json!({"id": "prt_2", "messageID": "msg_2", "type": "text", "text": "hi from opencode"}).to_string(),
    );
    root
}

fn codex_root(tag: &str) -> PathBuf {
    let root = temp_root(tag);
    let lines = [
        serde_json::json!({"timestamp": "2026-12-26T00:00:00Z", "type": "session_meta", "payload": {"session_id": "codex-demo", "cwd": WORKSPACE}}).to_string(),
        serde_json::json!({"timestamp": "2026-12-26T00:00:01Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hello from codex user"}]}}).to_string(),
        serde_json::json!({"timestamp": "2026-12-26T00:00:02Z", "type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hi from codex"}]}}).to_string(),
    ]
    .join("\n");
    write(
        &root,
        "2026/12/26/rollout-2026-12-26T00-00-00-codex-demo.jsonl",
        &(lines + "\n"),
    );
    root
}

fn dsh_root(tag: &str) -> PathBuf {
    let root = temp_root(tag);
    let lines = [
        serde_json::json!({"type": "session", "version": 4, "id": "dsh-demo", "createdAt": 1, "cwd": WORKSPACE}).to_string(),
        serde_json::json!({"type": "user/message", "data": {"content": [{"type": "text", "text": "hello from dsh user"}]}}).to_string(),
        serde_json::json!({"type": "assistant/message", "data": {"message": {"role": "assistant", "content": [{"type": "reasoning", "text": "hidden"}, {"type": "text", "text": "hi from dsh"}]}}}).to_string(),
    ]
    .join("\n");
    write(
        &root,
        &format!("{}/dsh-demo/session.v4.jsonl", dsh_project_dir(WORKSPACE)),
        &(lines + "\n"),
    );
    root
}

fn bridge(opencode: &Path, codex: &Path, dsh: &Path, mock: &Path) -> ContextBridge {
    let mut bridge = ContextBridge::with_adapters(vec![
        Box::new(OpenCodeAdapter::new(opencode)),
        Box::new(CodexAdapter::new(codex)),
        Box::new(DshAdapter::new(dsh)),
        Box::new(MockAdapter::new(mock)),
    ]);
    bridge.register(Box::new(MockAdapter::new(mock)));
    bridge
}

#[test]
fn native_adapters_locate_and_read_sessions_by_workspace_and_id() {
    let opencode = opencode_root("oc");
    let codex = codex_root("cx");
    let dsh = dsh_root("dsh");
    let mock = temp_root("mock");
    let bridge = bridge(&opencode, &codex, &dsh, &mock);
    assert_eq!(
        bridge.agent_kinds(),
        vec!["opencode", "codex", "dsh", "mock"]
    );

    let oc = bridge
        .read_session("opencode", &SessionHint::by_workspace(WORKSPACE))
        .unwrap()
        .unwrap();
    assert_eq!(oc.session_id, "ses_demo");
    assert_eq!(oc.messages.len(), 2);
    assert_eq!(oc.messages[0].text, "hello from opencode user");
    assert_eq!(oc.messages[1].author, "opencode");
    assert_eq!(
        bridge
            .read_session("opencode", &SessionHint::by_session("ses_demo"))
            .unwrap()
            .unwrap()
            .messages
            .len(),
        2
    );

    let cx = bridge
        .read_session("codex", &SessionHint::by_workspace(WORKSPACE))
        .unwrap()
        .unwrap();
    assert_eq!(cx.session_id, "codex-demo");
    assert_eq!(
        cx.messages
            .iter()
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>(),
        ["hello from codex user", "hi from codex"]
    );

    let ds = bridge
        .read_session("dsh", &SessionHint::by_workspace(WORKSPACE))
        .unwrap()
        .unwrap();
    assert_eq!(ds.session_id, "dsh-demo");
    assert_eq!(ds.messages.len(), 2);
    assert_eq!(ds.messages[1].text, "hi from dsh");
    assert!(!ds.messages[0].text.contains("hidden"));

    assert!(
        bridge
            .read_session("opencode", &SessionHint::by_workspace(r"C:\other"))
            .unwrap()
            .is_none()
    );
    let err = bridge
        .read_session("unknown", &SessionHint::by_workspace(WORKSPACE))
        .unwrap_err();
    assert_eq!(err.kind, ContextErrorKind::UnknownAgent);
}

#[test]
fn imports_and_converts_sessions_across_agent_formats() {
    let opencode = opencode_root("oc2");
    let codex = codex_root("cx2");
    let dsh = dsh_root("dsh2");
    let mock = temp_root("mock2");
    let bridge = bridge(&opencode, &codex, &dsh, &mock);

    // opencode -> codex (different agent: canonical format conversion)
    let target_codex = temp_root("import-codex");
    let out = bridge
        .inject_session(
            "opencode",
            &SessionHint::by_workspace(WORKSPACE),
            "codex",
            Some(target_codex.clone()),
            Some("from-opencode".into()),
        )
        .unwrap();
    assert!(!out.same_agent);
    assert_eq!(out.target_session_id, "from-opencode");
    assert_eq!(out.files.len(), 1);
    assert!(out.files[0].is_file());
    let reread = CodexAdapter::new(&target_codex)
        .read(
            &CodexAdapter::new(&target_codex)
                .locate(&SessionHint::by_session("from-opencode"))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(reread.source_agent, "codex");
    assert_eq!(reread.session_id, "from-opencode");
    assert_eq!(
        reread
            .messages
            .iter()
            .map(|m| (m.role.as_str(), m.text.as_str()))
            .collect::<Vec<_>>(),
        [
            ("user", "hello from opencode user"),
            ("assistant", "hi from opencode")
        ]
    );
    assert!(out.prompt_block.contains("hi from opencode"));

    // codex -> dsh
    let target_dsh = temp_root("import-dsh");
    let out = bridge
        .inject_session(
            "codex",
            &SessionHint::by_session("codex-demo"),
            "dsh",
            Some(target_dsh.clone()),
            Some("dsh-import".into()),
        )
        .unwrap();
    assert!(!out.same_agent);
    let adapter = DshAdapter::new(&target_dsh);
    let located = adapter
        .locate(&SessionHint::by_session("dsh-import"))
        .unwrap()
        .unwrap();
    let reread = adapter.read(&located).unwrap();
    assert_eq!(reread.messages[0].text, "hello from codex user");
    assert_eq!(reread.messages[1].text, "hi from codex");

    // dsh -> opencode
    let target_oc = temp_root("import-oc");
    let _out = bridge
        .inject_session(
            "dsh",
            &SessionHint::by_workspace(WORKSPACE),
            "opencode",
            Some(target_oc.clone()),
            Some("oc-import".into()),
        )
        .unwrap();
    let adapter = OpenCodeAdapter::new(&target_oc);
    let located = adapter
        .locate(&SessionHint::by_session("oc-import"))
        .unwrap()
        .unwrap();
    let reread = adapter.read(&located).unwrap();
    assert_eq!(reread.messages.len(), 2);
    assert_eq!(reread.messages[1].text, "hi from dsh");

    // opencode -> opencode (same agent kind: direct native layout rehydration)
    let target_same = temp_root("import-same");
    let out = bridge
        .inject_session(
            "opencode",
            &SessionHint::by_session("ses_demo"),
            "opencode",
            Some(target_same.clone()),
            Some("same-oc".into()),
        )
        .unwrap();
    assert!(out.same_agent);
    let fresh = OpenCodeAdapter::new(&target_same);
    let reread = fresh
        .read(
            &fresh
                .locate(&SessionHint::by_session("same-oc"))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(reread.messages.len(), 2);
}

#[test]
fn decodes_compressed_dsh_session_and_mock_roundtrip() {
    // Compressed DSH session fixture produced with zstd (session.v4.jsonl.zstd).
    const ZSTD: &[u8] = &[
        0x28, 0xb5, 0x2f, 0xfd, 0x60, 0x3e, 0x00, 0xad, 0x05, 0x00, 0xb2, 0x8b, 0x23, 0x20, 0x50,
        0x6b, 0xd3, 0x06, 0x50, 0x30, 0x9b, 0x51, 0x8a, 0xa2, 0x99, 0x36, 0x42, 0x40, 0x9c, 0x9a,
        0x9b, 0xd0, 0xe1, 0x86, 0x5c, 0x18, 0xac, 0x17, 0x09, 0xe9, 0x64, 0x64, 0x26, 0x76, 0x58,
        0x03, 0xc7, 0x5a, 0x2b, 0xb1, 0xac, 0xce, 0x68, 0xc2, 0x44, 0x51, 0x6e, 0x6e, 0x13, 0xae,
        0x22, 0x55, 0x5c, 0x89, 0x65, 0x3d, 0x83, 0x01, 0x91, 0x5f, 0x16, 0xd4, 0xf0, 0x99, 0xd7,
        0xe1, 0x9b, 0x70, 0xde, 0xf4, 0x4d, 0x0a, 0xe2, 0xe6, 0x8c, 0x8b, 0x69, 0xf3, 0x15, 0xa8,
        0xfa, 0x85, 0x00, 0x75, 0x65, 0x1c, 0x4b, 0xe0, 0xbc, 0xd8, 0xe5, 0x07, 0x49, 0x41, 0x8b,
        0x8a, 0x27, 0x4f, 0xdb, 0x35, 0x41, 0x85, 0x73, 0x3e, 0x7f, 0x04, 0x45, 0x36, 0x2b, 0x73,
        0xce, 0x39, 0x67, 0xc0, 0x20, 0xb6, 0x81, 0xf3, 0x16, 0xe4, 0x17, 0xaf, 0x10, 0x9b, 0x1b,
        0x00, 0x0b, 0x4d, 0x9f, 0x13, 0xd9, 0x08, 0x4e, 0xbd, 0xc1, 0xe6, 0xa4, 0x20, 0xd5, 0xab,
        0xcf, 0x5f, 0x1e, 0xd6, 0x4d, 0x0d, 0x00, 0xf8, 0x28, 0x00, 0x9b, 0x05, 0x51, 0x15, 0xdc,
        0x8d, 0xad, 0x1a, 0x02, 0x78, 0x98, 0x4e, 0x86, 0x46, 0x74, 0x38, 0x7c, 0x95, 0x51, 0xd2,
        0xb4, 0x3c, 0x98, 0x43, 0xc1, 0xfc, 0x8c, 0xa7, 0x57, 0x69, 0x02,
    ];
    let root = temp_root("dsh-z");
    let ws = r"C:\\ws";
    let path = root
        .join(dsh_project_dir(ws))
        .join("dsh-z")
        .join("session.v4.jsonl.zstd");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, ZSTD).unwrap();
    let adapter = DshAdapter::new(&root);
    let located = adapter
        .locate(&SessionHint::by_workspace(ws))
        .unwrap()
        .unwrap();
    let transcript = adapter.read(&located).unwrap();
    assert_eq!(transcript.messages.len(), 2);
    assert_eq!(transcript.messages[0].text, "zipped question");
    assert_eq!(transcript.messages[1].text, "zipped answer");

    // Mock adapter roundtrip
    let mock_root = temp_root("mock-z");
    let adapter = MockAdapter::new(&mock_root);
    let transcript = agent_context::CanonicalTranscript {
        source_agent: "opencode".into(),
        session_id: "src".into(),
        workspace: Some(WORKSPACE.into()),
        messages: vec![CanonicalMessage {
            role: "user".into(),
            author: "user".into(),
            text: "mock hello".into(),
            at: None,
        }],
    };
    let encoded = adapter
        .encode(
            &transcript,
            &agent_context::EncodeTarget {
                session_id: "mock-1".into(),
                workspace: Some(WORKSPACE.into()),
            },
        )
        .unwrap();
    install_encoded_files(&mock_root, &encoded).unwrap();
    let reread = adapter
        .read(
            &adapter
                .locate(&SessionHint::by_session("mock-1"))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(reread.messages[0].text, "mock hello");
}

#[test]
fn writes_shared_context_board_and_rejects_escaping_paths() {
    let workspace = temp_root("ws-board");
    let entries = vec![
        ContextEntry {
            at: "2026-12-26T00:00:00Z".into(),
            author: "human".into(),
            kind: "request".into(),
            node_key: None,
            text: "请做一个 TodoList".into(),
        },
        ContextEntry {
            at: "2026-12-26T00:00:05Z".into(),
            author: "worker:build".into(),
            kind: "node_result".into(),
            node_key: Some("build".into()),
            text: "server.js written; checks 2/2".into(),
        },
    ];
    let rendered = render_shared_context(&entries);
    assert!(rendered.contains("[request]"));
    assert!(rendered.contains("worker:build [node_result · node=build]"));
    assert!(render_shared_context(&[]).is_empty());

    let transcript = agent_context::CanonicalTranscript {
        source_agent: "opencode".into(),
        session_id: "ses_1".into(),
        workspace: Some(WORKSPACE.into()),
        messages: vec![CanonicalMessage {
            role: "user".into(),
            author: "user".into(),
            text: "native line".into(),
            at: None,
        }],
    };
    let md = render_context_markdown("mock", &entries, Some(&transcript));
    assert!(md.contains("Shared context"));
    assert!(md.contains("Native session context (`opencode`)"));
    assert!(md.contains("native line"));

    let bridge = ContextBridge::with_adapters(vec![Box::new(MockAdapter::new(temp_root("m")))]);
    let path = bridge
        .write_workspace_board(&workspace, "mock", &entries, Some(&transcript))
        .unwrap();
    assert_eq!(
        path.file_name().unwrap().to_string_lossy(),
        WORKSPACE_CONTEXT_FILE
    );
    let disk = fs::read_to_string(&path).unwrap();
    assert!(disk.contains("请做一个 TodoList"));
    assert!(disk.contains("server.js written"));

    let bad = vec![agent_context::EncodedFile {
        relative_path: PathBuf::from("../escape.json"),
        content: b"x".to_vec(),
    }];
    let err = install_encoded_files(&workspace, &bad).unwrap_err();
    assert_eq!(err.kind, ContextErrorKind::Format);

    assert_eq!(
        dsh_project_dir(r"C:\Users\woshi\ws"),
        "--C-Users-woshi-ws--"
    );
    assert_eq!(dsh_project_dir(""), "_no-cwd");
}

#[test]
fn adapter_roots_are_configurable() {
    let root = temp_root("oc-root");
    let adapter = OpenCodeAdapter::new(&root);
    assert_eq!(adapter.agent(), "opencode");
    assert_eq!(adapter.root(), root.as_path());
    assert!(
        adapter
            .locate(&SessionHint::by_workspace(WORKSPACE))
            .unwrap()
            .is_none()
    );
    assert!(
        CodexAdapter::new(temp_root("cx-root"))
            .locate(&SessionHint::default())
            .unwrap()
            .is_none()
    );
    assert!(
        DshAdapter::new(temp_root("dsh-root"))
            .locate(&SessionHint::default())
            .unwrap()
            .is_none()
    );
    assert!(
        MockAdapter::new(temp_root("mock-root"))
            .locate(&SessionHint::default())
            .unwrap()
            .is_none()
    );
}
