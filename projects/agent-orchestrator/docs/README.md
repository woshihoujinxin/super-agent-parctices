# agent-orchestrator

应用/编排层（`:8082`）：维护一等 Agent 定义与执行池、共享上下文、DAG 调度、验收/返工/重试、工单同步与运行实况聚合。

## 模块

| 文件 | 职责 |
|---|---|
| `src/agents.rs` | `build(config)`：读取 `PLANNER_AGENT`/`WORKER_AGENT`/`ACP_AGENTS_CONFIG` 构建 `AcpAgent` 池（`AgentRegistry`）与 `AgentCatalog`（`planner:<agent>` + `worker:<agent>` 定义）；内置 `DEFAULT_PLANNER_PERSONA` / `DEFAULT_WORKER_PERSONA`；默认/回退链解析 |
| `src/context_board.rs` | `ContextEntry` 构造、最近 40 条限制、plan/node_result/node_failed 文本、从 root 恢复上下文的辅助函数 |
| `src/domain.rs` | `RootWork`/`WorkNode`/`Plan`/`AcceptancePolicy` 等；DAG 校验、`plan_parallel_width`、ready 集合、时间戳/duration、work card/delivery card 生成（`DeliveryCard.deployment` 从节点 `result.output.deployment` 提取已部署服务 URL/health/port） |
| `src/planner.rs` | `decide_with_agent(registry, runtime_hint, request)`：经 Agent 抽象执行 Planner job，把 `PlannerResponse` 映射为 domain 决策（key/kind 归一含 `act`、DAG 校验、人工验收覆盖、`max_parallel` 默认 4 并提升到不低于 DAG 并行宽度；`decision=act` 映射为 1 节点 `key=direct/kind=act` 的 Plan 快速通道） |
| `src/engine.rs` | `on_trigger`（Planner 流程；`decision=act` 走单节点 `kind=act` 快速通道，`execution_mode=act`、不拆 DAG）、`on_action`（accept/reject/cancel/retry）、`run_root` 调度循环、`execute_node`（Worker job + 质量闸 + 产物上传）、`finalize_root`（`act` 交付摘要直接使用节点 summary）、共享上下文追加 |
| `src/workitems.rs` | 调用 workitem-service 物化 root/task 工单+关系、同步执行态与 root 状态 |
| `src/lib.rs` | `Config`、`AppState`、持久化/恢复（`roots.json`/`contexts.json`/`context_journal.jsonl`/`.bak`、加载修复）、WAL/备份协调、HTTP 路由与 `runtime_overview` |

## 对外接口与数据

- 路由：`/api/triggers`、`/api/actions`、`/api/roots[/{id}[/tickets|/history]]`、`/api/agents`、`/api/contexts/{conversation_id}`、`/api/runtime`、`/health`；`/api/roots/{id}/history` 返回该 root 审计事件 + gateway 中 `request_ref==id` 的运行记录，供 Web 运行回放；字段与状态规则见 [../../../docs/versions/1.0/SYSTEM-DESIGN.md](../../../docs/versions/1.0/SYSTEM-DESIGN.md) §2–§4。
- 执行链：只通过 `AgentRegistry.execute(hint, AgentJob)` 调 Agent；唯一装配后端为 `acp_agent::AcpAgent`（[acp-agent](../../acp-agent/docs/README.md)）；无本地 Planner/Worker 回退。
- 上下文：权威存储在 orchestrator（`contexts.json` + root `shared_context` + `context_journal.jsonl`）；持久化/恢复顺序见 [../../../docs/versions/1.0/CONTEXT-LAYER.md](../../../docs/versions/1.0/CONTEXT-LAYER.md) §3。
- 不负责：ACP 协议/工作区/prompt（gateway/bridge）；工单自身存储（workitem-service）；产物存储（artifact-service）。

## 测试

`cargo test -p agent-orchestrator`（19）：domain DAG/ready/work_card；`plan_parallel_width` 最宽层计数；context_board 截断与恢复；agents 定义/默认/回退/persona 隔离/配置追加；planner job 映射/无本地回退；`act`→单节点 direct/act 映射与回退指令；`max_parallel` 默认 4 与按 DAG 并行宽度提升；`/api/runtime` 聚合；`/api/roots/{id}/history` 事件与 gateway runs 过滤；持久化/任务记录重建/context journal replay 等。
