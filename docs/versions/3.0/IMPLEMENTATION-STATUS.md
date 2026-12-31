# 3.0 实现现状核查（对照 9 个交互模型 / Q1–Q90）

> 更新日期：2026-12-31（第二轮补齐后）；对象：分支 `feat/router-worker-context-v3` 的 `projects/agent-v3`、`projects/context-service`、`scripts/sa_v3.py`、`skills/superagent-context/SKILL.md`、演示台 `/demo`。
> 结论先行：**交互闭环（M0 的 API 入口幂等、M1–M6、M8 的取消/重开/并发）已在 mock executor 下补齐并通过单测 + 隔离实测；** v3 仍**未接入** im-service/Mattermost/Admin/artifact-service/经验采集，ACP executor 未做真实模型验证，M7 直连交互尚未实现。

---

## 1. 直接结论（Supported / Partial / Missing）

| 交互模型 | 状态 | 已支持（真实存在，已验证） | 仍缺失（对照设计） |
|---|---|---|---|
| **M0 入口守卫** | 🟡 API 层已支持，IM 层未接 | `POST /api/v3/triggers` 接受 `message_id`（同会话幂等，重复请求返回 `deduplicated:true` 与原响应）、`conversation_id`、`requester_id/member_id`、`thread_root_id`、`choice/choice_task_id`、`confirm_reopen`、`acceptance_policy`；任务绑定/路由前先做 pending 解析 | 未接 im-service/Mattermost/飞书；无群聊 @ 过滤/未 @ 忽略；无停用/权限校验；无多 @/多数字员工；无数字员工互触发防循环；无附件/编辑撤回；无统一入口回执发回 IM |
| **M1 直达应答** | 🟡 mock 规则 + ACP prompt 路径 | Router 只做 `reply|clarify|dispatch`；问候/普通问题直达 reply；`router.route` Pack 带 `active_tasks`；ACP Router prompt 保持只路由 | mock 规则仍只覆盖固定短语；身份/帮助/越权拒绝等话术未完善；未经真实 LLM 验证 |
| **M2 澄清填空** | ✅ mock 验证 | 需求澄清 `pending` 持久化（TTL `V3_PENDING_TTL_MS`）+ journal/Meta 回放；下一句回答合并进 dispatch（`clarified.from_pending`）；“算了/取消”放弃；新任务标记会丢弃旧 pending；重问刷新 TTL | 多 pending 并行、澄清超时提醒、建议选项仅对任务消歧提供；未接真实 LLM 澄清质量评估 |
| **M3 派发与任务树** | 🟡 核心原型通（mock） | 无状态 `worker.start/continue` Pack；Worker `spawn/report` 工具；`waiting_children` + 子任务终态自动唤醒父任务；最大深度 4、`V3_MAX_CHILDREN` 子任务数上限；失败重试 `V3_MAX_ATTEMPTS`；任务 `inbox`、`acceptance_*`、`permission` 持久化；`acceptance_policy=auto|rule|human`（rule 检查失败按失败处理）；`GET /api/v3/tasks?conversation_id=&active=1` | mock executor 固定脚本；`V3_EXECUTOR=acp` 未实机验证；无预算/超时/费用上限；无 workitem 工单同步；无 artifact 上传；无经验采集；无并发队列上限 |
| **M4 任务绑定与后续** | ✅ mock 验证 | 确定性 binder：显式 `v3t_…` > `thread_root_id`（含回复线程）> 标题/关键词唯一匹配 > 同用户 sticky（`V3_STICKY_TTL_MS`）> 唯一候选 > 多候选 clarify > Router。`status_query` 由 Status Responder 直接读任务树/进度/子任务/阻断项回答（不调 Worker）；`followup` 写入 Task Inbox（`queued`→`delivered`→`consumed`）；运行中追加不打断当前 run，结束后自动 `worker.continue` 消费；done 后同任务 reopen；`POST /api/v3/tasks/{id}/messages`、`GET /api/v3/tasks/{id}/status`、`POST /api/v3/tasks/{id}/control`（cancel/retry/steer/pause 提示）；failed/cancelled 后追加需确认重开 | 绑定依据未写入独立审计日志；sticky 仅同 sender、未按角色/线程分桶；`pause` 仅提示暂不支持；未接 IM 按钮/线程元数据透传 |
| **M5 人工介入与验收** | 🟡 mock 验证，权限未接真实 ACP | `waiting_input`（`report status=needs_input` 或 mock 触发）→ 回答作为 `answer` 写入 Inbox 并立即恢复；`waiting_permission`（`report status=needs_permission` + `permission_action`）→ `POST /api/v3/tasks/{id}/permission`（approve/deny）恢复并写回指令；`acceptance_policy=human` → `waiting_acceptance`；`POST /api/v3/tasks/{id}/acceptance` accept/reject（必填原因，写入 Inbox 返工，返工上限 5，`rework_count` 记录）；验收/驳回计入指标 | 未接 acp-bridge 真实权限请求挂起/转发（ACP executor 仍自动批准）；无验收超时提醒；无产物预览/下载链接（mock 仅文件名）；无 Admin/IM 审批卡片 |
| **M6 多任务/多角色消歧** | ✅ mock 验证 | `router.route` Pack 注入 `active_tasks`；多候选不猜，返回 `clarify kind=target` + 选项按钮（候选任务、`两个都加/都处理`、`都不是/新任务`）；`choice_task_id`/`choice=both|none` 确定性处理；`both` 扇出到候选任务并逐个写 Inbox；`none` 取消或按新任务处理；文本序号/标题关键词/“两个都…”也可解析 | 仅单数字员工；多数字员工/多 bot 协作与扇出、私聊/群跨频道权限隔离未做 |
| **M7 直连交互** | ❌ 未实现 | 无（当前仅演示台 1.5s 轮询任务 API，不是直连/流式） | 无 Interactive Session Actor；无 bridge 持久 ACP 会话/WS/SSE；无 `session/prompt` 双向交互；无人工权限转发；无接管/退出交回/断线恢复 |
| **M8 异常/恢复/并发** | 🟡 已补关键项 | 任务 JSON+journal+`.bak` 持久化（Task + Meta：sticky/pending/idempotency）；`active` 集合防同任务重入；取消后忽略在途 Worker outcome；取消时 best-effort 调用 bridge cancel；失败重试；`message_id` 幂等；`GET /api/v3/metrics` 增加 accepted/rejected/followups/status_queries/controls | 无权限 token/作用域（仅本机绑定）；无独立审计日志；指标仅内存（重启清零）；无显式限流/并发上限/预算；无 context 重试/缓存策略；重启后 running 任务不自动恢复调度 |

---

## 2. 新增/变更 API（本轮）

| 方法/路径 | 说明 |
|---|---|
| `POST /api/v3/triggers` | 扩展 body：`message_id`、`thread_root_id`、`choice_task_id`、`choice`（`both|none|cancel`）、`confirm_reopen`、`acceptance_policy`（`auto|rule|human`）；返回 `decision` ∈ `reply|clarify|dispatch|status_query|followup|control|task_action` |
| `GET /api/v3/tasks?conversation_id=&active=1` | 按会话/活跃状态过滤任务 |
| `GET /api/v3/tasks/{id}/status` | Status Responder：`progress_pct`、`progress_summary`、`children{total,done,failed}`、`checks`、`artifacts`、`queued_inbox`、`blocking{kind,question}`、`next_actions`、任务树 |
| `POST /api/v3/tasks/{id}/messages` | 直接向任务追加消息（`kind` 默认 `waiting_input→answer`，否则 `instruction`；支持 `message_id` 幂等、`confirm_reopen`） |
| `POST /api/v3/tasks/{id}/control` | `cancel` / `retry` / `steer`（写 Inbox）/ `pause`（提示不支持） |
| `POST /api/v3/tasks/{id}/acceptance` | `accept` / `reject`（`reason` 必填；返工上限 5） |
| `POST /api/v3/tasks/{id}/permission` | `approve` / `deny`（可带 `detail`） |
| `POST /api/v3/tasks/{id}/report` | 新增 `status=needs_permission` 与 `permission_action` |

Context Service：`router.route` Pack 新增 `ctx://thread/{conversation_id}/active-tasks`（调 agent-v3 `/api/v3/tasks?conversation_id=` 投影任务列表与状态）；`worker.*` Pack 与 `read` 新增 `ctx://task/{id}/inbox`（只注入 `queued|delivered` 条目，不注入已 `consumed` 的旧条目）。

## 3. 实测证据

### 3.1 单元/集成测试

- `cargo test -p agent-v3`：**10 tests 全部通过**（`0.69s`）
  - 原有：Router reply/clarify + research 任务树（1 根 + 3 子、5 次 worker run）；spawn/report + 持久化。
  - 新增 8 个：
    - `followup_during_running_worker_is_queued_then_consumed_in_continue_run`：运行中追加 → Inbox `queued`、状态仍 `running` → 结束后自动 `worker.continue`（attempt=2）处理并 `consumed`；
    - `followup_status_thread_sticky_idempotency_and_inbox`：`message_id` 幂等、Status Responder（不增加 worker_runs、不建任务）、线程绑定追加并 reopen、Inbox 消费、sticky 绑定；
    - `clarification_answer_and_pending_requirement_flow`：pending 澄清回答合并进 dispatch、“算了”取消；
    - `needs_input_flow_resumes_after_answer`：waiting_input → status blocking → 回答 immediate 恢复 → done；
    - `human_acceptance_reject_rework_accept`：human 验收 → 驳回（缺 reason 400）→ rework_count=1 → accept → done；
    - `multi_task_disambiguation_buttons_and_fanout`：两任务同会话、第三用户模糊追加 → clarify target 选项 [任务A][任务B][两个都加][都不是]；`choice_task_id` 只绑定选中任务；`choice=both` 扇出到两任务并消费；`none` 取消；
    - `cancel_inflight_ignores_outcome_and_followup_requires_reopen_confirmation`：运行中取消后等待 450ms 状态仍 cancelled；对 cancelled 任务追加先返回 `confirm_reopen` 澄清，确认后同任务重开；`/messages`、`/status`、`/retry` 幂等；
    - `permission_request_flow_via_report_endpoint`：report needs_permission → waiting_permission → deny → 继续执行并写回拒绝指令。
- `cargo test -p context-service`：**3 tests 全部通过**（新增 `active_tasks` 注入与 inbox 只注入未消费条目、`ctx://task/{id}/inbox` 读取断言）。

### 3.2 隔离实测（临时端口 18091/18092 + 独立数据目录 `.run/live-v3-check/`）

按原先失败的同类场景发送消息（会话 `c_live`）：

| 输入 | 实际结果 |
|---|---|
| 写一份项目周报 | `dispatch` → 任务 A（done） |
| 写一个 PPT 大纲 | `dispatch` → 新任务 B（done，显式新任务标记） |
| 周报进度如何 | `status_query` → 绑定 A，直接回进度，**不建任务、不调 Worker** |
| 在周报里加一个风险章节 | `followup` → 绑定 A（reopen），Inbox `instruction` → `consumed`，结果包含追加内容 |
| 在PPT里加一个结论页 | `followup` → 关键词匹配绑定 B，同一任务 |
| 加一个总结（第三人 u9） | `clarify kind=target`，选项：[写一份项目周报][写一个 PPT 大纲][两个都加 / 都处理][都不是 / 新任务] |
| 点击 `choice=both` | `followup fanout=true` 扇出到 A、B 两任务 |
| 结果 | 会话内仍只有 **2 个任务**（此前 5 条消息变 5 个独立任务） |
| 验收（human）| `waiting_acceptance` → reject(缺少风险章节) → 返工 `rework_count=1` → accept → `done/accepted` |
| 待确认（needs_input）| “先确认格式再写一份新周报” → `waiting_input` → 回答“用 Markdown 两节即可” → `followup effective=immediate` → done（结果含回答） |
| 实时 Context Pack | `router.route` entries kinds 含 `active_tasks`；`worker.continue` Pack 正常返回 |

日志：`.run/live-v3-check/`（隔离目录，不影响演示/生产数据）。

### 3.3 演示台

`/demo` 已升级：任意消息输入框 + 发送；澄清/消歧选项按钮（`choice`/`choice_task_id`）；任务卡显示验收状态、权限请求、Inbox；按钮支持 接受/驳回/批准权限/拒绝权限/取消任务/重试；消息带 `message_id` 幂等；状态标签含 `waiting_permission` / `waiting_acceptance`。

## 4. 仍未完成 / 与生产集成现状

| 能力 | 状态 |
|---|---|
| im-service / Mattermost / 飞书 / H5 接入（回执、按钮回调、thread/message_id 透传） | ❌ 未接：v3 是独立服务（8091/8092），im-service 仍只触发 v2 orchestrator（8082）；`start-all.ps1` 不启动 v3 |
| ACP executor 实机验证（真实模型 + `sa_v3.py` 工具 + 报告解析 + 权限挂起） | ❌ 未验证：本轮全部证据来自 mock executor |
| Admin Console 页面（v3 任务/Inbox/审批/验收/直连） | ❌ 未接：只有 `/demo` |
| 经验库采集（v3 终态任务 → experience-service capture） | ❌ 未接：context-service 只读检索已发布经验 |
| artifact-service 产物上传/下载 | ❌ 未接：mock 只返回文件名 |
| workitem-service 工单/审计、独立审计日志、持久化指标 | ❌ 未接/未做 |
| M7 直连交互 | ❌ 未实现（需要 bridge 持久 ACP 会话 + WS/SSE + Interactive Session Actor） |
| 多数字员工/多 bot 协作、群权限隔离、预算/限流/并发队列 | ❌ 未做 |

## 5. 建议下一步（按优先级）

1. **接 IM 入口与回执**：im-service 触发转发/兼容 v3，透传 `message_id/thread_root_id/sender/mentions`，把 `reply/clarify` 选项与 `task` 状态渲染成 IM 卡片/按钮并回发原会话；加群 @ 守卫、停用/权限校验、数字员工互触发防循环。
2. **真实 ACP 验证与集成**：跑通 `V3_EXECUTOR=acp` 至少 1 个适配器（工具 `sa_v3.py`、JSON 报告、`needs_input/needs_permission` 解析），并把 bridge 权限请求挂起转发到 `/permission`；后续接 artifact-service 上传与经验采集 capture。
3. **可运营化**：审计日志（原始消息、绑定理由、Router 决策、Inbox 消费、审批/取消）、持久化指标、重启恢复 running 任务、并发/队列/预算上限、限流与上下文重试。
4. **M7 直连（可选 lane）**：bridge 持久 ACP 会话 + `session/cancel` + 权限挂起 + WS/SSE 事件流；Interactive Session Actor（接管/退出/交回/断线恢复/并发限制/审计），默认不开放。

## 6. 一句话回答

**交互设计的主干（M1–M6 的绑定、Inbox、Status Responder、消歧/扇出、人工回答/验收/返工、取消/重开/幂等，以及 Context 的 `active_tasks`/`inbox`）已在 mock executor 下补齐并用 10+3 个测试与隔离实测验证；** 但 v3 还不是生产可替换版本：IM/Admin/经验/产物集成、ACP 实机验证和 M7 直连仍未完成，不能把 mock 通过当作真实模型或生产接入的证明。
