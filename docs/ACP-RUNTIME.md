# ACP 运行时：acp-gateway + acp-bridge + ACP agent

> Worker 是**角色契约 + ACP driver**（唯一执行族）。Planner 与 Worker 都是真正的 **ACP Agent**（默认 `opencode acp`；其它 ACP 兼容 agent 通过配置注册为 `acp:<agent>`）。
> 不再有本地 LLM/确定性 runtime 服务、`agent-runtime`、独立 `worker-runtime` crate 或 CLI driver；确定性测试使用 **mock ACP agent**（`acp:mock`），仍走真实 `acp-gateway → acp-bridge → ACP stdio` 链路。
> 抽象与多 ACP agent 扩展见 [WORKER-RUNTIME.md](WORKER-RUNTIME.md)。
> 协议：**Agent Client Protocol (ACP) v1**（官方 Rust SDK `agent-client-protocol 5.10`，Apache-2.0）。本机验证版本：opencode `v2.6.7`（`opencode acp`）。
> 组件拓扑与数据流图见 [ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md)；任务编排时序见 [SEQUENCE.md](SEQUENCE.md)。

## 1. 角色与边界

| 角色 | 面向谁 | 做什么 | 不做什么 |
|------|--------|--------|---------|
| **planner ACP agent**（默认 opencode；测试 mock） | 人类对话 | 阅读最近对话历史 + 当前用户消息；判断 `reply / confirm / plan`；`plan` 时动态设计 DAG（1–8 节点、key、依赖、每节点 `instruction`、验收策略、rationale/assumptions） | 不执行节点、不改工作区文件（gateway 对 planner 拒绝权限请求） |
| **worker ACP agent**（默认 opencode；可选 dsh / codex ACP adapter；测试 mock） | 具体任务节点 | 在按 root 隔离的工作区里执行一个 WorkItem：真实读写文件、运行命令/测试、写出交付物；结束时给出 `summary + checks` | 不拆 DAG、不写验收结论；是否通过由 checks + orchestrator 决定 |
| **acp-gateway**（`:8085`） | 编排/运行时通道 | planner 角色通道；**ACP worker runtime driver**：按 `x-worker-agent`/`x-worker-model` 或默认绑定选 ACP 适配器；构造角色 prompt 与输出契约；解析/校验 agent 输出并在非法时重试；维护 worker 工作区快照/产物收集/检查合并；`deploy.json` 部署监管；记录运行审计 | 不直接说 ACP 协议（只调 acp-bridge HTTP API）；不做 runtime 选择/回退（由 orchestrator ACP RuntimeRegistry 负责） |
| **acp-bridge**（`:8086`） | 自研 ACP 客户端桥 | 启动/驱动任意 ACP 兼容 agent 子进程：`initialize → session/new → (set_config_option model) → session/prompt`；处理 `session/request_permission`；收集流式文本、thought、tool calls、usage；超时终止子进程；维护适配器注册表与运行记录；PATH 解析与 Windows `.cmd/.bat` 包装 | 不决定角色语义、不解析业务 JSON、不管理任务 DAG |
| **ACP agent 进程** | 模型 + 工具运行时 | 通过 ACP stdio 提供 planner/worker 能力；实际调用模型、执行文件/命令工具（或 `mock` 测试替身不调用模型） | 无直接用户界面；由 bridge 会话驱动 |
| **agent-orchestrator**（`:8082`） | 任务编排内核 | 调用 gateway `/api/planner/decide`（无本地 planner 回退）；通过 `RuntimeRegistry`（`WorkerRuntime` trait + `AcpWorkerRuntime`）执行 worker（runtime id `acp:<agent>`，默认 `acp:<WORKER_AGENT>`）；维持 DAG 调度/重试/验收；记录 runtime attempts/回退 | 不直接实现 ACP 协议；不手写 LLM/确定性 worker 或 CLI driver |

```text
用户消息（IM / 群聊 / 单聊）
   │
   ▼
im-service :8081 ── AgentTrigger（带最近 10 条 history）──▶ agent-orchestrator :8082
                                                               │
               ┌───────────────────────────────────────────────┴──────────────────────────────┐
               ▼ PlannerRequest                                                  ExecuteRequest{runtime?} │ Worker
   acp-gateway :8085 /api/planner/decide                          orchestrator ACP RuntimeRegistry
   （角色=planner，历史上下文，生成 Decision JSON）                  └─ acp:opencode（默认）/ acp:dsh / acp:codex / acp:mock
               │                                                         │ POST /api/worker/execute（x-worker-agent/model）
               │                                                         ▼
               │                                              acp-gateway :8085 /api/worker/execute
               │                                              （per-root 工作区，收集 files/checks，deploy.json 部署监管）
               ▼                                                         ▼
   AcpRunRequest（role/cwd/prompt/model/timeout/auto_approve_permissions）
               │
               ▼
   acp-bridge :8086 /api/acp/runs  ── 启动子进程 ──▶ ACP agent（`opencode acp` / `dsh acp` / codex ACP adapter / mock）
               ▲
               └── session/update（agent_message_chunk / agent_thought_chunk / tool_call / tool_call_update / usage_update）
                   session/request_permission（planner 拒绝；worker 允许 AllowOnce 优先）
                   session/prompt 响应（stopReason）
               │
               ▼ 返回 AcpRunResponse（output / tool_calls / stop_reason / acp_session_id / context_tokens）
   gateway 解析 → PlannerResponse（source=acp:<agent>） / ExecuteResponse（trace=真实工具调用）
               │
               ▼
orchestrator 继续 DAG / 上传产物到 artifact-service :8084 / 交付或等待人工验收
```

失败处理（保证不静默卡死）：

1. **Planner**：gateway 对 planner agent 输出解析 + DAG 校验，失败自动重试（`GATEWAY_PLANNER_MAX_ATTEMPTS` 默认 2）；仍失败返回错误 → orchestrator 记录 `plan.failed`，trigger 返回错误。**没有本地 planner 回退**（不会直连模型或模板兜底）。
2. **Worker**：`RuntimeRegistry` 按链（请求 hint → `WORKER_RUNTIME`/默认 `acp:<WORKER_AGENT>` → `WORKER_FALLBACK_RUNTIMES` 中的已注册 ACP runtime）执行；gateway 不可达/超时/5xx/4xx/非法响应属于 runtime 通道失败，切换到下一个 ACP runtime 并在 `RuntimeExecution.attempts` 留痕；orchestrator 写 `worker.runtime_fallback` 事件、trace `runtime.fallback`、`usage.executor +fallback`。worker 正常返回但 `checks` 失败是工作质量失败，**不切换 runtime**，由节点重试/返工处理。当前未配置回退时（默认仅 `acp:opencode`），runtime 失败直接让节点重试/失败。
3. **任务级失败**：worker checks 有任何 `passed=false`（含未产出文件、refusal 等）→ 节点按 attempt 重试，用尽后 root 失败并通知用户。

## 2. ACP 交互细节（acp-bridge 实现）

- 传输：子进程 stdio，换行分隔 JSON-RPC 2.0（官方 SDK `AcpAgent` + `Client.v1()` 处理）。
- 一次 run 的生命周期：
  1. 解析适配器启动命令（默认自动定位 opencode；配置适配器走 PATH/PATHEXT 解析，Windows `.cmd/.bat` 自动加 `cmd.exe /C`）；
  2. `initialize { protocolVersion: 1 }` → 记录 `agentInfo`；
  3. `session/new { cwd: <绝对路径>, mcpServers: [] }` → 记录 `sessionId`（如 `ses_...`）；
  4. 若请求带 `model`：`session/set_config_option { sessionId, configId: "model", value }`；
  5. `session/prompt { sessionId, prompt: [{type:"text", text}] }`；
  6. 持续处理 `session/update`：`agent_message_chunk` 累积 `output`；`agent_thought_chunk` 统计；`tool_call`/`tool_call_update` 维护工具调用表并映射为 `ToolTraceStep { tool, summary, ok, duration_ms }`；`usage_update` 记录 context tokens；
  7. `session/request_permission`：worker `auto_approve_permissions=true` 时按 `allow_once` 优先、其次 `allow_always`；planner `auto_approve_permissions=false` 一律 `Cancelled`；记录 grants/denials；
  8. 收到 prompt 响应读取 `stopReason` 并关闭连接；整体超时由 gateway 传入的 `timeout_ms` 控制，超时终止子进程并返回错误。
- 每次 run 一个新 ACP 会话/进程；多轮上下文由 im-service 最近历史 + gateway prompt 提供。
- `mock` ACP agent（`scripts/mock-acp-agent.mjs`）遵循同一协议：planner 输出确定性 JSON，worker 写工作区文件并上报 `tool_call`（`write_file`/`read_file`）与末尾 JSON `summary + checks`，不调用模型；用于 `-Deterministic` 栈与确定性回归。

## 3. 角色契约

### 3.1 Planner（面向人）

请求 `PlannerRequest { conversation_id, conversation_kind, trigger_id, requester_id, requester_name, text, history[] }`；
gateway prompt 包含：角色说明（只决策、不调用工具、不改文件）、最近对话历史、当前用户消息、决策规则（reply/confirm/plan、1–8 节点、acceptance、节点 instruction 要求）、严格 JSON schema；输出非法时附上一次错误/输出片段重试。
返回 `PlannerResponse`：`decision` + `reply` / `question,hints` / `title,acceptance,max_parallel,nodes[]` + `rationale,assumptions,source("acp:<agent>"),agent,acp_session_id,trace[]`。
gateway 校验：`decision` 合法；`reply/question` 非空；`plan` 节点 1–8、key 非空唯一、deps 存在且无环；`acceptance` 归一为 `auto|rule|human`。orchestrator 再做领域归一（key 清洗、kind 归一、`validate_plan`、含「人工验收」强制 human）。

### 3.2 Worker（面向任务）

请求沿用 `ExecuteRequest`（节点 key/title/kind/description/instruction、原始需求、依赖结果、attempt、revision_note、可选 runtime hint）。
gateway prompt 指定：工作目录 = root 共享工作区绝对路径；逐条完成 planner instruction；代码任务写源码+测试并实际运行；文档任务写 Markdown；前置结果与驳回修订意见必须落实；最终回复末尾输出 fenced JSON `{"summary","checks":[{"name","passed","detail"}]}`；`checks` 只描述本节点自己负责的交付物。
gateway 后处理：
1. 运行前快照工作区（相对路径 → 长度/修改时间/SHA-256，跳过 `.git/target/node_modules` 等）；
2. 运行后快照，新增/内容变化的文件（≤16 个、单文件 ≤512KB；跳过 `.db/.sqlite/.log/.lock/二进制/空文件/非 UTF-8`）读取为 `RuntimeArtifact`，其余记入 `skipped_files`；
3. 解析最终 JSON 得到 `WorkerReport{summary, checks}`；解析失败用回复尾部摘要；
4. 合并检查：agent 自报 checks + 强制「产物文件已落盘」（文件类节点未写文件即失败）+ `stop_reason=refusal` 失败；无检查时补默认；
5. trace = ACP 工具调用；若 agent 未调用工具则补一条 `acp_agent` 摘要；
6. 返回标准 `ExecuteResponse`：`usage.executor = acp-worker:<agent>`，`output` 含 `acp_session_id / acp_agent_name / stop_reason / files / context_tokens / permission_grants / deployment` 等。

## 4. HTTP API

### acp-bridge（`:8086`）

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | `service=acp-bridge`、默认 agent、适配器数量、最近运行数 |
| `GET /api/agents` | 适配器列表：`id/name/description/command/args/available/is_default`（不暴露 env） |
| `POST /api/acp/runs` | 执行一次 ACP prompt run：`AcpRunRequest{agent?,role,cwd,prompt,model?,timeout_ms?,auto_approve_permissions?}` → `AcpRunResponse` |
| `GET /api/acp/runs` / `GET /api/acp/runs/{id}` | 最近 100 条运行记录（内存；落盘 `runs.jsonl`） |

`AcpRunResponse` 字段：`run_id, agent, role, acp_session_id, agent_name, agent_version, stop_reason, output, thought_chars, tool_calls[], permission_grants, permission_denials, context_tokens, context_window, model_requested, duration_ms`。

### acp-gateway（`:8085`）

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | 状态、`implements=worker-runtime/v1`、`driver=acp`、bridge 可达性、角色绑定、最近运行/部署数 |
| `GET /api/agents` | 角色绑定 + 代理 bridge `/api/agents` |
| `POST /api/planner/decide` | `PlannerRequest` → `PlannerResponse`（失败/非法返回 502 `{error}`） |
| `POST /api/worker/execute` | `ExecuteRequest` → `ExecuteResponse`；请求头 `x-worker-agent` / `x-worker-model` 可按请求选择 ACP 适配器与模型（缺省用 `WORKER_AGENT` / `ACP_WORKER_MODEL`）；失败返回 502 `{error}`；工作区 `deploy.json` 触发部署监管 |
| `GET /api/runs`、`GET /api/runs/{id}` | 网关运行审计（`gateway-runs.jsonl`） |
| `GET /api/deployments`、`GET /api/deployments/{root_id}`、`POST /api/deployments/{root_id}/stop` | 本地部署监管记录与停止（`deployments.json`） |

### orchestrator 对接

- `ACP_GATEWAY_URL`（默认 `http://127.0.0.1:8085`；`off`/`none`/`0`/空串禁用 ACP，则无 planner 且无默认 worker runtime）。
- `WORKER_AGENT`（默认 `opencode`；`-Deterministic` 为 `mock`）同时决定 gateway 默认 worker 绑定与 orchestrator 内置 `acp:<WORKER_AGENT>` runtime id；`PLANNER_AGENT` 决定 gateway planner 绑定。
- Planner：`planner::decide_with_gateway` → gateway；任何错误返回给 trigger（记录 `plan.failed`），无本地回退；成功时 `Plan.source = "acp:<agent>"`，事件 `plan.decided` 与 Work 卡都带来源和 rationale。
- Worker：`engine::execute_node` 调 `RuntimeRegistry.execute(ExecuteRequest)`；`AcpWorkerRuntime` → gateway `/api/worker/execute`（`x-worker-agent` / 可选 `x-worker-model`）；`ExecuteRequest.runtime` 可按节点指定 ACP runtime；`WORKER_RUNTIMES_CONFIG` 注册 `acp:dsh` / `acp:codex` 等；`GET /api/runtimes` 暴露注册表/健康。
- `-Deterministic`：`start-all.ps1` 把 `scripts/examples/mock-agents.json` 作为 `BRIDGE_AGENTS_CONFIG`、`PLANNER_AGENT=WORKER_AGENT=mock`、`WORKER_RUNTIME=acp:mock`、`MOCK_AGENT_DELAY_MS=$StepDelayMs`；仍走完整 gateway/bridge/ACP 链路。

## 5. 适配器与多 ACP agent 演进

- 默认适配器：`opencode`，命令解析顺序：
  1. `ACP_OPENCODE_COMMAND` + `ACP_OPENCODE_ARGS`（默认 `acp`）；
  2. 扫描 `PATH`：`opencode.exe` → `opencode.cmd`（Windows 下若同目录存在 `node_modules/@opencode/cli/bin/opencode.exe` 自动改用该 exe，否则 `cmd.exe /C <cmd> acp`）→ Unix `opencode`；
  3. 回落 `opencode acp`。
- 其它 ACP agent：`BRIDGE_AGENTS_CONFIG`（示例 [scripts/examples/agents.json](../scripts/examples/agents.json)）：

```json
{
  "agents": [
    { "id": "opencode", "name": "OpenCode", "command": "opencode", "args": ["acp"] },
    { "id": "dsh", "name": "DeepSeek Harness (ACP)", "command": "dsh", "args": ["acp"] },
    { "id": "codex", "name": "Codex (ACP adapter)", "command": "codex-acp", "args": [] },
    { "id": "kode", "name": "Kode (ACP)", "command": "kode-acp", "args": [] }
  ]
}
```

  - 加载时对每个适配器执行 PATH 解析：Windows 裸命令名只匹配 `PATHEXT` 候选（跳过 npm/pnpm 的 extensionless Unix shim），`.cmd/.bat` 自动包 `cmd.exe /C`；Linux/macOS 用解析后的路径。
  - `GET /api/agents` 的 `available` 可看各适配器是否就绪（`codex-acp` 需本机安装对应 ACP 适配器）。
- 在 orchestrator 声明 runtime（`WORKER_RUNTIMES_CONFIG`，示例 [scripts/examples/runtimes.json](../scripts/examples/runtimes.json)）：

```json
{
  "runtimes": [
    { "agent": "codex", "name": "Codex (ACP)" },
    { "agent": "dsh", "name": "DSH (ACP)", "model": "可选模型名" }
  ]
}
```

- 选择示例：

```powershell
$env:BRIDGE_AGENTS_CONFIG = "scripts/examples/agents.json"
$env:WORKER_RUNTIMES_CONFIG = "scripts/examples/runtimes.json"
$env:WORKER_RUNTIME = "acp:dsh"      # 或 acp:codex；不设则默认 acp:opencode
# 可选：$env:WORKER_FALLBACK_RUNTIMES = "acp:codex,acp:opencode"
pwsh scripts/start-all.ps1 -Fresh
Invoke-RestMethod http://127.0.0.1:8082/api/runtimes
Invoke-RestMethod http://127.0.0.1:8086/api/agents
```

- 非 ACP 工具：不新增自研 CLI driver/local LLM loop；优先使用现成 ACP 适配器或成熟 ACP agent。

## 6. 验证（真实 opencode，非 mock）

```powershell
# 前置：opencode 已安装并完成登录（opencode auth list 有可用 provider）
pwsh scripts/verify-opencode.ps1 -NoBuild
```

该脚本：启动干净 6 服务栈（默认 ACP 模式，`/api/runtimes` 仅 `acp:opencode`、无本地回退）→ 通过 IM API 发送真实请求 →
`opencode planner` 产出动态 DAG → `opencode worker` 真实写文件、运行验证 → 收集 artifact 并下载校验（含 workspace 文件一致）→
检查工单 + blocks 关系 → 检查 gateway/bridge 运行记录、事件日志、IM 卡片 → 停止全部服务。

最近一次实际运行结果（2026-12-26，opencode v2.6.7，默认模型 `opencode-go/deepseek-v4.1-flash`）：

- **57 项检查全部 PASS**；
- `/api/runtimes` 仅注册 `acp:opencode`（healthy，无 fallback）；planner 约 13.0s 生成 2 节点动态 DAG（`plan_source=acp:opencode`，rationale/assumptions 已记录），root 约 72.9s 关闭；
- 2 个节点全部由 `acp-worker:opencode` 执行（无 `runtime.fallback` / `worker.runtime_fallback`），ACP bridge 记录 **10 次真实工具调用**、6 项检查通过；
- 交付物：`README.md`、`hello.js`，下载内容与工作区文件一致，仅文本交付物被收集（无数据库/日志/二进制）；
- 3 次 ACP 运行（1 planner + 2 worker）均为真实 opencode session（`ses_...`），gateway/bridge 运行日志落盘；工单 root `WO-0001` + 2 个子工单 + parent/blocks 关系；Work 卡携带根/子工单号。

相关验证：

| 命令 | 覆盖 | 最近结果 |
|------|------|---------|
| `cargo test --workspace` | 52 个单测（含 acp-bridge 5、acp-gateway 18、agent-orchestrator 14、workitem-service 5 等） | **52 passed** |
| `pwsh scripts/start-all.ps1 -Fresh -Deterministic` + `e2e-smoke.ps1` / `ws-check.mjs` / `ui-check.mjs` | mock ACP agent 经真实 gateway/bridge/ACP：确定性编排 + WS + UI | 68 / PASS / 28 项 PASS |
| `pwsh scripts/verify-interactions.ps1 -NoBuild` | 交互矩阵（三模式/三场景/三验收/三状态/三动作） | 51 项 PASS |
| `pwsh scripts/verify-todolist.ps1 -NoBuild` | 群聊 TodoList 全栈 + SQLite + Web 部署（真实 opencode） | 见 SYSTEM-DESIGN §4.1 |

## 7. 已知限制与下一步

- **一次 run 一个 ACP 会话**：planner 不保留会话记忆（靠最近 10 条历史）；后续可按 `conversation_id` 复用长驻 ACP 会话并流式推送中间事件到 IM。
- **权限策略**：worker 自动批准 `allow_once`，planner 一律拒绝；尚未按工具/路径做细粒度白名单或容器/沙箱隔离；worker 继承宿主用户权限，生产部署需要沙箱。
- **运行时回退**：只在已注册的 ACP runtime 间按配置回退；默认只注册 `acp:opencode`，不提供本地 runtime 回退。
- **多 ACP agent**：worker 已支持 `BRIDGE_AGENTS_CONFIG` + `WORKER_RUNTIMES_CONFIG` 注册与静态选择/回退；planner 仍是单 agent 角色绑定；无动态能力/成本路由。真实 dsh/codex E2E 依赖本机凭证与适配器安装。
- **会话取消**：HTTP 超时会终止子进程；尚无 `session/cancel` 主动取消与 UI 取消透传。
- **模型配置**：gateway 仅在设置 `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` 或 runtime `model` 时调用 `session/set_config_option(model)`（通过 `x-worker-model`），否则用 agent 默认模型。
