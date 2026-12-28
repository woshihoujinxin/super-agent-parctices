# 系统设计、API 与验证

本文只负责**产品/领域规则、API 契约、持久化与恢复、配置、运行命令、验证证据**。
架构分层与 Planner/Worker 流程见 [ARCHITECTURE.md](ARCHITECTURE.md)；上下文 SPI/原生格式见 [CONTEXT-LAYER.md](CONTEXT-LAYER.md)；ACP 后端细节见 [ACP-RUNTIME.md](ACP-RUNTIME.md)；执行模式/拆解质量/上下文类型学见 [BEST-PRACTICES.md](BEST-PRACTICES.md)。

## 1. 产品目标与闭环

**人的注意力是稀缺资源。** 人只负责表达意图与验收结果；Agent 负责规划、拆解、执行、验证、返工与部署。

```text
提需求 → Planner 判断 reply / confirm / act / plan
       → plan：创建 RootWork + DAG + 工单 → Worker 按 ready 节点执行
       → 产物/SHA-256/checks/trace/共享上下文回写
       → auto / rule 自动关闭，或 human 等待人工验收（可驳回返工/取消）
```

- Planner 与 Worker 都是 Agent；`AgentDefinition` 描述角色/绑定/模型/instructions；`AgentRegistry` 负责执行、选择与回退（见 [ARCHITECTURE.md](ARCHITECTURE.md)）。
- 每个产出的交付文件必须落盘、可下载、可检查；验收策略决定是否需要人工。
- 上下文持久化以追加日志 + 原子快照 + 备份为核心：重启/`-Fresh` 后 Planner 仍能看到对话与任务上下文。

## 2. 领域模型与规则

### 2.1 核心对象

| 对象 | 关键字段/组成 | 说明 |
|---|---|---|
| `AgentDefinition` | `id`、`name`、`role: planner\|worker`、`runtime: "acp:<agent>"`、`agent`、`model?`、`description`、`instructions`、`shared_context` | `/api/agents` 暴露；Planner/Worker 定义均在此 |
| `Persona` | `DEFAULT_PLANNER_PERSONA` / `DEFAULT_WORKER_PERSONA`（orchestrator `agents.rs`） | 默认 instructions；可用 `PLANNER_INSTRUCTIONS` / `WORKER_INSTRUCTIONS` / `ACP_AGENTS_CONFIG.instructions` 覆盖；经请求 `instructions` 注入 gateway prompt |
| `RootWork` | `id`、`title`、`request_text`、`conversation_id/kind`、`requester`、`state`、`acceptance`、`acceptance_state/by`、`max_parallel`、`nodes`、`plan_source/rationale/assumptions`、`ticket_code`、`bundle`、`shared_context`、`started_at/finished_at/duration_ms`、`revision_note`、`rejection_reason` | 一次需求的完整执行记录 |
| `WorkNode` | `id/key/title/description/instruction/kind/deps/ticket_code`、`status`、`attempt`、`result`、`last_error`、`started_at/finished_at/duration_ms` | DAG 节点；与 task 工单 1:1 |
| `WorkItem` / `WorkItemRelation` | root/task 工单（`WO-xxxx`）、`parent`（root→task）、`blocks`（前驱→后继）、`status`、`blocks` 列表、`root_state/acceptance_*`、`revision_note` | 工单组件持久化；`GET /api/roots/{id}/tickets` 返回 `WorkItemGraph{root, items, relations, ready_ids}` |
| `Card` | `WorkCard`（DAG 节点/工单号/trace）、`DeliveryCard`（产物/checks/验收/`deployment?` 已部署服务链接）、`ConfirmCard`（问题+hints） | IM 消息内嵌卡片；`DeliveryCard.deployment{name,status,url,health_url,port,detail}` 来自节点输出 `deployment`，Web 直接给可点击访问链接 |
| `ContextEntry` | `at/author/kind/node_key?/text` | 共享上下文板条目，见 [CONTEXT-LAYER.md](CONTEXT-LAYER.md) |
| `ArtifactMeta` | `id/root_id/name/media_type/size_bytes/digest(url)` | artifact-service 持久化元数据 + 内容 |
| `CheckResult` | `name/passed/detail` | agent 自检 + gateway 强制检查 |

### 2.2 DAG 规则

- Planner 生成的 `plan` 必须 1–8 个节点；`key` 唯一（ASCII snake_case 归一），`deps` 只能引用已有节点，无自依赖/环（gateway + orchestrator 双重校验）。gateway 会先把节点 `kind` 归一为规范值（`build/test/doc/verify/...`，兼容模型输出的 `backend/frontend/testing/deploy/docs` 等同义词），再对**依赖完整性**（多节点不允许全空 `deps`；`test`→`build`；写 `deploy.json` 的部署节点→全部 `build`；部署后验证→部署节点（平台在部署节点结束后才启动服务）；`doc`/README→build/test；独立 `design` 节点必须有下游依赖，引用其设计文档如 `docs/design.md` 的节点必须依赖它）先按阶段规则**自动补齐缺失/竞态依赖边**（记录日志并在 `rationale` 注明），再校验；结构性非法（JSON/未知依赖/环）带错误重试。
- `kind`：`collect | compare | analyze | design | build | test | draft | produce | doc | verify`。
- 调度：`ready_node_keys` = `status=pending` 且所有 `deps` 已 `done` 的节点；每批最多派发 `max_parallel`（1–4）。`max_parallel` 默认 **4**，并取 planner 给的值与 DAG 并行宽度（`plan_parallel_width`：最宽依赖层的节点数，上限 4）的较大者，避免可并行 DAG 被 planner 的低值串行化。
- 拆分原则（同时写进 planner prompt 与默认 persona）：一个节点只做一个可独立验收的交付物/文件/阶段；“全部调研+对比+报告”或“后端+前端+测试+部署”不得塞进一个节点；调研/对比按对象/维度并行拆 2–4 个来源节点 → 汇总/对比 → 报告（compare 依赖 collect，report 依赖 compare）；软件按（可选）设计契约 → 后端/数据库 → 前端 → 测试 → 部署 → 部署后验证 → 文档分阶段，设计契约推荐内联进实现节点 instruction（保留独立 design 节点时所有实现节点必须依赖它）；`deps` 按真实前后置补齐；`max_parallel` 按 DAG 最宽一层可并行节点数取 2–4（不固定写 1）；单节点默认 1–3 个外部来源，预计超过 5–6 分钟或来源 >3 继续拆分；简单 1–3、一般 3–6、复杂 5–8 节点。**`act` 快速通道**：探测/检查/验证/诊断/单目标小任务（单 worker 会话 ≤3 分钟、外部调用 ≤3–5 次）默认 `act`，映射为 1 个 `kind=act` 直接执行节点（`key=direct`、`max_parallel=1`、`execution_mode=act`），不拆 DAG、不强制文件/报告；禁止把 SSH/端口连通性探测拆成 inspect→probe×N→report；完整路由矩阵/红线/上下文类型学见 [BEST-PRACTICES.md](BEST-PRACTICES.md)。
- 返回给 Planner 的 `history`：IM 最近 30 条消息（旧→新），卡片转富文本（Confirm 问题+hints；Work 节点状态/工单；Delivery 摘要/验收），单条上限 1500 字；不足时从 orchestrator `context_journal.jsonl` 补最多 15 条（总 history ≤45，按文本去重）。

### 2.3 状态机与时间字段

`RootWork`/`WorkNode` 均记录 `started_at`、`finished_at`（RFC3339）与 `duration_ms`（可空，兼容旧数据）；`/api/runtime` 额外计算 `elapsed_ms`（运行中节点到当前时间）。验收/失败/重试状态图见 [ARCHITECTURE.md](ARCHITECTURE.md) §8，规则如下：

| 对象 | 迁移 | 规则 |
|---|---|---|
| Node | `pending → running` | 调度时 `attempt+1`，记录 `started_at`，清 `last_error` |
| Node | `running → done` | 质量闸通过，写 `result`/`finished_at`/`duration_ms`，同步工单 `done` |
| Node | `running → pending`（重试） | 失败且 `attempt < ORCH_MAX_ATTEMPTS(3)`；`node.retry_scheduled`，等待 `ORCH_RETRY_DELAY_MS` 退避 |
| Node | `running → failed` | `attempt >= ORCH_MAX_ATTEMPTS`；`node.failed`，同步工单 failed；root 随之失败 |
| Node | `pending/running → cancelled` | 人工取消/root 终态归一；记录 `finished_at/duration_ms` |
| Node | 返工重置 | 驳回时把产物/验证/test/doc 类节点及其下游重置为 `pending`（attempt=0、清空 result/error/时间戳、同步工单 reset）；纯分析无产物节点保留 |
| Root | `running → verifying` | 全部节点 done/checks 通过且 `acceptance=human`；等待人工 |
| Root | `running → closed` | 全部 done/checks 通过且 `acceptance=auto/rule`；写 `system [acceptance]`，`acceptance_by=bfa:auto`/`bfa:rule:checks-passed` |
| Root | `verifying → closed` | 人工 `accept`；`acceptance_by=user:<name>`，写 `acceptance` 上下文 |
| Root | `verifying → running` | 人工 `reject`；记录 `revision_note/rejection_reason`，写 `rejection` 上下文并返工 |
| Root | `running/verifying → cancelled` | 人工 `cancel`；pending/running 节点与工单取消；写 `cancel` 上下文，旧 DAG 只读归档 |
| Root | `running → failed` | 节点重试耗尽/依赖不可满足；发失败消息，保留审计 |
| Root | `failed → running` | 人工 `POST /api/actions {action:"retry"}`：仅 `Failed` 允许；重置 failed 节点（attempt=0、清结果/错误/时间戳）、追加 `human:<id> [retry]` 上下文与 `root.retried` 事件、重新调度 |

- **加载修复**：启动时把 Running root 中残留 Running 节点回退 Pending（不扣 attempt）；终态 root 残留的 pending/running 节点按终态归一为 Cancelled/Failed/Closed；补齐缺失 `started_at/finished_at`；sweeper 周期重拉未调度的 Running root；调度循环 fail-safe 保证不静默卡死。

### 2.4 验收策略

| `acceptance` | 触发 | 结果 |
|---|---|---|
| `auto`（默认） | 全部节点 done + 全部 checks 通过 | root `closed/accepted`，`acceptance_by=bfa:auto`，Delivery 卡自动 accepted |
| `rule` | 用户消息包含「规则验收 / 测试通过即通过 / 全部检查通过即交付」等意图 | 全部检查通过后 `closed/accepted`，`acceptance_by=bfa:rule:checks-passed` |
| `human` | 消息包含「人工验收 / 我来验收 / 待我验收 / 人工确认 / 我确认后再交付」等意图 | root `verifying/pending`，Delivery 卡等待 `accept`/`reject`/`cancel` |

### 2.5 质量闸：checks / 产物 / 部署

- **产物**：worker 工作区前后 diff；仅新增/修改的 UTF-8 文本文件；≤16 个/节点、单文件 ≤512KB；排除 `.db/.sqlite/.log/.exe/.png/.zip` 等运行时/二进制文件、空文件，以及显式排除 `AGENT_CONTEXT.md`、`RESUME_*.md`。
- **checks**：agent 输出末尾 fenced JSON 的 `summary` + `checks`；gateway 合并强制检查：产物文件已落盘（缺失/未写文件时失败）、`stop_reason=refusal` 失败、无 checks 时补默认项。orchestrator 要求 `status=="done"` 且全部 `passed=true` 才通过；否则工作质量失败（不回退 Agent，按节点重试/返工）。
- **deploy.json**：worker 在 root 工作区根目录写入/更新时，gateway 在节点结束后校验 manifest、白名单启动（node/python/python3/cargo/rustc，无 shell）、轮询 `health_url`，结果写 `deployments.json`/运行输出/checks；worker 不等待部署端口。规则与 manifest 格式见 [ACP-RUNTIME.md](ACP-RUNTIME.md) §6。

## 3. API 参考

### 3.1 im-service（`:8081`）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/`、`/app.js`、`/styles.css` | Web 客户端静态资源 |
| GET | `/health`、`/api/bootstrap` | 健康/初始化数据（用户、会话、`instance_id`） |
| GET / POST | `/api/users` | 用户列表 / 创建人类成员 `{name, title?}`（广播 `user.created`） |
| POST | `/api/users/import` | CSV/名单批量导入人类成员 `{users:[{name,title?}]}` → `{created, skipped[{name,error}]}`（≤500 条，逐行校验，跳过重复/非法） |
| POST | `/api/agents` | 注册独立 Agent 身份 `{name, title?, acp_agent?, instructions?}`（`acp_agent` 为 ACP 绑定，留空跟随默认；`instructions` 为人设） |
| PATCH | `/api/agents/{id}` | 更新 Agent 的 `name/title/acp_agent/instructions`（空值清空绑定/人设）；广播 `user.updated` |
| POST | `/api/conversations` | 创建单聊/群聊（单聊按成员去重，自动补 `u_me`） |
| GET / POST | `/api/conversations/{id}/messages` | 读取消息 / 发送消息（解析 `@` mentions；与 Agent 单聊每条触发，群聊只触发被 @ 的 Agent，可多个；`@` 人类不触发） |
| POST / DELETE | `/api/conversations/{id}/members[/{user_id}]` | 群聊添加/移除成员（不能移除自己、至少 2 人；广播 `conversation.updated`） |
| POST | `/api/agent/actions` | 代理到 orchestrator `/api/actions`（accept/reject/cancel/retry） |
| GET | `/api/roots/{id}/tickets` | 代理 workitem 工单图 |
| GET | `/api/runtime` | 代理 orchestrator `/api/runtime`（Web 同源轮询运行实况） |
| POST | `/internal/agent/events` | orchestrator 回调写入/更新 Agent 消息与卡片；`agent_user_id` 决定发送身份的 Agent（缺省 `u_agent`） |
| WS | `/ws` | `hello`（含 `instance_id`）+ 实时 `user.created` / `user.updated` / `conversation.created` / `conversation.updated` / `message.created` / `message.updated` 广播 |

### 3.2 agent-orchestrator（`:8082`）

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/triggers` | IM 触发：`AgentTrigger -> TriggerResponse{accepted, intent: reply\|confirm\|act\|plan, root_work_item_id?}`；Planner job；失败 502 |
| POST | `/api/actions` | `AgentAction{root_work_item_id, action: accept\|reject\|cancel\|retry, user_id, user_name, text?}` → `ActionResult{ok, message}` |
| GET | `/api/roots`、`/api/roots/{id}` | root 列表/详情（含节点、bundle、`shared_context`、时间字段） |
| GET | `/api/roots/{id}/tickets` | 代理 workitem-service 工单图（`WorkItemGraph`） |
| GET | `/api/roots/{id}/history` | 任务运行回放数据：`{root_id, events[], runs[], runs_error}`；`events` 为该 root 的审计事件（按时间顺序，最多 600 条），`runs` 为 gateway `/api/runs` 中 `request_ref==id` 的 worker/planner 运行记录；im-service 同路由透传，Web「运行回放」消费 |
| GET | `/api/agents` | `spi=agent/v1`、`driver=acp`、`default_agent`、`fallbacks`、`agents[]`（descriptor+health）、`definitions[]`（planner/worker AgentDefinition） |
| GET | `/api/contexts/{conversation_id}` | `{conversation_id, entries: ContextEntry[]}` |
| GET | `/api/runtime` | 运行实况聚合：`{at, spi, driver, default_agent, fallbacks, agents, definitions, persona_sources, roots[], live_runs[], gateway_live, gateway_error, events[]}`；root 附带 `total_nodes/done_nodes/running_nodes/pending_nodes/failed_nodes/elapsed_ms`，节点附带 `elapsed_ms/live/executing` 等实况字段 |
| GET | `/health` | `status`、`service`、`roots`、`active`、`agent_pool` 摘要、`agent_definitions`、`contexts` 计数 |

### 3.3 acp-gateway（`:8085`）与 acp-bridge（`:8086`）

端点完整说明见 [ACP-RUNTIME.md](ACP-RUNTIME.md) §2：

- gateway：`POST /api/planner/decide`、`POST /api/worker/execute`、`GET /api/agents`、`GET /api/runs[/{id}]`（启动时从 `gateway-runs.jsonl` 恢复最近 100 条历史，记录含 `node_key/node_title/attempt`）、`GET /api/live`（启动时从 `gateway-runs.jsonl` 恢复最近 60 条历史运行，流式细节不可恢复但保留 agent/model/session/耗时/工具数/节点归属）、`GET /api/deployments[/{root_id}]`、`POST /api/deployments/{root_id}/stop`、`GET /health`。
- bridge：`POST /api/acp/runs`、`GET /api/acp/runs[/{id}]`、`GET /api/acp/live[/{id}]`、`POST /api/acp/runs/{id}/cancel`、`GET /api/agents`、`GET /health`。

### 3.4 workitem-service（`:8087`）与 artifact-service（`:8084`）

- workitem：`POST /api/workitems/plan`（物化 root/task 工单 + parent/blocks 关系，幂等）、`GET /api/workitems`、`GET /api/workitems/{id}`、`POST /api/workitems/{id}/execution`（状态/attempt/结果/产物/checks/reset）、`GET /api/roots/{root_id}/graph`、`POST /api/roots/{root_id}/state`、`GET /api/events`、`GET /health`（orchestrator 经 `workitems.rs` 同步；同步失败记录 `workitem.sync_failed` 不阻断任务）。
- artifact：`POST /api/artifacts`（`ArtifactUpload{root_id?, name, media_type, content}`）、`GET /api/artifacts`、`GET /api/artifacts/{id}`、`GET /api/artifacts/{id}/download`、`GET /health`；启动时根据 `ARTIFACT_PUBLIC_URL` 重写公开 URL。

## 4. 持久化、WAL 与恢复

### 4.1 数据文件

| 服务 | 文件（均在各自 `artifacts/data`） | 说明 |
|---|---|---|
| im-service | `state.json` + `state.json.bak` + `journal.jsonl` | 用户/会话/消息（含卡片）；追加 WAL + 原子快照 |
| orchestrator | `roots.json` + `.bak` | RootWork/节点/时间戳/bundle/`shared_context` |
| orchestrator | `contexts.json` + `.bak` + `context_journal.jsonl` | 会话共享上下文板 + 上下文 WAL |
| orchestrator | `events.jsonl` | 追加事件：`plan.decided/failed`、`trigger.*`、`root.created/verify_ready/closed/failed/cancelled/retried`、`node.started/completed/retry_scheduled/failed`、`agent.fallback`、`acceptance.accepted/rejected`、`workitem.sync_failed` 等 |
| gateway | `gateway-runs.jsonl`、`deployments.json`、`workspaces/<root_id>/` | 运行审计、部署记录、共享工作区（含 `AGENT_CONTEXT.md`、`RESUME_*.md`、产物源文件） |
| bridge | `runs.jsonl` | ACP 运行记录（session id、工具数、耗时等） |
| workitem-service | `tickets.json`、`relations.json`、`events.jsonl` | 工单/关系/审计 |
| artifact-service | `index.json` + `files/` | SHA-256 元数据（`ArtifactMeta` 列表）与内容文件 |

### 4.2 写入与重放顺序

- **IM 对话**：每次变更先把事件 append 到 `journal.jsonl` 并 `fsync`，再做原子快照（tmp + 旧文件到 `.bak` + rename + `sync_all`）。加载顺序：`state.json → state.json.bak → journal.jsonl` replay（按 id 幂等 upsert）；两个快照都坏/丢失时仍可恢复已提交消息/会话。
- **任务/上下文**：上下文条目先 `fsync` 追加到 `context_journal.jsonl`，再原子写 `contexts.json(.bak)`、`roots.json(.bak)`。加载顺序：
  1. `contexts.json` → 失败则 `contexts.json.bak`；
  2. `roots.json` → 失败则 `roots.json.bak`；
  3. `context_journal.jsonl` 逐行 replay，按 `(at, kind, text)` 去重补全会话上下文并保留最近 40 条；
  4. `recover_contexts()` 从已加载的任务记录/root `shared_context` 补齐缺失条目（按 `(kind,text)` 合并、时间排序、保留 40 条）并回写快照。
- **Planner history 恢复**：`on_trigger` 在写入本轮 request 前读取 `conversation_journal(conversation_id)`，把 IM `history` 中缺失的持久化条目按文本去重补入（最多 15 条，总 ≤45）。即使 IM 历史丢失，Planner 仍能从 orchestrator journal 看到此前对话/任务上下文。
- **重启修复**：加载 roots 时回退 Running 节点、归终态残留节点、补齐时间戳（规则见 §2.3）；`context_journal` replay 后重新物化 `contexts.json`。
- **前端一致性**：im-service 每次启动生成新的 `instance_id` 放在 `/api/bootstrap` 与 WS `hello`；Web 检测到变化自动重拉 bootstrap，避免展示旧实例消息。
- **原生会话**（opencode/codex/dsh；pi 默认隔离在 `.run/im-poc/pi-agent/sessions`，zcode 走 `~/.zcode/cli/db/db.sqlite`，claudecode 复用 Claude Code 会话）不被 orchestrator 写入；gateway 自动链路只读；显式导入通过 `ContextBridge::inject_session` 写入指定目标目录，详见 [CONTEXT-LAYER.md](CONTEXT-LAYER.md)。

### 4.3 备份与恢复

- `start-all.ps1 -Fresh`：清理前把各服务 `artifacts/data`（以及 gateway workspaces）复制到 `.run/backups/<timestamp>/...`；默认数据目录非空时 `-Fresh` 会直接拒绝（且在停服务/构建前检查），确需清空生产数据必须显式加 `-ForceReset`。测试/实验用 `-DataRoot <dir>` 使用隔离目录，绝不触碰生产数据。
- `pwsh scripts/start-all.ps1 -RestoreBackup latest` 或 `-RestoreBackup <目录>`：启动前从备份恢复全部数据目录，再启动服务；`latest` 只匹配 `yyyyMMdd-HHmmss` 时间戳目录（忽略 `pre-restore-*` 等快照目录），不能与 `-DataRoot` 同用。
- 普通重启（不带 `-Fresh`）：原样加载所有数据，Planner 上下文不丢。

## 5. 配置

### 5.1 启动脚本

```powershell
pwsh scripts/start-all.ps1 [-Fresh] [-ForceReset] [-DataRoot <dir>] [-NoBuild] [-Deterministic] [-StepDelayMs 60]
pwsh scripts/stop-all.ps1 [-Quiet]
pwsh scripts/start-all.ps1 -Fresh -RestoreBackup latest
```

- `-Fresh`：备份后清理数据与 workspace；`-NoBuild`：跳过 `cargo build`；`-Deterministic`：mock ACP 适配器进程（不调用模型，仍走真实 Agent/ACP 链路，见下）。
- 启动自动探测局域网 IP（优先 `192.168.*`，可用 `SUPER_AGENT_LAN_IP` 覆盖）；`im-service` 与 `artifact-service` 默认绑定 `0.0.0.0:8081/8084`，其他内部服务保持 `127.0.0.1`；启动日志打印本机与 LAN Web 地址、产物公开地址。

### 5.2 环境变量

| 作用域 | 变量 | 默认 | 说明 |
|---|---|---|---|
| orchestrator | `ACP_GATEWAY_URL` | `http://127.0.0.1:8085` | ACP gateway；空/`off`/`none`/`0` 时无 Agent 可执行 |
| orchestrator | `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` | Planner/Worker 内置绑定 ACP 适配器 id |
| orchestrator | `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 | AgentDefinition 模型覆盖 |
| orchestrator | `PLANNER_INSTRUCTIONS` / `WORKER_INSTRUCTIONS` | 未设 | 覆盖默认 Persona 的全局 instructions |
| orchestrator | `AGENT_DEFAULT` / `AGENT_FALLBACKS` | 派生 `acp:<WORKER_AGENT>` / 未设 | 默认 Agent 执行绑定 / 有序回退链（`off/none/-` 关闭） |
| orchestrator | `ACP_AGENTS_CONFIG` | start-all 默认 `scripts/examples/orchestrator-agents.json`（未设时仅内置 opencode） | 追加/特化 ACP 适配器进程绑定 JSON |
| orchestrator | `ORCH_MAX_ATTEMPTS` / `ORCH_RETRY_DELAY_MS` / `ORCH_SWEEP_MS` | `3` / `400` / `1000` | 节点自动重试次数、退避、waker 扫描 |
| orchestrator | `ORCH_DATA_DIR` / `IM_URL` / `ARTIFACT_URL` / `WORKITEM_URL` | `projects/agent-orchestrator/artifacts/data` / `:8081` / `:8084` / `:8087` | 数据目录与依赖服务 |
| gateway | `ACP_BRIDGE_URL` / `GATEWAY_BIND` | `http://127.0.0.1:8086` / `127.0.0.1:8085` | bridge 地址与监听 |
| gateway | `PLANNER_AGENT` / `WORKER_AGENT` / `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | `opencode` / `opencode` / 未设 / 未设 | 角色默认绑定与模型（请求/头优先） |
| gateway | `GATEWAY_WORKSPACE_ROOT` / `GATEWAY_DATA_DIR` | `projects/acp-gateway/artifacts/workspaces` / `.../data` | 工作区根、运行/部署数据 |
| gateway | `GATEWAY_PLANNER_TIMEOUT_MS` | `120000`（5s–600s） | planner 单次 ACP 超时 |
| gateway | `GATEWAY_WORKER_TIMEOUT_MS` / `GATEWAY_WORKER_IDLE_TIMEOUT_MS` | `1800000` / `180000` | worker 绝对安全网 / 无进展空闲超时 |
| gateway | `GATEWAY_WORKER_BUDGET_MS` / `GATEWAY_WORKER_HARD_CAP_MS` | `1800000` / `14400000` | 软预算（80% 告警，不杀）/ 硬上限（0=不限） |
| gateway | `GATEWAY_PLANNER_MAX_ATTEMPTS` / `GATEWAY_MAX_WORKER_RUNS` | `2`（1–3）/ `4`（1–16） | planner 非法输出重试 / 并发 worker 上限 |
| gateway | `GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS` | `20000` | 部署健康检查窗口 |
| bridge | `BRIDGE_BIND` / `BRIDGE_DATA_DIR` / `BRIDGE_DEFAULT_AGENT` | `127.0.0.1:8086` / `projects/acp-bridge/artifacts/data` / `opencode` | 监听、数据、默认适配器 |
| bridge | `BRIDGE_AGENTS_CONFIG` | start-all 默认 `scripts/examples/agents.json`（未设时仅内置 opencode） | 追加 ACP 适配器 JSON（`scripts/examples/agents.json` / `mock-agents.json`） |
| bridge | `BRIDGE_DEFAULT_TIMEOUT_MS` / `BRIDGE_MAX_TIMEOUT_MS` | `3600000` / `86400000` | ACP run 默认超时 / 上限（1s–24h） |
| bridge | `ACP_OPENCODE_COMMAND` / `ACP_OPENCODE_ARGS` | 自动解析 / `acp` | opencode 启动覆盖 |
| bridge | `MOCK_AGENT_DELAY_MS` | `0` | mock ACP 适配器进程执行前延迟 |
| context | `OPENCODE_STORAGE_DIR` / `CODEX_SESSIONS_DIR` / `DSH_SESSIONS_DIR` / `MOCK_CONTEXT_DIR` | 各 agent 默认 / 临时目录 | 原生会话根覆盖 |
| im | `IM_BIND` / `IM_DATA_DIR` / `ORCHESTRATOR_URL` / `IM_TRIGGER_TIMEOUT_MS` | start-all 设 `0.0.0.0:8081` / `projects/im-service/artifacts/data` / `http://127.0.0.1:8082`；触发超时代码默认 `120000`（start-all 设 `180000`） | 监听、数据、编排器地址、触发超时 |
| artifact | `ARTIFACT_BIND` / `ARTIFACT_DATA_DIR` / `ARTIFACT_PUBLIC_URL` | start-all 设 `0.0.0.0:8084` / `projects/artifact-service/artifacts/data` / `http://<LAN-IP>:8084` | 监听、数据、公开下载地址 |
| LAN | `SUPER_AGENT_LAN_IP` | 自动检测 | 指定 start-all 使用的 LAN IP |

**确定性模式**：`-Deterministic` 设置 `BRIDGE_AGENTS_CONFIG=scripts/examples/mock-agents.json`、`BRIDGE_DEFAULT_AGENT=PLANNER_AGENT=WORKER_AGENT=mock`、`AGENT_DEFAULT=acp:mock`、`AGENT_FALLBACKS=off`、`MOCK_AGENT_DELAY_MS=<StepDelayMs>`，无需模型 key。

## 6. 运行与常用命令

```powershell
# 启动/停止（真实 opencode；普通重启保留数据）
pwsh scripts/start-all.ps1 -NoBuild
pwsh scripts/stop-all.ps1

# 常用查询
Invoke-RestMethod http://127.0.0.1:8082/api/agents
Invoke-RestMethod http://127.0.0.1:8082/api/contexts/c_agent
Invoke-RestMethod http://127.0.0.1:8082/api/runtime
Invoke-RestMethod http://127.0.0.1:8086/api/acp/live

# 确定性栈（隔离数据目录，不触碰生产数据）
pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60 -DataRoot .run/test-data/e2e
pwsh scripts/e2e-smoke.ps1 -DataRoot .run/test-data/e2e
pwsh scripts/verify-interactions.ps1 -NoBuild
node scripts/ui-check.mjs
node scripts/ws-check.mjs

# 真实 ACP 回归
pwsh scripts/verify-opencode.ps1 -NoBuild
pwsh scripts/verify-todolist.ps1 -NoBuild     # 约 21 分钟，含自动部署 + SQLite CRUD

# 备份恢复
pwsh scripts/start-all.ps1 -RestoreBackup latest
```

## 7. 验证与证据

> 单测/静态检查为当前工作树最新结果（2026-12-27）；端到端数字为 2026-12-26 基线实测 + 2026-12-27 真实 opencode TodoList 全栈复跑（§7.4）；新增的 WAL/恢复、运行实况、空闲超时/cancel/RESUME、Planner 依赖自动修复/kind 归一、部署链接展示由本轮新增单测及针对性实测覆盖。完整日志在 `.run/`（不入库）。

### 7.1 单元/集成与静态检查

- `cargo test --workspace`：**85 passed / 0 failed**。
  - `agent-orchestrator` 20（含 `/api/runtime` 聚合、`/api/roots/{id}/history` 回放数据、`plan_parallel_width` 与 `max_parallel` 提升、`act` 快速通道映射为单节点 direct/act、任务记录重建、context journal replay、DAG/ready、planner job、Agent 人设与基础 instructions 合并）
  - `acp-gateway` 24（含 `/api/live`、启动从 `gateway-runs.jsonl` 恢复历史 live、空闲超时/取消后 RESUME、planner 四档决策与依赖完整性校验/自动修复、`act` prompt 与免产物检查、上下文注入/产物/checks/deploy）
  - `acp-bridge` 9（含 live/cancel、真实 stdio mock 会话/权限/工具、超时终止、PATH/.cmd、ACP 会话 resume/load）
  - `im-service` 9（含 WAL 重放、快照备份、卡片 history；注册人类/Agent、群成员增删、自定义 Agent 反馈归属、多 Agent mention 路由、Agent 人设 PATCH、CSV 批量导入）
  - `agent-context` 5、`acp-agent` 3、`agent` 4、`workitem` 5、`artifact` 2、`contracts` 2、`web-client` 1、`super-agent` 1
- `cargo clippy --workspace --all-targets`：**0 warnings**。

### 7.2 确定性端到端（mock ACP 适配器进程，真实 gateway/bridge/ACP 链路）

| 命令 | 覆盖 | 结果 |
|---|---|---|
| `start-all.ps1 -Fresh -NoBuild -Deterministic -StepDelayMs 60 -DataRoot .run/test-data/e2e` | 6 服务健康；`/api/agents` 暴露 `acp:mock` + planner/worker AgentDefinition；数据写入隔离目录 | 启动成功 |
| `scripts/e2e-smoke.ps1` | `/api/agents`、reply/confirm/plan、4 节点 DAG/产物/工单关系/trace、人工驳回→返工→接受、群聊、共享上下文板、`AGENT_CONTEXT.md`、事件/审计 | **76 checks PASS** |
| `scripts/verify-interactions.ps1 -NoBuild` | 单聊/群聊/@触发、自动/规则/人工验收、pending→rejected→pending→accepted、cancel、上下文 board 全 kind、root 快照、`AGENT_CONTEXT.md`、审计 | **56 checks PASS** |
| `node scripts/ui-collab-check.mjs`（全新确定性栈） | 添加同事/Agent、CSV 批量导入、Agent 人设弹窗（`PATCH /api/agents/{id}` 并写入 `RootWork.agent_instructions`）、群成员增删、`@` 成员弹层过滤与键盘选择、`@` 人类不触发、`@` 多 Agent 各自派发与身份归属、自定义 Agent 单聊、390px 手机端回归；截图 `ui-17..23`（见 [UI-DESIGN.md](UI-DESIGN.md) §7） | **PASS**（49 checks，7 张截图） |
| `node scripts/ui-check.mjs` | Web 首页/工作台/交互式 DAG/卡片/**运行实况** overlays；截图写入 `docs/assets/` | **PASS**（39 checks，7 张截图 `ui-01..07`） |
| `node scripts/ui-layout-check.mjs` | 响应式外壳：桌面三栏折叠、1100px 平板工作台抽屉、390px 手机会话/工作台抽屉与全屏运行实况、三视图分段 Tab；截图 `ui-11..16`（见 [UI-DESIGN.md](UI-DESIGN.md)） | **PASS**（25 checks，6 张截图） |
| `node scripts/ws-check.mjs` | WebSocket hello + 用户 `message.created` + Agent 回复广播 | **PASS** |

### 7.3 真实 opencode 基线

`verify-opencode.ps1 -NoBuild`（opencode v2.6.7，真实 `opencode acp` planner + worker，root `wi_be42495c7cbe`）：

- **opencode E2E PASSED: 62 checks**；
- `/api/agents`：`agent/v1`、默认 `acp:opencode`、仅注册并健康 `acp:opencode`、无 fallback；definitions `planner:opencode[planner]` + `worker:opencode[worker]`，`shared_context=true`；
- planner 约 **10.9s** 创建 root，root 约 **43.4s** 关闭；2 节点动态 DAG，**7 次真实工具调用**，**7 项 worker checks** 通过，2 个产物（`hello.js`、`README.md`）与下载/工作区一致；
- 3 次 gateway 运行（1 planner + 2 worker）`done`，bridge 3 个真实 `ses_...` ACP 会话；无 `agent.fallback`；
- root `shared_context` 含 request/plan/node_result，`/api/contexts/c_agent` 含 planner+worker 条目，工作区 `AGENT_CONTEXT.md` 已物化并注入 worker；
- 工单：root + 2 task、2 parent + 1 blocks、ready 空；IM Work/Delivery 卡与审计完整。

### 7.4 TodoList 全栈（2026-12-27 真实 opencode 复跑，最新）

`verify-todolist.ps1 -NoBuild`（opencode v2.6.7）通过 **76 checks**，root `wi_99c4a76287a5` 关闭，总耗时 **638s**（planner 70s，6 节点、11 条依赖边、`max_parallel=2`、76 次真实工具调用、8 个 ACP 会话、无 fallback、11 个产物）：

- DAG：`backend_api_db[]` / `frontend_ui[]`（并行）→ `automated_tests[backend_api_db, frontend_ui]` → `deploy_config[backend_api_db, frontend_ui, automated_tests]` → `verify_deployed[deploy_config]` → `readme_doc[backend_api_db, frontend_ui, automated_tests, deploy_config, verify_deployed]`；旧版平铺 DAG（0 边）问题已通过 Planner prompt + gateway `kind` 归一 + 依赖边自动修复/校验修复。
- 部署：`deploy.json` 自动部署 `todolist-web` 于 `http://127.0.0.1:18420/`（健康检查 `/api/health` 200，LAN 访问通过 `HOST=0.0.0.0` 默认绑定）；Delivery 卡片带 `deployment`（`url`/`health_url`/`port`）并可直接点击跳转；Web/REST CRUD、SQLite `data/todos.db` 持久化、删除校验、工单/关系/卡片/审计全部通过。
- 脚本默认保留服务与已部署应用并打印访问链接（`-StopAfter` 才清理）。已知可优化点：worker 批次调度按整波等待，`automated_tests`/`deploy_config` 串行使墙钟偏长，后续可改增量派发。
- 对照案例：同一天 SSH 连通性探测任务（WO-0008）被过度拆成 4 节点、耗时 492s，而真实 ssh 命令仅 2.6s；据此引入 `act` 快速通道与路由红线，复盘见 [BEST-PRACTICES.md](BEST-PRACTICES.md) §5.1。

### 7.5 多 Agent 与 H5 思考过程（2026-12-27）

- **真实 ACP 端到端**（planner+worker 固定同一 Agent，均在工作区产出文件）：`opencode`、`dsh`、`codex`、`pi`、`zcode` 通过；`workbuddy`（`codebuddy --acp` + 本地 CCR `custom-local` 模型）对话返回 `WORKBUDDY_OK` 且同 session resume 成功；`dsh` 原生 CLI 可用 `dsh --profile headless --patch ... --session-id <sid>` 恢复 ACP 会话（`DSH_NATIVE_VISIBLE_OK`）；`claudecode`（`claude-agent-acp@0.120.1`）通过单轮（`CLAUDE_ACP_OK`，返回 301 字思考文本）和同 session resume（`CLAUDE_RESUME_OK`，`resume_mode=resume`）。
- **自然语言 Agent 路由**：IM Bridge 支持“用 dsh 帮我创建文件 a.txt”“让 codex 看看项目”“接下来都用 pi”“恢复默认”，并继续兼容 `/agent` 斜杠命令；`AgentTrigger.agent` 会把 planner 与全部 worker 节点固定到指定 Agent。
- **WebUI 上传（2026-12-28）**：`POST /api/uploads` 接收 `{name, media_type, content_base64}`（≤20MB），写入 `IM_DATA_DIR/uploads/<id>/<name>` 并返回 `Attachment`；WebUI 支持 📎 多选文件与粘贴图片，消息带 `attachments` 触发同一条链路；实测 root `wi_93b5c44e85c2`。
- **二进制产物（2026-12-28）**：worker 产物收集允许 `.png/.jpg/.jpeg/.gif/.webp/.pdf`（≤8MB），以 `RuntimeArtifact.content_base64` → `ArtifactUpload.content_base64` 上传；artifact-service 改为按字节存储 blob（`Vec<u8>`，兼容旧文本索引），下载返回正确 MIME；实测 root `wi_bc4095e87adb` 生成 `chart.png`（artifact `art_0194babe5571`，169B，PNG 签名校验通过，H5 详情可见）。
- **多模态输入（2026-12-28）**：飞书 `image`/`file`/`post` 附件经 `lark-cli im +messages-resources-download` 落到 `.run/im-poc/bridge/uploads/<message_id>/`，随 `AgentTrigger.attachments` → `PlannerRequest.attachments` → `RootWork.attachments` → `ExecuteRequest.attachments` 传递；gateway 在 planner/worker 工作区 `uploads/` 物化（worker 在快照前复制，不计为产物），prompt 列出路径/MIME/大小并默认走 `act`；`acp-bridge` 在 agent 声明 `promptCapabilities.image` 时发送 ACP `ImageContent`。实测：`dsh`（root `wi_a92afd9ba7a0`）读取附件字节数并写出 `attach_check.txt`；`claudecode`（root `wi_9a7da2c69b98`）纯视觉描述飞书截图且未调用工具；真实飞书 `post` 消息下载 109KB JPEG 成功。
- **思考过程展示**：`acp-bridge` 将 `agent_thought_chunk` 汇总为 `thought_text`（尾部最多 32K 字符），gateway 透传到 `live.acp.thought_text` 与 `output.thought_text`；H5 节点详情以「模型思考过程」`<details>` 折叠区展示，2 秒轮询不重置展开状态（实测 root `wi_592694f11392`，dsh 返回 2400 字思考文本）。zcode 为 headless `-p` 模式无思考流，不显示该折叠区；历史老任务不会补写思考内容。

### 7.6 界面截图

> 2026-12-27 起 WebUI 按 [UI-DESIGN.md](UI-DESIGN.md) 统一为 Mattermost × 飞书 H5 风格：`ui-01..07`、`ui-11..16` 与协作/人设能力 `ui-17..23` 为新界面截图；`ui-08..10` 为运行回放/真实部署专项在主题刷新前的历史抓图（功能与数据仍有效，仅配色较旧）。

| 首页 | 交付工作台 | 待验收 |
|---|---|---|
| ![首页](../../assets/ui-01-home.png) | ![交付](../../assets/ui-02-delivery.png) | ![待验收](../../assets/ui-03-pending-verify.png) |

| 驳回返工 | 接受交付 | 群聊 @ 触发 |
|---|---|---|
| ![驳回返工](../../assets/ui-04-reworked.png) | ![接受交付](../../assets/ui-05-accepted.png) | ![群聊](../../assets/ui-06-group.png) |

运行实况（Agent 池/Persona、实时运行、可点击 DAG、耗时）：

![运行实况](../../assets/ui-07-runtime.png)

运行实况三视图：任务视图 / Agent 视角（按 `acp:<agent>` 聚合运行、节点与统计）/ 运行回放（按审计事件逐帧回放 DAG + gateway 运行历史）；DAG 支持缩放（工具栏/Ctrl+滚轮/适应/100%）与拖拽平移，节点详情随帧变化：

![运行回放](../../assets/ui-08-replay.png)

交付卡片直接展示已部署应用链接（`DeliveryCard.deployment`，LAN 打开时自动替换主机名）：

![已部署应用链接](../../assets/ui-09-deployed.png)

运行回放跟随当前选中的新任务并自动刷新历史（下拉框手动选择只在本次打开期间固定；重新打开回到当前任务）：

![运行回放跟随当前任务](../../assets/ui-10-replay-live.png)

## 8. 边界与后续工作

1. **长任务续跑**：已实现 idle/budget/hard-cap 监督、bridge cancel、部分产物回收、`RESUME_<key>.md` 检查点与下一 attempt prompt 续跑，以及 ACP `session/resume`/`session/load` 会话级续跑（bridge 支持 `session/list`，gateway planner 自动续接、worker 按节点续接）；未实现 bridge 异步 202 run、失败自动拆子节点。
2. **多 ACP 适配器进程 真实 E2E**：opencode / dsh / codex / pi / zcode 已完成 planner+worker 真实端到端验证（均产出工作区文件）；workbuddy（`codebuddy --acp` + 本地 CCR 模型）ACP 对话与同 session resume 通过；claudecode（`claude-agent-acp@0.120.1`）单轮 ACP（`CLAUDE_ACP_OK`，301 字思考文本）与同 session resume（`CLAUDE_RESUME_OK`，`resume_mode=resume`）通过；原 trae 因 TRAE CLI 需要企业版/会员资格且本机无登录态已移除。
3. **TodoList 全栈复跑**：2026-12-27 已真实 opencode 重跑通过（76 checks，见 §7.4）；后续可把 worker 批次调度改为增量派发（当前整波等待，墙钟时间偏长）。
4. **原生会话**：`inject_session` 支持 opencode/codex/dsh/mock 跨格式导入与 `.zst/.zstd` 解码；自动链路只读不写入用户真实存储；dsh ACP 会话可用原生 `dsh --session-id <sid>` 恢复；pi 会话默认在隔离目录，默认 Pi 客户端不可见。
8. **多模态边界**：已支持飞书/WebUI 图片与文件输入、ACP 图片内容块、图片/PDF 二进制产物自动收集上传与 H5 图片预览；飞书语音/视频、WebUI 气泡内图片缩略图、Office（docx/xlsx/pptx）二进制产物自动收集尚未实现。
5. **生产化**：当前是本地单机多进程；分布式需要远端 ACP transport、共享工作区存储、鉴权、数据库与可观测性后端。
6. **上下文预算**：上下文板每会话/root 最近 40 条、渲染 12,000 字符上限；更长记忆可接摘要/向量检索。
7. **最佳实践路线**：`act` 快速通道与路由规则已落地（P0）；评估集/golden set、过度拆分自动折叠、上下文注入调试视图、`act` 升级转 `plan` 见 [BEST-PRACTICES.md](BEST-PRACTICES.md) §6（P1/P2）。
