# 3.0 任务绑定与后续消息（Follow-up）设计

> 问题：群聊/单聊里同时有多个任务（“帮我写周报”“帮我写 PPT”），随后又问“周报进度如何”——第一句和第三句是同一个任务，怎么路由回同一个 Worker？需要路由吗？
>
> 结论：**需要的是“消息 → 任务（task_id）”的绑定/路由，不是“消息 → 同一个 Worker 进程”的路由。** Worker 是无状态的，任何一次 Worker 调用只要拿到同一个任务的 Context Pack 就等价于“同一个 Worker”。而且“进度如何”是状态查询，**不需要打扰正在运行的 Worker**，直接从任务状态/进度记忆回答即可。

## 1. v2 现状（为什么会困惑）

v2 的真实行为：

1. im-service 每条触发消息各自 `tokio::spawn(dispatch_trigger)`：
   - 单聊（人类 ↔ 数字员工）：每条人类消息都触发；
   - 群聊：**只有 @ 到数字员工才触发**，普通发言不触发。
2. orchestrator `on_trigger` 对每条触发消息都重新跑 Planner；若 `plan/act`，各自创建一个新的 `RootWork`（新 DAG/新任务）。
   - **没有“同一会话任务队列”，没有“follow-up 归属到已有 root”的概念**；
   - 两个任务（周报、PPT）在同一个会话里可同时运行，互不感知（`active_roots` 只防同一个 root 重入，不按 conversation 限流）。
3. Worker 启动后是一个独立 ACP run，prompt 在启动时一次性拼好；**运行中的 Worker 收不到新消息**（只有 human 验收驳回后的 `revision_note` 会在返工时注入）。
4. 新消息到来时 Planner 能看到的是：
   - 最近 IM 历史 + 会话共享上下文板（human request / plan / 已恢复的 node_result / reply / confirm 等）；
   - 看不到“当前正在跑的 Worker 的实时内部状态”，也没有“把这条消息交回 root A”的机制。
5. 结果：
   - “帮我写周报” → root A；“帮我写 PPT” → root B；
   - “周报进度如何”：如果没 @bot（群聊）则不会触发；如果 @了，则开启第三次 Planner 调用——Planner 可能根据上下文板里已有的计划/节点结果直接回答（如果它判断为 reply），也可能又建一个新任务；**不会自动回到 root A 的 Worker**。

所以 v2 缺的是：**任务归属 / follow-up 路由 / 任务收件箱**。

## 2. 3.0 设计：按“任务”绑定，而不是按“Worker 进程”

### 2.1 三类消息

| 类型 | 例子 | 处理 |
|---|---|---|
| `new_task` | “帮我写周报”“帮我写 PPT” | 新建独立任务（task A / task B） |
| `status_query` | “周报进度如何” | **直接读任务 A 的状态与 progress/children 回答**；不调用 Worker（0 成本），不改任务状态 |
| `instruction / info / control` | “周报加一个风险章节”“先别做 PPT 了”“补充数据在 uploads/x.csv” | 绑定到任务后，写入任务 **Inbox**；若 Worker 正在运行，排队等当前 run 结束/下一次 `worker.continue` 时注入；若任务已完成则重新调度一次 `worker.continue` 扩展；`cancel` 直接终止任务 |

### 2.2 绑定优先级（最短路径 + 最确定优先）

```text
1. 回复/线程归属：消息在 task 卡片/交付卡所在 thread 或 reply 引用 → 直接绑定 task_id（不需要 Router）
2. 显式引用：消息里带 task id / 卡片引用 / “周报这个任务” + 唯一活跃任务 → 直接绑定
3. 确定性 Fast path：单聊/任务线程里只有 1 个活跃任务，且消息不是明显新需求 → 绑定该 task
4. Router 语义分类（只有无法确定时才调）：
   Router Pack 里带 conversation 的 active_tasks 摘要：
   [{task_id, title, state, progress_brief, updated_at, thread_id}]
   Router 输出扩展决策：
   - status_query {task_id}
   - followup {task_id, kind: instruction|info|control}
   - new_task
   - clarify（多个候选且无法判断时，一次问清，例如“你问的是【周报】（运行中 60%）还是【PPT】（排队中）？”）
5. 无匹配 → new_task / reply / clarify
```

要点：

- **Router 只在模型能帮忙消歧时调用**；线程回复、显式 task_id、唯一活跃任务走确定性规则，零 LLM 开销。
- “周报进度如何”在 Router 分类里也是 `status_query`，不是普通 reply；由 **Task Runner 的 Status Responder** 读取 `task.state + result.summary + progress 记忆 + children 状态 + 最近活动时间**，生成简洁进度答复（可带“查看任务”链接），不启动 Worker。
- 真正需要 Worker 的只有 `instruction/info`（修改/补充/返工）与 `new_task`。

### 2.3 无状态 Worker 怎么“收到”后续消息？

不把后续消息塞进正在运行的 ACP 进程（不可靠、可能打断、难以审计），而是：

1. **Task Inbox（任务收件箱）** 持久化在 agent-v3（或 context-service `ctx://task/{id}/inbox`）：
   ```json
   {"id":"msg_x","task_id":"v3t_A","kind":"instruction","text":"周报加一个风险章节","status":"queued|delivered|answered","created_at":"..."}
   ```
2. **任务运行中**
   - 消息追加到 inbox（`queued`），可由 Status Responder 立即回执：“已收到，会加入当前周报任务；当前进度：…”。
   - 当前 Worker 的这一轮 ACP run 不被中断；它结束本轮（`done`/`waiting_children`/`waiting_input`）后，Task Runner 发现 inbox 有新的未处理指令，自动再调度一次 `worker.continue`（新 run，新 Context Pack，**仍然是无状态 Worker**）。
   - `worker.continue` / `worker.start` 的 Context Pack 增加 `ctx://task/{id}/inbox` 条目和 hint“先处理未读指令”。
   - 若任务已经 done：把任务状态改回 queued/running，用 `worker.continue` 扩展结果并更新交付。
   - 若当前 run 必须立刻响应（例如紧急取消/需求推翻）：`control/cancel` 走控制通道取消运行中的 ACP run，再按需重启；普通补充默认不打断。
3. **为什么不是“路由回同一个 worker 实例”**：v3 Worker 每次运行进程/会话都是新的；连续性来自任务契约 + progress/decisions/evidence/inbox（Context Service）+ 产物。换一个 Worker 实例、甚至换机器，只要绑定同一个 `task_id` 就是同一个工作上下文。这正是无状态架构的收益。

### 2.4 群聊多话题：按 Thread + Task 隔离

- **绑定键 =（conversation_id, thread_root_id, task_id）**，不是整个群：
  - 每个任务从自己的卡片/发起消息所在 thread 生长；后续在该 thread 内回复（含“进度如何”）自动归属该 task，不经过 Router。
  - 普通群聊消息没有 @数字员工 时不进入系统（保持 v2 的安静原则）；若开了“监听群内所有消息”的配置，也只能作为会话背景摘要，不自动新建任务。
  - Worker 的 Context Pack 只带：本任务契约、本任务 inbox、发起 thread 的必要上下文、项目上下文、相关经验——**不把整个群的所有讨论灌给每个 Worker**。
  - 多个任务同时在同群运行：每个 task 有独立 inbox/progress/workspace，互不串台；Router Pack 给 active_tasks 列表只用于消歧。

### 2.5 示例（三句话）

```text
用户: 帮我写个周报
  Router: dispatch → task A（周报）创建，Worker A 启动；thread A（发起消息卡片/线程）
用户: 帮我写个PPT
  Router: dispatch → task B（PPT）创建，Worker B 启动；thread B
用户: 周报进度如何
  绑定：若在 thread A 内回复 → 直接 task A；
        若在群里平铺 @bot → Router 拿 active_tasks=[A:周报 running 60%, B:PPT running 20%] → status_query(task A)
  Status Responder: 读取 A 的 state/progress/children → 直接回答“周报已完成资料收集（2/4），正在写初稿…”；不调用 Worker
用户: 周报加一个风险章节（假设 A 还在跑）
  绑定 task A → kind=instruction → 追加到 A 的 inbox（queued）→ 回执；A 当前 run 结束后 runner 自动 worker.continue，把 inbox 带给新 run；
  若 A 已 done，则把 A 重新 queued 并 worker.continue 增量修改
```

## 3. 需要的接口/数据模型增量（下一步实现）

- **agent-v3**：
  - `Task`: 增加 `thread_root_id: Option<String>`、`thread_id`、`inbox: Vec<TaskInboxItem>`（或独立存储）；`messages` 端点。
  - `Router` 决策扩展：`reply | clarify | dispatch | followup{task_id, kind} | status_query{task_id}`；Router Pack 数据由 context-service 提供 active tasks。
  - 新端点：
    - `POST /api/v3/tasks/{id}/messages`：追加 follow-up（`kind: instruction|info|control`），返回 `queued` 或 `answered`；
    - `GET /api/v3/tasks/{id}/inbox`（或通过 context-service `ctx://task/{id}/inbox` 读取）；
    - `POST /api/v3/tasks/{id}/status`（可选，纯读也是 GET）；Status Responder 生成结构化状态（state/progress_pct/children/artifacts/next）。
  - Runner 逻辑：任务结束本轮后，若 inbox 有 queued 指令则自动 `worker.continue`；`cancel` 控制中止当前 run。
- **context-service**：
  - `ctx://thread/{id}/active-tasks` 或 `router.route` Pack 的 `active_tasks` 段（从 agent-v3 任务树读，按 conversation_id/thread_id 过滤，state 非终态或最近 N 分钟活跃）；
  - `ctx://task/{id}/inbox`（可写/可读，或由 agent-v3 任务视图提供）；
  - Worker Pack 的 subtasks/progress 保留 + inbox 条目。
- **im-service / 插件**：回复关系/线程 id 透传到 AgentTrigger（`thread_root_id`/`reply_to_message_id`），前端在任务卡片/thread 内回复优先绑定。

## 4. 什么时候不需要 Router

- 明确线程回复 / 引用卡片 / task id / 按钮操作（查看进度、取消、验收）→ 代码直接映射，不花 LLM 调用；
- 单聊或任务线程里只有一个活跃任务 → 默认绑定（除非消息明显在提新任务，如“再帮我写个 PPT”）；
- 纯状态查询且只有一个匹配任务 → Status Responder 直接答；
- 只有“群聊平铺、多个活跃任务、语义不清（如‘那个怎么样了’）”才走 Router 分类或 clarify。

## 5. 结论

- 需要**任务级绑定/路由**，不需要“路由回同一个 Worker 进程/会话”；v3 Worker 无状态，绑定同一个 `task_id` 即可。
- “周报进度如何”：若绑定到 task A → **直接由任务状态/进度记忆回答**，不触发 Worker，也不新建任务；如未绑定/无 @，按群聊安静规则不触发。
- 真正要修改任务（加需求/补充资料/返工）→ 绑定 task A → 写 Inbox → 当前 run 结束后自动 `worker.continue` 注入；不打断正在运行的 Worker。
- v2 目前没有这套绑定/Inbox，所以三句话会变成三次独立 Planner 触发（且群聊无 @ 不触发）；这正是 v3 要补的关键能力。

## 6. 如果确实需要与 Worker 直连

先区分三种“直连”，不要混成一个：

| 需求 | 例子 | 推荐做法 | 是否破坏无状态 |
|---|---|---|---|
| **A. 实时旁听（只读）** | 想看 Worker 正在读什么文件/跑什么命令/卡在哪 | 流式事件通道：任务事件 SSE/WS + bridge live 快照；Worker 的 progress/decisions 写回 Context Service，前端订阅任务事件 | 否 |
| **B. 实时插话/打断（控制）** | “周报别调研了，先出提纲”“取消 PPT” | 默认走 Task Inbox；紧急用 **Control lane**：`cancel` 当前 run → 用包含 inbox 的新 `worker.continue` Pack 重跑；或拆短 run（checkpoint）让插话在一个 step 内生效 | 否（仍是每次新 run） |
| **C. 真·直连交互会话（配对/调试/接管）** | 人要和同一个 ACP 会话多轮对话、实时看流、审批权限、随时接管 | 新增可选 **Interactive Worker Session**：持久的 ACP 连接 actor + WebSocket/IM thread 双向通道 | 是（仅此模式；与默认任务执行隔离） |

### 6.1 技术约束（ACP 的真实能力）

- ACP 一个 session 同一时刻只能有 **一个 `session/prompt` 请求在进行**；过程中通过 `session/update` 流式通知（文本/思考/工具调用），通过 `request_permission` 请求权限。
- 支持 `session/cancel` 通知取消当前 turn（是否及时停止取决于适配器）；`session/load` / `session/resume` 用于在新进程恢复会话。
- 我们现在 `acp-bridge` 的 `run_acp_with_live` 是**一次 HTTP run = 一个子进程 + 一个 prompt**；`cancel` 目前是结束连接/终止子进程，**不是**“对同一连接发 session/cancel 后继续下一轮”。
- 所以“直连”有两种实现层级：
  1. **不改造 bridge（推荐先做）**：只读 live + Inbox/Control（B/A），不追求向运行中的 prompt 塞文本；
  2. **改造成持久会话（C）**：在 bridge 增加 session actor / 双向通道。

### 6.2 B（实时插话）的推荐实现：Inbox + Control lane

1. 消息进入 Task Inbox（`instruction/info`），Status Responder 立即回执；当前 run 不被普通插话打断。
2. **紧急控制**：`POST /api/v3/tasks/{id}/control {action: "cancel"|"steer"|"pause"}`：
   - `cancel`：调 gateway/bridge 取消当前 run（记录取消原因），任务置 `cancelled` 或等待重排；
   - `steer`：取消当前 run → 把 Inbox 里未处理消息 + 用户最新指令合并进新的 `worker.continue` Pack → 立即启动新 run（如果原 run 留下工作区文件/进度，Pack 的 progress/evidence 会带上，不丢进度）。代价是当前 turn 已做但未落盘的思考丢失；所以 Worker 规范要求“边做边写 progress/证据/落盘”。
3. **降低插话延迟**：让 Worker 的 run 变短——每完成一个子任务/阶段就 `context_write` + `task_report`，由 Runner 检查 Inbox；有插话就在下一 run 注入。任务树（`task_spawn`）天然鼓励把长活拆成短 run。
4. 只读实时层：`Task Runner` 提供 `GET /api/v3/tasks/{id}/events`（SSE/WS），聚合 context-service 的 progress/记忆写入、子任务状态变化、ACP live 工具调用（从 bridge `/api/acp/live/{run_id}` 轮询转发）。IM 卡片/演示台订阅它即可“看着 Worker 干活”。

### 6.3 C（真·直连交互会话）的设计草案

仅用于**显式进入的“交互模式/接管”**，默认任务仍是后台无状态 Worker。

```text
用户/控制台 ──(WS / IM thread)──▶ InteractiveSessionActor ──ACP stdio──▶ Worker 适配器进程
                                      │  ├─ session/prompt（人类每条消息一轮）
                                      │  ├─ session/update（流式文本/思考/工具 → 前端/IM 卡片）
                                      │  ├─ request_permission（转成审批卡片：允许一次/总是/拒绝）
                                      │  └─ session/cancel（用户点“停止”）
                                      ├─ 实时写入 ctx://task/{id}/progress|notes
                                      └─ 结束/超时：生成 task_report 或交回无状态 Runner
```

- **会话生命周期**：`POST /api/v3/tasks/{id}/interactive`（或 gateway `/api/acp/sessions`）创建/恢复一个持久 ACP 会话（`session/load` 可续），返回 `session_id` + WebSocket 地址；只有任务所有者/管理员可调用并写审计。
- **输入**：人类每条消息转成 `session/prompt`（同一 session，排队串行）；如果 Worker 正在执行上一条 prompt，用户输入进入该 session 的输入队列；支持“停止当前轮”（session/cancel）和“强制结束会话”。
- **输出**：流式 `session/update` 通过 WS 推给界面；IM 侧表现为同一 thread 内的实时进度/回复（Mattermost 卡片原地更新 / 飞书卡片更新 / H5 流式）；`request_permission` 不再是默认自动批准，而是转成审批动作（保持“权限由宿主/人强制”的原则）。
- **与无状态 Runner 的切换**：进入交互模式时，暂停该任务的自动调度（同一任务同一时刻只能一个 runner）；退出交互模式时把会话摘要/决策/产物/未完成项写入任务工作记忆，之后可由后台 Worker `worker.continue` 接管；反之亦然。
- **bridge 需要新增的能力**：
  - 持久连接型 API：`POST /api/acp/sessions`、`POST /api/acp/sessions/{id}/prompt`、`POST /api/acp/sessions/{id}/cancel`、`GET/WS /api/acp/sessions/{id}/events`；权限请求不自动批准时挂起等待 `POST .../permission`；
  - 现有 `/api/acp/runs` 一次性 API 保留给后台任务；`session/cancel` 在持久会话内发 ACP 通知而非直接杀进程（超时/异常再杀）。
- **风险**：这是“交互式 Copilot/Session”形态，成本高（长连接、并发会话、权限开放），且 worker 不再无状态；因此只作为特定任务/排障/专家接管入口，不作为默认 IM 处理模型。参考官方原型 `Main Session 只路由 + Executor Session 执行` 的思路，交互模式本质是“人暂时坐进 Executor Session”。

### 6.4 什么情况下值得做 C

- 需要人机配对完成复杂调试/探索（探索步骤不可预知，计划/任务拆分失效）；
- Worker 卡住需要人实时接管看日志、改方向、批权限；
- 客服/专家工作台需要实时看 Worker 每一步并随时插话；
- 反之：普通“提需求 → 等交付物”的异步任务不需要 C，B 的 Inbox + 只读 live 已足够，保持无状态的可替换/可重放优势。

## 7. 多个活跃任务时，“加一个风险章节”到底加到哪？

场景：群里同时有 task A（周报，运行中）和 task B（PPT，运行中），用户只说“加一个风险章节”，没有说加到哪个任务。**原则：能确定就确定，不能确定就一次问清，绝不静默猜。**

### 7.1 消歧优先级（确定性越强越优先）

```text
1. 线程/回复/引用/按钮：
   - 在 task A 的 thread / 卡片 thread 内回复 → task A
   - 点的是 task B 的“加需求”按钮 / reply 引用了 B 的消息 → task B
2. 显式目标：
   - 文本含“周报”“PPT”等能唯一匹配 task title/aliases → 对应 task
   - 含 task_id / 产物名 / @对应数字员工 → 对应 task
3. 待回答的澄清（pending clarification）：
   - 上一条系统问过“周报还是 PPT？”，用户回复“周报”/点了按钮 → 对应 task（确定性映射，不再调 LLM）
4. 用户粘性（sticky last_task）：
   - 同一 (conversation_id, sender_id) 最近一次明确指向/查询的任务是 A（例如上一句刚问“周报进度如何”），
     且未超过 TTL（默认 15–30 分钟），且这条消息是修改类指令（加/改/删/补充）而不是明显新任务
     → 绑定 A
5. 候选唯一：
   - 当前活跃/最近相关任务只有一个（例如 B 已完成归档/已取消，或 B 不匹配消息中的对象词） → 绑定它
6. Router 语义判断（仅当以上都不能确定时）：
   - 把 active_tasks 摘要 + 最近 2–3 轮消息 + 用户粘性 task 给 Router；
   - Router 只返回 followup(task_id) 或 clarify(candidates)，不允许“猜一个”；
   - 若多个候选都合理（周报和 PPT 都可以有“风险章节”）→ 必须 clarify，语义匹配不用于强行选一个
7. “两个都加 / 都改 / 两个都要” → 扇出到两个候选 task（各自 Inbox）
```

### 7.2 澄清卡片（结构化、一次问清）

不要反问一句自然语言让用户再打一遍；直接给可点击选项：

```text
你想在哪个任务里加“风险章节”？
[ 周报（task A · 运行中 60%） ]  [ PPT（task B · 运行中 20%） ]  [ 两个都加 ]
```

- 实现：Router `clarify` 返回 `{reason: "ambiguous_target", candidates:[{task_id,title,state,brief}], pending_text:"加一个风险章节"}`；Mattermost interactive buttons / 飞书卡片按钮 / H5 / 演示台按钮；
- 用户点击/回复“周报” → 确定性解析 task A → 写入 A 的 Inbox（`instruction`）→ 回执“已加到周报任务” → 更新 sticky task A；
- 点“两个都加” → 给 A、B 各写一条 Inbox；
- pending clarification 有 TTL（如 10 分钟）；期间用户发新任务/无关消息 → 丢弃 pending，不进旧任务；
- 用户回复“周报”或“第一个”等短答，只要 pending 存在，优先按 pending 解析，不再调用 Router。

### 7.3 用户粘性（sticky）的更新与边界

- 状态存在任务绑定存储：`(conversation_id, sender_id) -> { last_task_id, last_task_at }`；
- 任何消息明确指向/查询/修改某 task（线程回复、显式目标、按钮、status_query、followup）后更新；
- 新建任务会更新该用户的 sticky 到新任务（避免“刚说写周报，又说加风险章节”被误绑到旧 PPT），但显式线程回复仍按线程优先；
- TTL 过期后不再默认绑定，退回 Router/clarify；
- 群聊按**用户**独立 sticky，不是整个群共享：甲刚问过周报，乙说“加风险章节”时乙的 sticky 为空 → 乙会被问清，而不是跟甲的周报走。

### 7.4 例子

| 上下文 | 用户说 | 判定 |
|---|---|---|
| 在 task A（周报）thread 内 | 加一个风险章节 | 直接 task A（线程优先，不调 Router） |
| 群里平铺，上一句（同一用户）刚问“周报进度如何” | 加一个风险章节 | sticky = A（周报）→ task A；回执中注明“已加到周报任务” |
| 群里平铺，没有上文，A/B 都在运行 | 加一个风险章节 | 两个都合理 → clarify 卡片给 [周报][PPT][两个都加] |
| 群里平铺，B（PPT）已取消/完成归档 | 加一个风险章节 | 只剩 A 活跃 → task A（候选唯一） |
| 群里平铺 | “PPT 加一个风险章节” | 显式目标 → task B，不调 Router |
| 群里平铺，pending 在问 A/B | 用户点 [周报] | pending 解析 → task A，不再调 Router |
| 群里平铺，甲刚问周报，乙说“加一个风险章节” | 乙无 sticky、A/B 都可能 | clarify（按乙的视角提问），不跟甲走 |
