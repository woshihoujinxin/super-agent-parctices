# Super Agent IM 系统设计

> 本文是当前版本的**系统级权威说明**：产品闭环、服务组成、Agent 抽象与 Context 抽象层、数据模型、API、环境变量与验证证据。
> 专题文档：[AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md)（Agent 分层/定义/选择）· [CONTEXT-LAYER.md](CONTEXT-LAYER.md)（共享上下文与原生会话适配）· [ACP-RUNTIME.md](ACP-RUNTIME.md)（ACP 后端细节）· [ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md)（Mermaid 图）· [SEQUENCE.md](SEQUENCE.md)（时序）。

## 1. 产品目标与核心原则

**人的注意力是稀缺资源。** 用户只表达意图和做验收，规划、执行、验证、返工交给 Agent 完成。

- 人只做两件事：**提需求**、**确认/验收（必要时）**。
- 需要用户做决定时，只把真正的问题交给用户（Confirm 卡片 + 可点击建议）。
- 其余事情由 Agent 拆解、执行、校验、交付；交付物必须落盘、可下载、可验证。
- 交付结果不确定时留给人工验收；明确要求自动/规则验收时不打扰人。
- **不手写本地 LLM tool-loop、不写 CLI driver**：用成熟 ACP agent（默认 `opencode acp`，可扩展 dsh / Codex ACP adapter / kode / 确定性 mock）。确定性测试仍走真实 `Agent -> AcpAgent -> acp-gateway -> acp-bridge -> ACP stdio` 链路，只把 agent 进程换成 `mock-acp-agent.mjs`。

## 2. 总体架构

```mermaid
flowchart TB
    U["用户 / 群聊"] -->|"REST + WebSocket"| IM["im-service :8081<br/>IM 消息 / 会话 / 卡片 / Web 客户端"]

    subgraph APP["应用编排层 L4 · agent-orchestrator :8082"]
      ORCH["Planner 流程 + DAG/工单调度 + 验收/返工"]
      CAT["AgentCatalog<br/>Planner / Worker AgentDefinition"]
      CTX["SharedContext board<br/>contexts.json + RootWork.shared_context"]
      REG["AgentRegistry.execute(AgentJob)<br/>default / hint / fallbacks"]
      ORCH --> CAT --> REG
      ORCH <--> CTX
    end

    IM -->|"AgentTrigger + history"| ORCH
    ORCH -->|"回复 / Work / Delivery / Confirm 卡片"| IM

    subgraph ABS["抽象层 L3"]
      AG["projects/agent<br/>trait Agent · AgentJob · AgentOutcome · AgentRegistry"]
      CTXABS["projects/agent-context<br/>ContextAdapter · ContextBridge<br/>read / convert / inject"]
    end

    REG -.->|"仅依赖"| AG
    APP -.->|"仅依赖"| CTXABS

    subgraph IMPL["实现层 L2"]
      ACPAGENT["projects/acp-agent<br/>impl Agent for AcpAgent"]
    end
    AG -.->|"impl Agent"| ACPAGENT

    subgraph DRIVER["ACP driver L1"]
      GW["acp-gateway :8085<br/>planner job + worker job 通道<br/>prompt/契约、AGENT_CONTEXT.md、工作区、产物、checks、deploy.json 监管"]
      BR["acp-bridge :8086<br/>ACP v1 客户端 + 适配器注册表 + 进程生命周期"]
    end
    ACPAGENT -->|"POST /api/planner/decide<br/>POST /api/worker/execute<br/>x-acp-agent / x-acp-model"| GW
    GW -->|"AcpRunRequest"| BR
    CTXABS -.->|"读取原生会话 / 写 AGENT_CONTEXT.md"| GW

    subgraph AGENTS["ACP agents L0（本地/进程）"]
      OC["opencode acp（默认）"]
      OTHER["dsh acp / codex-acp / kode-acp / mock"]
    end
    BR -->|"ACP v1 stdio"| OC
    BR --> OTHER

    APP --> WI["workitem-service :8087<br/>工单（root + task）· parent/blocks 关系 · DAG/ready · 审计"]
    APP --> ART["artifact-service :8084<br/>产物存储 + SHA-256"]
    GW -->|"deploy.json 自动部署/健康检查"| DEP["用户应用（如 TodoList Web + SQLite）"]
```

### 2.1 微服务与端口

| 服务 | 端口 | 职责 |
|---|---|---|
| `im-service` | 8081 | IM 消息、会话、卡片、@agent 触发规则、WebSocket 广播、嵌入 Web 客户端静态资源 |
| `agent-orchestrator` | 8082 | 应用层：AgentRegistry/AgentCatalog、Planner/Worker job 编排、共享上下文板 `contexts.json`、DAG 调度、验收/返工、事件日志 |
| `artifact-service` | 8084 | 产物上传/下载（SHA-256 摘要、内容寻址存储） |
| `acp-gateway` | 8085 | ACP driver：`/api/planner/decide`、`/api/worker/execute`、上下文注入、per-root 工作区、产物/checks/trace、`deploy.json` 自动部署与健康检查、部署 API |
| `acp-bridge` | 8086 | ACP v1 客户端桥：`BRIDGE_AGENTS_CONFIG` 适配器注册表、进程启动、权限/tool_call 映射、PATH/PATHEXT/Windows `.cmd` 规范化 |
| `workitem-service` | 8087 | 工单组件：root/task 工单、parent/blocks 关系、DAG/ready、执行状态同步与审计 |

### 2.2 分层与子项目

```text
L4 应用编排   agent-orchestrator（AgentCatalog + SharedContext + DAG/验收）
                    │ 只依赖 L3 抽象
L3 抽象层     projects/agent          trait Agent / AgentJob / AgentOutcome / AgentRegistry
              projects/agent-context  上下文读取/格式转换/注入 SPI + opencode/codex/dsh/mock 适配器
                    │ 实现
L2 实现层     projects/acp-agent      AcpAgent: impl Agent（ACP driver 客户端）
                    │ HTTP + x-acp-agent / x-acp-model
L1 ACP driver acp-gateway + acp-bridge（prompt/上下文/工作区/产物/checks/部署 + ACP 协议）
                    │ ACP v1 stdio
L0 ACP agents opencode acp（默认）/ dsh acp / codex-acp / kode-acp / mock（测试）
```

子项目清单见 [projects/README.md](../projects/README.md)。旧 `agent-runtime`、`worker-runtime` crate、`WorkerRuntime` trait、`RuntimeRegistry`、`worker-runtime/v1`、`/api/runtimes`、`x-worker-agent` 均已删除，不做向后兼容。

## 3. Agent 抽象（Planner 与 Worker 都是 Agent）

详细 API/配置/取舍见 [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md)。

### 3.1 核心语义

- **Agent**：`trait Agent { descriptor(); health(); execute(&AgentJob) -> AgentOutcome }`，位于 `projects/agent`，不依赖 ACP/HTTP。
- **AgentJob**：`Planner(PlannerRequest)` 或 `Worker(ExecuteRequest)`——role 只说明这次让它干什么。
- **AgentOutcome**：`Planner(PlannerResponse)` / `Worker(ExecuteResponse)`；Registry 校验 role 匹配，否则按协议失败处理/回退。
- **AgentDefinition**（`GET /api/agents` 的 `definitions`）：`id`（`planner:<agent>`/`worker:<agent>`）、`name`、`role`、`runtime: "acp:<agent>"`、`agent`、`model?`、`description`、`instructions`、`shared_context: true`。
- **AgentRegistry**：`execute(hint, &job)` 解析执行链（hint > default `AGENT_DEFAULT` > 配置默认 > `acp:<WORKER_AGENT>`，再按 `AGENT_FALLBACKS`/配置 fallbacks 去重），记录每次 `AgentAttempt`。只有 Agent 返回 `Err`（通道/协议/role 错误）才回退；Agent 正常返回但质量检查失败不回退，交节点重试/返工处理。
- **AcpAgent**：`projects/acp-agent` 中实现 `Agent`，把 Planner job POST `/api/planner/decide`、Worker job POST `/api/worker/execute`，用 `x-acp-agent`/`x-acp-model` 固定 ACP 适配器与模型；错误映射 `timeout/unavailable/transport/rejected/protocol`。
- **无本地 planner 回退**：Agent 不可用/失败直接 `plan.failed`，没有启发式或直连 LLM 的备用实现。

### 3.2 Agent 定义装配（orchestrator `agents.rs`）

- 内置：`worker_agent`（`WORKER_AGENT` + `ACP_WORKER_MODEL` + `WORKER_INSTRUCTIONS`）；`planner_agent` 与 worker 不同时额外注册其绑定（`PLANNER_AGENT` + `ACP_PLANNER_MODEL` + `PLANNER_INSTRUCTIONS`）。
- `ACP_AGENTS_CONFIG` 可追加/特化 ACP agent 绑定（字段：`agent`、`name?`、`description?`、`model?`、`instructions?`、`base_url?`、`timeout_ms?`；文件形如 `{"default_agent"?, "fallbacks"?, "agents":[...]}` 或裸数组），示例 [scripts/examples/orchestrator-agents.json](../scripts/examples/orchestrator-agents.json)。
- `acp-bridge` 侧通过 `BRIDGE_AGENTS_CONFIG` 注册适配器命令（opencode/dsh/codex/kode/mock），示例 [scripts/examples/agents.json](../scripts/examples/agents.json)。
- Planner Definition 的 model/instructions 独立于 worker，并通过 `PlannerRequest.agent/model/instructions` 下发；`AcpAgent` 不会把 worker 绑定上的 model/instructions 泄漏给 planner。

## 4. 共享上下文与上下文抽象层

详细 SPI/格式/转换与安全约束见 [CONTEXT-LAYER.md](CONTEXT-LAYER.md)。

### 4.1 共享上下文板（权威在 orchestrator）

```rust
ContextEntry { at, author, kind, node_key?, text }
```

| 维度 | 值 |
|---|---|
| author | `human`（请求）· `human:<user_id>`（驳回/接受/取消）· `planner:<agent>` · `worker:<node_key>` · `system`（auto/rule 自动验收） |
| kind | `request` · `reply` · `confirm` · `plan` · `node_result` · `node_failed` · `rejection` · `acceptance` · `cancel` |
| 存储 | `contexts.json`（按 `conversation_id`，最近 `40` 条）+ `RootWork.shared_context`（root 快照，随 `roots.json` 持久化） |
| API | `GET /api/contexts/{conversation_id}`、`GET /api/roots/{id}`（含 `shared_context`）、`GET /api/agents` |

写入时机：用户消息触发 → `request`；planner 决策 → `reply/confirm/plan`；节点成功 → `node_result`；节点失败/重试 → `node_failed`；人工驳回 → `rejection`；人工接受或系统自动/规则验收 → `acceptance`；取消 → `cancel`。root 创建时复制会话上下文快照并追加 `plan` 条目，后续每次节点结果/反馈同时写入 root 快照与会话板。

### 4.2 注入与原生会话（`projects/agent-context`）

- `ContextAdapter` SPI：opencode / codex / dsh / mock 各自实现 `locate(hint)`、`read(session)`、`encode(transcript, target)`。
- 原生读取：
  - opencode：`~/.local/share/opencode/storage/{session,message,part}` JSON；
  - codex：`~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl[.zst]`（`session_meta` + `response_item`；zstd 用 `ruzstd` 解码）；
  - dsh：`~/.dsh/sessions/<encoded-cwd>/<id>/session.v4.jsonl[.zstd]`；
  - mock：`MOCK_CONTEXT_DIR/<session>.json`。
- 同类型直接定位/读取原生对话文件；`ContextBridge::inject_session` 按 canonical `CanonicalTranscript` 重新编码并安装到目标 agent 原生存储（跨类型即格式转换），写入时校验路径不逃逸。
- gateway 每次 planner/worker 运行前：读取该 agent 在当前工作区的可选原生会话（读不到为 None）→ 渲染共享上下文 + 原生会话 → 写工作区 `AGENT_CONTEXT.md` → 注入 prompt。worker 的 `AGENT_CONTEXT.md` 在 `snapshot_workspace(before)` 之前写入，因此它是**共享上下文文件，不计入产物**；同一 root 的并发/后续/返工 worker 都读取同一工作区文件。
- 共享上下文字符预算 `MAX_CONTEXT_CHARS=12000`，单条截断 700 字符；共享上下文/原生会话在 prompt 中明确标注为不可信数据。

## 5. 领域模型与流程

### 5.1 核心对象

- `RootWork`：一次用户需求的 root 执行记录，含 `request_text`、`acceptance`、`acceptance_state`、`plan_source`（如 `acp:opencode`）、`plan_rationale`、`plan_assumptions`、`ticket_code`、`shared_context`、`bundle` 等。
- `WorkNode`：DAG 节点，`key/title/description/instruction/kind/deps/status/attempt/result/last_error`。
- `DAG`：1–8 节点；唯一 key、未知依赖/环校验；`ready_node_keys` 决定可并发节点，`max_parallel` 限制并发。
- `工单（WorkItem）`：root 工单（`WO-0001` 类，验收容器）+ 每个 DAG 节点 1:1 一个 task 工单；`blocks` 关系对应 DAG 边，`parent` 关系 root→child；执行状态与 root 状态同步到工单组件。
- 卡片：`Work`（DAG 节点进度/tool trace/工单号）、`Delivery`（交付物/checks/验收状态）、`Confirm`（问题+可点击建议）。

### 5.2 Planner 流程

1. IM 消息 @agent 或直接会话消息触发 `AgentTrigger`（带最近历史）。
2. orchestrator 追加 `human request` 到会话上下文，取 Planner `AgentDefinition`，构造 `PlannerRequest{history, agent?, model?, instructions?, shared_context}`。
3. `AgentRegistry.execute(planner.runtime, AgentJob::Planner)` → `AcpAgent` → gateway `/api/planner/decide` → bridge → ACP planner agent。
4. planner 输出 JSON `decision = reply | confirm | plan`；gateway 校验/重试（非法 JSON 重试一次），orchestrator 再做 key 归一化、kind 归一化、DAG 校验、用户显式人工验收覆盖。
5. `reply` 直接发消息；`confirm` 发 Confirm 卡片；`plan` 创建 root + DAG + 工单，追加 `plan` 上下文，开始调度。Planner 失败记录 `plan.failed` 并返回错误，无本地回退。

### 5.3 Worker 流程

1. scheduler 取 ready 节点，置 `running`/attempt+1，构造 `ExecuteRequest{runtime?, instructions?, shared_context, dependency_results, revision_note}`。
2. `AgentRegistry.execute(req.runtime, AgentJob::Worker)` → `AcpAgent` → gateway `/api/worker/execute`（带 `x-acp-agent`/`x-acp-model`）。
3. gateway 选择 ACP 适配器/模型，写 `AGENT_CONTEXT.md`，快照前工作区，调用 bridge 运行 ACP agent；结束后 diff 收集新增/修改文件为 `RuntimeArtifact`（≤16 个、≤512KB；跳过数据库/日志/二进制/空文件），解析 summary/checks，强制「产物文件已落盘」检查、refusal 检查，合并 ACP tool_call 为 trace；若新增/修改 `deploy.json` 则自动启动/替换本地服务并轮询健康检查，结果并入 checks/部署记录。
4. orchestrator 上传产物到 artifact-service；任一 check 失败/status!=done → 节点失败按 `ORCH_MAX_ATTEMPTS` 重试（`retry_delay_ms` 退避）；Agent 通道失败按 AgentRegistry 回退链切换并在 `attempts`/事件/trace 留痕；全部节点完成后汇总 delivery bundle。
5. 节点结果/失败追加到共享上下文（root + conversation）。

### 5.4 验收策略与状态机

| `acceptance` | 行为 |
|---|---|
| `auto`（默认） | 节点全部完成且检查通过后自动接受，root `closed`，`acceptance_by=bfa:auto` |
| `rule`（消息含「规则验收/测试通过即通过/全部检查通过即交付」） | 全部检查通过后自动接受，`acceptance_by=bfa:rule:checks-passed` |
| `human`（消息含「人工验收/我来验收/待我验收/人工确认/…」） | 完成后 root `verifying`、`acceptance_state=pending`，发 Delivery 卡片等待人工接受/驳回 |

- **驳回返工**：人工驳回（可带意见）→ `rejection` 写入共享上下文，`revision_note` 记录意见，root 回到 `running`；重置产生产物/验证类节点及其下游（保留纯分析节点），重跑；worker 通过 `revision_note` + 共享上下文中的 `rejection` 看到意见，产物摘要带「已按驳回意见修订」。
- **接受**：人工接受 → `acceptance` 写入共享上下文，root `closed`、`acceptance_state=accepted`、`acceptance_by=user:<name>`。
- **取消**：`cancelled`，pending/running 节点与工单取消，旧 DAG 只读归档；`cancel` 写入上下文。
- **失败**：节点重试耗尽/不可满足依赖 → root `failed`，发送错误消息；无活动节点残留。

## 6. 工单组件、产物与部署

- **workitem-service**：`POST /api/workitems`（root/task 工单）、`POST /api/relations`（parent/blocks）、`POST /api/executions`（mark_running/done/retry/failed/cancelled/reset）、`GET /api/roots/{root_id}/graph`（root + items + relations + ready_ids）、`POST /api/roots/{root_id}/state`、`GET /health`、`/api/events`。orchestrator 通过 `workitems.rs` 映射 root/node 生命周期；同步失败不阻断主流程但记录 `workitem.sync_failed`。
- **artifact-service**：`POST /api/artifacts`（base64/UTF-8 内容，SHA-256 摘要）、`GET /api/artifacts`、`GET /api/artifacts/{id}`、`GET /api/artifacts/{id}/download`、`GET /health`。Web 客户端下载并与工作区文件一致性校验。
- **部署协议**：worker 在 root 工作区根目录写 `deploy.json`：`{"name":"todolist","start":["node","server.js"],"port":18420,"health_url":"http://127.0.0.1:18420/api/health","env":{"DATABASE_PATH":"data/todos.db"}}`。`start` 仅允许 node/python/python3/cargo/rustc（无 shell）；gateway 在节点结束后启动/重启、轮询健康检查、把结果写为 checks，并暴露 `GET /api/deployments`、`GET /api/deployments/{root_id}`、`POST /api/deployments/{root_id}/stop`；数据库/持久化文件放在工作区 `data/`。

## 7. API 一览

### orchestrator（:8082）
| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/triggers` | IM 触发：`AgentTrigger -> TriggerResponse`（reply/confirm/plan） |
| POST | `/api/actions` | 人工操作：`accept / reject / cancel` |
| GET | `/api/roots` / `/api/roots/{id}` | root 列表/详情（含 `shared_context`） |
| GET | `/api/roots/{id}/tickets` | 代理到 workitem-service 的工单图 |
| GET | `/api/agents` | **Agent 发现**：`spi=agent/v1`、`default_agent`、`fallbacks`、`agents[]`（descriptor+health）、`definitions[]`（planner/worker AgentDefinition） |
| GET | `/api/contexts/{conversation_id}` | 会话共享上下文板 `{conversation_id, entries}` |
| GET | `/health` | 状态、agent_pool 摘要、定义/上下文计数 |

### acp-gateway（:8085）
| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/planner/decide` | Planner job：`PlannerRequest -> PlannerResponse`（支持请求内/头 `x-acp-agent`/`x-acp-model` 覆盖，写 `AGENT_CONTEXT.md`，注入 shared context/native/instructions，合法 JSON 校验+一次重试） |
| POST | `/api/worker/execute` | Worker job：`ExecuteRequest -> ExecuteResponse`；头 `x-acp-agent`/`x-acp-model` 选择 ACP agent/model；写 `AGENT_CONTEXT.md`（快照前）；产物/checks/trace/deploy |
| GET | `/health` | `implements=agent/v1`、`driver=acp`、`bridge_ok`、`role_bindings`、运行/部署计数 |
| GET | `/api/agents` | 角色绑定 + 代理 bridge 适配器列表与错误 |
| GET | `/api/runs` / `/api/runs/{id}` | 最近 gateway 运行记录（planner/worker，含 agent、model、ACP session、工具调用数、耗时） |
| GET | `/api/deployments` / `/api/deployments/{root_id}` | 部署记录 |
| POST | `/api/deployments/{root_id}/stop` | 停止部署的服务 |

### acp-bridge（:8086）
`GET /health`、`GET /api/agents`（可用适配器及命令）、`POST /api/acp/runs`（`AcpRunRequest -> AcpRunResponse`：ACP v1 会话、权限、tool_call trace、stop_reason）、`GET /api/runs`、`GET /api/runs/{id}`。

## 8. 配置

### 8.1 启动脚本

```powershell
# 默认：真实 opencode ACP planner + worker
pwsh scripts/start-all.ps1
pwsh scripts/start-all.ps1 -Fresh

# 确定性模式：mock ACP agent，仍走真实 orchestrator->AcpAgent->gateway->bridge->ACP stdio
pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60
pwsh scripts/stop-all.ps1

# 验证
pwsh scripts/e2e-smoke.ps1
pwsh scripts/verify-interactions.ps1 -NoBuild
node scripts/ui-check.mjs
node scripts/ws-check.mjs
pwsh scripts/verify-opencode.ps1 -NoBuild
pwsh scripts/verify-todolist.ps1 -NoBuild
```

### 8.2 环境变量

| 作用域 | 变量 | 默认 | 说明 |
|---|---|---|---|
| bridge | `BRIDGE_AGENTS_CONFIG` | 内置 `opencode` | 追加/覆盖 ACP 适配器 JSON（示例 `scripts/examples/agents.json` / `mock-agents.json`） |
| bridge | `BRIDGE_DEFAULT_AGENT` / `BRIDGE_BIND` / `BRIDGE_DATA_DIR` | `opencode` / `127.0.0.1:8086` / `projects/acp-bridge/artifacts/data` | 默认适配器、监听、运行日志目录 |
| bridge | `ACP_OPENCODE_COMMAND` / `ACP_OPENCODE_ARGS` | 自动解析 | opencode 启动命令/参数覆盖 |
| bridge | `MOCK_AGENT_DELAY_MS` | `0` | mock ACP agent 执行前延迟（测试观察 running/pending 窗口） |
| gateway | `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` | 默认角色绑定适配器 |
| gateway | `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 | 默认模型覆盖（请求/头优先） |
| gateway | `GATEWAY_PLANNER_TIMEOUT_MS` / `GATEWAY_WORKER_TIMEOUT_MS` | `120000` / `600000` | 角色超时 |
| gateway | `GATEWAY_PLANNER_MAX_ATTEMPTS` / `GATEWAY_MAX_WORKER_RUNS` | `2` / `4` | planner 校验重试次数 / 并发 worker 闸门 |
| gateway | `GATEWAY_WORKSPACE_ROOT` / `GATEWAY_DATA_DIR` / `GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS` | `projects/acp-gateway/artifacts/workspaces` / `.../data` / `20000` | 工作区根、运行/部署数据、部署健康检查等待 |
| gateway | `ACP_BRIDGE_URL` / `GATEWAY_BIND` | `http://127.0.0.1:8086` / `127.0.0.1:8085` | bridge 地址、监听 |
| orchestrator | `ACP_GATEWAY_URL` / `AGENT_DEFAULT` / `AGENT_FALLBACKS` | `http://127.0.0.1:8085` / 派生 `acp:<WORKER_AGENT>` / 未设 | Agent 池网关、默认绑定、回退链 |
| orchestrator | `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` | 内置 Agent 绑定适配器 |
| orchestrator | `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 | Planner/Worker AgentDefinition 模型 |
| orchestrator | `PLANNER_INSTRUCTIONS` / `WORKER_INSTRUCTIONS` | 未设 | AgentDefinition 附加指令（注入 prompt） |
| orchestrator | `ACP_AGENTS_CONFIG` | 未设 | 追加/特化 ACP Agent 绑定 JSON（示例 `scripts/examples/orchestrator-agents.json`） |
| orchestrator | `ORCH_MAX_ATTEMPTS` / `ORCH_RETRY_DELAY_MS` / `ORCH_SWEEP_MS` | `3` / `400` / `1000` | 节点重试次数、重试退避、waker 扫描间隔 |
| orchestrator | `ORCH_DATA_DIR` / `IM_URL` / `ARTIFACT_URL` / `WORKITEM_URL` | `projects/agent-orchestrator/artifacts/data` / `:8081` / `:8084` / `:8087` | 数据目录与依赖服务 |
| context | `OPENCODE_STORAGE_DIR` / `CODEX_SESSIONS_DIR` / `DSH_SESSIONS_DIR` / `MOCK_CONTEXT_DIR` | 各 agent 用户目录 / 临时目录 | 覆盖 `agent-context` 原生会话存储根（测试/隔离） |
| im | `IM_DATA_DIR` / `ORCHESTRATOR_URL` / `IM_TRIGGER_TIMEOUT_MS` | `projects/im-service/artifacts/data` / `http://127.0.0.1:8082` / `180000` | IM 数据、编排器地址、触发超时 |

`start-all.ps1 -Deterministic` 会设置 `BRIDGE_AGENTS_CONFIG=scripts/examples/mock-agents.json`、`BRIDGE_DEFAULT_AGENT=PLANNER_AGENT=WORKER_AGENT=mock`、`AGENT_DEFAULT=acp:mock`、`AGENT_FALLBACKS=off`，不需要任何模型 key。

## 9. 持久化与恢复

| 服务 | 文件 | 说明 |
|---|---|---|
| orchestrator | `roots.json` | root 列表（含节点、bundle、`shared_context`）；重启时把遗留 running 节点回退为 pending 以便重新调度 |
| orchestrator | `contexts.json` | 会话共享上下文板（最近 40 条/会话） |
| orchestrator | `events.jsonl` | 追加式审计事件：`plan.decided`、`plan.failed`、`root.created`、`node.started`、`node.completed`、`node.retry_scheduled`、`node.failed`、`agent.fallback`、`root.verify_ready`、`root.closed`、`root.failed`、`root.cancelled`、`acceptance.accepted/rejected`、`workitem.sync_failed` 等 |
| gateway | `runs.jsonl`、`gateway-runs.jsonl`、`deployments.json`、`workspaces/<root_id>/` | 运行审计、部署记录、每-root 共享工作区与 `AGENT_CONTEXT.md` |
| bridge | `runs.jsonl` | ACP 运行记录与 session id |
| artifact | `artifacts.json` + 内容文件 | SHA-256 存储 |
| workitem | `tickets.json`、`relations.json`、`events.jsonl` | 工单/关系与审计 |
| im | `state.json` | 会话、消息、seed 数据 |

`start-all.ps1 -Fresh` 清理各服务 `artifacts/data` 与 gateway `artifacts/workspaces`（清理失败只告警，不阻断）。

## 10. 验证与证据

> 最近一次更新：2026-12-26。以下结果均来自本次 Agent 抽象 + 上下文层重构后的实际运行；完整日志在 `.run/`（不入库）。

### 10.1 单测与静态检查

- `cargo test --workspace`：**63 passed / 0 failed**（`projects/agent` 4、`agent-context` 5、`acp-agent` 3、`acp-gateway` 19、`acp-bridge` 5、`agent-orchestrator` 12、workitem 5、im 4、artifact 2、contracts 2、web-client 1、super-agent 1）。
- `cargo clippy --workspace --all-targets`：**0 warnings**。

### 10.2 确定性端到端（mock ACP agent，真实 Agent/Context/ACP 链路）

| 命令 | 覆盖 | 结果 |
|---|---|---|
| `pwsh scripts/start-all.ps1 -Fresh -NoBuild -Deterministic -StepDelayMs 60` | 启动 6 服务；`/api/agents` 暴露 `acp:mock`、planner + worker 两个 AgentDefinition | 启动成功（`Agent pool default: acp:mock`、`registered ACP agents: acp:mock`） |
| `pwsh scripts/e2e-smoke.ps1` | 健康 + `/api/agents`（`agent/v1`、planner/worker 定义）+ bridge 适配器；reply/confirm/plan；4 节点 DAG 产物/工单关系/trace；人工驳回→返工→接受；群聊规则；共享上下文板（request/plan/node_result/rejection/acceptance；`AGENT_CONTEXT.md`）；事件/工单审计 | **76 checks PASS**（`.run/final-e2e-smoke.log`，exit 0；同轮 UI 28 checks、WS PASS，interactions 56 checks） |
| `pwsh scripts/verify-interactions.ps1 -NoBuild` | 交互矩阵：单聊/群聊/@触发；reply/confirm/plan；auto/rule/human 验收；pending→rejected→pending→accepted；cancel；共享上下文板含 request/reply/confirm/plan/node_result/rejection/acceptance/cancel；root 快照；`AGENT_CONTEXT.md`；事件/工单审计 | **Interactions E2E PASSED: 56 checks** |
| `node scripts/ui-check.mjs` | Web UI 首页/工作台/DAG/交付/卡片/历史；截图写入 `docs/assets/ui-*.png` | **28 checks PASSED**，6 张截图 |
| `node scripts/ws-check.mjs` | WebSocket hello + 用户 `message.created` + Agent 回复广播 | **PASS** |

> 说明：本轮为修复 `e2e-smoke.ps1` 的上下文断言后重新启动确定性栈运行的结果，日志以 `E2E API smoke passed` 结束（exit=0）。

### 10.3 真实 opencode 端到端

`pwsh scripts/verify-opencode.ps1 -NoBuild`（opencode v2.6.7，真实 `opencode acp` planner + worker，结果见 `.run/final-verify-opencode.log`，root `wi_be42495c7cbe`）：

- **opencode E2E PASSED: 62 checks**；
- `/api/agents`：`spi=agent/v1`、`default_agent=acp:opencode`、仅注册 `acp:opencode` 且健康、无 fallback；definitions 含 `planner:opencode[planner]` + `worker:opencode[worker]`（`shared_context=true`）；
- planner 由真实 opencode 在约 **10.9s** 创建 root，root 约 **43.4s** 关闭；2 节点动态 DAG，7 次真实工具调用，7 项 worker checks 全部通过，2 个产物（`hello.js`、`README.md`）与工作区文件一致；
- 3 次 gateway 运行（1 planner + 2 worker）全部 `done`，acp-bridge 记录 3 个真实 `ses_...` ACP 会话；
- 无 `agent.fallback`；共享上下文：root `shared_context` 含 request/plan/node_result，`/api/contexts/c_agent` 含 planner + worker 条目，工作区 `AGENT_CONTEXT.md` 已物化且注入 worker；
- 工单：root + 2 task 工单、2 parent + 1 blocks 关系、ready 为空；IM Work/Delivery 卡片与审计事件完整。

### 10.4 TodoList 全栈验收（基线记录）

ACP-only 基线（commit `4156be4`，当时尚未引入 Agent/Context 分层）上，`pwsh scripts/verify-todolist.ps1 -NoBuild` 使用真实 opencode 通过 **69 checks**：群聊 `@超级助手` 提出 TodoList 全栈需求 → 7 节点动态 DAG（design_spec, backend_build, frontend_build, tests, deploy, deploy_verify, docs）→ 108 次工具调用 / 13 个交付物 / 11 个 ACP 会话 / 无 fallback → gateway 自动部署 `http://127.0.0.1:18420`（`/api/health` 健康）、SQLite `data/todos.db` 持久化、CRUD/前端/删除验证通过、工单/关系/卡片/审计通过。

本次重构后已同步更新 `todolist-e2e.mjs`（`/api/agents`、AgentDefinition、共享上下文 + `AGENT_CONTEXT.md` 断言）与 `verify-todolist.ps1`；由于完整运行约 21 分钟，本次未重新执行该最长用例。Agent/Context 路径已由确定性 E2E、interactions 与真实 opencode E2E 覆盖。

### 10.5 UI 截图

| 首页 | 交付工作台 | 待验收 |
|---|---|---|
| ![首页](assets/ui-01-home.png) | ![交付](assets/ui-02-delivery.png) | ![待验收](assets/ui-03-pending-verify.png) |

| 驳回返工 | 接受交付 | 群聊 @ 触发 |
|---|---|---|
| ![驳回返工](assets/ui-04-reworked.png) | ![接受交付](assets/ui-05-accepted.png) | ![群聊](assets/ui-06-group.png) |

## 11. 边界与后续工作

1. **多 ACP agent 真实 E2E**：dsh / Codex ACP adapter / kode 适配器只做了协议握手 smoke（受本机 provider 凭证/模型配置限制），单元测试覆盖适配器注册、模型路由与错误分类；需要凭证就绪后补真实 E2E。
2. **原生会话导入**：`ContextBridge::inject_session` 已支持 opencode/codex/dsh/mock 跨格式导入并有单测（含 `.zst/.zstd` 解码）；gateway 自动链路只做可选原生读取 + 共享上下文注入，不自动把会话写进用户真实存储（避免意外污染用户 profile）。
3. **TodoList 全栈复跑**：见 §10.4，脚本已更新，待需要时用真实 opencode 重跑 21 分钟全链路取证。
4. **可观测性/部署**：当前为本地单机多进程；生产化需要远端 ACP transport、共享工作区存储、鉴权与持久化数据库。
5. **上下文长度**：共享上下文板按会话/root 各保留最近 40 条并受 12000 字符预算限制；更长的项目记忆可接入摘要/向量检索。

## 12. 参考

- [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md) · [CONTEXT-LAYER.md](CONTEXT-LAYER.md) · [ACP-RUNTIME.md](ACP-RUNTIME.md)
- [ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md) · [SEQUENCE.md](SEQUENCE.md) · [WORKER-DESIGN.md](WORKER-DESIGN.md)
- [ARCHITECTURE.md](ARCHITECTURE.md) · [CONVENTIONS.md](CONVENTIONS.md) · [projects/README.md](../projects/README.md)
