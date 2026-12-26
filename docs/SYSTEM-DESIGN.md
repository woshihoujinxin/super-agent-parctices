# Super Agent IM 系统设计

> 目标：直接对话 → **ACP Planner Agent 拆解任务** → **工单组件 + DAG** → **ACP Worker Agent 用真实工具干活** → 交付可验收的产出物。
> **Worker Runtime 抽象只保留 ACP driver**：runtime id 为 `acp:<agent>`（默认 `acp:opencode`）；`acp-gateway` + `acp-bridge` + ACP agent 是唯一执行族。
> 不再自研本地 LLM/确定性 worker、`agent-runtime` 服务、独立 `worker-runtime` crate 或 CLI driver。详见 [WORKER-RUNTIME.md](WORKER-RUNTIME.md)。
> Planner 同样只走 ACP（`acp-gateway /api/planner/decide` + `acp-bridge` + ACP agent），无本地 LLM/启发式回退。
> 确定性测试使用 **mock ACP agent**（`acp:mock`）经过真实 gateway/bridge/ACP 链路，不调用模型。
>
> 当前状态：真实 opencode planner + worker、工单组件、`deploy.json` 本地部署监管、群聊 TodoList 全栈闭环均已落地；验证结果见第 4 节。
> v11 完整内核中尚未落地的项（lease/CAS、独立 BFA 服务、容量准入、L0–L2 升级等）明确列在第 5 节，不把当前版本说成完整 v11。
>
> 相关文档：[ARCHITECTURE.md](ARCHITECTURE.md)（概念）、[ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md)（**Mermaid 架构图与组件数据流**）、
> [SEQUENCE.md](SEQUENCE.md)（任务编排时序：工单 + DAG）、[WORKER-RUNTIME.md](WORKER-RUNTIME.md)（Worker Runtime 抽象与 ACP agent 扩展）、
> [ACP-RUNTIME.md](ACP-RUNTIME.md)（ACP 运行时细节）、[WORKER-DESIGN.md](WORKER-DESIGN.md)、[SUPERAGENT-COMPARE.md](SUPERAGENT-COMPARE.md)、
> [IM-CLIENT-OPTIONS.md](IM-CLIENT-OPTIONS.md)（IM 选型）。

## 1. 全景

```text
                        浏览器（http://127.0.0.1:8081）
                        ┌───────────────────────────────┐
                        │ Web SPA（内嵌在 im-service）    │
                        │ 会话列表｜聊天/卡片｜工作台      │
                        └───────────┬───────────────────┘
                          REST + WebSocket(/ws)
                                    ▼
┌──────────────────────────────────────────────────────────────────────┐
│ im-service :8081          IM 网关 + 前端托管 + 实时广播                │
│  users / conversations / messages（state.json）                      │
│  触发规则：Agent 单聊全部触发；群聊仅 @超级助手/@agent 触发             │
│  AgentTrigger 附带最近 10 条对话历史供 planner agent 理解上下文         │
└───────────────┬──────────────────────────────▲───────────────────────┘
   POST /api/triggers（异步）                   │ POST /internal/agent/events
                ▼                               │（AgentFeedback 回调）
┌──────────────────────────────────────────────────────────────────────┐
│ agent-orchestrator :8082    Planner 调度 + 领域内核 + 验收/返工        │
│  planner 只走 ACP gateway（失败记录 plan.failed，无本地 planner 回退）   │
│  worker 走 Worker Runtime SPI：RuntimeRegistry（仅 acp:<agent>）       │
│    默认 acp:opencode；可选 acp:dsh / acp:codex（配置）；测试 acp:mock    │
│  ready set 并发 / max_parallel / 重试退避 / 验收 auto|rule|human       │
│  人工验收：accept / reject（revision_note 返工）/ cancel                │
│  roots.json + events.jsonl（plan.decided / worker.runtime_fallback …） │
└───────┬───────────────────────────────┬──────────────────┬──────────┘
        │ planner: POST /api/planner/decide │ worker: ExecuteRequest{runtime?}
        │                               │ 经 ACP RuntimeRegistry         │
        ▼                               ▼                              │
┌──────────────────────────────────────────────┐                          │
│ acp-gateway :8085  planner 通道 + ACP driver   │                          │
│  planner：面向人，历史+消息 → Decision JSON     │                          │
│  worker：按 x-worker-agent/model 选适配器；     │                          │
│          per-root 工作区快照/产物/检查/deploy   │                          │
│  runs 审计（gateway-runs.jsonl）               │                          │
└───────────────┬──────────────────────────────┘                          │
                │ AcpRunRequest {role,agent,cwd,prompt,model,timeout,auto_approve}
                ▼
┌──────────────────────────────────────────────────────────────────────┐
│ acp-bridge :8086    我们的 ACP v1 客户端桥（agent-client-protocol SDK） │
│  适配器注册（默认 opencode；BRIDGE_AGENTS_CONFIG 可加 dsh/codex 适配器）│
│  命令解析（PATH + Windows .cmd 包装）                                  │
│  initialize → session/new → set_config_option(model) → session/prompt │
│  处理 session/update 流（文本/thought/tool_call/usage）                │
│  处理 session/request_permission：planner 拒绝，worker 优先 allow_once │
│  runs 审计（runs.jsonl）                                              │
└───────────────┬──────────────────────────────────────────────────────┘
                │ ACP v1 over stdio (JSON-RPC 2.0, newline-delimited)
                ▼
      ACP agent 子进程：opencode acp（默认）/ dsh acp / codex ACP adapter /
      kode-acp / mock ACP agent（-Deterministic 测试，不调用模型）
                │
                ▼ worker 在 per-root 工作区写真实文件、跑真实测试
┌──────────────────────────────────────────────────────────────────────┐
│ artifact-service :8084   交付物存储：SHA-256 + blobs + index + 下载     │
│  orchestrator 把 gateway 收集到的文件产物上传，生成下载 URL             │
└──────────────────────────────────────────────────────────────────────┘
```

共享契约：`projects/contracts`（crate `super-agent-contracts`）；Web 资源：`projects/web-client`（`include_str!` 编译进 `im-service`）。

### 为什么这样拆

| 服务 | 变化原因 | 状态 | 可替换性 |
|------|---------|------|---------|
| im-service | UI/IM 形态、触发规则 | 有状态（JSON） | 高：换 Tailchat/Mattermost 只重写适配器 |
| agent-orchestrator | 调度策略、验收策略、ACP runtime 注册表 | 有状态（roots + events） | 中：领域核心，保留 |
| acp-gateway | planner prompt/契约 + ACP worker runtime driver（工作区/产物/检查/deploy.json） | 有状态（工作区 + 审计日志） | 高：换 ACP agent 只改适配器/runtime 配置 |
| acp-bridge | ACP 协议版本、适配器注册/启动、进程管理 | 轻状态（runs 日志） | 高：协议细节封装在官方 SDK 后 |
| workitem-service | 工单模型、关系/依赖、执行态与审计 | 有状态（state.json + events.jsonl） | 中：工单 + blocks 关系为事实源 |
| 部署监管（gateway 内置） | 从 `deploy.json` 启动/健康检查本地服务 | 轻状态（deployments.json + 子进程） | 中：单机进程监管，可替换为容器编排 |
| ACP agent（外部，opencode 默认） | 模型/工具/权限 | agent 自身会话 | 高：任意 ACP 兼容 agent 可通过配置替换（dsh / codex 适配器等） |
| artifact-service | 存储后端 | 有状态（index + blobs） | 高：换 S3/OSS 不改调用方 |
| contracts | 跨服务协议 | 纯库 | 版本化演进 |

## 2. 领域模型

### 2.1 官方 `dsh-superagent-prototype` 概念

- **Source → Trigger 入口**：外部消息先标准化为 `AgentTrigger`（含最近对话历史），再做意图判定。
- **Ticket 式 root + attempts**：根任务（`RootWork`）拆成 `WorkNode`；失败重试与人工驳回返工都有明确次数与历史。
- **Attention / 验收门**：只在必要时把决策交给人（`verify_ready`），人工动作统一为 `AgentAction`。
- **Single writer + 事件**：orchestrator 独占 root 状态写入；`events.jsonl` 只追加。

### 2.2 Worker 工作体系 v11 概念（已落地部分）

- **角色分工**：planner（面向人）只决策拆图；worker（面向任务）只执行一个 WorkItem；两者都是 **真实 ACP Agent**。
- **Worker Runtime 抽象（仅 ACP）**：orchestrator `src/runtimes.rs` 定义 `WorkerRuntime` trait + `RuntimeRegistry`；唯一实现 `AcpWorkerRuntime` 调 `acp-gateway /api/worker/execute`（`x-worker-agent` / `x-worker-model` 选 bridge 适配器）。不手写本地 LLM loop/确定性 worker/CLI driver。
- **DAG = 节点 + 依赖边**：建图后不可变；范围变更走「取消旧任务 + 新任务」。
- **ready set + max_parallel**：依赖全部 `done` 的节点可调度，按计划顺序取满并行上限。
- **验收策略**：`auto`（默认，检查通过即交付）/ `rule`（检查项全部通过即交付）/ `human`（等待人工）。
- **统一 Feedback 回写**：`AgentFeedback{message_id?}` 决定新建还是原地更新卡片。
- **安全网 waker**：定时扫 `Running` 的 root；启动时把遗留 `Running` 节点回收为 `Pending`。

### 2.3 Planner（面向人的 ACP Agent，无本地回退）

- 入口：`agent-orchestrator` 收到触发后发 `PlannerRequest{conversation_id, conversation_kind, trigger_id, requester, text, history[]}` 到 `acp-gateway /api/planner/decide`。
- gateway 组 prompt（角色规则 + 最近 10 条历史 + 当前消息 + 严格 JSON schema）→ bridge → ACP planner agent（默认 `opencode acp`；`-Deterministic` 为 `mock`；planner 权限请求被拒绝，保证只决策不动文件）。
- gateway 解析 agent 输出 JSON 并校验（`reply`/`confirm`/`plan` 字段、1–8 节点、唯一 key、未知依赖/环）；非法输出自动重试（`GATEWAY_PLANNER_MAX_ATTEMPTS=2`）。
- 返回 `PlannerResponse`（`source="acp:<agent>"`、`agent`、`acp_session_id`、`trace`）→ orchestrator 做领域归一（key 清洗、kind 归一、`validate_plan`、消息含「人工验收」强制 `human`）。
- 溯源：事件 `plan.decided` 记录 `decision/source/rationale/assumptions/nodes`；root 持久化 `plan_source/plan_rationale/plan_assumptions`；Work 卡与工作台展示 planner 来源与理由。
- **失败**：gateway 不可用 / 502 / 输出非法且重试后仍失败 → orchestrator 记录 `plan.failed`，trigger 返回错误；**没有本地 planner 回退**，不创建未校验工单。

### 2.4 Worker（面向任务的 ACP Agent）+ Runtime 选择

- **角色契约**：orchestrator 对每个 ready 节点构造 `ExecuteRequest`（instruction、前置结果、`revision_note`、可选 `runtime` hint），交给 `RuntimeRegistry`。
- **运行时选择**：`ExecuteRequest.runtime` hint > `WORKER_RUNTIME` > 配置 `default_runtime` > 派生 `acp:<WORKER_AGENT>`；随后 `WORKER_FALLBACK_RUNTIMES` / 配置 `fallbacks`（均须是已注册的 `acp:<agent>`）。`WORKER_RUNTIMES_CONFIG` 注册额外 ACP agent（如 `acp:dsh`、`acp:codex`）；`GET /api/runtimes` 暴露注册表/健康。
- **ACP driver**：`AcpWorkerRuntime` → `acp-gateway /api/worker/execute`（带 `x-worker-agent` / 可选 `x-worker-model`）→ `acp-bridge` → ACP agent。gateway 准备/读取 per-root 工作区（`projects/acp-gateway/artifacts/workspaces/<root_id>/`），做 SHA-256 快照 → 组 worker prompt → 运行 ACP agent（cwd=工作区绝对路径；自动批准 `allow_once` 权限请求）。
- ACP agent 使用自己的文件读写/命令工具完成 instruction（同 root 共享工作区文件；所有 `acp:*` runtime 共用同一个工作区根，可按节点切换 ACP agent）。
- gateway 运行后快照对比：新增/修改文件（≤16 个、≤512KB；跳过数据库/日志/二进制/空文件）作为产物；解析 agent 末尾 JSON 得到 `summary + checks`；追加强制检查「产物文件已落盘」（文件类节点未写文件即失败）、refusal 失败检查；返回标准 `ExecuteResponse`（`trace` 为 ACP `tool_call` 映射，`usage.executor=acp-worker:<agent>`）。
- **运行时失败 vs 工作质量失败**：只有 runtime 返回 `Err`（不可达/超时/5xx/4xx/非法响应）才由 registry 切换下一个已注册 ACP runtime，`RuntimeExecution.attempts` 记录失败项；orchestrator 写 `worker.runtime_fallback` 事件、trace `runtime.fallback` 失败步骤、`usage.executor +fallback`。worker 正常返回但 `status!=done` 或任何 `passed=false` 检查 → **不切换 runtime**，节点失败重试。
- **确定性测试**：`-Deterministic` 把 `scripts/mock-acp-agent.mjs` 注册为 bridge 适配器 `mock`（`acp:mock`），planner/worker 都走真实 gateway/bridge/ACP 协议；mock agent 不调用模型，planner 输出确定性 reply/confirm/plan JSON，worker 写工作区文件并回传 tool_call trace + summary/checks。
- **部署监管**：若 worker 在本次运行写入/修改了工作区根目录 `deploy.json`，gateway 停止旧部署 → 无 shell 启动 manifest 指定的服务（程序白名单 `node/python/python3/cargo/rustc`、端口占用检查或接管健康服务、stdout/stderr 写 `deploy.log`）→ 轮询 `health_url` 或 TCP `port`；成功追加 trace `deploy` + 检查 `部署健康检查通过`，失败则终止进程并把日志尾部写入失败检查（触发节点重试）；部署记录写 `deployments.json` 并暴露 `/api/deployments`。
- 验收：任何 `passed=false` 检查导致节点失败并按 attempt 重试；用尽则 root `failed`。worker prompt 要求 `checks` 只描述本节点负责的交付物，避免把下游节点职责误标为失败。

### 2.5 工单组件与 DAG（workitem-service）

- 拆解不是只存在内存 nodes 数组：orchestrator 在 `plan` 时强制调用 `POST /api/workitems/plan` 物化：
  - **根工单** `WorkItem{kind:"root", code:"WO-0001"}` = 验收容器 + DAG 根（保存 `root_state/acceptance_* / revision_note`）；
  - **子工单** `WorkItem{kind:"task", code:"WO-0002"...}` 与 DAG 节点 **1:1**（`node_key` 对应 `collect/draft/...`），保存 `status/attempt/result_summary/artifacts/checks/last_error`；
  - **关系** `WorkItemRelation`：`parent`（root→子工单）与 `blocks`（前驱工单→后继工单，**即 DAG 的边**）。物化时 Kahn 成环/未知依赖/重复 key 校验；幂等（同 root id 重复调用返回既有图）。
- **DAG 由工单 + blocks 关系推导**：`GET /api/roots/{root_id}/graph` 返回 `WorkItemGraph{root, items, relations, ready_ids}`；`ready_ids` = 自身 `idle` 且所有 blocks 前驱 `done` 的 task 工单。
- orchestrator 在派发/完成/失败/重试/取消/驳回重置/root 状态变化时同步执行态与 root 状态；每次变化追加 `workitem-service/events.jsonl`（`workitem.created/relation.created/execution.updated/root.state_changed`）。
- UI 工作台通过 `im-service → orchestrator → workitem-service` 的 `GET /api/roots/{id}/tickets` 展示工单面板：WO 编号、根/子工单、状态、blocks 前驱、依赖边、ready 集合；Work 卡节点与工作台节点都带工单号徽标。
- 当前调度循环仍由 orchestrator 本地 DAG 状态驱动并同步工单组件（工单组件 ready 计算可查询、E2E 已核对一致）；lease/CAS 驱动调度留给后续。

### 2.6 生命周期

```text
message(发送) ─▶ im-service 保存并广播 message.created（同时截取最近 10 条 history）
             ─▶ should_trigger? ──否──▶ 结束（普通群聊/普通单聊）
                    │是（剥离 @mention 文本）
                    ▼
             POST /api/triggers ─▶ planner（acp-gateway → acp-bridge → ACP planner agent）
                                    ├▶ reply: Agent 消息
                                    ├▶ confirm: Confirm 卡片
                                    ├▶ plan: 建不可变 DAG（每节点 instruction）
                                    └▶ 失败: 记录 plan.failed + 返回错误（不创建工单）
                                         │
      ┌──────────────────────────────────┴─────────────────────────────┐
      │ run_root：ready 节点 ≤ max_parallel 并发 → ACP RuntimeRegistry  │
      │   → gateway → bridge → ACP worker（工作区真实文件/命令）         │
      │   快照 diff → artifacts/checks/trace → orchestrator 上传 artifact│
      │   运行时失败按回退链尝试下一个 ACP runtime；checks 失败重试节点   │
      └──────────────────────────────────┬─────────────────────────────┘
                                         ▼
      finalize_root：汇总 artifacts（同名取最新）/checks/node_summaries → DeliveryBundle
        auto/rule → Closed；human → Verifying + Pending 待验收卡
                                 │ accept / reject / cancel
              accept → Closed；reject → 重置产物/校验节点及下游，带 revision_note 重新执行
```

## 3. 服务实现要点

### 3.1 contracts（`projects/contracts`）

IM 域：`User / UserKind / Conversation / ConversationKind / ChatMessage / SenderKind / HistoryTurn`；
卡片：`Card::{Work, Delivery, Confirm}`、`WorkCard`（`plan_source/plan_rationale`）、`NodeCard`（`ticket_id/ticket_code/tool_steps/trace`）、`DeliveryCard`、`AcceptanceInfo`、`ConfirmCard`、`CheckResult`；
工单组件：`WorkItem`、`WorkItemRelation`、`WorkItemGraph`；
Worker 轨迹：`ToolTraceStep { tool, summary, ok, duration_ms }`；
触发/动作：`AgentTrigger`（含 `history`）、`TriggerResponse`、`AgentAction`、`ActionResult`、`AgentFeedback`、`FeedbackAck`；
ACP 通道：`PlannerRequest`、`PlannerResponse`、`PlannedNodeSpec`；
产物/Runtime：`ArtifactMeta`、`ArtifactUpload`、`ExecuteRequest`（含 `instruction`、`runtime: Option<String>` hint）、`DependencyResult`、`ExecuteResponse`（含 `trace`）、`RuntimeArtifact`、`Usage`、`WORKER_RUNTIME_SPI="worker-runtime/v1"`。
`new_id(prefix)` / `now_iso()`；新增字段均 `#[serde(default)]`。

### 3.2 im-service（:8081，有状态）

- 种子用户/会话：`u_me`、`u_lin`、`u_chen`、`u_agent`；`c_agent`（与超级助手单聊）、`c_group`（研发协作群含 Agent）、`c_lin`。
- 接口：`/health`、`/api/bootstrap`、`/api/users`、`POST /api/conversations`（单聊去重）、`GET/POST /api/conversations/{id}/messages`、`POST /api/agent/actions`（代理 orchestrator）、`GET /api/roots/{id}/tickets`（代理 orchestrator）、`POST /internal/agent/events`（Feedback 新建/原地更新）、`GET /ws`（`hello/message.created/message.updated/conversation.created`）、`/` `/styles.css` `/app.js`。
- 触发时附带最近 10 条历史 `HistoryTurn{role,speaker,text}`（卡片消息以 `[卡片消息] 文本` 表示）。
- 触发规则：Agent 单聊全部触发；群聊含 Agent 时仅 `@超级助手/@agent/@super-agent` 触发。
- 调度失败兜底：向会话补一条 Agent 错误消息（例如 ACP planner 不可用）。
- 持久化：`projects/im-service/artifacts/data/state.json`。

### 3.3 agent-orchestrator（:8082，有状态）

- `POST /api/triggers`：幂等；`planner::decide_with_gateway`（仅 ACP gateway，无本地回退）→ 解析/归一/校验 → 三通道；`plan` 建图后立即返回 `root_work_item_id`。
- `POST /api/actions`：`accept/reject/cancel`；非法状态 400。
- `GET /api/roots`、`GET /api/roots/{id}`：全量状态（节点 instruction/result/trace、bundle、plan_*、revision_note）；`GET /api/roots/{id}/tickets` 代理 workitem-service 的工单 + DAG 图。
- `GET /api/runtimes`：ACP runtime 发现（`spi=worker-runtime/v1`、`default_runtime`、`fallbacks`、`runtimes[]` 含 descriptor + 健康）；`/health` 带 `worker_runtime` 摘要。
- 工单同步：`plan` 经 `workitems::materialize_plan` 强制物化 root/子工单 + parent/blocks 关系（并回填 `ticket_code`/节点 `ticket_code`）；派发/完成/失败/重试/取消/驳回重置/root 状态变化调用 `workitem-service` 同步（失败记录 `workitem.sync_failed` 事件）。
- ACP Runtime 注册表（`src/runtimes.rs`）：`WorkerRuntime` trait + `RuntimeRegistry` + 唯一实现 `AcpWorkerRuntime`（HTTP → gateway，带 `x-worker-agent`/`x-worker-model`）；内置 `acp:<WORKER_AGENT>`，`WORKER_RUNTIMES_CONFIG` 追加其它 ACP agent；`WORKER_RUNTIME`/`WORKER_FALLBACK_RUNTIMES` 选择与回退；`ExecuteRequest.runtime` hint 优先；`GET /api/runtimes` 探活。
- 调度：ready 节点置 `Running`、`attempt += 1`，并发调 `RuntimeRegistry.execute`；整批返回后写状态并推 Work 卡；`ExecuteResponse.trace` 存 `NodeResult.trace` 并映射到 `NodeCard.trace/tool_steps`；重试退避 `ORCH_RETRY_DELAY_MS`，`ORCH_MAX_ATTEMPTS` 用尽失败。
- 校验：runtime/agent 返回任何 `passed=false` 检查即节点失败并触发重试（不回退 runtime）；runtime 通道失败（`Err`）按 ACP runtime 回退链切换，并记录 `worker.runtime_fallback`、trace `runtime.fallback`、`usage.executor +fallback`。
- 验收：`auto` → `bfa:auto`；`rule` → `bfa:rule:checks-passed`；`human` → 等待；人工动作后 `acceptance_by=user:<name>`。
- 驳回：重置集合 = 产出过产物的节点 ∪ `draft|produce|doc|verify|test|review`，传播到所有下游；清空 bundle；`revision_note` 带入后续 `ExecuteRequest`；同名产物新结果覆盖。
- 持久化：`roots.json`、`events.jsonl`（`plan.decided`、`plan.failed`、`worker.runtime_fallback`、`root.*`、`node.*`、`acceptance.*`、`workitem.sync_failed` 等）。

### 3.4 acp-gateway（:8085，planner 通道 + ACP worker runtime driver + 部署监管）

- `POST /api/planner/decide`、`POST /api/worker/execute`；`GET /health`（`implements=worker-runtime/v1`、`driver=acp`、`bridge_ok`、`role_bindings`）、`GET /api/agents`、`GET /api/runs`、`GET /api/runs/{id}`、`GET /api/deployments`、`GET /api/deployments/{root_id}`、`POST /api/deployments/{root_id}/stop`。
- 默认绑定：`PLANNER_AGENT` / `WORKER_AGENT`（默认 `opencode`），可选 `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL`；worker 请求可用 `x-worker-agent` / `x-worker-model` 按请求覆盖（一个 gateway 服务多个 `acp:*` runtime），并写入运行审计。
- 并发闸：`GATEWAY_MAX_WORKER_RUNS`（默认 4，Semaphore）；超时：planner `120s`、worker `600s`（可配到 900s）、部署健康检查 `20s`。
- 输出解析/重试/校验、工作区快照 diff（跳过 `.db/.log/二进制/空文件`，≤16 个/≤512KB）、checks 合并见 §2.3/§2.4 与 [ACP-RUNTIME.md](ACP-RUNTIME.md)；`deploy.json` 部署监管见 §2.4。
- 运行时选择/回退不在 gateway（由 orchestrator `RuntimeRegistry` 负责）；gateway 是 ACP driver 的执行载体。
- 持久化：`projects/acp-gateway/artifacts/data/{gateway-runs.jsonl,deployments.json}` + `projects/acp-gateway/artifacts/workspaces/`。

### 3.5 acp-bridge（:8086，ACP 客户端桥 + 适配器注册表）

- `POST /api/acp/runs`、`GET /api/acp/runs`、`GET /api/acp/runs/{id}`、`GET /api/agents`、`GET /health`。
- 基于官方 `agent-client-protocol 5.10` 的 `Client.v1()`；`AcpAgent` 子进程启动；通知/权限处理器；流式工具 trace 映射；超时 kill；`runs.jsonl` 审计。
- 适配器：内置 `opencode`（自动解析 Windows `opencode.cmd`→ bundled `opencode.exe`，或 `ACP_OPENCODE_COMMAND`/`ACP_OPENCODE_ARGS`）；`BRIDGE_AGENTS_CONFIG` 注册其他 ACP agent（`dsh`=`dsh acp`、codex ACP adapter、`kode-acp`、`hermes-acp`、`mock`）；加载时解析 PATH，Windows 裸命令名只匹配 `PATHEXT` 候选（跳过离合的 Unix shim），`.cmd`/`.bat` 自动包 `cmd.exe /C`。
- 示例：`scripts/examples/agents.json`（ACP 适配器）、`scripts/examples/mock-agents.json`（确定性 mock ACP agent）、`scripts/examples/runtimes.json`（orchestrator ACP runtime 条目）。

### 3.6 workitem-service（:8087，工单组件）

- `POST /api/workitems/plan`（物化 root + task 工单 + parent/blocks 关系，幂等 + 成环校验）、`GET /api/roots/{root_id}/graph`（DAG 视图 + ready_ids）、`GET /api/workitems?root_id=`、`GET /api/workitems/{id}`、`POST /api/workitems/{id}/execution`（running/done/failed/idle/cancelled/reset）、`POST /api/roots/{root_id}/state`（root 工作流/验收状态）、`GET /api/events?root_id=`、`GET /health`。
- 存储：`projects/workitem-service/artifacts/data/{state.json,events.jsonl}`；详见 [projects/workitem-service/docs/README.md](../../projects/workitem-service/docs/README.md)。

### 3.7 artifact-service（:8084，有状态）

- `POST /api/artifacts`、`GET /api/artifacts`、`GET /api/artifacts/{id}`、`GET /api/artifacts/{id}/download`；SHA-256 摘要、blobs、`index.json`、RFC 5987 中文文件名。`ARTIFACT_PUBLIC_URL` 控制下载 URL 前缀。

### 3.8 web-client（内嵌 SPA）

- 三栏布局：会话栏、聊天流（气泡 + Work/Delivery/Confirm 卡）、工作台（DAG、planner rationale、**工单组件面板**、交付摘要/交付物/自检）。
- Work 卡显示根工单/节点工单号徽标、planner 来源（`Agent planner · opencode` / `Agent planner · mock`，`source=acp:*`）、节点 tool trace chips（含 `deploy` 部署步骤）、工具步数；Delivery 卡显示交付物下载、自检清单、验收按钮；Confirm 卡提供可点击提示并填入输入框。
- 工作台「工单组件 · WorkItem + blocks DAG」面板调用 `/api/roots/{id}/tickets`：展示 root/task 工单、`WO-xxxx`、状态、blocks 前驱、blocks 依赖边、ready 集合。
- WebSocket 增量事件按消息 id 幂等 upsert；动态文本 `escapeHtml`；无外部 CDN。

## 4. 运行与验证

环境：Rust 1.92+（Edition 2024）、PowerShell 7；默认模式需要 `opencode` CLI 已安装并认证（`opencode auth list` 有可用 provider）；浏览器回归另需本机 Chrome + 全局 Playwright。

```powershell
# 默认：6 个服务 + 真实 ACP 运行时（opencode planner/worker）
pwsh scripts/start-all.ps1 -Fresh
# 打开 http://127.0.0.1:8081
pwsh scripts/stop-all.ps1

# 确定性模式：mock ACP agent 经真实 acp-gateway → acp-bridge → ACP stdio（不调用模型）
pwsh scripts/start-all.ps1 -Fresh -Deterministic
```

可选环境变量（`start-all.ps1` 转发）：`PLANNER_AGENT`、`WORKER_AGENT`、`ACP_PLANNER_MODEL`、`ACP_WORKER_MODEL`、`BRIDGE_AGENTS_CONFIG`、`ACP_OPENCODE_COMMAND`、`ACP_OPENCODE_ARGS`、`WORKER_RUNTIME`、`WORKER_FALLBACK_RUNTIMES`、`WORKER_RUNTIMES_CONFIG` 等，完整表见下；Worker Runtime 与扩展见 [WORKER-RUNTIME.md](WORKER-RUNTIME.md)。

自动化验证（最近一次实际运行）：

| 命令 | 覆盖 | 结果 |
|------|------|------|
| `cargo test --workspace` | contracts(2)、artifact(2)、im-service(4)、web-client(1)、super-agent(1)、workitem-service(5)、agent-orchestrator(14：domain 3 + planner gateway-only 4 + ACP runtime/回退/`/api/runtimes` 7)、acp-bridge(5：mock ACP + 启动规范化)、acp-gateway(18：prompt/JSON/工作区产物/检查/重试/502/按请求选 agent/deploy) | **52 passed** |
| `cargo clippy --workspace --all-targets` | 静态检查 | **0 warnings** |
| `pwsh scripts/verify-opencode.ps1 -NoBuild` | **真实 opencode** 全链路：`/api/runtimes` 仅 `acp:opencode`（无本地回退）→ ACP planner 生成 2 节点动态 DAG（13.0s）→ ACP worker 写真实文件/测试（root 72.9s）→ 10 次工具调用/6 项检查 → 2 个产物（hello.js、README.md）与 workspace 一致 → 工单/关系/IM 卡片/审计 | **57 项检查 PASS** |
| `pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60` + `pwsh scripts/e2e-smoke.ps1` | mock ACP agent（真实 gateway/bridge/ACP）：健康 + `/api/runtimes` 仅 `acp:mock` + bridge mock 适配器；reply/confirm/plan；research 4 节点 DAG、产物、工单关系；人工验收驳回/修订/接受；群聊规则；事件与审计 | **68 项断言 PASS** |
| `node scripts/ws-check.mjs`（确定性模式） | WebSocket `hello` + `message.created` 实时事件 | PASS |
| `node scripts/ui-check.mjs`（确定性模式） | 真实 Chrome：加载、发需求、DAG 卡 + planner 标识 + trace chips、交付卡、artifact 链接、工作台 rationale、工单面板、人工驳回→接受、Confirm 卡提示点击、建群 + @ 触发、无控制台错误 | **28 项 PASS** + 6 张截图 |
| `pwsh scripts/verify-interactions.ps1 -NoBuild`（确定性模式） | 三种交互模式、三种会话场景、三种验收 auto/rule/human、人工状态 pending→rejected→accepted、动作 accept/reject/cancel、工单同步 | **51 项检查 PASS** |
| `pwsh scripts/verify-todolist.ps1 -NoBuild`（真实 opencode） | 群聊 @超级助手 全栈 TodoList（SQLite + REST + 前端 + 测试）+ `deploy.json` 自动部署 + 健康/CRUD/SQLite 持久化 + 工单 DAG | **69 项检查 PASS**（7 节点 / 13 产物 / 108 次工具调用 / 11 个 ACP 会话 / 1279s；部署 `http://127.0.0.1:18420`，SQLite `data/todos.db`） |

截图（`docs/assets/`）：

| | |
|---|---|
| ![首屏](assets/ui-01-home.png) | ![自动验收交付（含 planner 标识与 worker trace）](assets/ui-02-delivery.png) |
| ![待人工验收](assets/ui-03-pending-verify.png) | ![驳回返工后](assets/ui-04-reworked.png) |
| ![接受交付](assets/ui-05-accepted.png) | ![群聊 @ 触发](assets/ui-06-group.png) |

### 4.1 TodoList 验收（真实 opencode）

`pwsh scripts/verify-todolist.ps1 -NoBuild` 最近一次实际运行结果（2026-12-26）：

- **69 项检查全部 PASS**；群聊 `@超级助手` 提出 TodoList 全栈需求（SQLite + REST API + Web 前端 + 测试 + `deploy.json`）；
- `acp:opencode` planner 约 39s 生成 **7 节点动态 DAG**（design_spec, backend_build, frontend_build, tests, deploy, deploy_verify, docs）；全部由 `acp-worker:opencode` 执行，**108 次真实工具调用**，无 runtime 回退；
- 根任务耗时 **1279s** 关闭；产出 **13 个交付物**（docs/design.md、db.js、deploy.json、package.json、public/app.js、public/index.html、public/styles.css、server.js、test/api.test.js、README.md、VERIFICATION.md、verify-deploy.mjs、verify-report.json）；
- gateway 部署监管自动启动服务 **http://127.0.0.1:18420**（`/api/health` 健康），SQLite 数据库位于工作区 `data/todos.db`；前端页面、CRUD API（POST/GET/PATCH/DELETE）、`done=true` 落库、删除后数据库行移除均通过真实 HTTP + SQLite 查询验证；
- 工单组件：root `WO-0001` + 7 个 task 工单、7 parent + 8 blocks 关系、ready 集合清空；Work/Delivery 卡携带工单号与工具 trace；gateway/bridge 共记录 11 个真实 opencode ACP 会话，无 fallback。

### 环境变量

| 服务 | 变量 | 默认值 |
|------|------|--------|
| acp-bridge | `BRIDGE_BIND` / `BRIDGE_DATA_DIR` / `BRIDGE_DEFAULT_AGENT` / `BRIDGE_DEFAULT_TIMEOUT_MS` / `BRIDGE_MAX_TIMEOUT_MS` / `BRIDGE_AGENTS_CONFIG` / `ACP_OPENCODE_COMMAND` / `ACP_OPENCODE_ARGS` / `MOCK_AGENT_DELAY_MS` | `127.0.0.1:8086` / `projects/acp-bridge/artifacts/data` / `opencode` / `600000` / `900000` / 未设置（内置 opencode）/ 自动解析 / `acp` / `0`（mock agent 延迟） |
| acp-gateway | `GATEWAY_BIND` / `ACP_BRIDGE_URL` / `GATEWAY_WORKSPACE_ROOT` / `GATEWAY_DATA_DIR` / `PLANNER_AGENT` / `WORKER_AGENT` / `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` / `GATEWAY_PLANNER_TIMEOUT_MS` / `GATEWAY_WORKER_TIMEOUT_MS` / `GATEWAY_PLANNER_MAX_ATTEMPTS` / `GATEWAY_MAX_WORKER_RUNS` / `GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS` | `127.0.0.1:8085` / `http://127.0.0.1:8086` / `projects/acp-gateway/artifacts/workspaces` / `projects/acp-gateway/artifacts/data` / `opencode` / `opencode` / 未设置 / 未设置 / `120000` / `600000`（上限 900000） / `2` / `4` / `20000` |
| workitem-service | `WORKITEM_BIND` / `WORKITEM_DATA_DIR` | `127.0.0.1:8087` / `projects/workitem-service/artifacts/data` |
| agent-orchestrator | `ORCH_BIND` / `ORCH_DATA_DIR` / `ARTIFACT_URL` / `IM_URL` / `ACP_GATEWAY_URL` / `WORKITEM_URL` / `WORKER_AGENT` / `WORKER_RUNTIME` / `WORKER_FALLBACK_RUNTIMES` / `WORKER_RUNTIMES_CONFIG` / `ORCH_MAX_ATTEMPTS` / `ORCH_RETRY_DELAY_MS` / `ORCH_SWEEP_MS` | `127.0.0.1:8082` / `projects/agent-orchestrator/artifacts/data` / `http://127.0.0.1:8084` / `http://127.0.0.1:8081` / `http://127.0.0.1:8085`（`off`/`none`/`0`/空串禁用）/ `http://127.0.0.1:8087`（可关闭）/ `opencode` / 派生 `acp:<WORKER_AGENT>` / 无（`off`/`none`/`-` 关闭）/ 未设置 / `3` / `400` / `1000` |
| im-service | `IM_BIND` / `IM_DATA_DIR` / `ORCHESTRATOR_URL` / `IM_TRIGGER_TIMEOUT_MS` | `127.0.0.1:8081` / `projects/im-service/artifacts/data` / `http://127.0.0.1:8082` / `180000`（start-all；代码默认 `120000`） |
| artifact-service | `ARTIFACT_BIND` / `ARTIFACT_DATA_DIR` / `ARTIFACT_PUBLIC_URL` | `127.0.0.1:8084` / `projects/artifact-service/artifacts/data` / `http://<bind>` |

## 5. 当前边界与下一步

**已真实落地**

- Worker 执行只保留 **ACP driver**：`acp-gateway` + `acp-bridge` + ACP agent；默认 `acp:opencode` 端到端真实验证（57 项检查）；`acp:mock` 通过真实 ACP 协议驱动确定性测试（planner + worker）。
- Planner 只走 ACP：真实 opencode planner 动态拆解 DAG（reply/confirm/plan 三模式端到端）；无本地 LLM/启发式 planner 回退。
- Worker Runtime 抽象收在 orchestrator：`WorkerRuntime` trait + `RuntimeRegistry` + `AcpWorkerRuntime`；`GET /api/runtimes`；`ExecuteRequest.runtime` hint、`WORKER_RUNTIME`、回退链；网关按 `x-worker-agent`/`x-worker-model` 支持多 ACP 适配器；bridge 支持适配器注册 + PATH/Windows `.cmd` 启动规范化。
- 工单组件（root/task 工单、parent/blocks 关系推导 DAG、ready、执行态同步、审计）、本地部署监管（`deploy.json` → 健康检查/服务管理）、交付/自检/验收/驳回返工/取消、IM 卡片、工作台（DAG/工单面板/trace/planner 溯源）均可用。

**仍未实现 / 需生产化**

- **身份与权限**：用户固定 `u_me`，无登录/鉴权，CORS 全开放；任何能访问 API 的人都能触发 agent/审批。
- **持久化与多实例**：每服务单进程 JSON/JSONL + 文件工作区；orchestrator/acp-gateway/im-service 重启状态/WS 广播/许可信号量都是单机；无 Postgres/Redis/对象存储/分布式锁。
- **ACP 会话与多 agent 路由**：一次 gateway 调用一个新 ACP 会话（无持久 planner 会话，靠 history）；无 `session/cancel` 透传（只有超时 kill）；worker 支持多 ACP 适配器注册与静态选择/回退，但无按能力/成本/健康度动态路由，planner 仍单 agent 角色绑定。
- 真实多 ACP agent 验证：`dsh`（`dsh acp`）与 `kode`（`kode-acp`）的适配器注册/启动/健康/ACP 握手已通过实操验证（Windows `.cmd` 包装）；但模型调用受本机配置限制（`dsh` provider 错误 550、`kode-acp` 未配置 model pointer），`codex-acp` 未安装，尚未跑通除 opencode 外的真实模型端到端。
- **不支持非 ACP 工具自研接入**：按设计不再手写 local/CLI driver 或直连 LLM loop；非 ACP 工具应使用现成 ACP 适配器或成熟 ACP agent。
- **Worker 安全隔离**：opencode 以宿主用户执行工具并自动批准权限请求（`allow_once`），prompt 约束不越出工作区但缺少容器/文件系统/网络/资源硬隔离与每节点权限白名单；planner 权限请求被拒绝但 agent 进程本身仍有完整宿主能力。
- **v11 内核缺口**：无独立 BFA 服务与 `businessStatus` 分权、无 lease/CAS 与防晚到结果、无容量准入/配额/预算、无 L0→L1→L2 升级链与超时收口；调度循环仍由 orchestrator 本地 DAG 状态驱动并同步工单组件。
- **其他**：无文件/图片上传、已读回执、历史分页；worker 单文件 >512KB 不收集（跳过列入 skipped）；opencode 模型默认走其配置（可用 `ACP_*_MODEL` 或 runtime `model` 覆盖）。

**下一步优先级**

1. 生产化基础：OIDC 鉴权与审批授权、Postgres 持久化（roots/events/runs/im）、S3/OSS 产物存储、关闭开放 CORS。
2. Agent 安全沙箱：每 root/节点容器或受限沙箱（cwd 绑定、网络隔离、CPU/内存/时限）、按工具白名单裁剪 ACP 权限、输出/命令审计。
3. ACP 会话增强：按 conversation 复用长驻 planner ACP 会话；流式中间事件（thought/tool calls）实时推到 IM 工作台；`session/cancel` 与取消任务透传。
4. 多 ACP agent：在凭证就绪机器上验证 `dsh acp` / codex ACP adapter 真实 E2E；基于 `GET /api/runtimes` 与健康/成本做动态选型。
5. v11 内核补全：独立 BFA 服务、lease/CAS 与 stale 丢弃、容量准入与预算、L1/L2 升级卡与超时收口。
