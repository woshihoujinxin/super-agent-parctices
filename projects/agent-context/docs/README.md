# agent-context（上下文抽象层）

`projects/agent-context`（crate `agent-context`）定义“读取原生会话 → 规范化 → 格式转换 → 注入 agent 会话/工作区”的 SPI，把 Planner/Worker/人类共享上下文与各 agent 的原生对话文件连接起来。

## 核心 API

- `trait ContextAdapter { agent(); root(); locate(hint); read(session); encode(transcript, target) }`
- `ContextBridge`：`with_native_adapters()`、`read_session(agent, hint)`、`read_latest_for_workspace(agent, workspace)`、`inject_session(source, hint, target, target_root, new_session_id)`、`write_workspace_board(workspace, agent, entries, transcript)`。
- 规范化模型：`CanonicalTranscript { source_agent, session_id, workspace, messages: [{role, author, text, at}] }`；共享上下文使用 `super-agent-contracts::ContextEntry`。
- 渲染：`render_shared_context`、`render_transcript`、`render_context_markdown`（写入 `AGENT_CONTEXT.md`）。

## 原生适配器

| Agent | 存储格式 | 环境变量覆盖根目录 |
|---|---|---|
| `opencode` | `storage/session/**.json` + `message/<sid>/*.json` + `part/<mid>/*.json`（text parts） | `OPENCODE_STORAGE_DIR` |
| `codex` | `sessions/YYYY/MM/DD/rollout-*.jsonl[.zst]`（`session_meta` + `response_item` message） | `CODEX_SESSIONS_DIR` |
| `dsh` | `sessions/<encoded-cwd>/<id>/session.v4.jsonl[.zstd]`（`session`/`user/message`/`assistant/message`） | `DSH_SESSIONS_DIR` |
| `mock` | `<root>/<session>.json` canonical 消息 | `MOCK_CONTEXT_DIR` |

- 同类型（如 opencode→opencode）：直接读原生对话文件并由目标适配器重新编码为原生布局；异类（opencode→codex / codex→dsh / dsh→opencode）：统一经 canonical 转换后按目标格式落盘。
- `.zst`/`.zstd` 使用纯 Rust `ruzstd` 流式解码。
- 写入原生会话时拒绝绝对路径/`..` 逃逸；prompt/board 渲染有字符预算上限。

## 测试

`tests/context.rs` 5 项：原生 locate/read、跨格式 import 回读一致、压缩 DSH 会话解码 + mock 往返、`AGENT_CONTEXT.md` 渲染与路径逃逸拒绝、适配器根可配置。

完整语义与格式说明见 [docs/CONTEXT-LAYER.md](../../../docs/CONTEXT-LAYER.md)；共享上下文权威存储在 orchestrator（[`projects/agent-orchestrator`](../../agent-orchestrator/docs/README.md)）。
