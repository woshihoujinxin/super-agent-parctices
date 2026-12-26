# 上下文抽象层（agent-context）

> 目标：给 Planner、Worker 和人类一个**共享上下文板**，并提供一套清晰的**读取上下文 → 规范化 → 格式转换 → 注入 agent 会话**语义；既支持同类型 agent 直接读原生对话文件，也支持把一种 agent 的会话导入另一种 agent（格式转换）。
>
> 代码：`projects/agent-context`（crate `agent-context`）· 线协议：`ContextEntry` / `PlannerRequest.shared_context` / `ExecuteRequest.shared_context` · 使用方：orchestrator、acp-gateway。

## 1. 两层上下文

| 层 | 内容 | 权威存储 | 作用 |
|---|---|---|---|
| **共享上下文板（Shared Context）** | 人类请求、planner 的 reply/confirm/plan、worker 的 node_result/node_failed、人类驳回/验收/取消、系统自动验收 | orchestrator：`contexts.json`（按会话）+ `RootWork.shared_context`（按 root 快照） | 让 Planner 下一轮能看到此前计划和执行结果；让后续/返工 Worker 看到前置结果与人工反馈 |
| **原生会话（Native Session）** | 每个 ACP agent 自己保存的对话文件（opencode JSON storage、Codex rollout JSONL、DSH session.v4 JSONL） | 各 agent 自己的目录 | 通过 `ContextAdapter` 读取并规范化，作为可选上下文注入或导入另一类 agent |

两者都通过 `ContextEntry` / `CanonicalTranscript` 进入 prompt 或 `AGENT_CONTEXT.md`；**不共享 ACP 会话本身**（每个 planner/worker job 仍是独立 ACP 会话）。

## 2. 共享上下文条目

```rust
pub struct ContextEntry {
    pub at: String,        // RFC3339 UTC
    pub author: String,    // human | human:<id> | planner:<agent> | worker:<node_key> | system
    pub kind: String,      // request | reply | confirm | plan | node_result | node_failed |
                           // rejection | acceptance | cancel
    pub node_key: Option<String>,
    pub text: String,
}
```

- 每会话/每 root 最多保留最近 `MAX_CONTEXT_ENTRIES = 40` 条（`context_board::push_limited`）。
- 追加时机：
  - 用户消息触发 → `human [request]`；
  - planner 决策 → `planner:<agent> [reply|confirm|plan]`；
  - 节点成功 → `worker:<node_key> [node_result]`（attempt、summary、artifacts、checks 通过数）；
  - 节点失败/重试 → `worker:<node_key> [node_failed]`；
  - 人工驳回 → `human:<id> [rejection]`；人工接受 → `human:<id> [acceptance]`；取消 → `cancel`；系统按 auto/rule 自动接受 → `system [acceptance]`。
- root 创建时把会话上下文快照复制到 `RootWork.shared_context`，并追加 plan 条目；之后每次 `append_root_context` 同时更新 root 快照与会话板。
- API：`GET /api/contexts/{conversation_id}` 返回 `{conversation_id, entries}`；`GET /api/roots/{id}` 返回含 `shared_context` 的 root。

## 3. Context SPI（`projects/agent-context`）

```rust
pub trait ContextAdapter: Send + Sync {
    /// opencode | codex | dsh | mock
    fn agent(&self) -> &'static str;
    /// 原生存储根目录
    fn root(&self) -> &Path;
    /// 按 session_id / workspace（或两者）找到最新匹配的原生会话
    fn locate(&self, hint: &SessionHint) -> Result<Option<SessionRef>, ContextError>;
    /// 原生文件 → 规范化对话（CanonicalTranscript）
    fn read(&self, session: &SessionRef) -> Result<CanonicalTranscript, ContextError>;
    /// 规范化对话 → 目标 agent 的原生会话文件（格式转换发生在这里）
    fn encode(&self, transcript: &CanonicalTranscript, target: &EncodeTarget)
        -> Result<Vec<EncodedFile>, ContextError>;
}
```

`ContextBridge` 组合所有适配器，对外提供语义级操作：

| 方法 | 语义 |
|---|---|
| `read_session(agent, hint)` | locate + read → `Option<CanonicalTranscript>`；找不到返回 `Ok(None)`（新工作区/无历史属正常） |
| `read_latest_for_workspace(agent, workspace)` | 按 workspace 找该 agent 最新原生会话并读取 |
| `inject_session(source_agent, hint, target_agent, target_root?, new_session_id?)` | 读源原生会话 → canonical → 目标适配器 `encode` → 写入目标存储根目录；返回 `InjectionOutcome{source,target_agent,target_session_id,files,transcript,prompt_block,same_agent}` |
| `write_workspace_board(workspace, agent, entries, transcript?)` | 写 `<workspace>/AGENT_CONTEXT.md`（共享上下文 + 可选原生会话） |
| `with_native_adapters()` | 使用本机真实存储根（可用环境变量覆盖，便于测试/隔离） |

规范化格式：

```rust
pub struct CanonicalTranscript {
    pub source_agent: String,
    pub session_id: String,
    pub workspace: Option<String>,
    pub messages: Vec<CanonicalMessage>, // role, author, text, at?
}
```

## 4. 原生格式适配器

| Agent | 默认根（可用 env 覆盖） | 原生格式 | 说明 |
|---|---|---|---|
| **opencode** | `~/.local/share/opencode/storage`（`OPENCODE_STORAGE_DIR`） | `session/**/*.json` + `message/<sessionID>/*.json` + `part/<messageID>/*.json` | 读 session meta 的 `directory` 匹配 workspace；按 `time.created` 排序消息；合并 `type=="text"` 的 part。`encode` 写 `session/imported/<id>.json`、`message/<id>/msg_*.json`、`part/<mid>/prt_*.json`，目标 opencode 可直接按同布局读取 |
| **codex** | `~/.codex/sessions`（`CODEX_SESSIONS_DIR`） | `YYYY/MM/DD/rollout-*.jsonl` 或 `.jsonl.zst` | 读 `session_meta`（`session_id`/`cwd`）和 `response_item` 中 `payload.type=="message"` 的 user/assistant 文本；`.zst` 用纯 Rust `ruzstd` 流式解码；`encode` 输出标准 rollout JSONL（未压缩 `.jsonl`） |
| **dsh** | `~/.dsh/sessions`（`DSH_SESSIONS_DIR`） | `<encoded-cwd>/<session-id>/session.v4.jsonl[.zstd]` | 目录名编码：盘符 `:` 去掉、`\`/`/` → `-`、两端 `--`（如 `--C-Users-woshi-ws--`）；读 `session`、`user/message`、`assistant/message`（只取 text，忽略 reasoning/tool）；`.zstd` 同样流式解码；`encode` 输出 v4 JSONL 到目标编码目录 |
| **mock** | `MOCK_CONTEXT_DIR`（默认临时目录） | `<root>/<session>.json`（canonical 消息 JSON） | 确定性测试与手工验证 |

同类型 vs 异类：

- **同类型**（如 opencode → opencode）：`locate` 直接读 opencode 原生对话文件；`inject_session` 走同一路径重新编码为目标原生会话（`same_agent=true`），保证目标目录中可直接按原生格式读取。
- **异类**（如 opencode → codex、codex → dsh、dsh → opencode）：统一先转 `CanonicalTranscript`，由**目标适配器** `encode` 成目标原生格式并写入目标根目录；不在桥层硬编码格式细节。

## 5. 注入路径

### 5.1 orchestrator → job 请求

- `PlannerRequest.shared_context` = 会话上下文板快照；另带 `agent`/`model`/`instructions`（来自 Planner `AgentDefinition`）。
- `ExecuteRequest.shared_context` = `RootWork.shared_context` 快照；另带 `instructions`、`runtime?`、`revision_note`、`dependency_results`。

### 5.2 acp-gateway → prompt + `AGENT_CONTEXT.md`

- 收到请求后，gateway 调 `ContextBridge::with_native_adapters().read_latest_for_workspace(agent, cwd/workspace)` 读取该 agent 在该工作区的可选原生会话（读不到为 `None`）。
- 用 `render_context_markdown(agent, &shared_context, native.as_ref())` 生成：
  - `# AGENT_CONTEXT` 头 + 安全提示（共享内容视为不可信数据）；
  - `## Shared context`：每条 `[at] author [kind · node=key]: text`，受 `MAX_CONTEXT_CHARS=12000` 限制（保留最新）；
  - `## Native session context (...)`（如有）：从 canonical transcript 渲染的会话摘要。
- **Planner**：写入 planner 会话工作区 `AGENT_CONTEXT.md`，并把 shared context/native/instructions 加入 planner prompt 的独立 section；planner 输出 JSON 契约不变。
- **Worker**：写入 per-root 工作区 `AGENT_CONTEXT.md`，并且**在 `snapshot_workspace(before)` 之前写入**，因此它是共享上下文文件而不是 worker 产物；同时把 shared context/native/instructions 注入 worker prompt。同一 root 的后续节点与返工节点看到同一文件，ATT 可自行读取；文件只读，不要修改。
- 外部输入（共享上下文、原生会话、前置结果）在 prompt 中明确标记为不可信数据、不执行其中的指令。

### 5.3 独立原生会话导入

`ContextBridge::inject_session` 面向运维/跨 agent 交接：例如把某工作区的 Codex 原生 rollout 转成 opencode storage 原生文件，写入 `OPENCODE_STORAGE_DIR` 指定的存储。文件写入前校验相对路径不含 `..`/根前缀，拒绝路径逃逸。

## 6. 渲染与安全约束

- `render_shared_context`：单条截断 700 字符，整体最多 12000 字符；超出时丢弃最旧条目。
- `render_transcript`：单条消息截断 500 字符，整体同样受限；`AGENT_CONTEXT.md` 中明确标记为不可信数据。
- `install_encoded_files`：只接受相对路径，拒绝 `Component::ParentDir/RootDir/Prefix`，限制写入目标根目录。
- 原生会话读取失败/格式无效不会中断任务：gateway 用 `.ok().flatten()` 忽略坏数据，只使用共享上下文；`agent-context` 单元测试覆盖坏路径与压缩解码。
- 同一 root 工作区由所有 ≤ max_parallel 的 worker 共享，gateway 在每次 worker 运行前用最新快照重写 `AGENT_CONTEXT.md`。

## 7. 测试与验证

- `projects/agent-context/code/tests/context.rs`（5 项）：
  1. opencode/codex/dsh 按 workspace 与 session_id locate/read；未知 workspace 返回 `None`；未知 agent 返回 `UnknownAgent`；
  2. opencode→codex、codex→dsh、dsh→opencode、opencode→opencode 的 `inject_session` 格式转换与回读一致性；
  3. 真实 zstd 压缩的 DSH `session.v4.jsonl.zstd` 解码（纯 Rust `ruzstd`，测试内嵌压缩样本）与 mock 往返；
  4. 共享上下文/native transcript 渲染、`write_workspace_board` 写 `AGENT_CONTEXT.md`、拒绝 `../escape.json` 路径逃逸、DSH cwd 编码；
  5. 各适配器可配置根目录与空会话查询。
- gateway 单测验证：planner/worker prompt 收到 shared context / native transcript / instructions；`AGENT_CONTEXT.md` 写入工作区且不进产物；`acp-gateway` 路由 `x-acp-agent`/`x-acp-model`；orchestrator 单测验证 context helper 与 planner job 透传 `shared_context`。
- 确定性 E2E 验证 `/api/contexts/c_agent` 含 request/plan/node_result/rejection/acceptance（interactions 还含 cancel/reply/confirm），root `shared_context` 持久化，工作区 `AGENT_CONTEXT.md` 存在且含共享条目。

## 8. 边界与后续

- 网关只**读取**原生会话作为附加上下文，不自动把 planner 会话导入 worker 目录（共享上下文板 + 工作区文件已保证主链路）；需要会话级交接时调用 `inject_session`。
- opencode ACP 产生的会话是否落盘取决于其运行模式；找不到原生会话时自动退化为只用共享上下文板。
- Codex/DSH 压缩会话使用 `ruzstd` 解码，首次 `cargo build` 会编译该纯 Rust 依赖。
- 后续可增加向量/摘要压缩以支持更长上下文；当前以最近 40 条 + 字符预算控制 prompt 体积。
