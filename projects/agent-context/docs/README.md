# agent-context（上下文 SPI）

`projects/agent-context`（`agent-context`）实现上下文抽象层：把各 agent 的原生对话文件转为 canonical transcript，再按目标格式编码/注入；同时提供共享上下文板 Markdown 渲染。

## API

- `trait ContextAdapter`：`agent()`、`root()`、`locate(SessionHint)`、`read(SessionRef)`、`encode(CanonicalTranscript, EncodeTarget)`
- `ContextBridge`：`with_native_adapters()`、`register`、`read_session`、`read_latest_for_workspace`、`inject_session`、`write_workspace_board`
- 渲染/安装：`render_shared_context`、`render_transcript`、`render_context_markdown`、`install_encoded_files`
- 常量：`WORKSPACE_CONTEXT_FILE = "AGENT_CONTEXT.md"`、`MAX_CONTEXT_CHARS = 12_000`

## 原生适配器

| agent | 原生格式 | 根覆盖 |
|---|---|---|
| opencode | `session/**/*.json` + `message/<sid>/*.json` + `part/<mid>/*.json` | `OPENCODE_STORAGE_DIR` |
| codex | `sessions/YYYY/MM/DD/rollout-*.jsonl[.zst]` | `CODEX_SESSIONS_DIR` |
| dsh | `sessions/<encoded-cwd>/<id>/session.v4.jsonl[.zstd]` | `DSH_SESSIONS_DIR` |
| mock | `<root>/<session>.json` | `MOCK_CONTEXT_DIR` |

同类型直接读取原生会话并按目标原生布局重新编码；异类型经 `CanonicalTranscript` 转换；`.zst/.zstd` 用 `ruzstd` 解码；安装时拒绝绝对路径/`..` 逃逸。

## 边界与细节

- 不拥有权威共享上下文板（在 orchestrator），不依赖 gateway/orchestrator。
- 数据模型、SPI、格式转换、注入路径、截断/安全约束、恢复顺序见 [../../../docs/versions/1.0/CONTEXT-LAYER.md](../../../docs/versions/1.0/CONTEXT-LAYER.md)。

## 测试

`cargo test -p agent-context`：单元测试 + `tests/context.rs`（5 项：原生 locate/read、跨格式导入回读、zstd 会话解码/mock 往返、渲染/路径逃逸、适配器根配置）。
