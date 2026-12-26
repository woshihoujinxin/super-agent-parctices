# agent-orchestrator

## 定位

**DAG 调度 + 领域内核 + 验收 + ACP Worker Runtime 注册表**：把「对话里的一句话」变成可执行、可观察、可验收的 DAG 任务。

- **Planner 只走 ACP**：`ACP_GATEWAY_URL /api/planner/decide` → `acp-gateway` → `acp-bridge` → ACP planner agent（默认 opencode；`-Deterministic` 为 mock ACP agent）。无本地 LLM / 启发式 planner 回退；失败记录 `plan.failed` 并返回错误。
- **Worker 只走 ACP driver**：`src/runtimes.rs` 定义 `WorkerRuntime` trait + `RuntimeRegistry` + 唯一实现 `AcpWorkerRuntime`（POST gateway `/api/worker/execute`，带 `x-worker-agent`/`x-worker-model`）。runtime id 为 `acp:<agent>`：默认 `acp:<WORKER_AGENT>`（`acp:opencode`）；`WORKER_RUNTIMES_CONFIG` 可注册 `acp:dsh` / `acp:codex` 等；`ExecuteRequest.runtime` 可按请求指定；`WORKER_FALLBACK_RUNTIMES` 在已注册 ACP runtime 间有序回退。没有本地 worker 服务、LLM tool-loop 或 CLI driver。
- 融合官方 `dsh-superagent-prototype`（Trigger、Ticket 式 root、attempts、Attention 验收门、单一写入者 + 事件）与 Worker 体系 v11（planner/worker 分工、DAG、固定计划、ready set、max_parallel、重试、验收策略、统一 Feedback、waker 安全网）。

整体设计见 [docs/SYSTEM-DESIGN.md](../../../docs/SYSTEM-DESIGN.md)，Worker Runtime 抽象见 [docs/WORKER-RUNTIME.md](../../../docs/WORKER-RUNTIME.md)，ACP 运行时见 [docs/ACP-RUNTIME.md](../../../docs/ACP-RUNTIME.md)。

## 接口（默认 `http://127.0.0.1:8082`）

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | 健康检查（root 数、活跃 root 数、`worker_runtime` 摘要：spi/driver/default/fallbacks/registered） |
| `POST /api/triggers` | 接收入口触发（`AgentTrigger`），`trigger_id` 幂等；返回 `intent: reply|confirm|plan`；ACP planner 失败返回错误 |
| `POST /api/actions` | 人工动作：`accept` / `reject` / `cancel`（`AgentAction`） |
| `GET /api/roots` | 任务列表摘要 |
| `GET /api/roots/{id}` | 任务全量状态（节点 instruction/result/trace、ticket_code、bundle、验收、plan_source/rationale/assumptions、修订说明） |
| `GET /api/roots/{id}/tickets` | 代理 workitem-service 的 `WorkItemGraph`（工单 + parent/blocks 关系 + ready_ids） |
| `GET /api/runtimes` | ACP runtime 发现：`spi=worker-runtime/v1`、`default_runtime`、`fallbacks`、`runtimes[]`（id/kind/agent/model/endpoint + 实时 `health`） |

## 模块

- `src/planner.rs`：**Planner 调用层（仅 ACP gateway）**
  - `decide_with_gateway(http, gateway_url, &PlannerRequest)`：`ACP_GATEWAY_URL` 配置时 POST `/api/planner/decide`（带 history）；gateway 返回的 `PlannerResponse` 经 `decision_from_gateway_response` 做领域归一（key 清洗、kind 归一、`validate_plan`、人工验收覆盖）并保留 `source=acp:<agent>`；未配置或 gateway 错误直接返回 `Err`（无本地 planner）。
  - 校验：key 清洗/冲突检测 → 依赖映射 → `kind` 归一 → `validate_plan`（未知依赖/自依赖/环）→ 节点数 1–8；`acceptance` 取 agent 值，用户消息明确要求「人工验收」时强制 `human`。
- `src/domain.rs`：纯逻辑（无 I/O、可单测）
  - `AcceptancePolicy` / `parse_acceptance`：`human` / `rule` / `auto`
  - `Plan` / `PlannedNode` / `validate_plan`：唯一 key、依赖存在、无环（Kahn）
  - `RootWork`：`ready_node_keys`、`node_card_status`、`work_card`（含 `plan_source/plan_rationale`、节点 `tool_steps/trace`、工单号）、`delivery_card`
- `src/runtimes.rs`：**ACP Worker Runtime 抽象**（无独立 crate）
  - `WorkerRuntime` trait：`descriptor()` / `health()` / `execute(&ExecuteRequest)`；`RuntimeDescriptor{id,kind="acp",name,description,endpoint,agent,model?}`；`RuntimeError{kind,message}`（`unavailable/timeout/transport/rejected/protocol/unknown_runtime/not_configured`）。
  - `AcpWorkerRuntime`：POST `{gateway}/api/worker/execute`，带 `x-worker-agent`、可选 `x-worker-model`；2s 健康探针（`{gateway}/health`）。
  - `AcpRuntimeSpec{agent,name?,description?,model?,base_url?,timeout_ms?}` + `WORKER_RUNTIMES_CONFIG`（对象 `{default_runtime?,fallbacks?,runtimes[]}` 或裸数组；`base_url` 默认继承 `ACP_GATEWAY_URL`）；runtime id 自动为 `acp:<agent>`。
  - `RuntimeRegistry`：注册（同 id 覆盖）、默认、`WORKER_FALLBACK_RUNTIMES`、`resolve_chain(ExecuteRequest.runtime hint > default > fallbacks)`；`execute` 按链尝试，`Err` 才回退并记录 `RuntimeAttempt`，全部失败聚合错误；`statuses()` 并发探活。
  - 默认：`ACP_GATEWAY_URL` 可用时内置 `acp:<WORKER_AGENT>`（默认 `acp:opencode`）；`ACP_GATEWAY_URL=off` 时无内置 runtime（请求报 `not_configured`）。
- `src/engine.rs`：异步执行
  - `on_trigger`：构造 `PlannerRequest{..., history}` → `decide_with_gateway`（失败写 `plan.failed` 并返回 Err）→ 写 `plan.decided` 事件（source/rationale/assumptions/nodes）→ 三通道；`plan` 持久化 `plan_source/plan_rationale/plan_assumptions` 并异步跑 DAG；提示文案显示 `Agent planner（<agent>）`。
  - `run_root`：ready 节点（≤ max_parallel）并发调 `execute_node`（带 `instruction`）；失败按 attempt 退避重试；成功后保存 `NodeResult { summary, output, artifacts, checks, trace }`。
  - `execute_node`：调用 `RuntimeRegistry.execute(ExecuteRequest)`；失败 attempt（runtime 通道错误）按回退链自动切换下一 ACP runtime，并记录 `worker.runtime_fallback` 事件、trace 头部 `runtime.fallback` 失败步骤、`usage.executor` 追加 `+fallback`；全 runtime 失败则节点失败；runtime 正常返回但 `status!=done` 或任何 `passed=false` 检查属于工作质量失败（不回退 runtime），按节点失败重试；成功后上传产物到 artifact-service。
  - `finalize_root`：汇总 bundle（同名产物后写覆盖）/checks/交付摘要；`auto/rule` 关闭，`human` 进入 `verifying`；自定义 DAG 没有 `doc` 节点时用最后一个有产物的节点作摘要。
  - `accept_delivery` / `reject_delivery` / `cancel_root`：人工验收闭环；驳回重置集合 = 产出过产物的节点 ∪ `draft|produce|doc|verify|test|review` 并传播到所有下游；`revision_note` 带入后续 `ExecuteRequest`。
  - `spawn_sweeper`：定时拉起 `running` root；启动时回收遗留 `Running` 节点为 `Pending`（不重复计 attempt）。
- `src/workitems.rs`：工单组件客户端（`WORKITEM_URL`）
  - `materialize_plan`：`plan` 时强制 `POST /api/workitems/plan` 物化 root + 节点为工单 + parent/blocks 关系，并回填 `root.ticket_code` / 每节点 `ticket_code`；失败则该 trigger 失败。
  - 派发 → `mark_running`；完成/失败/重试/取消/驳回重置 → `apply_execution`/`reset_node`/`mark_cancelled` 同步工单执行态；`sync_root` 同步 root_state/acceptance/revision_note；失败记 `workitem.sync_failed` 事件。
  - `fetch_graph` 供 `/api/roots/{id}/tickets` 代理。
- `src/lib.rs`：`AppState`（含 `runtimes: Arc<RuntimeRegistry>`）、路由、持久化（`roots.json`、`events.jsonl` 追加）、`Config`。

## 状态与事件

- `RootState`: `running | verifying | closed | failed | cancelled`；`NodeStatus`: `pending | running | done | failed | cancelled`
- `AcceptancePolicy`: `auto | rule | human`；`AcceptanceState`: `not_required | pending | accepted | rejected`
- 事件：`plan.decided`、`plan.failed`、`worker.runtime_fallback`、`root.created`、`node.started`、`node.completed`、`node.retry_scheduled`、`node.failed`、`root.verify_ready`、`root.closed`、`root.failed`、`root.cancelled`、`acceptance.accepted`、`acceptance.rejected`、`workitem.sync_failed` 等。

## 环境变量

| 变量 | 默认 | 说明 |
|------|------|------|
| `ORCH_BIND` | `127.0.0.1:8082` | 监听地址 |
| `ORCH_DATA_DIR` | `projects/agent-orchestrator/artifacts/data` | `roots.json` + `events.jsonl` |
| `ACP_GATEWAY_URL` | `http://127.0.0.1:8085` | ACP driver / planner 通道基址；`off`/`none`/`0`/空串禁用（无 planner、无内置 runtime） |
| `WORKITEM_URL` | `http://127.0.0.1:8087` | 工单组件；`off`/`none`/`0`/空串关闭工单同步 |
| `WORKER_AGENT` | `opencode` | 内置 `acp:<WORKER_AGENT>` runtime 的 ACP agent id（与 gateway 同名配置） |
| `WORKER_RUNTIME` | 派生 `acp:<WORKER_AGENT>` | 默认 ACP runtime id（如 `acp:dsh`） |
| `WORKER_FALLBACK_RUNTIMES` | 无 | 逗号/空白分隔的已注册 ACP runtime 回退链；`off`/`none`/`-` 关闭 |
| `WORKER_RUNTIMES_CONFIG` | 未设置 | 追加 ACP agent runtime 的 JSON 文件（`AcpRuntimeSpec` 列表或 `{default_runtime?,fallbacks?,runtimes[]}`） |
| `ARTIFACT_URL` | `http://127.0.0.1:8084` | 产物服务 |
| `IM_URL` | `http://127.0.0.1:8081` | 回写 Feedback 的 IM 服务 |
| `ORCH_MAX_ATTEMPTS` | `3` | 节点最大尝试次数 |
| `ORCH_RETRY_DELAY_MS` | `400` | 重试退避 |
| `ORCH_SWEEP_MS` | `1000` | 安全网扫描间隔 |

## 运行与测试

```powershell
cargo run -p agent-orchestrator
cargo test -p agent-orchestrator
```

14 个单测：
- domain（3）：验收策略解析、DAG 校验（环/未知依赖）、ready set + work_card trace/planner 字段；
- planner（4）：gateway 响应转换（保留 `acp:*` 来源、key 清洗/kind 归一、人工验收覆盖、环拒绝、空 reply 拒绝）；未配置 gateway / 不可达返回错误；真实 HTTP gateway 响应映射；
- runtimes（7）：默认 `acp:<WORKER_AGENT>` 且无本地回退；`WORKER_RUNTIMES_CONFIG` 注册 `acp:dsh`/`acp:codex` 并覆盖 default/fallbacks；配置解析（裸数组、`none/off/-`）；`AcpWorkerRuntime` 转发 `x-worker-agent`/`x-worker-model` 并解析响应；502/400/非法 JSON/超时/无效 spec 错误分类；RuntimeRegistry hint 路由 + 502 回退 + 未知 hint + 全部失败聚合；`GET /api/runtimes` 注册表与健康。

## 已知未实现

lease/CAS 与防晚到结果、独立 BFA 服务与 `businessStatus` 分权、容量准入与配额、L0→L1→L2 升级链、持久化到 Postgres、按能力/健康/成本的动态 ACP runtime 选型、planner 多 agent 绑定。
