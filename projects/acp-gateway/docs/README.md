# acp-gateway

ACP driver 服务端（`:8085`）：执行 Planner/Worker 角色通道、注入上下文、管理共享工作区、收集产物/checks/trace、监督长任务、按 `deploy.json` 自动部署、聚合 live 状态。

## 模块

| 文件 | 职责 |
|---|---|
| `src/planner.rs` | 构造 planner prompt（历史、共享上下文、可选原生会话、AgentDefinition instructions、四档决策 `reply/confirm/act/plan`、默认倾向 `act` 与过度拆分红线、拆分/依赖边/输出契约）；解析/校验输出 JSON（含 `act` + `instruction`）、DAG 结构检查；节点 `kind` 规范归一（兼容 `backend/frontend/testing/deploy/docs/act` 等）；缺失/竞态依赖边自动修复（全空 deps、test→build、deploy→全部 build、部署后验证→deploy、doc→build/test、design 下游/设计文档引用）并做依赖完整性校验；结构性非法生成重试 prompt |
| `src/worker.rs` | 构造 worker prompt（共享上下文、依赖结果、驳回意见、RESUME 检查点、输出/检查/部署约定；`kind=act` 注入「快速通道 act」段、不强制文件产物）；工作区快照 diff、产物收集、报告/checks 合并（`act` 无产物不判失败）、trace 映射 |
| `src/deploy.rs` | 校验/启停 `deploy.json` 服务、白名单程序、健康检查与部署记录 |
| `src/lib.rs` | 配置/AppState、路由、planner/worker 处理、上下文注入与 `AGENT_CONTEXT.md`、运行/live 记录与聚合、bridge 调用、部署 API |

## 关键机制（细节集中在 docs）

- 端点、请求头、ACP 会话过程、产物/checks/部署规则、长任务空闲超时/软预算/硬上限/cancel/`RESUME_<key>.md` 续跑：见 [../../../docs/versions/1.0/ACP-RUNTIME.md](../../../docs/versions/1.0/ACP-RUNTIME.md)。
- 上下文注入点：gateway 在每次 job 前用 `agent-context` 读可选原生会话，写工作区 `AGENT_CONTEXT.md`（worker 在 snapshot 之前），并注入 prompt；`AGENT_CONTEXT.md` 与 `RESUME_*.md` 永不计入产物。详见 [../../../docs/versions/1.0/CONTEXT-LAYER.md](../../../docs/versions/1.0/CONTEXT-LAYER.md) §5。
- 不是 Agent 抽象的一部分：Agent 选择/回退在 orchestrator `AgentRegistry`；gateway 只按请求中的 `agent/model` 或环境默认值执行。
- 数据：`GATEWAY_DATA_DIR`（`gateway-runs.jsonl`、`deployments.json`）与 `GATEWAY_WORKSPACE_ROOT/workspaces/<root_id>/`；启动时从 `gateway-runs.jsonl` 恢复最近 60 条历史记录到 `/api/live`（无流式细节，保留 agent/model/session/耗时/工具数）。

## 测试

`cargo test -p acp-gateway`（24）：planner/worker prompt 与上下文注入、输出解析/DAG 校验、四档决策 `act` 解析与指令回退、planner 依赖完整性自动修复（扁平 DAG/竞态依赖补齐，TodoList 7 节点 DAG 原样通过）、`act` worker prompt 与无产物 checks 放行、产物收集/checks/trace、`AGENT_CONTEXT.md` 非产物、headers 路由、健康/错误、部署启停与失败、`/api/live`（含启动历史恢复）与长任务取消/RESUME 检查点、运行审计。
