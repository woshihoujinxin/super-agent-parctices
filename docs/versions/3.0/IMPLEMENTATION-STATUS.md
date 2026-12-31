# 3.0 实现现状核查（对照 9 个交互模型 / Q1–Q90）

> 核查日期：2026-12-31；对象：分支 `feat/router-worker-context-v3` 的 `projects/agent-v3`、`projects/context-service`、`scripts/sa_v3.py`、`skills/superagent-context/SKILL.md`、演示台 `/demo`。
> 结论先行：**v3 目前仍是一个可运行的垂直切片 demo / 原型，不是完整实现。** 它把“Router 只路由、Worker 无状态自拆任务树、Context Service 最短路径、任务树替代 DAG”的**主干骨架**跑通了（mock 执行器 + 确定性场景），但交互模型 M4/M5/M6/M7 基本没实现，M0/M1/M2/M8 只有局部能力，也尚未接入 IM / Mattermost / Admin / 经验采集。

---

## 1. 直接结论（Supported / Partial / Missing）

| 交互模型 | 状态 | 已支持（真实存在） | 缺失（对照设计） |
|---|---|---|---|
| **M0 入口守卫** | ❌ 大部分缺失 | 仅 `POST /api/v3/triggers` API 直入；`text` 非空校验 | 未接 im-service/Mattermost/飞书；无群聊 @ 过滤/未 @ 忽略；无 `message_id` 幂等；无停用/权限校验；无多 @/多数字员工；无数字员工互触发防循环；无附件/编辑撤回；无 thread 标识 |
| **M1 直达应答** | 🟡 demo 局部 | mock Router 对固定问候/含糊短语返回 reply/clarify；ACP Router prompt 支持 `reply|clarify|dispatch` | 只覆盖极少数固定短语（如“你好”）；无身份/帮助/系统状态/越权拒绝；无快捷入口；未经真实 LLM 验证；未接 IM 回复 |
| **M2 澄清填空** | 🟡 demo 局部 | mock 对固定含糊短语（“帮我处理一下”）返回 `clarify` 文本；Router ACP prompt 要求输出 clarify | 无 pending 存储/TTL；下一句回答不会被当作澄清答案合并进 dispatch；无建议选项/按钮；无多 pending/超时；无澄清放弃/改口处理 |
| **M3 派发与任务树** | 🟡 核心原型通（mock） | `dispatch` 创建任务；`worker.start/continue` Pack；无状态每次新 run；Worker `task_spawn` 生成子任务、`waiting_children`、子任务终态自动唤醒父任务；`report`/`spawn` API；任务 JSON+journal 持久化；失败自动重试（仅显式 Failed）；最大深度 4；`task_view` 含 children；演示台任务树/Context Pack 预览 | 默认 mock executor（固定脚本：调研类固定拆 3 个子任务）；`V3_EXECUTOR=acp` 已写但**未实机验证**；无预算/超时/子任务数量/并发/成本上限（只有 depth=4）；无 acceptance 策略/交付合格判定；无 workitem 工单同步；无 artifact 上传/产物服务；无经验采集；无手动重试 API |
| **M4 任务绑定与后续** | ❌ 未实现 | 无 | 无 `thread_root_id`/回复/引用绑定；无 sticky `last_task`；无 active_tasks；无 Router `followup/status_query/control` 决策；无 Task Inbox；无 Status Responder；无 cancel/steer/pause/retry 控制；无 done 后 reopen；无 failed/cancelled 后追加；无 `POST /api/v3/tasks/{id}/messages` |
| **M5 人工介入与验收** | ❌ 基本未实现 | Task/Report 结构里有 `waiting_input` 状态与 `Report{status:needs_input}` 赋值；`question` 字段可存问题 | 无“回答并恢复任务”的 API/流程（waiting_input 任务会卡住）；无 `waiting_permission`/权限请求审批；无 acceptance auto/rule/human/accept/reject/rework；无返工上限/意见记录；无产物验收/预览/下载 |
| **M6 多任务/多角色消歧** | ❌ 未实现 | 无 | Router Pack 不含 active_tasks；无任务消歧按钮 `[A][B][两个都加]`；无关键词/标题匹配绑定；无按用户隔离 sticky；无线程隔离；无多数字员工/多 bot 协作或扇出；无私聊/群权限隔离 |
| **M7 直连交互** | ❌ 未实现 | 无（当前仅演示台 1.5s 轮询任务 API，不是直连/流式） | 无 Interactive Session Actor；无 bridge 持久 ACP 会话/WS/SSE；无 `session/prompt` 双向交互；无人工权限转发；无接管/退出交回/断线恢复；无并发限制与审计 |
| **M8 异常/恢复/并发** | 🟡 部分基础 | 任务 JSON+journal+`.bak` 持久化，重启回放；`active` 集合防同一任务重入；失败重试（max_attempts）；Context 调用超时静默降级（pack 失败 worker 仍跑）；无法连接时返回错误；`/health`、`/api/v3/metrics` | 无 message_id/trigger 幂等；无取消/完成竞态处理；无 steer/取消；无权限 token/作用域（服务仅本机绑定）；无审计日志；无并发/队列/限流/超限反馈；无预算/费用；指标仅内存计数（重启清零）；无 Context 重试/缓存策略；无产物归属；无经验归因 |

---

## 2. 实测证据

### 2.1 代码扫描（agent-v3）

```
routes: / | /demo | /health | /api/v3/triggers | /api/v3/tasks | /api/v3/tasks/{id}
        | /api/v3/tasks/{id}/spawn | /api/v3/tasks/{id}/report | /api/v3/metrics
关键字计数：followup=0 status_query=0 inbox=0 thread=0 sticky=0 active_tasks=0
            waiting_permission=0 waiting_acceptance=0 rework=0 reject=0 steer=0 control=0
            pending=1 acceptance=9（仅契约文本，无验收状态） im_url=0 IM_SERVICE=0 experience=0 capture=0
```

`context-service`：已实现 `pack/read/search/write/node/metrics` 与工作记忆持久化；但**没有** `active_tasks`、`inbox`、任务线程消息、检索任务/线程（只 search 已发布经验 + 本地工作记忆）、权限 token/作用域、SSE/事件流。

### 2.2 隔离实测（临时端口 18091/18092，独立数据目录）

依次发送 5 条消息：

| 输入 | 当前实际结果 | 设计期望 |
|---|---|---|
| 帮我写个周报 | `dispatch` → 新任务 A | 新任务 A |
| 帮我写个PPT | `dispatch` → 新任务 B | 新任务 B |
| 周报进度如何 | **`dispatch` → 新任务 C（错误）** | `status_query(A)` 直接回进度，不建任务 |
| 加一个风险章节 | **`dispatch` → 新任务 D（错误）** | `clarify` 按钮 [周报][PPT][两个都加] 或按 sticky 绑定 A |
| 在周报里加一个风险章节 | **`dispatch` → 新任务 E（错误）** | `followup(A, instruction)` 写入 Inbox |
| 结果 | 5 个独立根任务，无绑定/无 Inbox/无进度回答 | 2 个任务 + status/followup |

详细日志：本轮核查临时目录 `.run/check-v3/`（已隔离，不影响演示数据）。

### 2.3 已有测试/对比覆盖

- `cargo test -p agent-v3`：2 tests（router reply/clarify + research 任务树；spawn/report + 持久化）——只覆盖 mock 主路径。
- `cargo test -p context-service`：3 tests（pack 最短路径、memory write/etag/persistence/search、只读拒绝）。
- `python scripts/compare_v3.py`：4 个确定性场景（reply/clarify/research/act）v2 vs v3 均通过；仅 mock，不验证真实 LLM。
- 演示台 `/demo`：可触发固定按钮、看任务树和 worker.continue Pack、看指标；未覆盖任何 followup/clarify 回答/取消/验收/权限/直连交互。

---

## 3. 与生产集成现状

| 能力 | 状态 |
|---|---|
| im-service / Mattermost / 飞书 / H5 接入 | ❌ 未接：v3 是独立服务（8091/8092），im-service 仍只触发 v2 orchestrator（8082）；`start-all.ps1` 不启动 v3（需 `start-v3.ps1`） |
| Admin Console 页面 | ❌ 未接：v3 只有内嵌 `/demo` 演示台，不在 Admin Console |
| 经验库采集（experience-service） | ❌ 未接：experience sweeper 只采集 v2 `RootWork`；v3 任务终态不会进入经验库（context-service 只读检索已发布经验） |
| artifact-service / 产物 | ❌ 未接：mock 只返回文件名；ACP 模式下 workspace 文件未上传 artifact-service，也无下载链接 |
| workitem-service 工单/审计 | ❌ 未接 |
| 验证/发布 | ⚠️ 仅 mock 确定性场景；ACP executor 未用真实模型验证；不能把演示效果当作生产效果 |

---

## 4. 这算 demo 还是可用版本？

**目前是 demo / 技术原型**，可以证明：

1. Router 只做 `reply/clarify/dispatch`（mock 规则 + ACP prompt 方案）可行；
2. Worker 无状态（每次从 Context Pack 起步、工作记忆持久化）可行；
3. Worker 自拆任务树 + `waiting_children` + 父任务 `worker.continue` 唤醒可行；
4. Context Service 的 `pack/read/search/write` 资源森林 + 工作记忆可行；
5. CLI + Skill + 演示台可观察结构，v2 vs v3 对比框架能跑。

但它**还不能承接真实日常交互**：最关键的“后续消息绑定/进度查询/追加/消歧/验收/权限/IM 集成”基本未实现；默认 mock 执行器固定脚本；直连/交互模式完全没有。

---

## 5. 补齐到“交互模型可用”的优先级清单

### P0（不补就不能上线/不能替代 v2）

1. **IM 入口与回执**：im-service 触发接入 v3（或 v3 兼容 `/api/triggers`），透传 `message_id`、`conversation_id`、`thread_root_id/reply_to`、sender、mention 列表、数字员工身份；幂等 + 停用/权限检查；回执发回原会话/卡片。
2. **任务绑定与后续（M4/M6）**：`active_tasks` 注册表进 `router.route` Pack；确定性 binder（thread/显式/pending/sticky/唯一候选）；`POST /api/v3/tasks/{id}/messages` + Inbox（queued/consumed/幂等）；Status Responder（不调 Worker）；Router 扩展决策 `followup/status_query/control`；多候选澄清按钮与“两个都加”；cancel/steer/retry 控制。
3. **人工介入/验收（M5）**：`waiting_input` 回答恢复 API；`waiting_permission` + 审批动作（对接 bridge 权限请求，不自动批准高风险）；acceptance auto/rule/human + accept/reject/rework（revision_note、返工上限、验收超时）。
4. **澄清状态（M2）**：pending clarification 持久化/TTL/答案解析；需求澄清与任务消歧两类的 pending 区分（避免互串）。
5. **真实执行与集成**：验证 `V3_EXECUTOR=acp`（open code/codex/doubao 等至少 1 个真实适配器，含工具调用 `sa_v3.py`、JSON 报告解析、工作区/产物上传 artifact-service）；v3 终态任务接 experience capture；任务/Workitem/审计写入。

### P1（完整交互与可运营）

6. 群聊/多数字员工/权限：多 @、数字员工互触发防循环、私聊/群/跨频道可见性、按用户 sticky、线程隔离。
7. 健壮性：message_id 幂等、取消/完成竞态、并发/排队/限流、预算（时间/token/费用）、子任务节点/并发上限、Context 失败降级与重试、重启恢复测试。
8. 可观测/审计/评测：审计日志（原始消息、绑定理由、Router 决策、Inbox 消费、审批/取消、接管）；持久化指标；E2E 测试矩阵覆盖 Q1–Q90 主路径；真实 LLM 灰度对比。
9. 演示台升级或并入 Admin Console：显示 active tasks、Inbox、澄清按钮、错误/重试、Context 检索测试等。

### P2（可选）

10. **M7 直连交互**：bridge 持久 ACP 会话（`sessions` API、`session/cancel`、权限挂起、WS/SSE 事件流）+ Interactive Session Actor（接管/退出/交回/断线恢复/审计/并发限制）。
11. 预算/多租户/细粒度策略等产物化能力。

---

## 6. 一句话回答

**没有。** v3 目前只实现了“Router/Worker/任务树/Context Service”的**主干原型**（M3 核心 + M1/M2 的 demo 片段 + M8 的基础持久化/重试），**交互设计里的 M4（绑定/后续/状态/控制）、M5（人工介入/验收）、M6（消歧/扇出）、M7（直连）基本都还没实现**，也尚未接入 IM/Admin/经验库。它是验证架构方向的可运行 demo，不是完整可用的 v3 产品；上面 P0/P1 是把它变成可用版本的最小补齐清单。
