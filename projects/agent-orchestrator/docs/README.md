# agent-orchestrator

应用/编排层（`:8082`）：维护一等 Agent 定义与执行池、共享上下文板、Planner/Worker job 编排、DAG/工单/验收与事件日志。

## 模块

- `src/agents.rs`：`build(config) -> (AgentRegistry, AgentCatalog)`
  - 读取 `PLANNER_AGENT` / `WORKER_AGENT` 与 `ACP_AGENTS_CONFIG`，构造 `acp_agent::AcpAgent` 并注册进 `super_agent_agent::AgentRegistry`
  - `AgentCatalog`：planner `AgentDefinition`（`planner:<agent>`）+ 每个已注册 runtime 一个 worker `AgentDefinition`（`worker:<agent>`），都带 `shared_context: true`
  - 默认选择：`AGENT_DEFAULT` > 配置文件 `default_agent` > `acp:<WORKER_AGENT>`；回退：`AGENT_FALLBACKS` / 配置文件 `fallbacks`
- `src/context_board.rs`：`ContextEntry` 构造/限量（40 条）、plan 摘要、node_result/node_failed 文本
- `src/planner.rs`：`decide_with_agent(registry, runtime_hint, &PlannerRequest)`；把 `PlannerResponse` 映射为 domain 决策（key/kind 清洗、DAG 校验、人工验收覆盖、保留 `source`）
- `src/engine.rs`：trigger → planner job；DAG 调度；`execute_node` 通过 `AgentRegistry.execute(Worker job)`；质量闸；验收/驳回返工/取消；共享上下文写入；事件与反馈
- `src/domain.rs`：`Plan`/`DAG` 校验、ready 集合、`RootWork`（含 `shared_context`）、卡片生成
- `src/workitems.rs`：调 workitem-service 物化 root/task 工单 + parent/blocks 关系并同步执行状态
- `src/lib.rs`：`Config`、`AppState`（`agents`、`catalog`、`contexts`）、路由、持久化、上下文 helper

## HTTP API

| 路由 | 说明 |
|---|---|
| `POST /api/triggers` | IM 触发：写入 request 上下文 → `AgentJob::Planner` → reply/confirm/plan；plan 时创建 root + DAG + 工单 |
| `POST /api/actions` | 人工动作：`accept` / `reject`（返工）/ `cancel`，写入共享上下文 |
| `GET /api/roots`、`GET /api/roots/{id}` | root 列表 / 详情（含 `shared_context` 快照） |
| `GET /api/roots/{id}/tickets` | 工单组件图（root + task 工单 + 关系 + ready） |
| `GET /api/agents` | `{spi:"agent/v1", driver:"acp", default_agent, fallbacks, agents:[descriptor+health], definitions:[AgentDefinition...]}` |
| `GET /api/contexts/{conversation_id}` | 会话共享上下文板 `{conversation_id, entries}` |
| `GET /health` | 健康 + `agent_pool` 摘要、定义数、上下文数 |

旧 `/api/runtimes` 已移除。

## Agent 执行与回退

- Planner 与 Worker 都只调用 `AgentRegistry.execute(hint, &AgentJob)`；`AcpAgent` 在独立 crate 实现 ACP 后端。
- 单个 Agent 返回 `Err`（不可达/超时/5xx/4xx/非法响应/role 不匹配）才回退到 `fallbacks` 中的下一个已注册 Agent，并写 `agent.fallback` 事件、trace `agent.fallback`、`usage.executor +fallback`。
- Agent 正常返回但 `status != done` 或 check 失败属于工作质量失败，不回退，按节点重试/返工策略处理。
- Planner 失败直接返回 502 并写 `plan.failed`，没有本地/启发式 planner 回退。

## 共享上下文生命周期

- `on_trigger`：`human [request]` → 会话上下文；planner 决策写 `planner:<agent> [reply|confirm|plan]`；创建 root 时快照整个会话上下文并把 `plan` 追加进 root 快照。
- 每个 worker job 携带 `root.shared_context` 快照；节点完成/失败后 `append_root_context` 同时写 root 快照与会话板（`worker:<key> [node_result|node_failed]`）。
- 人工驳回写 `rejection`；接受/取消写 `acceptance`/`cancel`；自动验收（auto/rule）在 finalize 写 `system [acceptance]`。
- 持久化：`contexts.json`（按会话）与 `roots.json`（含每个 root 的 `shared_context`）。

## 配置

| 环境变量 | 默认 | 说明 |
|---|---|---|
| `IM_URL` / `ARTIFACT_URL` / `WORKITEM_URL` | `http://127.0.0.1:8081/8084/8087` | 依赖服务；`off/none/0` 可禁用 workitem |
| `ACP_GATEWAY_URL` | `http://127.0.0.1:8085` | ACP driver 网关；空/`off` 时无 Agent 可执行 |
| `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` | planner/worker Agent 绑定的 ACP 适配器 id |
| `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 | 模型覆盖 |
| `PLANNER_INSTRUCTIONS` / `WORKER_INSTRUCTIONS` | 未设 | 追加到角色 prompt 的 Agent 指令 |
| `AGENT_DEFAULT` | `acp:<WORKER_AGENT>` | 默认 Agent 执行绑定 |
| `AGENT_FALLBACKS` | 未设 | 有序回退链（`off/none/-` 关闭） |
| `ACP_AGENTS_CONFIG` | 未设 | 追加 ACP Agent 配置 JSON（见 `scripts/examples/orchestrator-agents.json`） |
| `ORCH_MAX_ATTEMPTS` / `ORCH_RETRY_DELAY_MS` / `ORCH_SWEEP_MS` | `3` / `400` / `1000` | 节点重试与 sweeper |

## 测试

`cargo test -p agent-orchestrator`（12 tests）：domain（acceptance/DAG/ready）、context_board helper、agents（默认构造 planner+worker 定义、配置追加与 default/fallbacks、planner/worker instructions/model 隔离、裸数组）、planner（gateway 响应映射、人工覆盖/环路校验、AgentRegistry+AcpAgent 链路、未注册/不可达错误）。

## 事件类型

`plan.decided`、`plan.failed`、`trigger.reply`、`trigger.confirm`、`root.created`、`node.started`、`node.completed`、`node.retry_scheduled`、`node.failed`、`agent.fallback`、`root.verify_ready`、`root.closed`、`root.failed`、`root.cancelled`、`acceptance.accepted`、`acceptance.rejected`、`workitem.sync_failed` 等。
