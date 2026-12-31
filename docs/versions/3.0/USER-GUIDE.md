# Super Agent v3 使用指南（Router / Worker / Task Tree / Context Service）

> 适用分支：`feat/router-worker-context-v3`。本文只讲“怎么启动、怎么用、怎么验证、怎么排错”，设计说明见 `INTERACTION-FULL.md`，实现对照见 `IMPLEMENTATION-STATUS.md`。

---

## 1. v3 是什么、什么时候用

v3 是 Super Agent 的第二套执行架构：

| | v2（默认，master） | v3（本分支） |
|---|---|---|
| 入口决策 | Planner 预生成 `RootWork + DAG` | Router 只做 `reply / clarify / dispatch` |
| 任务拆解 | Planner 一次规划所有节点 | Worker 运行时自拆子任务（任务树，无预生成 DAG） |
| 上下文 | 共享上下文板 | Context Service 最短路径 `pack → read/search → write` |
| 后续消息 | 重新规划 | 确定性绑定 + Task Inbox + Status Responder |
| 人工介入 | 验收卡片 accept/reject | 回答/权限/验收/返工 + 取消/重试/直连会话 |
| 端口 | 8081–8089 | 8091 `context-service`、8092 `agent-v3`（可与 v2 共存） |

**选 v2**：需要现有 Planner + 工单/Artifact/经验采集的成熟链路。  
**选 v3**：希望 Router 不拆任务、Worker 自拆任务树、后续消息/进度查询/消歧/验收形成闭环，且可逐步迁移。

> 真实模型执行走 `V3_EXECUTOR=acp`（通过 acp-bridge 调 ACP agent）；`mock` executor 是确定性回归/演示用。已用真实 `opencode` / `codex` / `doubao` 完成端到端实测（见 §8.1）；`codex` 依赖本地 CCR 桌面应用在运行（:3456）。

---

## 2. 最快上手（3 条命令）

```powershell
# 在仓库根目录（worktree 根）执行；需要 Rust 工具链 + Python 3 + Node（仅 mock ACP agent 需要）

# 1) 构建整个工作区
cargo build --workspace

# 2) 启动完整栈（默认 Engine=v3，IM 消息走 v3；真实 ACP agent，默认 opencode）
pwsh scripts/start-all.ps1

# 3) 打开入口
#    IM WebUI：      http://127.0.0.1:8081/
#    Admin Console： http://127.0.0.1:8088/  → 左侧「v3 任务与事件」
#    v3 演示台：     http://127.0.0.1:8092/demo
```

本机已装好 `opencode`、`codex`、`doubao`（在 `C:\develop\nvm\prefix`，已登录）；`codex` 需先启动本机 **Claude Code Router 桌面应用**（CCR :3456，`Claude Code Router.exe`）。  
**想不调真实模型快速回归/演示**：

```powershell
# A. 确定性 mock executor（最快，不依赖 bridge）
pwsh scripts/start-all.ps1 -Deterministic

# B. 真实 ACP 协议链路 + mock ACP agent（验证 bridge/ACP 路径，不调用 LLM）
$env:V3_EXECUTOR="acp"; $env:V3_AGENT="mock"
pwsh scripts/start-all.ps1 -Deterministic
Remove-Item Env:V3_EXECUTOR, Env:V3_AGENT   # 用完清理
```

停止：

```powershell
pwsh scripts/stop-all.ps1          # 停整套栈（含 pids.json 里的 v3 服务）
pwsh scripts/stop-v3.ps1           # 只停 8091/8092（独立启动 v3 时用）
```

**不想启动完整栈，只跑 v3（mock）**：

```powershell
pwsh scripts/start-v3.ps1           # 启动 context-service:8091 + agent-v3:8092（mock executor）
pwsh scripts/start-v3.ps1 -NoBuild
# 需要 v3 把回复/卡片推回 IM 时（im-service 需已开启 TRIGGER_ENGINE=v3 / V3_URL）：
pwsh scripts/start-v3.ps1 -NoBuild -ImUrl http://127.0.0.1:8081
```

> 注意：`-Fresh` 仅用于测试且必须配 `-DataRoot .run/test-data/<name>`；正常重启不要带 `-Fresh`。脚本不会删除 `.run/backups`。

---

## 3. 在 IM WebUI 里使用（`:8081`）

启动 `-Engine v3` 后，`im-service` 会把所有 Agent 触发转发到 `agent-v3`，v3 再用 `IM_URL` 把回复/卡片推回当前会话（发送者是你 @ 的数字员工，默认 `超级助手`）。

### 3.1 基本对话

打开 http://127.0.0.1:8081/ ，进入和 **超级助手** 的私聊（或群聊里 `@超级助手`），输入：

| 你说 | v3 行为 |
|---|---|
| `你好` | `reply`：直接回复，不建任务 |
| `帮我处理一下` | `clarify`：问清目标与交付物；下一句回答会被合并进任务需求（说 `算了` 取消） |
| `写一份项目周报` | `dispatch`：创建任务 A，回一张 Work 卡（运行中）；完成后回 Delivery 卡 |
| `写一个 PPT 大纲` | 新任务 B（“写一个/再写/帮我调研”等新任务标记不会误绑旧任务） |
| `周报进度如何` / `现在到哪了` | `status_query`：Status Responder 直接读任务树回答（**不建任务、不调用 Worker**） |
| `在周报里加一个风险章节` | `followup`：绑定任务 A，写入 Inbox；如果 A 正在运行不打断，结束后自动 `worker.continue` 重新交付 |
| `在PPT里加一个结论页` | 按标题关键词绑定任务 B |
| `取消任务` / `取消周报` | `control cancel`：取消后忽略在途 Worker 结果 |
| `重试` | `control retry`（仅 failed/cancelled 任务有效） |
| `批准权限` / `拒绝权限` | 处理 `waiting_permission` 任务的权限请求 |
| 对已完成任务继续提修改 | 同任务 reopen 后重新运行，不新建任务 |

### 3.2 多任务消歧

同一会话有两个任务（如“周报”和“PPT”）时，第三人（或没有 sticky 绑定的你）说 `加一个风险章节`：

v3 不猜，回一张 **Confirm 卡**（选项按钮）：

- `写一份项目周报`
- `写一个 PPT 大纲`
- `两个都加 / 都处理`
- `都不是 / 新任务`

点哪个就确定性执行哪个（文字回答“第一个 / 第二个 / 两个都加 / 都不是”同样有效）。

### 3.3 任务卡片与人工介入

- **Work 卡**：任务运行中/拆子任务时展示根任务 + 子任务状态，带“取消任务”。
- **Delivery 卡**：任务完成/等待验收时展示摘要、产物下载链接、自检结果、验收状态。
  - 如果任务 `acceptance_policy=human`（例如通过 API 或 Admin 设置），状态为“待验收”：可点 **接受交付** 或 **驳回并返工**（会提示输入驳回原因，原因写入 Inbox 并触发返工，返工上限 5 次）。
- **需要补充信息**（`waiting_input`）：Confirm 卡显示问题，你直接回复即可恢复同一任务（回答以 `answer` 写入 Inbox）。
- **需要权限**（`waiting_permission`）：Confirm 卡提供「批准权限 / 拒绝权限」，点选或直接回复。
- **失败/取消后追加**：会先问“是否基于原任务重跑并加入这条修改？”（Confirm 卡），确认后同任务重开；不想重跑点取消。

> 等待人工处理的任务（`waiting_input` / `waiting_permission` / `waiting_acceptance`）不会自动超时关闭；可在 Admin Console 或 API 处理。

### 3.4 实时处理过程反馈（不再像“死了一样”）

任务运行期间，v3 会把实时状态更新到**同一张 Work 卡**（在 IM 聊天里原地刷新，不刷屏），并在 Admin/Demo 展示：

- **IM Work 卡**：收到任务后先出现 `⏳ 已派发给 Worker，正在准备 ACP 会话`；随后原地更新为：
  - `⏳ 启动 ACP 会话（1.2s）`
  - `⏳ 已发送任务提示词，等待 agent 执行（2.4s）`
  - `⏳ 调用工具 shell：shell（已调用工具 1 步 · 7.3s）`
  - `⏳ 工具 write 执行完成（已调用工具 2 步 · 12.2s）`
  - `⏳ 思考中（已调用工具 3 步 · 20.6s）`
  - 完成后发 Delivery 卡（摘要/产物/自检/待验收按钮）
- **Admin Console**「v3 任务与事件」：运行中的任务卡显示蓝色实时块（当前活动、工具步数、耗时、最近事件），页面每 2.5s 自动刷新。
- **演示台 `/demo`**：任务卡显示 `Task.live.text` 与最近事件。
- **API**：`GET /api/v3/tasks/{id}` 与 `/status` 的 `live` 字段（`stage/activity/text/elapsed_ms/tool_count/tool_steps/last_text/events`）；`GET /api/v3/events?task_id=` SSE 实时推送；`GET /api/v3/audit` 可看完整审计。
- **mock 模式想看到过程**：设置 `$env:V3_MOCK_DELAY_MS="2500"`（或 `start-v3.ps1 -MockDelayMs 2500`），mock executor 会分“分析上下文 → 执行生成交付物 → 整理自检”三段更新进度。

实现方式：`V3_EXECUTOR=acp` 时 v3 在等待 `/api/acp/runs` 的同时每 1.2s 轮询 acp-bridge `/api/acp/live/{run_id}`，把 ACP 的 activity/tool_steps/thought/output 映射成 `Task.live` 并原地更新 Work 卡（`im_card_message_id`）。实测 opencode 20s 任务期间 Work 卡原地更新 9 次。

### 3.5 回复线程 / 跨发送者绑定

通过 API 调用时可传 `thread_root_id`（IM 线程根/被回复消息 id）：同一线程内的消息会确定性绑定到该任务，即使换人/换文字。任务创建时会把 `message_id` 作为默认 `thread_root_id` 记录。

优先级：**显式任务 id（`v3t_…`）> `thread_root_id` > 标题关键词唯一匹配（有新任务标记则跳过）> 同用户 sticky（20 分钟 TTL）> 唯一候选 > 多候选 clarify > Router**。

---

## 4. Admin Console（`:8088`）的 v3 页面

打开 http://127.0.0.1:8088/ → 左侧 **「v3 任务与事件」**：

- 顶部 4 个指标：触发/路由、Worker 运行、后续/状态查询、Context 调用；任务完成数、接受/驳回、控制次数。
- 任务列表：标题、任务 id、attempt、耗时、会话、需求人、状态、验收/返工、子任务、自检、Inbox、权限请求、产物链接。
- 操作按钮：
  - 待验收：**接受 / 驳回**
  - 等权限：**批准 / 拒绝**
  - 活跃任务：**取消**；失败/取消：**重试**
  - **追加消息**：直接写入该任务 Inbox（不经过 Router 绑定）
  - **直连会话**：向该任务的持久 ACP 会话发一条消息（可选直连 lane，不写 Inbox）
- 底部 **v3 审计事件**：最近 40 条绑定/路由、分发、待人工、完成、失败、取消、验收/驳回、权限、直连、经验采集等事件。

Admin Console 通过自身代理访问 `agent-v3`（`V3_URL`，默认 `http://127.0.0.1:8092`）；若服务未启动，页面会显示代理错误。

---

## 5. 演示台（`:8092/demo`）

不经过 IM，直接调 `agent-v3` API 的轻量调试台：

- 顶部快捷按钮：`你好 → reply`、`帮我处理一下 → clarify`、`调研 Rust Web 框架 → dispatch/任务树`。
- 中间输入框：输入任意消息（同一会话 `c_agent`、用户 `u_me`），支持澄清回答、追问、进度查询、追加、取消、验收。
- 任务卡：查看 Worker Context Pack、接受/驳回、批准/拒绝权限、取消、重试；显示验收状态、权限请求、Inbox、子任务、自检。
- 右侧「需要你选择/处理」会渲染 clarify 选项按钮；「最近触发结果」显示完整 JSON。

---

## 6. HTTP API 速查（`:8092`）

所有接口均为 JSON；`base=http://127.0.0.1:8092`。

### 6.1 触发消息（Router / 绑定 / 后续 / 查询 / 控制）

```powershell
$body = @{
  text = "写一份项目周报"
  conversation_id = "c_agent"
  requester_id = "u_me"
  requester_name = "你"
  member_id = "u_me"
  message_id = "m_demo_1"          # 幂等键（同一会话重复提交返回原响应 + deduplicated=true）
  # thread_root_id = "m_xxx"       # 线程/回复绑定
  # choice_task_id = "v3t_xxx"     # 消歧按钮：选某个任务
  # choice = "both"                # "both" | "none" | "cancel"
  # confirm_reopen = $true         # 失败/取消任务确认重开
  # acceptance_policy = "human"    # auto | rule | human（默认 auto）
  # agent_user_id = "u_agent"      # IM 中回复卡片归属的数字员工
} | ConvertTo-Json
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:8092/api/v3/triggers -ContentType 'application/json; charset=utf-8' -Body ([Text.Encoding]::UTF8.GetBytes($body))
```

返回 `decision`：`reply` / `clarify` / `dispatch` / `status_query` / `followup` / `control` / `task_action`。  
`clarify` 会带 `kind`（`requirement` / `target` / `confirm_reopen`）、`question`、`options`（消歧时含 `task_id` 或 `choice`）。

### 6.2 任务、状态与 Inbox

| 方法与路径 | 说明 |
|---|---|
| `GET /api/v3/tasks?conversation_id=&active=1` | 任务列表（可按会话/活跃状态过滤） |
| `GET /api/v3/tasks/{id}` | 任务详情（含 `inbox`、`artifact_metas`、`acceptance_*`、`permission`、`children`、`acp_session_id`） |
| `GET /api/v3/tasks/{id}/status` | Status Responder：`progress_pct`、`blocking`、`next_actions`、`children`、`checks`、`artifacts`、`queued_inbox`、`reply` |
| `POST /api/v3/tasks/{id}/messages` | `{text, kind?, message_id?, confirm_reopen?}` 直接写 Inbox；`waiting_input` 默认 `kind=answer`，否则 `instruction` |
| `POST /api/v3/tasks/{id}/control` | `{action: "cancel"|"retry"|"steer"|"pause", text?, message_id?}`；`steer` 等同写 Inbox 指令；`pause` 目前提示不支持 |
| `POST /api/v3/tasks/{id}/acceptance` | `{action: "accept"|"reject", reason?, actor?}`；reject 必填 `reason`，返工上限 5 |
| `POST /api/v3/tasks/{id}/permission` | `{decision: "approve"|"deny", detail?}` |
| `POST /api/v3/tasks/{id}/direct` | `{message, auto_approve_permissions?}` 可选直连 lane：`acp` 下复用/恢复该任务的持久 ACP 会话；`mock` 下返回确定性回复 |
| `GET /api/v3/events?task_id=&conversation_id=` | SSE 实时事件流（任务状态变化、审计、反馈事件；`text/event-stream`） |
| `GET /api/v3/audit?task_id=&action=&limit=` | 审计事件（持久化到 `audit.jsonl`，重启回放） |
| `GET /api/v3/metrics` | 计数：triggers / dispatches / followups / status_queries / controls / worker_runs / worker_failures / children_spawned / context_calls / accepted / rejected / pack_chars / prompt_chars / total_latency_ms + 任务统计 |
| `GET /health` | 服务/executor/架构 |

### 6.3 Worker 工具接口（ACP Worker 通过 `scripts/sa_v3.py` 调用）

| 方法与路径 | 说明 |
|---|---|
| `POST /api/v3/tasks/{id}/spawn` | `{goal, title?, acceptance?, constraints?}` 创建子任务（深度上限 4，每父最多 `V3_MAX_CHILDREN=8`） |
| `POST /api/v3/tasks/{id}/report` | `{status: done\|needs_input\|needs_permission\|blocked\|waiting_children\|failed, summary?, artifacts?, checks?, question?, permission_action?}` |

CLI 示例：

```powershell
python scripts/sa_v3.py --help
$env:SA_TASK_ID="v3t_xxx"
python scripts/sa_v3.py pack --purpose worker.start --task v3t_xxx
python scripts/sa_v3.py read --uri ctx://task/v3t_xxx/contract --mode content
python scripts/sa_v3.py write --uri ctx://task/v3t_xxx/progress --content "第一步完成" --mode append
python scripts/sa_v3.py report --status needs_permission --summary "需要写生产数据库" --permission-action db.write
python scripts/sa_v3.py report --status done --summary "完成" --artifact report.md
```

### 6.4 Context Service API（`:8091`）

| 方法与路径 | 说明 |
|---|---|
| `POST /api/context/pack` | `{purpose: "router.route"|"worker.start"|"worker.continue", conversation_id?, task_id?, member_id?, project_id?, budget_tokens?}` |
| `POST /api/context/read` / `GET /api/context/node?uri=&mode=` | 读 `ctx://` 节点：`auto/summary/content/children` |
| `POST /api/context/search` | `{query, types?, limit?}` 检索已发布经验 + 任务工作记忆 |
| `POST /api/context/write` | 仅 `ctx://task/{id}/{progress|decisions|notes|evidence}`；`mode: append|put` + `etag` 乐观锁（冲突 409） |
| `GET /api/context/metrics` | packs/reads/searches/writes/errors/记忆数 |

资源树：`ctx://org/...`、`ctx://project/...`、`ctx://thread/{conv}/{summary|recent|active-tasks}`、`ctx://task/{id}/{contract|progress|decisions|notes|evidence|subtasks|inbox}`、`ctx://agent/registry`、`ctx://knowledge/experience/{id}`、`ctx://system/{policy|tools}`。

`router.route` Pack 自动包含本会话任务列表（`active_tasks`）；`worker.*` Pack 自动注入任务契约、工作记忆、子任务、项目、已发布经验和 **未消费的 Inbox 追加/回答**。外部上下文只读，只有任务工作记忆可写；上游不可达时优雅降级。

---

## 7. 执行器与真实 ACP 配置

| 配置 | 默认 | 说明 |
|---|---|---|
| `V3_EXECUTOR` | `mock`（standalone脚本）/ `acp`（start-all 非 Deterministic） | `mock` 确定性模拟；`acp` 经 acp-bridge 执行真实 ACP agent |
| `V3_AGENT` | `opencode` | ACP adapter id：已实测 `opencode`、`codex`、`doubao`；其他可选 dsh/pi/zcode/workbuddy/claudecode/mock（见 acp-bridge `/api/agents`） |
| `BRIDGE_URL` | `http://127.0.0.1:8086` | acp-bridge 地址 |
| `V3_BIND` | `127.0.0.1:8092` | agent-v3 监听 |
| `V3_DATA_DIR` | `projects/agent-v3/artifacts/data` | 任务/审计/幂等持久化目录 |
| `V3_WORKSPACE_ROOT` | `projects/agent-v3/artifacts/workspaces` | 每个任务一个子目录 `{task_id}/` |
| `CONTEXT_URL` | `http://127.0.0.1:8091` | context-service 地址 |
| `IM_URL` | 空（未启用） | 设置后 v3 把回复/Confirm/Work/Delivery 卡推送到 im-service `/internal/agent/events` |
| `ARTIFACT_URL` | 空（未启用） | 设置后任务完成时把 `artifacts` 上传到 artifact-service（文本/JSON 直接传，二进制 base64）并写入 Delivery 卡 |
| `EXPERIENCE_URL` | 空（未启用） | 设置后根任务终态（done/failed/cancelled）自动 POST `/api/experience/capture`（v2 兼容 root 结构，产出 draft 经验，走人工发布门禁） |
| `V3_STICKY_TTL_MS` / `V3_PENDING_TTL_MS` / `V3_RECENT_TASK_MS` | 20min / 10min / 30min | sticky / 澄清 pending / 完成后仍可作为后续候选的时间窗 |
| `V3_MAX_ATTEMPTS` / `V3_MAX_CHILDREN` / `V3_MOCK_DELAY_MS` / `V3_RETRY_DELAY_MS` | 2 / 8 / 30 / 120 | 重试次数 / 子任务上限 / mock 延迟 / 重试延迟 |
| `V3_DIRECT_AUTO_APPROVE` | `false` | 可选直连 ACP lane 是否自动批准权限请求（默认否） |

`im-service` 配置：

| 配置 | 说明 |
|---|---|
| `TRIGGER_ENGINE` | `v2`（默认）或 `v3`；`v3` 时触发与卡片动作走 agent-v3 |
| `V3_URL` | v3 地址（设置即启用 v3 路由，即使 `TRIGGER_ENGINE` 未设）；`off`/空表示关闭 |
| `ORCHESTRATOR_URL` | v2 地址（`v2` 时使用） |
| `IM_TRIGGER_TIMEOUT_MS` | im-service 发给触发接口的 HTTP 超时（默认 120s/180s） |

`admin-console` 配置：`V3_URL`（默认 `http://127.0.0.1:8092`），用于 `/api/v3/*` 代理与 v3 页面。

### 7.1 ACP Worker 提示与协议约定

- 每次 run 新建 ACP 会话（`auto_resume=false`，无状态），prompt 含 `role=worker`、任务 id/目标/验收标准、**本轮 Inbox 追加/回答强制段**、Context Pack 摘要与工具说明（`sa_v3.py`、`/spawn`、`/report`）。
- Worker 输出末尾的 ```json 代码块：`{"status":"done|needs_input|needs_permission|waiting_children|failed","summary":"...","artifacts":[],"checks":[{"name","passed","detail"}],"permission_action":"..."}`。
- 若 `artifacts` 为空，会枚举任务工作区顶层文件（≤8MB，忽略隐藏文件/`uploads`/`artifacts`）作为产物。
- 任务结束/失败/取消会自动上传产物（若配置 `ARTIFACT_URL`）、发送 IM 卡片/消息（若配置 `IM_URL`）、采集经验（若配置 `EXPERIENCE_URL`）。
- 经验采集产出为 `draft`，需在 Admin Console → 经验库人工审核发布后，才会被后续任务的 Context Pack 检索到（Phase 1 发布门禁）。

---

## 7.2 9 个场景（M0–M8）现在能测吗？

**能。** 完整可执行清单（每步输入、期望结果、mock/真实模型建议、已知边界）见 **[TEST-9-SCENARIOS.md](TEST-9-SCENARIOS.md)**：

- 最快回归：`pwsh scripts/start-all.ps1 -Deterministic`（mock executor，2 分钟跑完 M0–M6/M8；M7 用 Admin/API 直连）
- 真实模型：`pwsh scripts/start-all.ps1`（`V3_AGENT=opencode|codex|doubao`），适合验证 M3/M4 实时进度、真实产物与 M7 直连会话
- 边界：M7 的 WS 双向接管未做（当前是 SSE + 请求/响应直连）；真实 LLM 自动拆子任务树目前由 mock 覆盖；Mattermost/飞书插件未接（用内置 IM WebUI）

## 8. 验证与测试

```powershell
cargo test --workspace                    # 全工作区
cargo test -p agent-v3                    # 11 tests：任务树/Inbox/绑定/验收/消歧/权限/取消/IM反馈/产物/经验/直连/SSE/审计
cargo test -p context-service             # 3 tests：pack/read/write/search/active_tasks/inbox
cargo test -p im-service                  # 17 tests：含 v3 触发转发的卡片动作路由
cargo test -p admin-console               # 代理与控制台
python scripts/compare_v3.py              # v2 vs v3 确定性对比（需 8081–8089、8091、8092 空闲）
```

端到端人工验证（`start-all.ps1 -Deterministic` 后）：

1. IM 私聊发 `写一份项目周报` → 收到 Work 卡；片刻后收到 Delivery 卡（含 `output.txt` 下载）。
2. 发 `周报进度如何` → 直接文本回复进度，任务数不变。
3. 发 `在周报里加一个风险章节` → 同一任务 reopen 后重新交付，Delivery 摘要包含追加内容；Admin Console 任务列表仍只有 1 个任务，Inbox 显示 `consumed`。
4. 再发 `写一个 PPT 大纲` → 第 2 个任务；换一个用户/无 sticky 发 `加一个风险章节` → 收到 Confirm 选项卡；点“两个都加” → 两个任务都收到追加。
5. 通过 API 创建 `acceptance_policy=human` 任务 → Delivery 卡“待验收” → 点“驳回并返工”填原因 → 重跑后再次待验收 → 点“接受交付” → 状态完成。
6. Admin Console「v3 任务与事件」可看到上述任务、指标与审计事件；经验库出现对应 `draft` 条目，发布后可被检索。
7. 可选：`V3_EXECUTOR=acp V3_AGENT=mock` 走真实 acp-bridge 协议路径（mock ACP agent），验证产出文件上传与直连会话 resume。
8. 真实模型验证：直接 `pwsh scripts/start-all.ps1`（默认 `V3_EXECUTOR=acp`、`V3_AGENT=opencode`；改 `$env:V3_AGENT="codex"` 或 `"doubao"` 即可切适配器）。

### 8.1 真实 LLM 实测结果（2026-12-31，当前分支代码）

同一套端到端动作：派发建文件任务 → 追加消息（Inbox 指令、同任务 reopen）修改文件 → 直连会话两次：

| 适配器 | 首次执行 | 追加修改（同任务 attempt=2） | 产物上传 | 直连会话 |
|---|---|---|---|---|
| `opencode` | 20.0s 成功 | 17.2s 成功 | 成功 | 两次同 session `resumed=true`，回复 OK |
| `codex`（经本机 CCR） | 33.2s 成功 | 237.3s 成功（模型较慢） | 成功 | 两次同 session `resumed=true` |
| `doubao` | 21.0s 成功 | 49.7s 成功 | 成功 | 两次同 session `resumed=true`，回复 OK |

注意：
- `codex` 如果报 `405 ... /v1/responses` 或卡住，先确认 **Claude Code Router 桌面应用** 在运行（`http://127.0.0.1:3456/health` 应返回 `core: http://127.0.0.1:3457`）；不要用 `ccr-cli.js start` 代替桌面应用（缺 renderer/API 路由会 405）。
- 取消 ACP 任务已传 `run_id`（`v3_{task}_{attempt}`），可命中 bridge 在途 run。
- 真实 LLM 当前验证覆盖单 Worker 执行、Inbox 追加返工、产物上传、直连会话；**自动拆子任务树（`waiting_children` + 父汇总）目前由 mock 覆盖，尚未做真实模型专项测试**。

---

## 9. 数据、备份与排错

**持久化文件**（`V3_DATA_DIR`）：
- `state.json` / `state.json.bak`：任务、sticky、pending、幂等缓存
- `journal.jsonl`：Task 与 Meta 追加日志（启动回放）
- `audit.jsonl`：审计事件（启动回放最近 5000 条）

**常见问题**

| 现象 | 排查 |
|---|---|
| `/health` 正常但 IM 发消息无反应/报调度不可用 | 看 `.run/im-service.err.log` 和 `.run/agent-v3.err.log`；确认 im-service 环境 `TRIGGER_ENGINE=v3` / `V3_URL` 且 agent-v3 已启动；确认数字员工未被停用、会话包含它或消息 @ 了它 |
| 没有回复/卡片推回 IM | agent-v3 需要 `IM_URL=http://127.0.0.1:8081`（start-all -Engine v3 自动设置；standalone 用 `-ImUrl`）；且会话 id 在 im-service 存在 |
| v3 任务完成但没产物 | 配置 `ARTIFACT_URL`；ACP 模式下检查任务工作区 `V3_WORKSPACE_ROOT/{task_id}` 是否有文件；mock 模式会用任务标题/摘要生成 `output.txt` |
| 经验库没新条目 | 配置 `EXPERIENCE_URL`；只有根任务终态才采集；新条目为 `draft`，需在 Admin Console 发布才会被检索 |
| ACP 任务失败 `acp bridge error` | 确认 acp-bridge :8086 已启动、`V3_AGENT` 在 bridge `/api/agents` 中存在且 `available=true`；看 `.run/acp-bridge.err.log` 和 agent-v3 任务 `error` |
| 直接会话 `direct` 权限被拒 | 直连默认 `V3_DIRECT_AUTO_APPROVE=false`，权限请求会被拒绝；显式传 `auto_approve_permissions:true` 或设环境变量（仅建议受信环境） |
| 多个任务时追加被要求澄清 | 这是设计行为（不猜）；用 Admin Console/Demo 的选项按钮，或回复“第一个/任务标题/两个都加”，或传 `choice_task_id`/`choice` |
| 端口被占用 / 构建报 `拒绝访问 (os error 5)` | 先 `pwsh scripts/stop-all.ps1` 与 `pwsh scripts/stop-v3.ps1` 停掉旧进程再 `cargo build`；不要 `-Fresh` 清生产数据 |
| 想单独重置 v3 演示数据 | 停 v3 后手动备份/清理 `projects/agent-v3/artifacts/data` 与 `projects/agent-v3/artifacts/workspaces`；不要删 `.run/backups` |

**安全边界**：v3 默认只绑定 `127.0.0.1`；Admin Console 可用 `ADMIN_CONSOLE_TOKEN` 保护（请求头 `X-Admin-Token`）；直连 lane 默认不暴露在 IM 输入里（只能通过 API/Admin 显式调用）。

---

## 10. 与 v2 的关系与迁移建议

- **当前默认已统一为 v3**：`scripts/start-all.ps1` 默认 `-Engine v3`（IM 触发与卡片动作走 agent-v3，v2 orchestrator 仅保留服务用于兼容/对比）；`-Engine v2` 可切回原 Planner+DAG 行为。
- 本机从 master 工作树迁移过来的生产数据（IM 会话/成员/项目/经验库/旧任务/产物）已复制到本 worktree 默认数据目录；迁移前旧 v3 数据备份在 `.run/backups/pre-unified-v3-20261231-154658/`（master 原数据未删除）。普通重启 `pwsh scripts/start-all.ps1` 会保留数据，不要带 `-Fresh`。
- 切回 v2（仅用于对比/回退）：`pwsh scripts/start-all.ps1 -Engine v2`；`compare_v3.py`/`e2e-smoke.ps1`/`verify-*.ps1` 等 v2 回归脚本已显式传 `-Engine v2`。
- v3 列表接口与 v2 不同（v2 RootWork 是 DAG，v3 是任务树）；Admin Console 的「任务与运行」看 v2，「v3 任务与事件」看 v3。
- 经验库共用 experience-service：v3 采集出来的也是 draft 经验，发布后 v2/v3 都能检索。
- 限制：暂无多数字员工互触发防循环、预算/并发队列限流；权限审批在 ACP 链路仍是“任务级报告 + 人工 approve/deny 后重跑”，不是 ACP 进程内挂起式交互审批；Mattermost/飞书宿主插件尚未接 v3（当前 v3 通过内置 IM WebUI 验证完整闭环）。
