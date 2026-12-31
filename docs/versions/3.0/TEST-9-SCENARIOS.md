# v3 九个交互场景（M0–M8）测试清单

> 对应交互设计：[INTERACTION-FULL.md](INTERACTION-FULL.md)；使用说明：[USER-GUIDE.md](USER-GUIDE.md)。
> 目标：按 M0–M8 逐项验证“现在能测什么、怎么测、应该看到什么”。所有场景均可在内置 IM WebUI（`:8081`）+ Admin Console（`:8088`）+ v3 演示台/API（`:8092`）上手工执行。

## 0. 准备

```powershell
# 推荐先用确定性 mock executor 跑完整回归（不调用 LLM，约 2 分钟）
$env:V3_MOCK_DELAY_MS="2500"      # 可选：让 mock 任务慢一点，便于观察实时进度（不设=30ms）
pwsh scripts/start-all.ps1 -Engine v3 -Deterministic

# 真实模型验证（opencode 默认；切 codex/doubao 见 USER-GUIDE §8.1）
pwsh scripts/start-all.ps1 -Engine v3
```

- 入口：IM `http://127.0.0.1:8081/`（私聊「超级助手」或群聊 `@超级助手`）；Admin `http://127.0.0.1:8088/` →「v3 任务与事件」；演示台 `http://127.0.0.1:8092/demo`。
- 测试会话：私聊 `c_agent`（`u_me` ↔ `u_agent`）；群聊 `c_group`（有 `u_lin`、`u_chen` 可模拟“不同人”）。
- 测试时建议打开 Admin Console 的 v3 页面，实时看任务/Inbox/子任务/live 进度/审计。

---

## M0 入口守卫（@、停用、幂等）

| 步骤 | 期望 |
|---|---|
| 1. 群聊 `c_group` 发一条不带 `@超级助手` 的普通消息 | 不触发 v3、不建任务（im-service 原有 @ 规则） |
| 2. 群里 `@超级助手 你好` | 触发 v3，收到直达回复 |
| 3. Admin →「成员与数字员工」把 `超级助手` 停用，再 `@超级助手 你好` | 不触发（im-service 拒绝/忽略停用成员） |
| 4. 测试后重新启用数字员工 | 恢复正常 |
| 5. 幂等（API）：连续两次 `POST /api/v3/triggers` 带同一 `conversation_id` + `message_id` | 第二次返回同一响应 + `deduplicated:true`，不重复建任务 |

```powershell
$body = @{ text="写一份项目周报"; conversation_id="c_agent"; requester_id="u_me"; message_id="dup-test-1" } | ConvertTo-Json
1..2 | ForEach-Object { Invoke-RestMethod -Method Post -Uri http://127.0.0.1:8092/api/v3/triggers -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body)) | ConvertTo-Json -Depth 2 -Compress }
```

> 未接 Mattermost/飞书宿主插件；守卫以 im-service 内置 WebUI 为准。

## M1 直达应答（reply / clarify / dispatch 分流）

| 输入 | 期望 |
|---|---|
| `你好` | `decision=reply`，直接回复，不建任务 |
| `帮我处理一下`（或很短含糊句） | `decision=clarify`，收到 Confirm 卡“请说明具体目标…” |
| `写一份项目周报` | `decision=dispatch`，建任务，出现 Work 卡（⏳ 实时进度） |
| 真实模型（`V3_AGENT=opencode`）`你好` | Router ACP 回复中文；`写一份项目周报` 走 dispatch |

## M2 澄清填空

| 步骤 | 期望 |
|---|---|
| 1. 发 `帮我处理一下` | 收到澄清问题（Confirm 卡） |
| 2. 下一句发 `整理一份项目周报，包含本周进展和下周计划` | 合并为**同一个任务**（request_text 包含原句+补充），`clarified.from_pending`，开始执行 |
| 3. 再发 `帮我看看` → 发 `算了` | 取消 pending 澄清，不建任务（回复“好的，已取消”） |
| 4. 大模型（可选）发 `帮我处理一下` → 回答一句具体需求 | 真实 Router 先 clarify 再 dispatch |

## M3 派发与任务树 + 实时进度

| 步骤 | 期望 |
|---|---|
| 1. **mock** 发 `帮我调研 Rust Web 框架并输出对比报告` | 根任务自拆 3 个子任务（axum/actix-web/Rocket），全部 done 后父任务 resume 汇总；Admin 任务卡显示 3 个子任务，attempt=2 |
| 2. **mock** 设置 `V3_MOCK_DELAY_MS=2500` 后发普通任务（如 `写一份项目周报`） | 同一张 Work 卡原地更新：分析上下文 → 执行生成交付物 → 整理自检；不是卡死不动 |
| 3. **真实模型**（openCode/codex/doubao）发 `在工作区创建 hello.txt，内容写 Hello v3` | Work 卡原地刷新“启动 ACP 会话/调用工具/工具完成/思考中 + 耗时”，完成后发 Delivery 卡；Admin 卡片显示产物下载链接 |
| 4. 点开 Delivery 卡产物链接 | 下载 200（artifact-service），内容与要求一致 |
| 5. 任务完成后 Admin →「经验库」 | 出现该任务对应 `draft` 经验（发布门禁，不会自动发布；发布后可被检索） |

> 真实 LLM 的“自拆子任务树”目前由 mock 覆盖；真实模型已验证单 Worker + 工具调用 + 产物。

## M4 任务绑定与后续（Inbox / 进度 / 控制 / reopen）

| 步骤 | 期望 |
|---|---|
| 1. 发 `写一份项目周报` → 等完成；再发 `周报进度如何` | `status_query` 直接答复进度/产物，**不新建任务、不调用 Worker**；Admin 任务数仍 1 |
| 2. 发 `在周报里加一个风险章节` | `followup` 绑定同一任务（reopen），Inbox 出现 `instruction` → 完成后 `consumed`；结果摘要包含“风险章节”；任务数仍 1 |
| 3. 运行中追加：真实模型发长任务（如 `在工作区写 report.md，内容 300 字…`）→ 运行中发 `顺便把标题改成 Final` | 追加写入 Inbox（queued），**不打断当前 run**；当前 run 结束后自动 `worker.continue` 消费并更新交付物 |
| 4. 线程/跨人绑定（API）：发送 `text` 同时带 `thread_root_id` = 任务创建时的 `message_id`（或任务 id） | 换一个 `requester_id` 也绑定到原任务，不新建 |
| 5. 取消：运行中发 `取消任务`（或 Admin 点取消） | 任务变 `cancelled`，在途 Worker 结果被忽略（等待超过 ACP 耗时不跳回 done） |
| 6. 对已取消任务追加 `把结论改成表格` | 先弹 Confirm 卡“是否重跑原任务”；确认后同任务重开并完成；点“取消”则保持 cancelled |
| 7. `重试` | 仅 failed/cancelled 有效，重新排队；其他状态返回提示不重试 |
| 8. 同一会话另一个任务 `写一个 PPT 大纲` + 发 `在PPT里加一个结论页` | 关键词绑定 PPT 任务（不误绑周报） |

## M5 人工介入与验收

| 场景 | 步骤 | 期望 |
|---|---|---|
| **needs_input** | 发 `先确认格式再写周报`（mock 触发 NeedsInput；真实模型可自行 `needs_input`） | 任务 `waiting_input`，Confirm 卡显示问题；回答 `用 Markdown，分本周进展和下周计划` | 同任务立即恢复（`effective=immediate`）→ done；Inbox 记录 `answer/consumed` |
| **human 验收** | 通过 API/Admin 创建 `acceptance_policy=human` 任务（或 `POST /api/v3/triggers {acceptance_policy:"human"}`） | 任务 `waiting_acceptance`，Delivery 卡显示“待验收”，有「接受交付 / 驳回并返工」按钮 |
| 驳回返工 | 点「驳回并返工」输入 `缺少风险章节` | 任务回到 `queued` 并返工（attempt+1，`rework_count=1`），再次待验收；原因写入 Inbox 与审计 |
| 接受 | 点「接受交付」 | 任务 `done/accepted`，收到验收通过消息，经验采集为 accepted/draft |
| **权限** | 用 Worker 工具 `POST /tasks/{id}/report {status:"needs_permission", summary:"需要写生产库", permission_action:"db.write"}`（或真实 Worker 报告） | 任务 `waiting_permission`，Confirm 卡提示「批准权限/拒绝权限」；点批准（或回复“批准权限”）→ 任务继续并处理指令；拒绝则写回拒绝说明继续尝试替代方案 |

## M6 多任务消歧与扇出

| 步骤 | 期望 |
|---|---|
| 1. 同一会话先后发 `写一份项目周报`、`再写一份产品发布 PPT 大纲` | 两个独立任务（“再写/写一个”是新任务标记，不会绑到周报） |
| 2. 换一个人（群聊 `u_lin`，或 API `requester_id:"u_lin"`）发 `加一个风险章节` | 不猜：返回 `clarify kind=target` Confirm 卡，选项 [写一份项目周报][写一个产品发布 PPT 大纲][两个都加 / 都处理][都不是 / 新任务] |
| 3. 点其中一个任务按钮 | 只绑定选中任务并写 Inbox；另一个任务 Inbox 不受影响 |
| 4. 再发模糊追加 → 点「两个都加 / 都处理」（或文字 `两个都加`） | 扇出：两个任务都收到 Inbox 并被 reopen，各自完成 |
| 5. 再发模糊追加 → 点「都不是 / 新任务」或 `取消` | `none`/取消：不绑定，提示重新说明或按新任务处理 |

## M7 直连交互（可选 lane，默认不暴露在 IM 输入）

| 步骤 | 期望 |
|---|---|
| 1. Admin v3 任务卡点「直连会话」（或 `POST /api/v3/tasks/{id}/direct {message}`） | 返回 `decision=direct`、`lane=acp`（mock executor 返回 `lane=mock`）、`acp_session_id`、`reply`、`tool_calls` |
| 2. 再点一次直连发另一句话 | 同任务复用上一次 `acp_session_id`（`resumed=true`）；任务详情 `acp_session_id` 持久化 |
| 3. 真实模型 `opencode/codex/doubao` 各测一次（见 USER-GUIDE §8.1） | 均通过：两次直连同 session `resumed=true`（codex 首条回复可能带配置告警前缀） |
| 4. SSE 事件流：`curl -N "http://127.0.0.1:8092/api/v3/events?task_id=<id>"` | 先收到 `stream.ready`，随后收到任务状态/审计/反馈事件 JSON |
| 5. 直连权限 | 默认 `V3_DIRECT_AUTO_APPROVE=false`，需要工具权限的直连请求会被拒绝；显式传 `auto_approve_permissions:true` 或在受信环境设置该环境变量 |

> 边界：当前直连是请求/响应 + SSE 只读流 + 会话 resume，不是持久 WS 双向交互/人工接管/断线恢复 UI。

## M8 异常恢复与并发

| 场景 | 步骤 | 期望 |
|---|---|---|
| 消息幂等 | 同 `message_id` 重发（见 M0） | 返回缓存响应，不重复执行 |
| 取消竞态 | 真实慢任务运行中点取消 / 发 `取消任务` | 任务立刻 `cancelled`；超过原任务预计耗时后仍是 `cancelled`，无迟到交付卡 |
| 失败重试 | 测试环境将任务 report 为 `failed`，或通过 mock 失败脚本 | 自动重试到 `V3_MAX_ATTEMPTS`（2）；最终 `failed`；对 failed 任务追加需确认重开；`重试` 可重新排队 |
| 重启持久化 | 停 v3（`stop-v3.ps1 -Quiet`）再启动（不带 `-Fresh`） | 任务/Inbox/验收/sticky/审计恢复；已 done 的任务仍可查、可追加 |
| 审计 | Admin 底部或 `GET /api/v3/audit?task_id=<id>` | 含 trigger.dispatch / trigger.status_query / trigger.followup / task.waiting_* / task.done / acceptance.* / task.cancel / direct.message / experience.capture |
| SSE | 打开 `/api/v3/events` 时发消息 | 实时收到事件；Admin v3 页 2.5s 自动刷新，Work 卡原地更新不刷屏 |
| 已知限制 | — | 重启时 `running` 中的任务不会自动恢复调度（会停留 running，需要手动 retry/重新派发）；无并发队列/预算/限流；指标不持久化 |

---

## 快速判定“是否全部通过”

- **M0–M6 + M8**：`start-all -Engine v3 -Deterministic` 下全部可按上表验证；核心自动化覆盖见 `cargo test -p agent-v3`（11 tests）、`context-service`（3）、`im-service`（17）、`admin-console`（2）。
- **M3/M4 真实执行/实时进度 + M7 直连**：`start-all -Engine v3`，`V3_AGENT` 分别用 `opencode` / `codex` / `doubao` 验证（opencode/codex/doubao 已实测通过，见 `USER-GUIDE.md` §8.1）。
- **不能声称已覆盖**：真实 LLM 自动拆子任务树（只有 mock 验证）、M7 的 WS 接管/断线恢复、Mattermost/飞书插件、ACP 进程内交互式权限挂起。
