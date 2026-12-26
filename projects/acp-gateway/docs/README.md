# acp-gateway

## 定位

**planner 角色通道 + ACP worker runtime driver**（`:8085`）：
- **planner（面向人）**：接收带最近对话历史的 `PlannerRequest`，调用 planner agent（默认通过 acp-bridge → opencode），解析/校验其 JSON 决策，返回 `PlannerResponse`（`source=acp:opencode` + `acp_session_id` + trace）。
- **worker（面向任务，ACP driver）**：接收单个节点 `ExecuteRequest`，准备/快照 per-root 工作区，调用 worker ACP agent 在真实工作区干活，回收新增/修改文件作为产物、解析最终 `summary + checks`，返回标准 `ExecuteResponse`。
- **在 Worker Runtime 抽象中的位置（仅 ACP driver）**：gateway 是 `acp` driver 的执行载体（`/health` 返回 `implements=worker-runtime/v1`、`driver=acp`）；orchestrator 把 `acp:<agent>` 注册为 `AcpWorkerRuntime`，按请求发送 `x-worker-agent` / `x-worker-model` 选择 bridge 里的适配器。运行时选择/回退在 orchestrator ACP RuntimeRegistry（见 [docs/WORKER-RUNTIME.md](../../../docs/WORKER-RUNTIME.md)）。
- 角色与 agent 解耦：`PLANNER_AGENT` / `WORKER_AGENT` 是默认绑定；单次 worker 请求可用 `x-worker-agent` / `x-worker-model` 覆盖（同一 gateway 服务 `acp:opencode`、`acp:codex`、`acp:dsh`、`acp:mock` 等 runtime）；planner 仍按 `PLANNER_AGENT` 绑定。
- 不直接实现 ACP 协议（调用 `acp-bridge` HTTP API）；不维护 DAG 状态（orchestrator 负责）；不做运行时回退。

## HTTP API

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | 状态、`implements`（`worker-runtime/v1`）、`driver=acp`、bridge 可达性、角色绑定、最近运行/部署数 |
| `GET /api/agents` | 角色绑定 + 代理 bridge `/api/agents` |
| `POST /api/planner/decide` | `PlannerRequest` → `PlannerResponse`；无法得到合法决策返回 502 `{error}` |
| `POST /api/worker/execute` | `ExecuteRequest` → `ExecuteResponse`；可选请求头 `x-worker-agent` / `x-worker-model` 覆盖默认 `WORKER_AGENT` / `ACP_WORKER_MODEL`（写入运行审计与 `output.executor`）；agent/bridge 失败返回 502 `{error}`；工作区存在 `deploy.json` 时附带本地部署与健康检查 |
| `GET /api/runs` / `GET /api/runs/{id}` | 网关运行审计（`gateway-runs.jsonl`，内存保留最近 100 条） |
| `GET /api/deployments` / `GET /api/deployments/{root_id}` | 本地部署记录（`deployments.json`：pid / url / health_url / status / log_path） |
| `POST /api/deployments/{root_id}/stop` | 停止已部署进程并标记 `stopped` |

## Planner 通道（`src/planner.rs`）

- `build_planner_prompt(req)`：角色规则 + 最近对话历史（`[role] speaker：text`）+ 当前消息 + 三通道规则/动态 DAG/acceptance 规则 + 严格 JSON schema；明确要求不调用工具、不修改文件、只输出 JSON。
- 调 `acp-bridge` 时 `auto_approve_permissions=false`（planner 只读决策；若尝试请求工具权限会被拒绝）。
- `parse_planner_output(output)`：从自由文本/代码块中提取带 `decision` 的 JSON 对象；校验：
  - `reply` 必须有非空 `reply`；`confirm` 必须有 `question`，`hints` 归一为空则给默认 3 个；
  - `plan` 1–8 节点、key 非空唯一、deps 存在且不能自依赖/重复/成环（Kahn）；`acceptance` 归一为 `auto|rule|human`。
- 输出非法时用 `build_retry_prompt` 附上一次错误+输出片段重试，最多 `GATEWAY_PLANNER_MAX_ATTEMPTS` 次（默认 2）；仍失败返回 502 → orchestrator 用本地 planner 回退并记录 `fallback_reason`。
- 成功后填 `source = "acp:<agent>"`、`agent`、`acp_session_id`、`trace`（planner 的工具调用——预期为空）。

## Worker 通道（`src/worker.rs` + `src/lib.rs`）

1. `workspace_dir(workspace_root, root_work_item_id)` 创建并转换为**绝对路径**（ACP 要求；子目录在工作区内隔离）；并发由信号量 `GATEWAY_MAX_WORKER_RUNS` 限制。
2. 解析本次 worker agent/model：`x-worker-agent` 请求头 > `WORKER_AGENT`；`x-worker-model` 请求头 > `ACP_WORKER_MODEL`；用于 `AcpRunRequest` 与运行审计。
2. **运行前快照**：`snapshot_workspace` 递归列出工作区文件（跳过 `.` 开头目录、`target`、`node_modules`），记录 `len + sha256`（≤400 文件）。
3. `build_worker_prompt(req, workspace, existing_files)`：角色说明、工作区绝对路径、原始需求、节点 `instruction/description/kind/attempt`、依赖结果（截断）、`revision_note`（驳回意见必须落实）、已有文件、交付要求、末尾 fenced JSON 输出契约（`summary` + `checks[]`）。
4. 调 `acp-bridge`：`auto_approve_permissions=true`（worker 需要写文件/跑命令；按 `allow_once` 优先授权）。
5. **运行后快照**：`collect_changed_artifacts` 对比差异，新增/修改文件（≤16 个、单文件 ≤512KB）读取为 `RuntimeArtifact` 并按扩展名给 media type；超限/读取失败进入 `skipped_files`。
6. `parse_worker_report(output)`：提取最后一个含 `summary` 的 JSON 对象解析 `summary + checks[]`；失败则用回复末尾几行作为摘要；`finalize_worker_checks` 合并：
   - agent 自报 checks（原样保留 passed 值）；
   - 产物非空 → 自动追加「产物文件已落盘」passed=true；
   - 产物为空且节点 kind 属文件产出类（`draft/produce/doc/build/code/research/collect/analyze`）→ 追加「交付物文件已落盘」passed=false（触发 orchestrator 重试）；
   - `stop_reason=refusal` → 追加失败检查；
   - 无任何检查 → 默认「agent 完成执行」passed=true。
7. `trace_for_agent`：使用 ACP 工具调用 trace；为空时补一条 `acp_agent` 摘要步骤。
8. **本地部署监管（`src/deploy.rs`）**：若工作区运行后存在 `deploy.json`（agent 写入）且该 manifest 本次新增/修改，或上次部署不存在/不健康：
   - manifest 形如 `{"name":"todolist","start":["node","server.js"],"port":18420,"health_url":"http://127.0.0.1:18420/api/health","env":{...}}`；`start` 支持数组或空白分隔字符串，程序白名单 `node/python/python3/cargo/rustc`；`health_url` 仅允许 `127.0.0.1/localhost`；需有 `health_url` 或 `port`；
   - 先停止同一 root 的旧部署（`taskkill /PID <pid> /T /F` 或 `kill -TERM`）；在工作区以无 shell 方式 spawn（端口检查避免冲突），stdout/stderr 写 `deploy.log`，注入 `PORT`/`HOST` 与 manifest.env；
   - 每 300ms 轮询健康检查（HTTP 2xx 或 TCP 端口）直到 `GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS`；成功/失败都写 `deployments.json` 并暴露 `/api/deployments`；失败时终止进程、读取 `deploy.log` 尾部；
   - 向 worker 响应追加 trace 步骤 `deploy`（命令 → URL [healthy/failed]）与检查 `部署健康检查通过`（失败会触发 orchestrator 重试节点）；`output.deployment` 带 deployment 信息。
9. 返回 `ExecuteResponse`：`usage.executor = "acp-worker:<agent>"`，`output` 包含 `acp_session_id/acp_agent_name/stop_reason/files/artifact_names/has_artifact/skipped_files/tool_calls/context_tokens/context_window/permission_grants/deployment/preview`，`usage.tokens = context_tokens`（上下文 token 量，非生成 token）。

## 环境变量

| 变量 | 默认 | 说明 |
|------|------|------|
| `GATEWAY_BIND` | `127.0.0.1:8085` | 监听地址 |
| `ACP_BRIDGE_URL` | `http://127.0.0.1:8086` | acp-bridge 地址 |
| `GATEWAY_WORKSPACE_ROOT` | `projects/acp-gateway/artifacts/workspaces` | per-root worker 工作区与 `planner/<conversation>` 目录 |
| `GATEWAY_DATA_DIR` | `projects/acp-gateway/artifacts/data` | `gateway-runs.jsonl` |
| `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` / `opencode` | 角色绑定到 bridge 适配器 id |
| `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设置 | 传给 ACP `session/set_config_option(model)`；未设置用 agent 默认模型 |
| `GATEWAY_PLANNER_TIMEOUT_MS` / `GATEWAY_WORKER_TIMEOUT_MS` | `90000` / `300000` | 单次 ACP run 超时（5s–600s） |
| `GATEWAY_PLANNER_MAX_ATTEMPTS` | `2` | planner 输出非法时最大尝试次数（1–3） |
| `GATEWAY_MAX_WORKER_RUNS` | `4` | 并发 worker ACP run 上限（信号量） |
| `GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS` | `20000` | `deploy.json` 服务启动后的健康检查超时（1s–120s） |

## 运行与测试

```powershell
cargo run -p acp-gateway
cargo test -p acp-gateway
```

18 个单测：
- `planner.rs`：prompt 包含历史/输出契约；解析 fenced plan 并校验；拒绝环/未知依赖/重复 key/空节点/非法 reply/未知 decision；reply/confirm 默认 hints。
- `util.rs`：从 fenced/prose/多 JSON 对象中提取；截断工具。
- `worker.rs`：prompt 含 instruction/revision/deps/已有文件/输出契约；快照 diff（新增/修改、隐藏目录忽略、数据库/日志/二进制/空文件跳过）；报告解析与 fallback；检查合并（产物缺失失败、拒答失败）。
- `deploy.rs`：manifest 校验（程序白名单、仅本地 health_url、port/health_url 必填）；真实 spawn Node HTTP 服务 → 健康检查 → 记录 pid → 停止后端口不可达；崩溃服务 → 失败记录 + `deploy.log` 尾部；接管健康存活服务。
- `lib.rs`（mock `acp-bridge` HTTP 服务）：planner 端点返回带 `acp:mock` 溯源的计划并校验 history 到达 prompt；非法输出自动重试一次成功；worker 端点把 mock agent 真实写入工作区的 `calculator.js`/`README.md` 收为产物并合并 checks/trace/落盘；`x-worker-agent` + `x-worker-model` 按请求路由到指定 ACP agent 并写入运行审计；bridge 不可达时返回 502。

真实端到端验证见根 [docs/ACP-RUNTIME.md](../../../docs/ACP-RUNTIME.md) 与 `pwsh scripts/verify-opencode.ps1 -NoBuild`。

## 已知限制

一次 run 一个 ACP 会话（无长驻 planner 会话）；没有主动取消/流式事件推送到 IM；不做 runtime 选择/回退（由 orchestrator `RuntimeRegistry` 负责）；worker 工作区在网关本机路径上，分布式部署需要共享卷或对象存储；planner 仍为单 agent 角色绑定。
