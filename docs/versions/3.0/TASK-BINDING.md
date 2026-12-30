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
