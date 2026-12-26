# Planner / Worker 角色与任务执行设计

> **术语前提**：中心抽象是 **Agent**（[`projects/agent`](../projects/agent/docs/README.md)）。Planner 和 Worker 都是 Agent，只是 `AgentJob` 的 role 不同；Worker 不是一个 runtime 抽象，ACP 也不是抽象本身而是 Agent 的实现方式（[`projects/acp-agent`](../projects/acp-agent/docs/README.md)）。本文描述两类 role 的契约、共享上下文、DAG 与验收/返工设计。
>
> 完整分层/取舍见 [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md)；上下文 SPI 见 [CONTEXT-LAYER.md](CONTEXT-LAYER.md)；ACP 后端见 [ACP-RUNTIME.md](ACP-RUNTIME.md)。

## 1. 两类角色（同一个 Agent 抽象上的 job）

| 维度 | Planner job | Worker job |
|---|---|---|
| AgentJob | `AgentJob::Planner(PlannerRequest)` | `AgentJob::Worker(ExecuteRequest)` |
| 输入 | 对话历史 + 请求文本 + 共享上下文快照 + Planner AgentDefinition（agent/model/instructions） | 单个 WorkItem（instruction/deps/revision_note）+ root 共享上下文快照 + Worker AgentDefinition instructions + runtime? |
| 输出 | `PlannerResponse`：`reply` / `confirm` / `plan(DAG)`（JSON） | `ExecuteResponse`：`status/summary/artifacts/checks/trace/usage` |
| ACP 调用 | `acp-gateway /api/planner/decide`（只读、不写交付文件；`auto_approve_permissions=false`） | `acp-gateway /api/worker/execute`（共享工作区读写/运行命令；`auto_approve_permissions=true`） |
| 约束 | 不执行任务、不写工作区；信息不足只问一个关键问题；plan 1–8 节点、唯一 key、无环 | 只做当前 WorkItem，不重新拆 DAG、不改 `AGENT_CONTEXT.md`、不写验收结论；必须真实写文件并给 checks |
| 失败 | `plan.failed` → HTTP 502；**无本地 planner 回退** | Agent 通道失败 → Registry 回退（`agent.fallback`）；工作质量失败 → 节点重试/人工返工（不回退） |

两类 job 共用：`AgentDefinition`、`AgentRegistry`、`AcpAgent`、gateway 共享上下文注入、`projects/agent-context` 原生会话读取、同一份 `ContextEntry` 上下文板。

## 2. AgentDefinition 与配置

- Planner 定义：`planner:<agent>`，`runtime=acp:<agent>`，`agent=PLANNER_AGENT`，`model=ACP_PLANNER_MODEL`，`instructions=PLANNER_INSTRUCTIONS`，`shared_context=true`。
- Worker 定义：每个注册 runtime 一个 `worker:<agent>`，`runtime` 如 `acp:opencode`，`model/instructions` 取 `ACP_AGENTS_CONFIG` 条目或内置 `ACP_WORKER_MODEL`/`WORKER_INSTRUCTIONS`。
- `GET /api/agents` 统一暴露两类定义与可执行 Agent 池（`spi=agent/v1`）。
- 配置示例见 [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md) §7 与 [scripts/examples/orchestrator-agents.json](../scripts/examples/orchestrator-agents.json)、[scripts/examples/agents.json](../scripts/examples/agents.json)。

### 2.1 Agent 选择与回退

1. `hint`：Planner 用 `planner.runtime`；Worker 用 `ExecuteRequest.runtime`（默认 `None`）。
2. 默认：`AGENT_DEFAULT` > `ACP_AGENTS_CONFIG.default_agent` > 派生 `acp:<WORKER_AGENT>`。
3. 回退：`AGENT_FALLBACKS` / 配置文件 `fallbacks`——已注册、去重。
4. 只有 `Agent.execute` 返回 `Err`（不可达/超时/5xx/4xx/非法响应/role 不匹配）才切换下一个 Agent，并记录 attempts + `agent.fallback` 事件 + trace + `usage.executor +fallback`。
5. Agent 正常返回但 `status != done` 或 check 失败属于工作质量失败：留在本节点重试（`ORCH_MAX_ATTEMPTS`、`ORCH_RETRY_DELAY_MS`）或人工返工，不切换 Agent。

## 3. Planner 设计

### 3.1 Prompt 输入（gateway）

- 最近对话历史（`HistoryTurn`）；
- 共享上下文（`PlannerRequest.shared_context`，最多最近 40 条）；
- 可选原生会话（gateway 调 `agent-context` 读取该 planner agent 工作区历史，读不到为空）；
- AgentDefinition 扩展指令（`PlannerRequest.instructions`）；
- 会话信息与当前用户消息；
- 决策规则与严格 JSON 输出契约。

### 3.2 决策与校验

| decision | 行为 |
|---|---|
| `reply` | 直接回复，不创建 root/DAG；写共享上下文 `planner:<agent> [reply]` |
| `confirm` | 只问一个关键问题 + 2–4 个可点击建议（不足补默认建议）；`ConfirmCard`；不创建 root；写 `[confirm]` |
| `plan` | 1–8 节点 DAG；`key` snake_case、`deps` 仅引用已有节点且无环；每节点有可独立执行的具体 `instruction`（写文件/跑验证/API/数据库约定等）；`acceptance=auto\|rule\|human`；`max_parallel` 默认 2，夹取 1–4；写 `[plan]`，创建 root + DAG + 工单，启动调度 |

- gateway 负责 JSON 提取、结构检查、节点 key 唯一/未知依赖/环校验；非法输出用 retry prompt 重试（默认 2 次）。
- orchestrator 再做 key 归一化、kind 归一化、DAG 校验、用户显式人工验收覆盖（消息含「人工验收/我来验收/待我验收/人工确认/我确认后再交付」→ `human`；含「规则验收/测试通过即通过/全部检查通过即交付」→ `rule`）。

## 4. DAG / WorkItem 设计

- **节点数**：1–8；每节点有 `key/title/description/instruction/kind/deps`。
- **调度**：`ready_node_keys` = status=Pending 且所有 deps 为 Done 的节点；每轮最多派发 `max_parallel` 个；失败重试后回到 Pending，耗尽 `max_attempts` 标 Failed 并让 root 失败（若有不可满足依赖→root failed）。
- **工单组件（workitem-service）**：
  - root 工单（验收容器，`code=WO-xxxx`，`kind=root`，`root_state/acceptance_policy/acceptance_state`）；
  - 每个 DAG 节点对应一个 task 工单（1:1，`parent` 关系 root→节点工单）；
  - DAG 依赖边物化为 `blocks` 关系（前驱→后继）并在工单 `blocks` 字段镜像；`ready_ids` 由 ready 集合派生；
  - orchestrator 通过 `workitem-service` 同步 mark_running/done/retry/failed/cancelled/reset 与 root state；同步失败不阻断主流程但记录 `workitem.sync_failed`。
- **工单/卡片**：Work 卡节点带 `ticket_code/ticket_id`、`tool_steps/trace`；Delivery 卡带 root/title/summary/artifacts/checks/acceptance/rejection_reason。

## 5. Worker 执行与质量闸

1. **输入合同**：`ExecuteRequest` 含 `work_item_id/root_work_item_id/attempt/key/title/kind/description/instruction/request_text/dependency_results/revision_note/runtime?/instructions?/shared_context`。
2. **gateway 工作区**：`projects/acp-gateway/artifacts/workspaces/<root_id>/` 为 root 内所有节点共享。写 `AGENT_CONTEXT.md`（共享上下文 + 可选 native）在 `snapshot before` 之前完成；worker prompt 明确它只读、不要改。
3. **产物收集**：snapshot after - before；新增/修改文件为 `RuntimeArtifact`（≤16 个、≤512KB、UTF-8；跳过 `.db/.sqlite/.log/.exe/.png/.zip/...`、数据库日志二进制空文件）；由 orchestrator 上传 artifact-service（SHA-256）。
4. **checks 语义**：只描述**本节点自己负责的交付物**；gateway 合并 agent checks + 强制「产物文件已落盘/交付物文件已落盘」（文件类节点未写文件失败）+ refusal 检查（`stop_reason=refusal`）+ 无 checks 默认通过项。
5. **部署**：worker 在根目录写/更新 `deploy.json`（`start` 白名单 node/python/python3/cargo/rustc，无 shell；`port`/`health_url`；`env`）；gateway 节点结束后自动启动/替换并健康检查，结果并入 checks/部署记录；worker 不等待部署端口。数据文件放 `data/`。
6. **trace**：ACP `tool_call/tool_call_update` → `ToolTraceStep{tool, summary, ok, duration_ms}`；回退时 trace 头部附 `agent.fallback` 步骤。
7. **完成**：node 状态 Done；`node_result`/`node_failed` 追加到共享上下文（root 快照 + 会话板）；全部节点 Done 后 finalize。

## 6. 验收与返工

| 策略 | 触发 | 结果 |
|---|---|---|
| `auto`（默认） | 全部节点 done 且 checks 通过 | root `closed`，`acceptance_state=accepted`，`acceptance_by=bfa:auto`，写 `system [acceptance]` |
| `rule` | 同上，按规则验收 | root `closed`，`accepted`，`acceptance_by=bfa:rule:checks-passed`，写 `system [acceptance]` |
| `human` | 全部节点 done 且 checks 通过 | root `verifying`，`acceptance_state=pending`，Delivery 卡待人工接受/驳回 |

- **accept**：仅 `verifying` 可接受；root `closed/accepted`，`acceptance_by=user:<name>`，写 `human:<id> [acceptance]`，同步工单 closed/accepted。
- **reject**：仅 `verifying` 可驳回；`revision_note` + `rejection_reason` 记录；root 回 `running`/`acceptance_state=rejected`；`bundle` 清空；重置「产物/验证/测试/doc 等节点」及所有下游节点为 Pending（attempt 归零，纯分析无产物节点保留）；写 `human:<id> [rejection]`；返工 worker 在 prompt 看到 revision_note + 共享上下文中的 rejection；重新交付时摘要带「已按驳回意见修订」。
- **cancel**：非终态可取消；root `cancelled`，pending/running 节点与工单取消并归档只读；写 `human:<id> [cancel]`。
- 失败终态：root `failed`，写错误消息；不再继续调度。

## 7. 共享上下文在角色间的流动

- Planner 每轮读取会话上下文快照：看到此前 reply/confirm/plan、worker 结果/失败、人工驳回/验收/取消，因此多轮对话能延续计划与反馈。
- 每个 Worker 读取 root 快照：看到原始 plan、前置节点结果/失败、人工 rejection（返工）以及 root 生命周期上的 acceptance/cancel。
- Worker 不直接改写 root 上下文；orchestrator 在节点完成后统一追加 `node_result/node_failed`。
- 共享上下文条目上限：每会话/每 root 最近 40 条；prompt/board 渲染有 12000 字符预算（单条截断）。
- 原生会话（`agent-context`）：gateway 读取可选 native transcript 附在 prompt/board；跨 agent 会话交接可显式 `ContextBridge::inject_session` 转换写入目标存储（详见 [CONTEXT-LAYER.md](CONTEXT-LAYER.md)）。

## 8. 历史映射（v11 / superagent 概念 → 当前实现）

| 历史概念 | 当前实现 |
|---|---|
| Worker role 合同（一进一出） | 保留为 `AgentJob::Worker(ExecuteRequest) -> AgentOutcome::Worker(ExecuteResponse)`；不再是独立 runtime 抽象 |
| Agent runtime 抽象 | `projects/agent`：`trait Agent`、`AgentRegistry`；Planner/Worker 共用 |
| ACP driver / runtime 注册表 | `projects/acp-agent`（`AcpAgent` 实现）+ `AgentRegistry`（选择/回退）；gateway/bridge 是 ACP driver 服务端 |
| deterministic / local LLM worker | 已移除；确定性测试用 `mock` ACP agent 走真实 ACP driver |
| Worker 固定五节点/流水线 | 由 Planner agent 动态生成 1–8 节点 DAG（按需求/环境自适应） |
| DAG 节点 / 工单 | `WorkNode` ↔ workitem-service task 工单 1:1，blocks 关系即 DAG 边 |
| 人工验收 | `human` 策略 + verifying/pending → rejected/rework → accepted；另有 auto/rule |

## 9. 测试覆盖（当前）

- `orchestrator`：domain（DAG/ready/acceptance 解析）、context_board helper、agents（planner/worker 定义同池、配置追加、default/fallbacks、instructions/model 隔离）、planner job 经 Registry+AcpAgent、错误无回退。
- `acp-gateway`：planner/worker prompt 注入 shared context/native/instructions、产物/checks/trace、`AGENT_CONTEXT.md` 非产物、`deploy.json` 部署/失败清理、planner retry。
- `agent-context`：opencode/codex/dsh 原生会话 locate/read、zstd 解码、跨格式注入、board 渲染/路径安全。
- 端到端：确定性 76+56+28 checks、真实 opencode 62 checks（详见 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md) §10）。
