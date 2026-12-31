# agent-v3（Router / Worker / Task Tree，`:8092`）

> 新架构原型：**无状态 Router + 无状态 Worker + Worker 自拆任务树（无 Planner、无预生成 DAG）+ Context Service**。
> 设计见 `docs/versions/2.0/CONTEXT-SERVICE.md`；对比见 `docs/versions/3.0/COMPARE-RESULT.md`。

## 核心语义

- **Router（router_decide）**：只做 `reply / clarify / dispatch`；不拆任务、不写 DAG、不做技术方案；输入来自 `context_pack(purpose=router.route)`。
- **Worker（stateless）**：每次运行（attempt）都从 `context_pack(purpose=worker.start|worker.continue, task_id)` 开始；没有跨 run 的进程会话记忆；把进度/决策/证据写回 context-service 工作记忆。
- **任务树（替代 DAG）**：Worker 需要并行/分工时调用 `POST /api/v3/tasks/{id}/spawn`（或 mock executor 直接返回 `WaitingChildren`）创建子任务，再 `POST /api/v3/tasks/{id}/report` `status=waiting_children`；所有子任务终态后自动 `schedule` 父任务，用 `worker.continue` Pack 唤醒父 Worker 汇总。深度上限 4，失败按 `V3_MAX_ATTEMPTS` 重试。

## API

| 方法/路径 | 说明 |
|---|---|
| `GET /` / `GET /demo` | 内嵌演示台 HTML：任意消息输入、澄清/消歧选项按钮、任务树、验收/权限/取消/重试按钮、Context Pack 预览、指标卡 |
| `GET /health` | 服务/executor/架构标识 |
| `POST /api/v3/triggers` | `{text, conversation_id?, requester_id?, requester_name?, project_id?, member_id?, message_id?, thread_root_id?, choice_task_id?, choice?, confirm_reopen?, acceptance_policy?}`；先做 pending 解析 + 确定性绑定（explicit task id > thread > 标题关键词 > sticky > 唯一候选 > 多候选 clarify > Router），返回 `decision: reply\|clarify\|dispatch\|status_query\|followup\|control`；`message_id` 同会话幂等（`deduplicated:true`） |
| `GET /api/v3/tasks` / `GET /api/v3/tasks/{id}` | 任务列表（支持 `conversation_id`、`active=1` 过滤）/详情（`children` 展开；含 `inbox`、`acceptance_*`、`permission`、`thread_root_id`） |
| `GET /api/v3/tasks/{id}/status` | Status Responder（不调 Worker）：`progress_pct`、`progress_summary`、`children{total,done,failed}`、`checks`、`artifacts`、`queued_inbox`、`blocking{kind,question}`、`next_actions`、`reply` |
| `POST /api/v3/tasks/{id}/messages` | 直接追加消息：`{text, kind?, message_id?, confirm_reopen?}`；`waiting_input` 默认 `kind=answer`，否则 `instruction` |
| `POST /api/v3/tasks/{id}/control` | `{action: cancel\|retry\|steer\|pause, text?, message_id?}` |
| `POST /api/v3/tasks/{id}/acceptance` | `{action: accept\|reject, reason?, actor?}`；reject 必填 reason，写入 Inbox 返工（上限 5） |
| `POST /api/v3/tasks/{id}/permission` | `{decision: approve\|deny, detail?}` |
| `POST /api/v3/tasks/{id}/direct` | `{message, auto_approve_permissions?}` 可选直连 lane：`acp` 复用/恢复任务持久 ACP 会话，`mock` 确定性回复 |
| `GET /api/v3/events?task_id=&conversation_id=` | SSE 事件流（任务状态、审计、反馈；`text/event-stream`） |
| `GET /api/v3/audit?task_id=&action=&limit=` | 审计事件（`audit.jsonl` 持久化 + 启动回放） |
| `POST /api/v3/tasks/{id}/spawn` | Worker 工具：`{goal, title?, acceptance?, constraints?}` → 新建子任务（返回 `child_task_id`；受深度 4 与 `V3_MAX_CHILDREN` 限制） |
| `POST /api/v3/tasks/{id}/report` | Worker 工具：`{status: done\|needs_input\|needs_permission\|blocked\|waiting_children\|failed, summary?, artifacts?, checks?, question?, permission_action?}` |
| `GET /api/v3/metrics` | 调用计数（triggers/router_replies/router_clarifies/dispatches/followups/status_queries/controls/worker_runs/worker_failures/children_spawned/context_calls/prompt_chars/pack_chars/total_latency_ms/accepted/rejected）与任务统计 |

## Executor

- `V3_EXECUTOR=mock`（默认）：确定性无状态 Worker 模拟器（用于测试与 v2/v3 对比）：research 任务由父 Worker 拆 3 个并行子任务，子任务完成并 `worker.continue` 唤醒后汇总；简单任务 1 次 Worker run 完成；带“先确认格式/需要确认”的任务返回 `NeedsInput` 模拟人工回答；每次 run 会处理 Inbox 中待处理的追加要求/回答/驳回意见并写回 progress/evidence。
- `V3_EXECUTOR=acp`：每次 run 调 `acp-bridge /api/acp/runs`（新建会话，不 resume）执行真实 ACP 适配器（`V3_AGENT` 默认 `opencode`），Worker 可通过 `scripts/sa_v3.py` 使用上下文/任务工具；提示词末尾要求 JSON 报告。已用真实 LLM 适配器验证：opencode / codex / doubao 均完成“建文件任务 → Inbox 追加返工 → 直连会话 resume”，产物上传成功（详见 `docs/versions/3.0/USER-GUIDE.md` §8.1）。

## 配置

`V3_BIND`(127.0.0.1:8092)、`V3_DATA_DIR`、`V3_WORKSPACE_ROOT`、`CONTEXT_URL`(http://127.0.0.1:8091)、`BRIDGE_URL`(http://127.0.0.1:8086)、`V3_EXECUTOR`(mock|acp)、`V3_AGENT`(opencode)、`V3_MAX_ATTEMPTS`(2)、`V3_MOCK_DELAY_MS`(30)、`V3_RETRY_DELAY_MS`(120)、`V3_STICKY_TTL_MS`(20min)、`V3_PENDING_TTL_MS`(10min)、`V3_RECENT_TASK_MS`(30min)、`V3_MAX_CHILDREN`(8)、`IM_URL`(空=不推 IM)、`ARTIFACT_URL`(空=不上传产物)、`EXPERIENCE_URL`(空=不采集经验)、`V3_DIRECT_AUTO_APPROVE`(false)。

## 外部集成（配置对应环境变量后生效）

- `IM_URL`：把 reply/clarify/followup/status_query/control 以及 Work 卡、Delivery 卡（pending/待验收/accepted）、Confirm 卡（澄清/needs_input/权限/确认重开）推送到 im-service `/internal/agent/events`，发送者用 `agent_user_id`。
- `ARTIFACT_URL`：任务完成/待验收时上传 `result.artifacts`（工作区文件或 mock 摘要）到 artifact-service，元数据存 `Task.artifact_metas` 并显示在 Delivery 卡；`GET /tasks/{id}` 可读。
- `EXPERIENCE_URL`：根任务终态（done/failed/cancelled）自动 POST `/api/experience/capture`（v2 兼容 root 结构 → draft 经验，走发布门禁）。
- 审计：`audit.jsonl` + `/api/v3/audit`；SSE：`/api/v3/events`；直连：`/direct`（见 `docs/versions/3.0/USER-GUIDE.md`）。

## 交互语义（mock 已验证）

- **绑定优先级**：显式任务 id > `thread_root_id` > 标题关键词唯一匹配（新任务标记如“再写/帮我调研”会跳过绑定）> 同用户 sticky（按 conversation+sender，TTL）> 唯一候选 > 多候选返回 `clarify kind=target` 选项（含 `两个都加`/`都不是`）> Router。
- **Inbox**：任务运行中到达的追加写入 `inbox`（`queued`），不打断当前 run；下一轮 `worker.continue` 前标记 `delivered`（Context Pack 注入 `ctx://task/{id}/inbox`），完成后 `consumed`；若本轮结束时仍有 `queued` 项则自动续跑。
- **人工介入**：`waiting_input` 的回答写为 `answer` 并立即恢复；`waiting_acceptance` 可 accept/reject（返工）；`waiting_permission` 可 approve/deny；`failed/cancelled` 后追加需 `confirm_reopen` 确认；运行中取消会忽略迟到的 Worker outcome。
- **State/Journal**：`state.json`+`.bak`+`journal.jsonl` 持久化 Task 与 Meta（sticky/pending/idempotency/order），重启回放。

## 运行/测试

```powershell
cargo test -p agent-v3                # 11 tests：任务树/spawn/report、followup/status/thread/sticky/幂等/Inbox、运行中追加续跑、澄清回答、needs_input、human 验收返工、多任务消歧与扇出、取消竞态与确认重开、权限请求、IM反馈/产物/经验/直连/SSE/审计
pwsh scripts/start-v3.ps1             # 启动 context-service:8091 + agent-v3:8092（与 v2 栈 8081..8089 共存）
python scripts/compare_v3.py          # 需要 8081..8089/8091/8092 空闲；对比 v2 vs v3 并生成报告
```

任务数据：`state.json` + `state.json.bak` + `journal.jsonl`（task upsert 与 Meta 事件），重启回放；`task_view` 供 context-service 组装 `worker.*` Pack。

## 与 v2 的关系

- v2（master）：Planner 预生成 `RootWork+WorkNode DAG`，Gateway `/api/planner/decide` + `/api/worker/execute`，共享上下文板，IM 卡片/验收/经验采集。
- v3（本分支原型）：Router + Worker + 任务树 + Context Service；当前**独立服务运行**（端口 8091/8092），尚未替换 im-service/Mattermost/Admin Console 接入；经验采集暂未接入 v3 任务终态（后续复用 experience-service capture）。
- 对比口径与结果见 `docs/versions/3.0/`。
