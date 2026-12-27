# acp-gateway

ACP driver 服务端（`:8085`）：执行 Planner/Worker 角色通道、注入上下文、管理共享工作区、收集产物/checks/trace、监督长任务、按 `deploy.json` 自动部署、聚合 live 状态。

## 模块

| 文件 | 职责 |
|---|---|
| `src/planner.rs` | 构造 planner prompt（历史、共享上下文、可选原生会话、AgentDefinition instructions、拆分/输出契约）；解析/校验输出 JSON、DAG 检查、重试 prompt |
| `src/worker.rs` | 构造 worker prompt（共享上下文、依赖结果、驳回意见、RESUME 检查点、输出/检查/部署约定）；工作区快照 diff、产物收集、报告/checks 合并、trace 映射 |
| `src/deploy.rs` | 校验/启停 `deploy.json` 服务、白名单程序、健康检查与部署记录 |
| `src/lib.rs` | 配置/AppState、路由、planner/worker 处理、上下文注入与 `AGENT_CONTEXT.md`、运行/live 记录与聚合、bridge 调用、部署 API |

## 关键机制（细节集中在 docs）

- 端点、请求头、ACP 会话过程、产物/checks/部署规则、长任务空闲超时/软预算/硬上限/cancel/`RESUME_<key>.md` 续跑：见 [docs/ACP-RUNTIME.md](../../../docs/ACP-RUNTIME.md)。
- 上下文注入点：gateway 在每次 job 前用 `agent-context` 读可选原生会话，写工作区 `AGENT_CONTEXT.md`（worker 在 snapshot 之前），并注入 prompt；`AGENT_CONTEXT.md` 与 `RESUME_*.md` 永不计入产物。详见 [docs/CONTEXT-LAYER.md](../../../docs/CONTEXT-LAYER.md) §5。
- 不是 Agent 抽象的一部分：Agent 选择/回退在 orchestrator `AgentRegistry`；gateway 只按请求中的 `agent/model` 或环境默认值执行。
- 数据：`GATEWAY_DATA_DIR`（`gateway-runs.jsonl`、`deployments.json`）与 `GATEWAY_WORKSPACE_ROOT/workspaces/<root_id>/`；启动时从 `gateway-runs.jsonl` 恢复最近 60 条历史记录到 `/api/live`（无流式细节，保留 agent/model/session/耗时/工具数）。

## 测试

`cargo test -p acp-gateway`（21）：planner/worker prompt 与上下文注入、输出解析/DAG 校验、产物收集/checks/trace、`AGENT_CONTEXT.md` 非产物、headers 路由、健康/错误、部署启停与失败、`/api/live`（含启动历史恢复）与长任务取消/RESUME 检查点、运行审计。
