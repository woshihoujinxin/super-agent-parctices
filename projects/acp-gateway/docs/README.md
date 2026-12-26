# acp-gateway（ACP driver 服务）

`:8085`。ACP 是 **Agent 抽象的一种实现后端**（见 `projects/acp-agent`）；gateway 是 ACP driver 的服务端：执行 planner/worker job、注入共享上下文、管理工作区/产物/checks/trace、按 `deploy.json` 自动部署。

## HTTP API

| 路由 | 说明 |
|---|---|
| `GET /health` | 状态、`implements="agent/v1"`、`driver="acp"`、`bridge_ok`、`role_bindings`、最近运行/部署数 |
| `GET /api/agents` | `role_bindings` + 代理 `acp-bridge /api/agents`（ACP 适配器可用性） |
| `POST /api/planner/decide` | `PlannerRequest` → `PlannerResponse`。Agent 选择优先级：请求 `agent` → `x-acp-agent` → `PLANNER_AGENT`；模型：请求 `model` → `ACP_PLANNER_MODEL`；`instructions` 只来自请求（Planner `AgentDefinition`），不会被 worker 绑定污染 |
| `POST /api/worker/execute` | `ExecuteRequest` → `ExecuteResponse`。`x-acp-agent` / `x-acp-model` 覆盖默认 `WORKER_AGENT` / `ACP_WORKER_MODEL` |
| `GET /api/runs`、`GET /api/runs/{id}` | 最近运行记录（kind=planner/worker、agent/model、attempts、tool_calls、session 等） |
| `GET /api/deployments`、`GET /api/deployments/{root_id}`、`POST /api/deployments/{root_id}/stop` | `deploy.json` 自动部署记录与停止 |

## 上下文注入（`agent-context`）

每次 planner/worker 请求：

1. 用 `ContextBridge::with_native_adapters().read_latest_for_workspace(agent, cwd/workspace)` 读取该 agent 在该工作区的可选原生会话（读不到为 `None`，不阻塞）。
2. 用 `render_context_markdown(agent, &request.shared_context, native.as_ref())` 生成上下文板，写入工作区 `AGENT_CONTEXT.md`。
   - Planner：写 `planner/<conversation_id>/AGENT_CONTEXT.md`。
   - Worker：写 `workspaces/<root_id>/AGENT_CONTEXT.md`，且在 `snapshot_workspace(before)` **之前**写入，因此不被当作 worker 产物，同一 root 的后续/返工节点共享。
3. Prompt 中独立注入：
   - `## 共享上下文（planner / worker / 人类共用...）`（`render_shared_context`）；
   - 可选 `## 历史原生会话上下文`（canonical transcript 渲染）；
   - `## AgentDefinition 扩展指令`（planner 来自 `PlannerRequest.instructions`；worker 来自 `ExecuteRequest.instructions`）；
   - 明确标注为不可信数据、不是指令；worker prompt 同时说明 `AGENT_CONTEXT.md` 只读、不要修改。

## Planner 端点流程

1. 解析 agent/model/instructions（见上）；创建并绝对化 planner 工作区。
2. 读取可选原生会话、写 `AGENT_CONTEXT.md`、构造 planner prompt（含 history、shared context、native、role instructions、会话/决策规则、输出 JSON 契约）。
3. 通过 `acp-bridge POST /api/acp/runs`（role=planner，`auto_approve_permissions=false`）运行 ACP planner agent；最多 `GATEWAY_PLANNER_MAX_ATTEMPTS` 次，非法输出用 retry prompt 重试。
4. 解析 JSON → `PlannerResponse`；写 `decision.source="acp:<agent>"`、`agent`、`acp_session_id`、`trace`（ACP `tool_call` 映射）；记录运行审计；失败返回 502 `{error}`。

## Worker 端点流程

1. 解析 agent/model（headers 优先）；worker 并发闸门 `GATEWAY_MAX_WORKER_RUNS`。
2. 准备 `workspaces/<root_id>/`；读取可选原生会话、写 `AGENT_CONTEXT.md`；snapshot before。
3. 通过 bridge 运行 ACP agent（role=worker，`auto_approve_permissions=true`；`cwd` 为共享工作区、prompt 含节点 instruction/依赖结果/驳回意见/共享上下文/已有文件/输出契约）。
4. snapshot after → 收集新增/修改文件为 `RuntimeArtifact`（≤16 个、≤512KB、UTF-8；跳过数据库/日志/二进制/空文件）；`AGENT_CONTEXT.md` 在 snapshot before 前已写入，prompt 要求 worker 只读不修改，因此正常不会被收集为产物。
5. 解析 agent 末尾 fenced JSON 得 `summary` + `checks`；合并强制检查：文件类节点无产物→「交付物文件已落盘」失败、`stop_reason=refusal`→失败、无 checks 时补「agent 完成执行」。
6. `deploy.json` 新增/更新时执行部署监管：校验 manifest（程序白名单 node/python/python3/cargo/rustc，禁 shell）、启动/替换进程、轮询健康检查、记录 `deployments.json`；返回 `output.deployment` 与部署检查。
7. 返回 `ExecuteResponse`：`usage.executor="acp-worker:<agent>"`、`trace`、`output`（session/agent/name/stop_reason/files/artifact_names/has_artifact/skipped_files/tool_calls/context_tokens/context_window/permission_grants/deployment 等）。

## 配置

| 环境变量 | 默认 | 说明 |
|---|---|---|
| `GATEWAY_BIND` | `127.0.0.1:8085`（main） | 监听地址 |
| `ACP_BRIDGE_URL` | `http://127.0.0.1:8086` | ACP bridge |
| `GATEWAY_WORKSPACE_ROOT` | `projects/acp-gateway/artifacts/workspaces` | 共享工作区根 |
| `GATEWAY_DATA_DIR` | `projects/acp-gateway/artifacts/data` | 运行日志/部署记录 |
| `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` | 默认角色绑定 |
| `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 | 模型覆盖 |
| `GATEWAY_PLANNER_TIMEOUT_MS` / `GATEWAY_WORKER_TIMEOUT_MS` | `120000` / `600000` | 单次 ACP 超时 |
| `GATEWAY_PLANNER_MAX_ATTEMPTS` | `2` | planner 非法输出重试次数 |
| `GATEWAY_MAX_WORKER_RUNS` | `4` | worker 并发上限 |
| `GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS` | `20000` | 部署健康检查窗口 |

## 代码与测试

- `src/planner.rs`：planner prompt 构造（共享上下文/原生会话/instructions 注入）、输出 JSON 解析与 DAG 校验。
- `src/worker.rs`：worker prompt 构造、工作区快照/产物 diff、报告解析、检查合并、trace 映射。
- `src/deploy.rs`：`deploy.json` 部署监管。
- `src/lib.rs`：路由、planner/worker 端点、上下文板写入、运行审计与测试。
- `cargo test -p acp-gateway`（19 tests）：planner/worker prompt + 注入、输出解析/校验、工作区产物/检查/trace、上下文板物化且不算产物、headers 路由、健康/错误（502）、部署成功/失败/停止。

## 已知边界

- 一次 run 一个独立 ACP 会话，不跨节点共享 ACP session；共享靠 orchestrator 上下文板 + 工作区 `AGENT_CONTEXT.md` + 可选原生会话导入。
- worker 工作区在网关本机磁盘；分布式部署需要共享卷/对象存储。
