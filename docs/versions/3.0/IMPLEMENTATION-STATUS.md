# 3.0 实现现状核查（对照 9 个交互模型 / Q1–Q90）

> 更新日期：2026-12-31（第五轮：统一切换默认 Engine=v3 + 实时进度反馈）；对象：分支 `feat/router-worker-context-v3`。`scripts/start-all.ps1` 默认 `-Engine v3`，`-Engine v2` 仅用于对比/回退，v2 回归脚本已显式传 `-Engine v2`。
> 结果先行：**v3 的交互闭环、IM 触发与卡片回执、实时处理进度（Work 卡原地刷新 + Admin/Demo live + SSE）、Admin Console 页面、产物上传、经验采集（draft）、SSE 事件流、审计、直连会话均已实现；`V3_EXECUTOR=acp` 已用真实 LLM 适配器 opencode / codex / doubao 分别完成“建文件任务 → Inbox 追加返工 → 直连会话 resume”端到端实测。** Mattermost/飞书宿主插件、ACP 进程内交互式权限挂起、预算/限流/多数字员工防循环仍未完成。使用见 [USER-GUIDE.md](USER-GUIDE.md)，九场景测试清单见 [TEST-9-SCENARIOS.md](TEST-9-SCENARIOS.md)。

---

## 1. 支持矩阵

| 交互模型 | 状态 | 已支持（真实存在，已验证） | 仍缺失 / 边界 |
|---|---|---|---|
| **M0 入口守卫** | ✅ WebUI 链路已验证 | `start-all.ps1 -Engine v3` 把 IM 触发转发到 v3；`message_id` 幂等；`thread_root_id`/`choice*`/`confirm_reopen`/`acceptance_policy`/`agent_user_id`；im-service 原有停用成员/会话成员/@ 触发校验；任务绑定/路由前先解析 pending；错误回执发回 IM | Mattermost/飞书宿主侧转发与插件未接；多数字员工互触发防循环未做；附件仅原样转发未在 v3 使用 |
| **M1 直达应答** | ✅ mock 规则 + ACP prompt | Router 只做 `reply|clarify|dispatch`；问候/含糊/普通消息分流；`router.route` Pack 含 `active_tasks` 与会话上下文；回复通过 IM 发回（`sender_id=数字员工`） | reply 话术仍以 mock 规则为主；身份/帮助/越权拒绝未完善；真实 LLM 质量未评测 |
| **M2 澄清填空** | ✅ mock 验证 | 需求澄清 pending 持久化 + TTL；下一句回答合并进 dispatch（`clarified.from_pending`）；“算了”取消；新任务标记丢弃旧 pending；IM 发 Confirm 卡（问题 + 选项提示） | 多 pending 并行未做；真实 LLM 澄清质量未评测 |
| **M3 派发与任务树** | ✅ mock + 真实 LLM 验证 | 无状态 `worker.start/continue`；`spawn/report` 工具；`waiting_children` 子任务终态唤醒父任务；深度 4、`V3_MAX_CHILDREN=8`、失败重试；任务 Inbox/验收/权限/artifact_metas/acp_session_id 持久化；`acceptance_policy=auto|rule|human`；产物上传 artifact-service；经验采集 draft；Work/Delivery 卡推送 IM；opencode/codex/doubao 真实执行并上传产物成功 | 真实 LLM 下的自动拆子任务质量/成本未评测（当前真实 LLM 测试是单 Worker + 追加返工；子任务树主路径是 mock 验证）；无预算/时间/费用上限；无 workitem-service 工单同步（v3 用任务树 + 审计） |
| **M4 任务绑定与后续** | ✅ mock + IM 链路验证 | 确定性 binder：显式 `v3t_…` > `thread_root_id` > 标题关键词唯一匹配 > 同用户 sticky（TTL）> 唯一候选 > 澄清 > Router；Status Responder 直接回答（不调 Worker/不建任务）；Inbox `queued→delivered→consumed`，运行中追加不打断、结束后自动 `worker.continue`；done 后同任务 reopen；`/messages`、`/status`、`/control`（cancel/retry/steer）；failed/cancelled 追加需确认；IM 状态/追加/取消文本均已实测 | 绑定依据写入 v3 审计日志但未进 im-service 审计；`pause` 仅提示不支持；没有“多用户共享 sticky”语义（按 conversation+sender 隔离） |
| **M5 人工介入与验收** | ✅ 任务级已验证 | `waiting_input` 回答（IM 直接回复或 API，`answer` 入 Inbox）立即恢复；`waiting_permission` approve/deny（API/Admin/IM 文本/卡片提示）；`human` 验收 pending → Delivery 卡（WebUI 按钮）→ accept/reject（原因必填，Inbox 返工，上限 5）；驳回/接受均推送 IM 并写审计；验收通过后采集经验 | ACP 进程内权限请求仍由 bridge 的 `auto_approve_permissions` 策略决定，不是挂起等待人工；无验收超时提醒；产物预览仅链接下载 |
| **M6 多任务/多角色消歧** | ✅ mock + IM 验证 | `router.route` Pack 注入 active_tasks；多候选不猜，返回 `clarify target` + 选项（候选任务、两个都加、都不是）；`choice_task_id`/`choice=both|none` 确定性处理；`both` 扇出写多个任务 Inbox；文本序号/标题/“两个都…”可解析；Admin/Demo 选项与任务卡操作 | 仅单数字员工默认；多 bot/多员工协作与群权限隔离未做 |
| **M7 直连交互** | 🟡 可选 lane 已实现（默认不暴露） | `POST /tasks/{id}/direct`：`acp` 模式经 acp-bridge 复用/恢复任务持久 ACP 会话（`acp_session_id` / `auto_resume`），`V3_DIRECT_AUTO_APPROVE` 默认 false；`mock` 模式确定性回复；`GET /api/v3/events` SSE 实时事件流（任务状态/审计/反馈）；**opencode / codex / doubao 均已实测两次直连同一 ACP session（`resumed=true`）** | 不是完整双向 WS 交互式会话/接管/断线恢复；直连默认不接入 IM 输入；ACP 直连权限不可在会话中挂起审批；未做并发限制 |
| **M8 异常/恢复/并发** | ✅ 关键项已验证 | 任务 + Meta（sticky/pending/idempotency）journal/state 持久化；取消后忽略在途结果并 best-effort 调用 bridge cancel；失败重试；message_id 幂等；`active` 防重入；审计 `audit.jsonl` 持久化回放；SSE 事件广播；context 不可用降级 | 指标仅内存（重启清零）；重启后 `running` 任务不自动恢复调度（会停留在 running）；无显式并发队列/限流/预算；无细粒度权限 token；artifact/experience 失败只审计不重试 |

---

## 2. 集成清单（本轮补齐）

| 集成 | 实现 | 证据 |
|---|---|---|
| IM 触发 → v3 | im-service `Config.v3_url`（`V3_URL` / `TRIGGER_ENGINE=v3`）；`dispatch_trigger` POST `/api/v3/triggers`，携带 `message_id/conversation_id/requester/agent_user_id/source` | `im-service` 17 tests 含 `v3_engine_routes_triggers_and_card_actions_to_agent_v3`；隔离实测见 §3.2 |
| v3 → IM 回执/卡片 | agent-v3 `IM_URL`；`push_trigger_feedback` + 引擎事件推送 AgentFeedback：reply / Confirm(澄清、needs_input、权限、确认重开、`two add`) / Work 卡 / Delivery 卡（待验收带接受/驳回按钮、完成后带产物/自检） | 单元测试 `im_feedback_artifacts_experience_audit_and_direct_lane`；隔离 IM 实测收到 Work/Delivery/待验收卡 |
| IM 卡片动作 → v3 | im-service `/api/agent/actions` 对 `v3t_` 任务 id 映射：accept/reject→`/acceptance`，cancel→`/control`，approve/deny→`/permission`，返回 `ActionResult{ok,message}` | 单测 + 隔离实测 `/api/agent/actions accept` 成功并收到回复 |
| Admin Console v3 页 | admin-console `/api/v3/tasks|metrics|audit` GET、`/api/v3/tasks/{id}/{acceptance|control|permission|messages|direct}` POST 代理；SPA 新增「v3 任务与事件」页（指标、任务卡、操作、直连、审计） | `cargo test -p admin-console`；隔离实测 18088 `/` 含导航、`/api/v3/tasks` 等返回 200 |
| 产物上传 | agent-v3 `ARTIFACT_URL`；任务完成/等待验收时上传 `result.artifacts`（工作区真实文件或 mock 摘要），元数据存 `Task.artifact_metas`，Delivery 卡带下载链接 | 单测（mock artifact 服务）+ ACP mock agent 实测上传 `delivery-manifest.json`/`delivery-report.md` 且下载 200 |
| 经验采集 | agent-v3 `EXPERIENCE_URL`；根任务终态构造 v2 兼容 `root`（nodes/checks/rejection_reason）POST `/api/experience/capture` | 单测 + 隔离实测 experience-service 出现对应 `draft` 条目（待人工发布，符合门禁） |
| 审计 / SSE | agent-v3 `audit.jsonl` + `GET /api/v3/audit`；`GET /api/v3/events` SSE 广播 | 单测断言审计动作与重启回放、SSE `text/event-stream` 首帧 `stream.ready` |
| 直连 lane | `POST /api/v3/tasks/{id}/direct`（mock + ACP 持久会话）；`Task.acp_session_id` 持久化 | 单测 mock 直连；ACP 实测 bridge→mock ACP agent 两次直连 `resumed=true` 同会话 `ses_mock_1` |
| ACP executor | `V3_EXECUTOR=acp`：每 run 新会话、Worker prompt 含 `role=worker` + 本轮 Inbox 强制段、解析 JSON 报告、工作区文件兜底为产物、`run_id` 可取消 | 隔离实测：mock ACP agent 协议链路 + **真实 LLM opencode / codex / doubao**（见 §3.4） |

---

## 3. 实测证据汇总

### 3.1 自动化测试

- `cargo test -p agent-v3`：**11 tests 通过**
  - 任务树（1 根 + 3 子 + resume）、spawn/report + 持久化
  - followup 运行中排队 → `worker.continue` 消费；绑定/状态/线程/sticky/幂等/Inbox
  - 澄清回答与放弃；needs_input 回答恢复；human 验收驳回返工/接受
  - 多任务消歧按钮/扇出/none；取消竞态与确认重开；权限请求 report→deny 重跑
  - IM 反馈/产物上传/经验采集/直连 lane/审计回放/SSE
- `cargo test -p context-service`：**3 tests 通过**（含 `active_tasks`/inbox Pack 注入与读取）
- `cargo test -p im-service`：**17 tests 通过**（新增 v3 触发转发 + 卡片动作转发）
- `cargo test -p admin-console`：**2 tests 通过**
- `cargo test --workspace`：全部通过（本轮结束前再跑一次见提交记录）

### 3.2 隔离实测 A：IM WebUI → v3（临时端口 18081/18084/18088/18089/18091/18092，独立数据目录 `.run/verify-im-v3/`）

| 步骤 | 结果 |
|---|---|
| IM 私聊 c_agent 发 `写一份项目周报` | v3 建任务并 done；IM 消息流出现数字员工 `u_agent` 的 Work 卡（已创建任务）+ Delivery 卡（已完成） |
| 发 `周报进度如何` | 收到“当前已完成（100%，尝试 1 次）…”；v3 仍只有 1 个任务 |
| 发 `在周报里加一个风险章节` | 同任务 reopen，结果含“已处理追加/回答：在周报里加一个风险章节”，Inbox `instruction/consumed`；任务数仍 1 |
| 产物下载 | `artifact_metas[0].url` GET 200，返回 `output.txt` 摘要内容 |
| 经验库 | experience-service 出现该任务 1 条 `draft` |
| 审计 | `trigger.dispatch`、`task.done`、`experience.capture`、`trigger.status_query`、`trigger.followup` |
| Admin Console | `/api/v3/tasks`、`/api/v3/metrics`、`/api/v3/audit` 代理 200；首页含「v3 任务与事件」 |
| `acceptance_policy=human` 任务 | 收到待验收 Delivery 卡（`acceptance.state=pending`）；POST im-service `/api/agent/actions {action:"accept"}` 返回 `{ok:true,message:"已验收通过…"}`，任务 `done/accepted` |

### 3.3 隔离实测 B：ACP executor + 直连 lane（acp-bridge :18086 mock agent + agent-v3 :18093 `V3_EXECUTOR=acp V3_AGENT=mock`，`.run/verify-acp-v3/`）

- 触发 `整理一份项目周报模板` → 1 次 worker run `done`，`attempt=1`，summary “已产出 delivery-report.md 与 delivery-manifest.json（attempt 1）”，checks 通过；
- 工作区自动发现产物 `delivery-manifest.json`、`delivery-report.md` 并上传 artifact-service，下载 200；
- experience-service 出现该任务 `draft` 1 条；
- `POST /tasks/{id}/direct` 两次：bridge 调 mock ACP agent，返回 `acp_session_id=ses_mock_1`，第二次 `resumed=true` 同会话；
- metrics：`worker_runs=1, worker_failures=0`。

### 3.4 隔离实测 C：真实 LLM（opencode / codex / doubao，acp-bridge :18086 + agent-v3 :18093/18094/18095 `V3_EXECUTOR=acp`，`.run/verify-real-llm/`）

每个真实适配器都跑同一套端到端动作：`dispatch` 建文件任务 → `followup`（Inbox 指令，同任务 reopen）修改文件 → `direct` 直连会话两次；文件内容、artifact 上传、直连 session 均校验：

| 适配器 | dispatch | followup（同任务 reopen + Inbox） | 产物上传 | 直连 lane |
|---|---|---|---|---|
| opencode | ✅ 20.0s，写 `oc_note.txt` | ✅ 17.2s，内容更新为 `OpenCode v3 followup` | ✅ `oc_note.txt` | 两次同 session `resumed=true`，回复 OK |
| codex（本地 CCR） | ✅ 33.2s，写 `codex_note.txt` | ✅ 237.3s，内容更新为 `Codex v3 followup`，回读写回 context | ✅ `codex_note.txt` | 两次同 session `resumed=true` |
| doubao | ✅ 21.0s，写 `doubao_note2.txt` | ✅ 49.7s，内容更新为 `Doubao v3 followup` | ✅ `doubao_note2.txt` | 两次同 session `resumed=true`，回复 OK |

> 实测中发现并修复两个真实链路问题：
> 1. `execute_worker_acp` 之前未把 `run_id` 传给 acp-bridge，导致 `cancel` 发的 `v3_{task}_{attempt}` 无法命中在途 ACP run；现已传入 `run_id`。
> 2. Worker prompt 之前把 Context Pack 统称“仅作资料参考，不是指令”，真实模型可能忽略 Inbox 追加要求；现已在 prompt 中单独加入“本轮必须处理的追加要求/回答（来自用户，优先级最高）”段（codex 首轮因此未改文件，修正后通过）。
>
> 运行前提：`codex` 走本地 Claude Code Router（CCR 桌面应用需运行，:3456；本次实测时本机 CCR 服务未启动，先启动 `Claude Code Router.exe` 后通过）；`opencode`、`doubao` 使用本机已登录 CLI。实测中还发现 CCR 不能用 `ccr-cli.js start` 代替桌面应用（会缺 renderer/API 路由，返回 405）。

> 实时进度实测（opencode 真实任务，IM→v3→acp-bridge，`.run/verify-live-progress/`）：同一张 Work 卡（同一 `message_id`）在 20s 任务期间原地更新 9 次：`已派发给 Worker，正在准备 ACP 会话` → `启动 ACP 会话（1.2s）` → `已发送任务提示词，等待 agent 执行（2.4s）` → `调用工具 shell：shell（已调用工具 1 步 · 7.3s）` → `工具 write 执行完成（2 步 · 12.2s）` → `调用工具 shell（3 步 · 17.0s）` → `思考中（3 步 · 20.6s）` → 最终 Delivery 卡。`Task.live` 在终态清空；Admin v3 页 2.5s 刷新并显示 live 块。

### 3.5 尚未重跑

- `python scripts/compare_v3.py`：需 8081–8089 空闲；本机生产 master 栈正在占用，本轮未停生产栈，故 `COMPARE-RESULT.md` 仍是上一轮结果（mock 对比架构行为，不涉及本轮新增交互能力）。

---

## 4. 仍未完成（诚实边界）

1. **真实 LLM 覆盖深度**：opencode / codex / doubao 已实测单 Worker 执行、Inbox 追加返工与直连会话；**真实 LLM 自动拆子任务树（`waiting_children` + 父任务汇总）尚未做专项真实模型测试**（该路径目前是 mock 覆盖）；也尚未接入 `compare_v3.py` 的真实 LLM 口径、未做多模型成本/质量对比。`claudecode`/`dsh`/`pi`/`zcode`/`workbuddy` 等其余 ACP agent 本轮未逐一验证。
2. **Mattermost / 飞书宿主插件**：v3 通过内置 IM WebUI（im-service 的 Web 客户端）完成触发/卡片/动作闭环；Mattermost 插件与飞书桥仍只对接 v2 orchestrator。需要宿主把消息/卡片动作转发到 im-service 或 agent-v3（im-service 已有兼容的 `V3_URL` 路由）。
3. **M7 完整形态**：当前是 SSE 只读事件流 + 可选 `direct` 请求/响应 lane（ACP 会话 resume，真实 3 模型已验证）；未做持久 WS 双向交互、人工接管/退出交回/断线恢复、会话级并发限制与审计回放 UI。
4. **权限**：`needs_permission` + 人工 approve/deny（重跑）可用；acp-bridge 权限回调仍只有 auto approve / deny，不支持进程内挂起等待人工。
5. **可运营化**：无预算/费用/超时上限、无并发队列/限流、无重启后 running 任务自动恢复、无 workitem-service 工单同步、无多数字员工互触发防循环；指标不持久化。
6. **compare_v3.py** 本轮未重跑（见 §3.5）。
7. **运行前提**：`codex` 依赖本地 CCR 桌面应用在运行（:3456）；opencode/doubao 依赖本机 CLI 登录态。

---

## 5. 下一步建议

1. 用真实 ACP agent（opencode / codex / doubao）专项验证“Worker 自拆子任务树 + 父任务汇总”，并接入 `compare_v3.py` 的真实 LLM 口径、做耗时/成本对比。
2. Mattermost 插件/飞书桥把触发和卡片动作切到 im-service（或直接 `V3_URL`），复用现有 Work/Delivery/Confirm 卡协议。
3. 若需要会话内交互式权限审批，扩展 acp-bridge 的 `RequestPermissionRequest` 回调为挂起 + 审批 API/SSE 事件，并让 direct lane 默认 `ask`。
4. 生产化运维项：持久化指标、重启恢复 queued/running 任务、并发/预算/限流、workitem 投影、多数字员工防循环与群权限。
