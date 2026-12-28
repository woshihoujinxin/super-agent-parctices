# 007 架构

本文是实现层面的开发者指南。它把从 [001 领域模型](001-domain.md) 到 [006 部署](006-deployment.md) 中的概念映射到类、接口与文件。请先阅读运行时与引擎，再把模块表和测试表当作代码索引。

## 核心类与粘合层

核心类以小接口封装领域概念与外部边界。粘合层将工具参数、HTTP 请求、来源负载（payload）与 DeepSeek Harness 事件转换为对这些类的调用，再把结果转换成卡片、视图与消息。

```mermaid
flowchart TB
  plugins[Source plugins] -->|SourceContext| engine
  tools[Session tools] --> engine
  http[Management routes] --> engine
  engine[Engine] -->|Repositories| store[Store]
  engine -->|Policy| policy[Policy]
  engine -->|SourceScope| registry[SourceRegistry]
  engine -->|Assessor| assessor[MasterAssessor]
  engine -->|Executor| executor[DshExecutor]
  assessor -->|decide| engine
  engine -->|Outbox| outbox[Outbox]
  executor -->|assignmentStarted, inputsDelivered, report| engine
  settings[Settings] -->|policyChanged| engine
  assessor & executor & sessions[Sessions] & outbox -->|enqueue| effects[Effects]
  effects --> store
```

`Runtime`（`src/app/runtime.ts`）构建应用、提供依赖，并掌管启动与关闭。`Engine` 构建自己的内部部件。执行器与评估器会回调引擎，因此运行时为它们提供 getter，而不要求按循环顺序构造。

### 运行时（Runtime）

`Runtime` 是组合根；它不包含任何领域规则。其构造函数锁定状态目录、打开 Store 并构建每个组件。若构建失败，它会关闭 Store 并释放锁。

启动时注册管理路由并运行设置流程（Setup）。设置流程完成后，它会安装会话与执行器钩子、确保主会话存在、启动策略同步、恢复被中断的分派，并启动巡检与副作用。`ready` 标志启动完成。

关闭时取消回合，等待巡检、副作用与代理结束，恢复进程环境，关闭 Store 并释放锁。来源插件通过窄接口 `SourceHost` 将运行时作为 `orchestrator` 服务注入。

| 部件 | 模块 | 职责 |
| --- | --- | --- |
| 设置流程（Setup） | `src/app/setup.ts` | 按工作者 shell 运行的方式探测各 CLI，以解析仓库与账号，写入并应用工作者的环境与命令垫片，并保留设置流程发现的问题；Settings 通过它检查变更后的账号，并通过它重启，重启会再次运行设置流程 |
| 巡检（Passes） | `src/app/passes.ts` | 每次只运行一个巡检，每两秒以及在任何命令要求时运行：先处理到期的副作用，再调用 `Engine.evaluateDue`；来源的触发器经由它到达引擎 |
| 发件箱（Outbox） | `src/app/outbox.ts` | 引擎的 `Outbox` 端口，也是回执的唯一写入者：`send` 在一个事务中保存消息的回执并将其 `reply` 副作用入队，该副作用的处理程序通过 `SourceRegistry.send` 发送；当来源关闭时消息等待，当对话已不存在或未被监听时消息被丢弃 |
| 通知（Notices） | `src/app/notices.ts` | 将领域事件与工作者活动转换为主会话消息。`eventNotice` 处理领域通知；`reportRelay` 立即转发问题、将普通进度保留在其工单上，并转发其他报告；`followupRelay` 列出拥有人工跟进的工单。在回合期间到达的转发会在该回合的下一个步骤，通过 DeepSeek Harness 收件箱一并送达 |

### 引擎（Engine）

`Engine`（`src/core/engine.ts`）是触发器、线程、决策、工单与分派的唯一写入者。它从 `src/core/ports.ts` 接收这些端口：`Repositories`、当前策略 getter、`SourceScope`、`Assessor`、`Executor` 与 `Outbox`。可选依赖为 `prepareTicket`、`now` 与 `emit`。

引擎的所有方法都是同步的。每条命令在一个事务中修改其聚合。`evaluateDue` 为它更改的每个评估或工单使用单独的事务。端口在事务内将外部工作入队；适配器在提交后执行。无效请求抛出 `UserError`。

引擎暴露一个入口并委派给五个内部部件。它掌管每条命令的事务。跨部件的命令（如 `attach`、`evaluateDue` 与 `policyChanged`）按顺序调用这些部件。

每个部件都继承 `EnginePart`（`src/core/part.ts`），后者提供选项与共享读取。部件之间的依赖单向流动：

| 部件 | 职责 | 依赖 |
| --- | --- | --- |
| `Intake` | 来源的触发器：连同其处置存储一次，记录在其线程及其关联关系上，扇出到已订阅的工单，并且除非它是到达某个工单的个人消息，否则在其主线程上排队等待评估 | Tickets |
| `Evals` | 线程的评估：分批、闸门的强度、行为者与依据（含赋予它们该强度的触发器 `primary`）、截止时间（从候选送达起算，并随暂停顺延）、过期评估的重新入队、候选、重放与交回、策略变更时的重新入队，以及每次评估最终得出的决策：接受、停止、忽略或不可用 | Tickets |
| `Tickets` | 工单生命周期：由接受创建工单及其授权令、订阅与首个分派，它跟踪的线程及其关闭（`followsDone`）、挂接的线程与为上下文而跟踪的线程、输入与备注、恢复及恢复所拒绝的消息、重试、重启、停止与结束、它放弃的订阅，以及策略变更通知给受影响的工单 | Replies |
| `Assignments` | 执行器及其工作者报告的内容：分派已开始、输入已到达或未能到达、重启中断了分派，以及工作者报告及其向人提出的问题 | Tickets、Replies |
| `Replies` | 通过 `Outbox` 的通道写入：确认、答复、结果与关注消息，各自遵循允许它的规则 | 无 |

命令使用祈使式名称（如 `stopTicket`）；适配器报告的事实使用过去式名称（如 `assignmentStarted`）。查询 `candidate` 使用名词。

调用方只会收到其角色对应的引擎 `Pick`：`EngineForSources`、`EngineForMainSession`、`EngineForPeople`、`EngineForSettings` 或 `EngineForExecutor`。

| 角色 | 方法 | 效果 |
| --- | --- | --- |
| Sources | `receive(trigger)` | 只存储一次触发器，并回答 `stored`、`duplicate`，或在没有来源接收它时回答 `filtered`；把它扇出到订阅了其线程的工单，其中个人消息会立即恢复已结束的工单（除非处理已暂停），并在其主线程上排队等待评估，除非它是到达了某个工单的个人消息，那样它仍归该工单处理 |
| Sources | `bindThread(ticketId, thread, own)` | 让一个打开的工单跟踪该来源的某个线程（例如拉取请求的线程），若该工单开启了它则 `own` 为真；已关闭的线程再次绑定时重新打开。结束工单的是线程的关闭，而非 `ready` 报告 |
| Sources | `threadClosed(thread, outcome, at)` | 一个线程已关闭：每个跟踪它的打开工单记录此次关闭，并在它已处理完所跟踪的线程时（`followsDone`：它开启的线程都不再打开，或者若它未开启任何线程，则它跟踪的每个线程都已关闭）结束。它以这些关闭中最近一次的结果结束为 `merged` 或 `closed`，除非关闭后有工作恢复且尚未报告 `ready`，或其执行器在其最近一次非 `progress` 报告或最近一个回合结束之后，通过确认或答复，接手了它判定为后续跟进的人工作；此时 `dropped` 报告会按关闭时的结果结束它 |
| Main Session | `candidate(triggerId)` | 持有某个触发器的评估，按评估器所见的样子 |
| Main Session | `candidateDelivered(evalId)` | 该评估的候选已到达主会话：其截止时间从此刻起算 |
| Main Session | `decide(triggerId, outcome)` | 记录评估决策，或针对明确请求的直接决策。接受会原子地创建工单、授权令、分派、订阅与确认。从其卡片上忽略的推断候选会先记录 `ignoredFromCard`，再记录所提供的理由。当 `followupOwners` 仍拥有人工跟进时，只允许停止 |
| Main Session | `attach(ticketId, triggerId, note?)` | 将触发器路由到它所指向的工单，其执行器随后将其作为跟进进行决策，并结束持有该触发器的评估，该评估的其他触发器则等待新的评估；已结束的工单立即按其授权令恢复，除非处理已暂停。执行器仍在决策的跟进会被拒绝，路由回交回它的那个工单的跟进也会被拒绝 |
| Main Session | `requestStatus(ticketId)` | 向正在等待的执行器会话询问状态，并回答是否已询问 |
| Main Session | `note(ticketId, text)` | 以文本输入的形式，将来自其他工作的一项事实交给工单的执行器，这不授予任何权限 |
| Main Session, Executor | `reply(request)` | 为消息目的所指定的通道将消息入队：`acknowledgement`、`answer`、`result` 或 `attention` |
| People | `stopTicket(ticketId, reason?)` | 人的停止操作，会撤回授权令 |
| People | `retryTicket(ticketId)` | 结束工单中停滞的分派（该工单在 `failed` 或 `blocked` 报告后等待人处理，或其输入送达失败（`canRetry`）），并启动新的分派 |
| People | `reevaluate(triggerId)` | 将已存储的触发器排队等待新的评估 |
| People | `unsubscribe(thread)` | 放弃某线程上的所有订阅，跟踪它的工单不再跟踪它；每个工单继续决策其在该线程上收到的跟进 |
| People | `dismiss(decisionId)` | 消除 `unavailable` 决策所显示的问题，该问题由该决策记录 |
| Executor | `assignmentStarted(ticketId, assignmentId)` | 分派正在运行；其等待中的输入被发出 |
| Executor | `inputsDelivered(ticketId, assignmentId, inputIds)` | 输入已到达分派的执行器会话，在那里每个输入等待某个步骤来取用 |
| Executor | `inputsRead(ticketId, inputIds)` | 执行器会话已将携带这些输入的消息纳入其历史（`user/message` 会话事件），模型由此获得它们；此前认领了它们但在之后被取消或失败的那个步骤不算。只有在随后有报告或回合结束时（重启之后也一样）才计为已读，且工单结束也不会让它被忽略；在记录读取之前送达的输入，只要在其送达后有报告或回合结束，也计为已读 |
| Executor | `turnEnded(ticketId, assignmentId)` | 执行器会话的一个回合结束，报告之后也会发生，时机是其后不再有后台运行，或它正交给人工处理。某步骤此前取用的内容即视为已读（`inputsRead`） |
| Executor | `deliveryFailed(ticketId, assignmentId, error)` | 输入送达失败；工单会显示这一点，直到某次送达成功、新分派启动或工单结束 |
| Executor | `report(ticketId, report)` | 记录报告及其向人提出的问题；`dropped` 结束工单，`ready` 完成不跟踪任何线程的工单，并按其跟踪线程的结束方式结束一个已完成这些线程的工单 |
| Executor | `markUnrelated(ticketId, thread, reason)` | 仅放弃该工单对某个它认定不相关的已挂接线程的订阅，并将该工单所决策的该线程上的跟进连同理由交回 |
| Executor | `followForContext(ticketId, thread)` | 将打开的工单订阅到相关线程以获取上下文：其消息会到达工单，但不会赋予工单跟进强度，也不会恢复它 |
| Executor | `handback(ticketId, triggerId, reason)` | 记录工单交回一个到达它的触发器，理由为其候选所携带的理由，并在没有其他工单决策它时（如果此前由本工单决策）将它排队等待新的评估；它回答是否已入队。每个工单对每个触发器只交回一次，并保留其订阅 |
| Executor | `assignmentInterrupted(ticketId, assignmentId)` | 宿主机停止时正在运行的分派：工作中被中断的分派，或其最近一次报告后收到输入的分派，会带着一条恢复备注以及送达给它但执行器会话未取用的输入重新启动，如同重试；此后已报告过的分派则保留其会话。DshExecutor 在启动时（`resume`）报告每个这样的分派，最早的工单优先，并重新排队那些处于等待的启动 |
| Passes | `evaluateDue()` | 除非处理已暂停：为排队触发器等待中的线程启动评估，每个线程一个评估，并将期间排队的触发器作为一个批次；将超过截止时间的评估的触发器再次排队，连续两次，第三次时将其记录为 `unavailable`；并在授权令仍然有效时，恢复暂停期间被个人消息到达的已结束工单。候选尚未到达主会话的评估不会过期。处理暂停期间，没有评估会过期；处理恢复后，每个截止时间顺延暂停的时长 |
| Settings | `policyChanged(from, to, effects)` | 告知每个活跃工单该变更如何影响它（`src/policy.ts` 中的 `policyEffects`：它被接受时所依据的规则已更改或不再适用、其请求方不得再发起工作，或不再接受主动工作），并按新版本重启进行中的评估 |

引擎将分批、授权、扇出、恢复与关注生命周期规则保持为私有。几个共享谓词使这些规则保持一致：

- `waitsForPerson`（`src/core/model.ts`）：最近一次分派报告了 `blocked` 或 `failed`，且此后没有人工消息到达。此条件成立期间，自动输入与失败的启动保持搁置。
- `followupOwners`：仍对在其自身线程上收到的人工跟进负责的工单。工单可以是活跃的，也可以是没有被人工停止、正在等待恢复的已结束工单。交回该消息即终止该归属。
- `settled`：决策已解决该请求；停止、不可用、已路由以及拒绝停止的决策不计入。
- `ticketStage`（`src/core/stage.ts`）：实现 [003 执行](003-execution.md) 中的阶段表。

工单结束时，未读的跟进会回到评估，除非另有工单仍拥有它们，或另有处置已解决它们。已确认、已答复和已交回的消息被排除在外。对于没有确认处置的旧记录，由发件箱回执提供该事实。最终报告也涵盖分派开始时所等待的消息，包括恢复该分派的那条消息。停止工单的那条消息不会被自动重新评估。

变更之后，引擎发出 `src/core/ports.ts` 中 `DomainEvents` 定义的事件：

`trigger.received`、`eval.started`、`decision.recorded`、`ticket.created`、`ticket.resumed`、`ticket.ended`、`assignment.started`、`assignment.ended`、`thread.subscribed`、`thread.unsubscribed`、`trigger.requeued` 或 `policy.changed`。

运行时将 `ticket.ended`、`trigger.requeued` 与 `thread.unsubscribed` 转换为通知。送达工单的人工 `trigger.received` 成为跟进转发。工单以 merged 或 closed 结束时，`pullEndNotices` 使用稳定 id 发送一条聊天通知。其他事件目前没有消费者。

### 模型

`src/core/model.ts` 存放领域类型，`src/core/stage.ts` 存放工单阶段。决策以 `reason` 记录原因，即 `Reason` 的列表（`src/core/reasons.ts`）：每个 `Reason` 是一个 `code` 及其 `values`，且对于批次中的某个触发器，还包含其 `triggerId`。

核心的代码（如 `timeout`、`policyChanged`、`routed` 与 `startedTicket`）定义在 `REASONS` 中，带有代理通过 `reasonText` 阅读的英文；闸门或来源作用域给出自己的代码，例如 `not_a_member`；`said` 则承载评估器或人所写的文字。面板用 `reason.<code>` 为每个代码措辞，来源过滤掉的触发器也以同样方式记录该来源的代码。

工单对每项事实只保留一次。只要它没有 `ended` 就是打开的，`ended` 记录它何时、由谁、为何以及以何种结果结束；它最后所说的内容是最近一次分派报告（`latestReport`）；其执行器会话以它命名（`src/executor/dsh.ts` 中的 `workerSessionId`）。

其字段是有类型的：`origin`，即赋予其评估批次强度并且属于该批次的可准入触发器（`triggerId`、`triggerIds`）；`execution`，执行器所选的内容（`name`、`directory` 与 `assignment`）；`delivery`，最近一次失败的输入送达（`error`、`at`），直到某次送达成功、新分派启动或工单结束；`follows`，来源使它跟踪的线程，每个为 `{thread, own, closed?}`：工单开启了它则 `own` 为真，一旦关闭则含 `at` 与 `outcome`。只有 Tickets 写入 `follows`；GitHub 来源通过 `pullsOf` 与 `pullOf` 读取其拉取请求（`src/sources/github-pull.ts`）。

携带触发器的输入会记录是否由人撰写，`waitsForPerson` 会读取该信息。线程还在 `context` 中列出仅为了上下文而跟踪它的已订阅工单，并在 `expired` 中统计其排队触发器的评估连续过期的次数；评估则记录其 `primary` 触发器以及其候选何时 `delivered`。

触发器的处置记录它通过扇出或挂接到达的工单、人的重新入队、每个交回它的工单及其理由，以及每个其执行器确认或答复过它的工单。

授权令的 `basis`（`MandateBasis`）记录闸门如何准入其触发器。重新校验会读取接收的 `source`、`scope` 与 `row`、所列的 `sender`、匹配的 `rules` 以及 `via`：

| `via` | 准入依据 |
| --- | --- |
| `addressed` | 被允许的发送者向代理发出消息 |
| `followup` | 消息到达了拥有工单的线程 |
| `admission` | 准入表单元格；`observation` 标记推断出的候选 |
| `bot` | 所列机器人产生了推断候选 |

触发器与线程的 `meta` 属于来源。核心不解释它们。

### 策略（Policy）

`src/policy.ts` 定义设置模式、授权与评估规则。`settingsPolicy(settings, scope)` 每次使用都返回一个新的无状态 `Policy`：

- `version`、`paused` 与 `evalTimeoutMs` 描述其当前状态。
- `gate(trigger, thread, tickets)` 返回准入强度与依据。
- `revalidate(mandate)` 检查现有授权令是否仍然有效。
- `admitsInferred(rules)` 仅在自动模式下且存在已启用的匹配规则时允许主动接受。

`assessmentOutcome(assessment, settings, strength)` 将模型的评估转换为引擎结果。它要求为每条已启用规则给出判断、方向已定、存在匹配规则以及意图证据。在自动模式之外，推断出的接受会变成一条“将接受（would accept）”记录。

`policyEffects(tickets, old, now, scope)` 识别一次变更会影响哪些打开工单及影响方式。`Engine.policyChanged` 只通知这些工单。`policyVersion` 对规则、接受模式以及各来源的策略部分（包括机器人列表）做哈希。

### 存储（Store）

`Store`（`src/app/store.ts`）拥有一个 SQLite 数据库。运行时在打开它之前获取目录锁，防止第二个进程迁移或写入同一状态。

其接口按用途分组：

- **领域仓储：** `atomic`，以及 `triggers`、`threads`、`tickets` 与 `decisions`，各自都有 `get`、`save` 与列表查询。带索引的工作集为 `threads.active()`、`tickets.open()`、`tickets.active()` 与 `read.subscribedThreads`。
- **读取查询：** `read` 通过 `threadTriggers`、`triggerStats`、`search` 与 `droppedReplies` 等方法为视图、工具与来源轮询提供服务。这些方法从不写入。
- **来源元数据：** `threads.describe` 与 `threads.patchMeta` 更新来源拥有的线程元数据。
- **设置：** `settings`、`saveSettings`、`blockRevision` 与 `settingsHistory`。设置与提示词使用带编号的 `Versions`（`src/app/versions.ts`）。
- **发件箱回执：** `replyStatus` 与 `receipts`，只由发件箱写入。回执操作有 `get`、`waiting`、`behind`、`add`、`settle` 与 `withdraw`。`behind` 检查同一工单与对话的较早消息是否仍在等待且失败少于三次。被撤回的消息以 `channelGone` 或 `channelIgnored` 结清。读取查询通过 `failingReplies`、`droppedReplies` 与 `droppedSince` 暴露失败与丢弃的回复。
- **带类型的键值记录：** `get`、`set`、`delete` 与 `keys`，使用 `KV` 中的条目。

`afterCommit` 只在事务提交后（绝不在回滚后）运行动作。运行时会按存储时的形状读取记录；模式 11 迁移在启动时转换较早的受支持记录。

### 副作用（Effects）

`Effects`（`src/app/effects.ts`）是持久的副作用队列。命令在其事务内调用 `enqueue(kind, key, payload)`；执行只在提交后开始。

每个 kind/key 对只占一行。将同一等待中的键入队会替换其负载，并立即使其到期，而不改变队列顺序。`handle(kind, run, options)` 为每种 kind 注册一个处理程序。它按最旧优先处理到期的行，最多达到并发上限。

失败会以指数退避重试。抛出 `Later` 会延迟工作而不计为失败，例如没有可用工作者槽位时。`start` 在设置流程后开始处理，`drain` 在关闭期间停止处理并保留待处理行，`pending`/`idle` 暴露队列状态。

| Kind | 处理程序 | 职责 | 立即处理 | 重试 |
| --- | --- | --- | --- | --- |
| `assessment` | MasterAssessor | 将评估的候选卡片引导进主会话的回合，然后告知引擎其已送达，从而启动评估的截止计时 | 4，暂停时为 0 | 2 秒起，倍增至 60 秒 |
| `launch` | DshExecutor | 启动待处理的分派：准备命令、执行器会话、分派消息 | 空闲的工作者槽位数，暂停时为 0 | 模型提供方或网络的暂时性失败在 5 秒后重试，倍增至 300 秒，共三次；任何其他失败以及准备命令失败都会使工单失败。被暂停或工作者槽位已满而搁置的分派在 5 秒后重试 |
| `delivery` | DshExecutor | 按顺序将工单等待中的输入交给正在运行的分派 | 4，暂停时为 0 | 2 秒起，倍增至 60 秒；等待工作者槽位的在 2 秒后重试 |
| `relay` | Sessions | 将工作者的报告或问题，或人的跟进，引导进主会话的回合 | 1，按队列顺序 | 2 秒起，倍增至 60 秒 |
| `notice` | Sessions | 向主会话注入通知而不唤醒它 | 1，按队列顺序 | 2 秒起，倍增至 60 秒 |
| `reply` | Outbox | 在其工单发往该对话的较早消息尚未失败三次之前，通过来源为通道发送消息；撤回消息会取消它 | 1，暂停时为 0 | 5 秒起，倍增至 300 秒；来源关闭或排在某条较早消息之后的在 5 秒后重试 |

每种 kind 在其名称下都有一个健康条目。当其某一副作用连续失败三次时，它报告错误，但 `delivery` 除外，其失败改在其工单上显示。转发保持其顺序，通知也是如此；失败的一个会阻挡其后同类的项。

### 来源（Sources）

来源通过 `src/sources/kind.ts` 中定义的 `SourceKind` 扩展宿主机。一个 kind 声明其身份、标题、描述、配置 `schema` 与 `fields`、派生 `facts` 以及 `health` 条目。可选行为包括 `scope`、`channel`（`allowed`、`send`、`link`）、`threadContext`、`find`、`policy`、`environment` 与 `refreshLabels`。

`SourceRegistry`（`registry.ts`）拥有已注册的 kind 与已存储的实例，并实现引擎的 `SourceScope`。注册会在 `HealthBoard` 上认领健康条目；重复认领与保留的 `sync:` 名称会被拒绝。`SourceContext` 只通过其注册所认领的条目写入，因此注销后的报告不起作用。

注册表的配置方法包括 `kind`、`instances`、`instance`、`validate`、`validatePolicy`、`policyPart`、`channelAllowed`、`declarations`、`environments`、`find` 与 `scope`。`find` 询问每个支持搜索的 kind。

通用代码通过注册表访问来源行为。`send(message, commands)` 调用 kind 的通道，并返回 `sent`、`gone`，或在该 kind 未安装时返回 `waiting`。`link` 解析其通道链接。`threadContext` 将 kind 的读取器与其配置配对，若该 kind 没有读取器则返回空。无效的已存储配置会禁用该实例。

插件接收 `SourceHost`：注册表与 `context(kind)`。kind 本身使用更窄的 `SourceContext`，由 `src/app/source-context.ts` 中的 `sourceContextOf` 构建。

该上下文提供部署与命令、设置流程就绪状态（`ready`、`configured`、`problem`）、配置、`receive`、`atomic` 以及带类型的 `state`。它还暴露线程读取与元数据写入、工单读取与绑定/关闭命令、触发器读取、通过发件箱的 `notify`，以及针对已声明健康条目的 `report`。

### DshExecutor

`DshExecutor`（`src/executor/dsh.ts`）为每个工单提供一个会话与一个目录。`start` 与 `deliver` 将 `launch` 与 `delivery` 副作用入队。`stop` 通过 `Store.afterCommit` 取消回合，因此回滚的结束不会停止工作者。

`prepare(ticket, outcome)` 提供引擎的 `prepareTicket` 钩子：短名称、目录与 `ticketExecution` 分派文本。`workerSessionId(ticket.id)` 派生会话 id。

`WorkerSlots` 在启动或唤醒空闲工作者的送达之前预留容量。人工消息可以使用超出 `maxWorkers` 的一个槽位，唤醒优先于启动。`activeCount` 为面板提供负载数据。

暂时性的提供方与网络失败会重试三次。启动使用副作用退避；失败的回合在 15、30 与 60 秒后收到续接消息。`inputMessage` 根据当前工单状态渲染每个输入，`mandateInstructions` 添加针对推断工作的匹配规则限制。

`install` 订阅会话事件；`dispose` 取消订阅。回合结束通常报告 waiting，但就绪之后或需要人工操作时除外。错误报告 failed。启动时，`resume` 通过 `assignmentInterrupted` 报告被中断的分派，并重新排队那些不等待人的待处理启动，最早的工单优先。

### MasterAssessor

`MasterAssessor`（`src/app/assessment.ts`）让主会话评估主动候选。`request` 将评估副作用入队；`release` 在其评估结束时丢弃缓存状态。

其 `context`、`read` 与 `decide` 方法服务于 `orchestrator_eval`、`orchestrator_eval_read` 与 `orchestrator_eval_decide`。它们通过 `SourceRegistry.threadContext` 提供有界的线程上下文、仓储上下文以及决策提交。没有上下文读取器的 kind 只提供触发器与批次。

`assessmentOutcome` 为 `Engine.decide` 转换模型的回答。评估会再次根据当前策略检查推断出的接受。

### 设置（Settings）

`Settings`（`src/app/settings.ts`）读写带修订号的设置块。`current` 与 `view` 读取它们；`save(block, value, revision, origin)` 校验一次保存；`pause(paused, origin)` 更改单独的 `paused` 设置。

每次保存都声明其来源：`panel`、`tool` 或 `sync`。只有 `panel` 能更改执行环境或 `SETUP_FIELDS`（`src/deployment.ts`）中列出的字段。

策略版本变更会计算 `policyEffects`，记录通知了哪些工单，并调用 `Engine.policyChanged`。`syncable` 与 `sync(id)` 刷新来源的策略部分。`refreshLabels(id)` 刷新显示名称。

### 提示词（Prompts）

`Prompts`（`src/app/prompts.ts`）将配置存储为 `Versions`。`current`、`version` 与 `history` 读取它们；`validate`、`preview` 与 `save(value, baseRevision, source)` 检查并保存它们。`compose` 与 `skills` 构建会话文本。

`builtInParts` 列出可覆盖键、角色、默认文本与必需的模板占位符。每个覆盖存储团队的 `text` 与一个 `base`：其原始默认值的 `builtInBase` 键。保存会把该默认值保留在 `KV.prompts.builtIn` 下。`defaultChanged` 随后报告已更改的默认值、可用时它们的旧文本，以及已移除的部件。

校验会从已保存的覆盖继承省略的 base，丢弃已保存数据中已移除的部件，并拒绝空白文本或其他未知键。这使保存工具能够对它读取的配置进行往返保存。`environmentSection` 与 `policySection` 仅使用自有键，替换模板值一次。不带覆盖的配置使用默认值。

### 会话（Sessions）

`Sessions`（`src/app/sessions.ts`）为两种角色管理 DeepSeek Harness 会话。`ensure` 使用其角色的模型创建会话。`install` 跟踪代理事件，并为受管会话注册提示词、技能与工具。

`prompt` 每个请求 id 只送达一次。`relay` 与 `notify` 将主会话消息入队，由 `relay` 与 `notice` 副作用处理。`src/app/notices.ts` 定义它们的内容；`delivery` 检查消息是否到达。

每个模型请求将会话绑定到当前提示词修订版。它使用过的修订版会被持久存储：`promptVersion` 标识活动的那一个，`mayRead` 限制工作者可以检查哪些版本。每个代理的注册都记录在一个 map 中。

`status` 与 `promptVersion` 为提示词页面服务。保存通过 `Prompts.save` 进行并通知主会话。`modelRetry` 暴露模型预算重试状态。

### 粘合层（Glue）

| 粘合 | 转换内容 |
| --- | --- |
| `src/app/runtime.ts` | 组合根：用各部件所使用的接口构建部件，注册路由与来源宿主，并启动和停止 dsh-superagent |
| `src/app/notices.ts` | 将领域事件与工作者报告转换为主会话的通知与转发 |
| `src/app/tools/main.ts`、`src/app/tools/executor.ts` | 将主会话与执行器会话的工具参数转换为对核心类的调用，并将结果转换为卡片 |
| `src/app/http.ts`、`src/app/views/`、`src/app/api.ts` | 将 HTTP 请求转换为调用，将 Store 读取转换为面板的视图；`api.ts` 为面板定义每条路由的类型 |
| `src/app/resources.ts`、`src/app/links.ts`、`src/app/cards.ts` | 将资源名称转换为读取，将来源消息转换为链接，将记录转换为给模型用的紧凑卡片 |
| `src/sources/github*.ts`、`src/sources/feishu*.ts`、`src/sources/poll.ts` | 将 GitHub 与飞书负载转换为触发器与线程事实，将消息转换为 CLI 调用 |
| `src/deployment.ts`、`src/setup.ts`、`src/infra/` | 设置流程探测与问题、CLI 传输、代理的进程环境 |

## 依赖规则

- **显式而狭窄的依赖。** 每个类接收一个命名其所用内容的接口，多为其他类的 `Pick` 类型：核心类使用 `ExecutorHost`、`AssessorHost`、`SessionsHost`、`SettingsHost`、`SetupHost`、`PassesHost` 与 `OutboxHost`，粘合层使用 `HttpHost`、`MainToolsHost`、`ExecutorToolsHost`、`ResourceHost`、`LinkHost` 与 `SourceContextDeps`，并以调用它的角色的 `Pick` 形式使用引擎。运行时只通过这些接口传递自身。来源插件注入 `orchestrator` 服务，其类型将其命名为 `SourceHost`：注册表与 `context(kind)`；其 kind 的代码只看到自己的 `SourceContext`。
- **谁可以导入谁。** `src/core` 除 Node 的哈希之外不导入其外部的任何内容，且不做 I/O。`src/sources` 不从 `src/app` 导入任何内容。面板只从宿主侧导入类型，以及 `src/admission.ts`、`src/limits.ts`、`src/setup.ts`、`src/navigation.ts`、`src/sources/host.ts`、`src/core/errors.ts`、`src/core/reasons.ts` 中的普通值与 `src/app/api.ts` 的过滤器列表。
- **每种状态一个写入者。** 每种状态只有一个写入者，其他方读取它或请求该写入者。

  | 状态 | 写入者 |
  | --- | --- |
  | 触发器、线程、决策、工单、分派 | 引擎 |
  | 来源的读取位置，以及它在其线程上保存的 meta（`label`、`url`、`facts` 及其自有键） | 该来源，通过 `SourceContext` |
  | 设置及其历史 | Settings |
  | 提示词版本 | Prompts |
  | 副作用行 | Effects |
  | 发件箱回执 | 发件箱：引擎的消息与来源的 `notify` 通过其 `send`，其 `reply` 副作用标记它们 |
  | 健康条目 | 在 `HealthBoard` 上认领它的部件（`src/infra/health.ts`），后者拒绝第二次认领：`runtime` 为运行时（巡检通过它报告），`evals` 为每次巡检后的运行时，`models` 为 Sessions，每种副作用 kind 为 Effects，`worker` 为 DshExecutor，某来源 kind 的条目为该 kind 来源的 SourceRegistry，`sync:<id>` 为 Settings |

  来源只通过 `SourceContext.tickets.bindThread` 与 `threadClosed` 更改工单，这两个方法调用引擎。
- **请求与事实。** 请求某事的方法以祈使动词及其对象命名（如 `stopTicket` 或 `bindThread`），并且可能被拒绝；记录适配器所做之事的方法用过去式命名（如 `assignmentStarted` 或 `deliveryFailed`）。每个宿主以其所需角色的类型接收引擎。
- **带类型的字段，来源数据位于来源之下。** 代码读取工单与授权令的带类型字段。来源不在工单上保留任何内容：工单跟踪其哪些线程是其 `follows`，它关于触发器或线程保留的内容位于它们的 `meta` 中。
- **固定的拒绝。** 人或代理可导致的拒绝是来自 `src/core/errors.ts` 中 `USER_ERRORS` 的 `UserError(code, values)`。管理 API 对 `missing` 代码返回 404，其余返回 400，面板用其语言为每个代码措辞。设置流程的问题是 `SetupError` 代码（`src/setup.ts`），固定健康文本是 `HealthCode`（`src/sources/host.ts`），以相同方式措辞。
### 特定于来源的依赖

一些通用模块仍直接引用 GitHub 或飞书：

- 发件箱应用飞书聊天的字数限制。
- `src/app/links.ts` 解析飞书消息链接与 `repliedTo`。它和运行时使用 `feishuSettings` 读取设置。
- `src/app/resources.ts` 读取 `feishu/` 与 `github/` 原始记录；`src/app/cards.ts` 为工单卡片使用 `pullOf`。
- 运行时为 merged 或 closed 的工单发送 `pullEndNotices`。
- 执行器工具使用运行时暴露的 GitHub 上下文，通过 `readPull` 与 `claimPull` 绑定报告的拉取请求。
- MasterAssessor 通过 `readRepositoryPath` 读取仓库文件。
- Sessions 与 Prompts 只为 GitHub 和飞书注册内置技能。迁移转换它们的模式 10 记录。
- 设置流程只探测 GitHub 与飞书账号字段（`SETUP_FIELDS`）。只有这些来源通过 `SourceContext.problem` 接收账号设置问题。


## 模块

| 路径 | 职责 |
| --- | --- |
| `src/index.ts` | 主插件入口：读取机器设置，启动运行时，并向它提供保存来源账号时所用的重启 |
| `src/deployment.ts` | 插件 `Config` 与 `Machine`；`resolveDeployment` 与 `resolveFeishuBot` 从来源设置解析仓库与账号，每个 CLI 都按执行器 shell 的运行方式运行；`SETUP_FIELDS` 列出设置流程读取的来源字段。代码不点名任何人、账号或组织 |
| `src/setup.ts` | 设置流程问题：`SetupError`，带代码、修复位置以及日志、主会话与面板共用的英文文本 |
| `src/policy.ts` | 策略：按块划分的设置模式、策略版本、闸门与授权令重新校验 |
| `src/admission.ts` | 准入表的值、每个单元格的选项与默认值，与面板共享 |
| `src/limits.ts` | 人可设定的值的限制，设置模式据此检查，面板字段据此提供选项 |
| `src/kv.ts` | `KV`：每个 `kv` 记录族及其键、值类型与所有者，以及 Store 与 `SourceContext.state` 接受的 `Key` 与 `Family` 类型 |
| `src/navigation.ts` | 当宿主机目录列出某个 DeepSeek Harness 会话后，从面板打开它 |
| `src/core/model.ts` | 领域类型，包括带类型的工单与 `MandateBasis`，以及 `threadKey`、`ticketOutcome`、`reached`、`followupOwners`、`settled`、`waitsForPerson`、`liveTicket`、`runningAssignment`、`latestAssignment` 与 `latestReport` |
| `src/core/ports.ts` | 端口：`Repositories`、`Policy`、`SourceScope`、`Assessor`、`Executor`、`Outbox`，以及领域事件 |
| `src/core/engine.ts` | 引擎，核心的入口，以及角色接口 `EngineForSources`、`EngineForMainSession`、`EngineForPeople`、`EngineForSettings` 与 `EngineForExecutor` |
| `src/core/part.ts` | `EnginePart`，引擎各部件的基类，以及 `EngineOptions` |
| `src/core/intake.ts` | `Intake`：从来源到其工单的触发器，以及（除非个人消息已到达工单）到评估的触发器 |
| `src/core/evals.ts` | `Evals`：线程的评估及其决策 |
| `src/core/tickets.ts` | `Tickets`：工单生命周期、工单跟踪的线程、订阅与输入 |
| `src/core/assignments.ts` | `Assignments`：执行器的事实及其工作者的报告 |
| `src/core/replies.ts` | `Replies`：引擎的通道写入 |
| `src/core/stage.ts` | `ticketStage` 与 `canRetry`：[003 执行](003-execution.md) 中的工单阶段 |
| `src/core/errors.ts` | `UserError` 与 `USER_ERRORS` |
| `src/core/reasons.ts` | `Reason`、`REASONS` 与 `reasonText`：核心按代码记录决策或搁置触发器的原因 |
| `src/core/ids.ts` | `key`：由其输入派生的 id，相同输入得到相同值 |
| `src/core/memory.ts` | `MemoryRepositories`：内存中按 Store 顺序并带其嵌套回滚的 Store 仓储，用于领域测试 |
| `src/core/index.ts` | 核心的导出 |
| `src/app/runtime.ts` | 运行时，组合根，及其启动与停止 |
| `src/app/setup.ts` | Setup，以及 `setupChanged`：一次保存是否更改了设置流程读取的字段 |
| `src/app/passes.ts` | 巡检（Passes），巡检调度器 |
| `src/app/outbox.ts` | 发件箱：引擎的 `Outbox` 端口、回执以及发送它们的 `reply` 副作用 |
| `src/app/notices.ts` | 主会话的通知与转发：`eventNotice`、`reportRelay`、`resultRelay` 与 `followupRelay` |
| `src/app/store.ts` | Store，以及 `Receipt`（发件箱的一条消息） |
| `src/app/store-read.ts` | `storeReads`：Store 为视图、工具与来源轮询提供的读取查询，从不写入 |
| `src/app/migration.ts` | 模式 11 迁移：从模式 10 一步完成，将每条已存储记录写为其当前形状 |
| `src/app/effects.ts` | Effects |
| `src/app/versions.ts` | `Versions`：将记录保存为带编号快照并带当前指针，用于设置与提示词 |
| `src/app/cache.ts` | `TextCache`：保存在内存中且有大小上限的文本，最先淘汰最近最少使用的 |
| `src/app/settings.ts` | Settings |
| `src/app/settings-history.ts` | `policyHistory`：每个已保存的设置修订版及其相对前一版的变化 |
| `src/app/prompts.ts` | Prompts、`builtInParts`（团队可覆盖的内置部件）与 `promptParts`（角色提示词各节的顺序） |
| `src/app/context.ts` | 内置提示词文本，从 `prompts/` 读取，以及 Sessions 读取的对话记录条目 |
| `src/app/skill-files.ts` | 打包文本：`promptFile`（将文件中每行一句话拼接为段落）与内置技能 |
| `src/app/sessions.ts` | Sessions |
| `src/app/delivery.ts` | `AgentDelivery`：每个请求 id 向 DeepSeek Harness 代理送达一次消息，在恢复的会话中也如此 |
| `src/app/retry-health.ts` | `RetryHealth`：哪些会话正在等待模型预算重试，供 `models` 健康条目使用 |
| `src/app/role-models.ts` | 解析评估与执行器模型，并用其角色的模型初始化新会话 |
| `src/app/assessment.ts` | MasterAssessor、评估模式以及 `orchestrator_eval` 回应的窗口 |
| `src/app/execution-environment.ts` | 执行环境：其变量、工单的值、目录根以及提示词章节的各行，`src/app/prompts.ts` 将其填入模板 |
| `src/app/source-context.ts` | `sourceContextOf`：每个来源 kind 的 `SourceContext` |
| `src/app/links.ts` | `sourceLink`（触发器消息的页面）与 `candidateCard` |
| `src/app/cards.ts` | 给模型用的触发器、工单、线程与决策紧凑卡片，封闭的工单卡片状态集合 `TICKET_STATES`，以及 `textPage` |
| `src/app/resources.ts` | `RESOURCES` 与 `readResource`：`orchestrator_read` 为每个角色读取的内容 |
| `src/app/tools/tool.ts` | `Tool` 类型、`readTool`（两种角色的 `orchestrator_read`）与 `AcknowledgementSchema` |
| `src/app/tools/main.ts` | 主会话的工具 |
| `src/app/tools/executor.ts` | 执行器会话的工具 |
| `src/app/http.ts` | `/orchestrator/api` 路由：同源检查、请求限制，以及每种失败对应一个状态码 |
| `src/app/api.ts` | `Api`，每条路由及其参数、查询、请求体与响应，以及列表的过滤器；它只导入类型，因此面板会打包它 |
| `src/app/views/text.ts` | 视图文本的两种形式：`preview`（单行纯文本）与 `markdown`（不含 HTML）；`plain` 与 `readable` |
| `src/app/views/records.ts` | 视图共享的行：触发器、工单、线程、决策与通道链接，以及 `ownersOf`（按一次请求读取的跟进所有者） |
| `src/app/views/tickets.ts` | 按阶段划分的工单列表、工单页面、授权令依据事实与执行器负载 |
| `src/app/views/threads.ts` | 线程列表、线程时间线、搜索与决策列表 |
| `src/app/views/sources.ts` | 来源状态：每个来源实例的状态、其最近一天的计数，以及当天它过滤和丢弃的内容 |
| `src/app/views/settings.ts` | 设置页面的视图：每个块及其修订版、每个来源及其 kind 表单的设置，以及执行环境 |
| `src/app/views/overview.ts` | 概览：需要人处理的工单、问题、最近一天的流转与执行器负载 |
| `src/executor/dsh.ts` | DshExecutor、`WorkerSlots`、`ticketExecution`、`inputMessage` 与 `mandateInstructions` |
| `src/executor/background.ts` | 工作者在 DeepSeek Harness 中的后台工作，其会话拥有的 shell 作业（`ctx.jobs`）与子代理（`ctx.subagents`）：`runningJobs`、`untilQuiet`、`killJobs`、`collectJobs`、`stopSubagents`、`stopBackground`、`until`，以及 `cancelled`（停止其子代理取消了其回合的工作者） |
| `src/infra/commands.ts` | `Commands`，CLI 传输：`run`；`api` 与 `pages` 限定于已配置仓库并经过校验；以机器人身份运行的 `lark`；`git`。`CliError` 携带命令输出所报告的代码（如 GitHub HTTP 状态），而没有任何输出的命令失败时会带上其结束方式，绝不带上其参数；`validItems` 跳过并统计列表中的格式错误项 |
| `src/infra/environment.ts` | 代理的进程环境：命令垫片、git 配置与凭据助手、`runAsWorker`，以及环境与工单目录的检查 |
| `src/infra/paths.ts` | 包根目录，即打包文件所在位置 |
| `src/infra/text.ts` | 字数统计与聊天消息限制、`fill` 与 `sameName` |
| `src/infra/health.ts` | `HealthBoard`，每个部件的健康条目，各由其唯一写入者认领 |
| `src/sources/kind.ts` | `SourceKind` 协议 |
| `src/sources/registry.ts` | `SourceRegistry` |
| `src/sources/host.ts` | `SourceHost`、`SourceContext`、`Health`、`health` 与固定健康文本 |
| `src/sources/poll.ts` | GitHub 与飞书轮询共用的内容：`POLL_HORIZON_MS`、`polled`、`cursorAt`，以及 `pollThreads`（将失败以 `pollError` 保留在其线程上） |
| `src/sources/github.ts` | GitHub kind 与插件入口，导出为 `./github-watch`：通知的一轮轮询、打开工单的拉取请求及其 CI，以及已订阅的线程 |
| `src/sources/github-trigger.ts` | 将 GitHub 评论、审查、Issue 正文与 CI 变更作为触发器，以及 GitHub 地址 |
| `src/sources/github-pull.ts` | 拉取请求规则：工单跟踪哪些拉取请求（`claimPull`、`observePull`）、它向引擎报告的关闭，以及 `pullEndNotices`（工单以 merged 或 closed 结束时的聊天通知） |
| `src/sources/github-channel.ts` | GitHub 通道：评论与审查线程回复，`sent` 或 `gone` |
| `src/sources/github-read.ts` | CI 快照、仓库读取、`github/` 资源，以及 `githubThreadContext`：按页读取 Issue 或拉取请求的对话 |
| `src/sources/feishu.ts` | 飞书 kind 与插件入口，导出为 `./feishu-watch` |
| `src/sources/feishu-trigger.ts` | 按对实时事件、历史页与话题页统一的规则，将飞书消息作为触发器 |
| `src/sources/feishu-loops.ts` | 飞书循环：事件消费者、历史恢复、聊天名称与已订阅话题的轮询 |
| `src/sources/feishu-channel.ts` | 飞书通道：话题回复，`sent` 或 `gone` |
| `src/sources/feishu-read.ts` | 对触发器消息及其根消息、父消息与话题的 `feishu/` 读取，以及 `feishuThreadContext`（将其连同图片提供给评估） |
| `src/sources/admission-context.ts` | 评估起始的有界窗口：通过其 kind 读取的触发器线程首页，以及触发器周围的消息 |
| `src/sources/feishu-image.ts` | 将飞书消息中的图片读取为附件，供评估会话使用 |
| `src/client/index.tsx` | 客户端插件入口：侧边栏条目、主面板以及 DeepSeek Harness 插件管理器中的页面 |
| `src/client/app.tsx` | 面板：页头、搜索、术语表、标签页与当前路由的页面 |
| `src/client/provider.tsx` | 每个页面从其宿主读取的内容：文案、调用、导航、通知、状态轮询，以及 `restart`（在 dsh-superagent 重启期间快速读取状态） |
| `src/client/api.ts` | 管理 API 的调用与轮询，由 `src/app/api.ts` 定义类型，以及评估状态的决策过滤器 |
| `src/client/route.ts` | 标签页、设置分组、`parseRoute` 读取的带类型路由，以及记住最后打开设置分组的路由记忆 |
| `src/client/overview.tsx` | 概览 |
| `src/client/source.tsx`, `trigger.tsx`, `eval.tsx`, `execution.tsx` | 每个阶段一个文件：其状态，以及（若有的）其设置 |
| `src/client/thread.tsx`, `ticket.tsx` | 记录页面：带时间线的线程，以及带授权、输入与分派的工单 |
| `src/client/settings.tsx` | 设置标签页：分组导航与屏幕上的分组 |
| `src/client/settings-kit.tsx` | 设置块的构建模块：各阶段分组共享的设置、`useBlockDraft`、字段（包括来源 kind 的字段）以及保存历史 |
| `src/client/prompts.tsx` | 提示词设置：页面拥有它读取的视图，编辑器拥有草稿，编辑、完整提示词与历史标签页由此渲染；内置部件的编辑器显示已更改的默认值，并保留或丢弃覆盖 |
| `src/client/prompt-config.ts` | 作为纯函数的、按节划分的提示词配置、团队分节、技能名、内置部件（`part/<key>`，带 `withOverride`）与提示词视图给出的部件标题，以及完整提示词的逐行差异 |
| `src/client/deployment.tsx` | 部署设置，也在 DeepSeek Harness 插件管理器中显示 |
| `src/client/draft.tsx` | 设置草稿：`draftReducer`、它们的状态及其与较新已保存修订版的合并、`saveBarText`（保存栏的文字行）以及保存栏 |
| `src/client/controls.tsx` | DeepSeek Harness 控件的本地副本，遵循其标记、键盘行为与设计令牌，因为打包产物不导入 `@deepseek-ai/dsh-client-ui-primitives`；它们不读取上下文 |
| `src/client/widgets.tsx` | 页面共享的小组件，读取面板上下文：分节、页面标题、加载状态、时间、链接、确认操作、设置流程检查与 Markdown |
| `src/client/rows.tsx` | 页面共享的行：工单、线程与决策，线程的标签，以及连续自动消息的折叠 |
| `src/client/markdown.ts` | 报告与问题中的 Markdown 子集，以及消息中的裸地址，转换为块与行内片段 |
| `src/client/text.ts` | 按 key 取文案，以及领域值、原因、发送者与时间的措辞 |
| `src/client/marks.ts` | 视图所分类状态的标记：工单或线程的阶段、来源状态与决策结果，各表现为一个圆点、图标、色调与标签 |
| `src/client/locales.ts` | 两种语言的全部文案，以及 [001 领域模型](001-domain.md) 的术语表 |
| `src/client/client.css`、`css.d.ts` | 面板的样式表，以文本加载 |

`src/sources/github.ts` 与 `src/sources/feishu.ts` 也是两个来源插件的入口，由 `tsdown.config.ts` 构建，并在 `package.json` 中导出为 `./github-watch` 与 `./feishu-watch`。打包产物的 `cordis.patch.yml` 插入三个插件，其中飞书处于禁用状态。

## 测试

| 测试 | 覆盖内容 |
| --- | --- |
| `tests/core-engine.spec.ts` | 内存仓储上的领域规则：接收、评估、扇出、恢复与停止、被中断的分派、暂停、策略变更、报告与结果、挂接、回复、送达失败与被消除的问题 |
| `tests/stage.spec.ts` | 工单阶段，逐行 |
| `tests/policy.spec.ts` | 来源作用域、闸门、准入表、授权令重新校验、策略版本、设置迁移与评估结果 |
| `tests/registry.spec.ts` | `SourceRegistry`：实例、校验、策略部分、通道与线程上下文 |
| `tests/sources.spec.ts` | `SourceContext` 上的飞书与 GitHub 来源：转换、轮询与读取位置、拉取请求规则、健康 |
| `tests/commands.spec.ts` | 以部署账号执行 CLI 调用、通道的回答，以及限定仓库的 GitHub 调用 |
| `tests/feishu-read.spec.ts`, `tests/github-read.spec.ts` | 飞书与 GitHub 读取 |
| `tests/admission-context.spec.ts`, `tests/feishu-image.spec.ts` | 评估的线程窗口，以及飞书图片读取 |
| `tests/assessment.spec.ts` | MasterAssessor 为每个评估保留什么，以及何时释放 |
| `tests/background.spec.ts` | 等待工作者的 shell 作业与子代理：唤醒它的结束，以及停止的宿主机 |
| `tests/bundle-patch.spec.ts` | 按 DeepSeek Harness 的读取方式读取打包产物的补丁，以及它定义的执行器会话代理预设 |
| `tests/effects.spec.ts` | 副作用队列：合并、限制、带退避的重试、健康与关闭 |
| `tests/passes.spec.ts` | 巡检：一次一个、巡检期间请求的巡检在之后合并为一次运行，以及失败巡检报告的运行时健康 |
| `tests/outbox.spec.ts` | 运行中的 Runtime 上的发件箱：处理暂停或其来源未安装时消息等待 |
| `tests/cache.spec.ts` | `TextCache` |
| `tests/queue.spec.ts` | 运行时通过副作用队列进行的工作，以及较早版本存储了什么 |
| `tests/followups.spec.ts` | 工单线程上的人工跟进：给主会话的通知、处理它的工具、一次爆发的代价；工作者的交回与上下文跟踪，以及主会话的备注 |
| `tests/health.spec.ts` | 每个部件一个健康条目，各自由自己的下一次成功清除 |
| `tests/delivery.spec.ts` | `AgentDelivery` |
| `tests/retry-health.spec.ts`, `tests/role-models.spec.ts` | 模型预算重试，以及两种角色的模型 |
| `tests/runtime.spec.ts` | 模拟 DeepSeek Harness 宿主机上的整个应用，经由工具与 HTTP |
| `tests/tools.spec.ts` | 各会话的工具：`orchestrator_read` 为每个角色读取什么，以及其他主会话工具的形状与检查 |
| `tests/runtime-concurrency.spec.ts` | 重叠的工作：巡检期间的触发器、在送达与启动期间变化的工单 |
| `tests/http.spec.ts` | 同源与回环检查、每种失败的状态、请求体限制、路径参数与查询 |
| `tests/settings.spec.ts` | 与模型或账号检查竞争的设置保存、赶在一次保存之前的策略同步，以及对暂停、同步和块的拒绝 |
| `tests/views.spec.ts` | 管理视图从 Store 派生什么，例如被丢弃消息所属的线程 |
| `tests/timeline.spec.ts` | 线程的页面与按时间再按 id 排列的触发器相邻项，每个已接收触发器的时间都采用同一形式 |
| `tests/migration.spec.ts` | 模式 11 迁移：每条已存储记录均为其当前形状，以及对更早模式的拒绝 |
| `tests/store.spec.ts` | 仓储及其工作集，在 SQLite 中与内存中一致，kv 区域（每个 `KV` 键只在 `src/kv.ts` 与迁移中拼写）、设置历史与查询 |
| `tests/prompts.spec.ts` | 提示词校验、组装与版本 |
| `tests/cards.spec.ts` | 内置文本必须按文件逐个陈述的规则 |
| `tests/model-surface.spec.ts` | 模型读取的一切：工具、提示词、技能与输入，对照工具模式、执行环境与术语表检查，且每个角色有大小预算 |
| `tests/deployment.spec.ts`, `tests/environment.spec.ts`, `tests/index.spec.ts` | 插件配置与设置、代理的进程环境、插件入口 |
| `tests/service-script.spec.ts` | `scripts/dsh-superagent` 对伪造的 `ps`、`tmux` 与 `dsh` |
| `tests/client.spec.tsx`, `tests/navigation.spec.ts`, `tests/controls.spec.tsx` | 客户端插件的注册与轮询、会话导航与路由记忆、本地控件，以及面板的导入（无循环） |
| `tests/panel-overview.spec.tsx`, `panel-source.spec.tsx`, `panel-trigger.spec.tsx`, `panel-eval.spec.tsx`, `panel-execution.spec.tsx` | 面板的每一页，对照按路由作答的伪造管理 API |
| `tests/panel-settings.spec.tsx`, `panel-prompts.spec.tsx`, `panel-deployment.spec.tsx`, `panel-panel.spec.tsx` | 设置分组、草稿与历史、提示词、部署页面，以及面板的搜索、术语表与路由记忆 |
| `tests/draft.spec.ts`, `tests/prompt-config.spec.ts`, `tests/markdown.spec.ts`, `tests/marks.spec.ts` | 草稿状态、合并与保存栏的文字行；按节的提示词配置与逐行差异；Markdown 子集及其链接；视图所分类的每个状态的标记 |
| `tests/locales.spec.ts`, `tests/styles.spec.ts` | 两种语言的文案、样式表 |
| `tests/class-docs.spec.ts` | `src` 中的每个类之前都有 JSDoc 块 |
| `tests/docs.spec.ts` | 编号文档只链接到更早的文档、每个本地链接都可解析、任何文档都没有合并冲突标记，并且本文档的表格列出了每个模块与每个测试 |

`tests/fixtures/` 存放多个测试共享的内容：`host.ts`（模拟的 DeepSeek Harness 宿主机）；`panel-server.ts` 与 `panel.tsx`（伪造的管理 API 与围绕页面的面板）；`deployment.ts`（已解析的部署）；`git.ts`（测试启动的每个 git 的环境，不点名任何仓库）；以及 `async.ts`。

## 持久化

一个 SQLite 文件，`<stateDir>/orchestrator.sqlite`，仅由 Store 打开。

| 表 | 存放 | 写入者 |
| --- | --- | --- |
| `trigger` | 每个触发器，其时间 `at` 采用 `Date#toISOString` 给出的唯一形式，在引擎接收它时设置，因此时间可按文本比较 | 引擎 |
| `disposition` | 每个触发器去了哪里：带来源原因代码的 `filtered`、其评估与决策、其通过扇出或挂接到达的工单、是否被重新入队、交回它的工单及其理由，以及其执行器确认或答复过它的工单 | 引擎 |
| `trigger_thread` | 每个触发器位于哪些线程上，及其时间与是否由人撰写，因此线程的触发器无需扫描每个触发器即可按时间再按 id 顺序读取：线程时间线的一页从 `<at>|<id>` 游标继续，共享同一时间的触发器不会被跳过 | Store，随每个触发器一起 |
| `thread` | 线程：订阅、仅作上下文跟踪它的工单、排队的触发器、进行中的评估、其过期次数与 `meta`；生成列 `active`（在触发器排队或评估运行时置位）与 `subscribed`（工单订阅它时为其来源） | 引擎；来源写入 `meta` |
| `ticket` | 工单及其授权令、来源、执行、分派、通道、输入与它跟踪的线程；生成列 `open`（尚未结束时置位）与 `active`（输入未送达或最近一次分派为 pending 或 running 时置位） | 引擎 |
| `decision` | 决策，按线程 | 引擎 |
| `effect` | 副作用队列：按 kind 与 key，负载、顺序、带最后错误的失败尝试以及到期时间 | Effects；模式 11 迁移会将较早版本为主会话保留的内容入队 |
| `outbox` | 每条发往通道的消息的回执，按 id，含其所属工单及其 `status`（`pending`、`sent` 或 `dropped`），保留它以便同一 id 永不被排队两次；对于被丢弃的消息，还包含何时与为何，表现为生成列 `dropped`、其时间与一个原因代码。等待中的消息有一个 `reply` 副作用，它持有其尝试 | 发件箱 |
| `kv` | 其他所有记录，按键 | 命名它的部件 |

生成列由其行的 JSON 计算得出，在集合之外为空，每个生成列的集合上都有索引，因此巡检只读取活跃的工作。在 Store 打开早于某列的数据库时，该数据库会获得该列。

`KV`（`src/kv.ts`）定义每条键值记录的所有者、键与类型。所有读写者都使用这些条目；只有迁移代码点名较早的键。

| 记录 | 键或内容 |
| --- | --- |
| 模式 | 当前模式版本 |
| 设置版本 | `settings-revision`、`settings-version:<n>`、`settings-block-revision:<block>`；快照包含来源、策略版本与受影响的工单 |
| 提示词版本 | `prompt-revision`、`prompt-version:<n>` |
| 主会话 | `master-id` |
| 会话提示词历史 | `session-prompts:<session id>` |
| 来源状态 | 读取位置（如 `github-cursor:<number>`）、PR CI 指纹与已见飞书话题消息；键以 kind 开头，或以 `thread-` 加线程键开头 |
| 显示名称 | `source-labels:<source id>` |

消除记录存储在其决策上。输入文本在读取时由工单渲染，因此两者都不需要单独的键值记录。

读取缓存使用有界的 `TextCache` 内存实例，重启后丢失。在原始来源记录或提示词预览中分页的会话在重启后必须从偏移 0 重新读取。接收后解析的飞书链接也以同样方式缓存；基于链接的搜索只有在当前进程生命周期内读取过该链接之后才能找到它们。

目前还没有任何东西删除旧记录，因此以下内容会无限增长：`trigger`、`disposition` 与 `decision` 行；已结束的工单及其线程；发件箱的回执；以及 `kv` 中每个已保存的设置修订版与提示词版本、每个会话使用过的提示词修订版，以及各来源按线程与按 Issue 或拉取请求的记录。

`SCHEMA_VERSION` 只增不减。版本较新的数据库拒绝启动；`src/app/migration.ts` 在启动时一次性升级预发布模式 10 的数据库，并拒绝更早的版本。

## 面向模型的接口

### 主会话工具

主会话有 14 个应用工具：

| 用途 | 工具 |
| --- | --- |
| 读取与路由 | `orchestrator_read`, `orchestrator_route` |
| 管理工单 | `orchestrator_ticket_retry`, `orchestrator_ticket_request_status`, `orchestrator_ticket_note` |
| 重新评估 | `orchestrator_trigger_requeue` |
| 评估主动工作 | `orchestrator_eval`, `orchestrator_eval_read`, `orchestrator_eval_decide` |
| 通信与取消订阅 | `orchestrator_reply`, `orchestrator_thread_unsubscribe` |
| 配置 | `orchestrator_settings_save`, `orchestrator_policy_sync`, `orchestrator_prompts_save` |

`orchestrator_route` 接受 1–20 条按顺序排列的决策。每个接受、挂接、停止或忽略都作为单独的引擎命令运行。它还允许直接从卡片上忽略推断候选。`orchestrator_ticket_note` 作为上下文而非权限发送事实。

设置保存选择 `policy`、`eval`、`executor`、`pause` 或 `source`；最后一项还要指定其来源 id。带 `preview: true` 的提示词保存只组装文本而不保存。

主会话还拥有 DeepSeek Harness 的 `skill`、`bash`、`read`、`read_image`、`job_output`、`job_list` 与 `job_kill`。避免读取代码是提示词规则，而不是工具限制。

### 预设与等待限制

新的主会话使用 `dsh-superagent-router`（`ROUTER_PRESET`）。Shell 命令与作业等待在 5 秒后返回。如果 Web UI 在第一个回合之前选择了其他预设，`Sessions` 会恢复此预设，工作者则恢复 `WORKER_PRESET`。

`src/app/sessions.ts` 中的 `noWait` 守卫拒绝在命令位置调用 `sleep` 的主会话 shell 命令、超过 30 秒的 shell `timeoutMs`，以及超过 5 秒的 `job_output` 等待。报告与作业结果会自动到达，因此等待只会延迟进入的候选。

处于 `standard` 的现有主会话也需要为前台命令与作业等待显式设置超时；否则该预设的默认值会分别让步骤停顿 60 秒与 30 秒。宿主通过 `presetForSession` 确定当前预设，回退到会话投影或头字段，若无法读取该值则假定为 `standard`。

### 执行器工具

每个执行器有六个应用工具：

| 工具 | 用途 |
| --- | --- |
| `orchestrator_read` | 读取其自身工单可用的资源 |
| `orchestrator_ack` | 确认一个请求 |
| `orchestrator_report` | 报告进度或结果，并按拉取请求规则绑定拉取请求 |
| `orchestrator_thread_unrelated` | 放弃不相关的已挂接线程，交回其拥有的跟进并告知主会话原因 |
| `orchestrator_thread_follow` | 订阅相关线程以获取上下文并告知主会话 |
| `orchestrator_trigger_handback` | 只交回一次消息，理由由其候选携带 |

如果另一工单仍拥有该消息，或本工单从未拥有过它，交回会返回 `queued: false`。例如，一条机器人消息独立地进入了评估。

工作者预设在 `cordis.patch.yml` 中定义，并通过 `WORKER_PRESET` 选择。`src/app/sessions.ts` 中的 `WORK_TOOLS` 保留可用的文件、搜索、shell、作业、web、技能、待办与子代理工具。工作者不会获得用于向人提问或展示、更改配置档、在工作者槽位之外调度工作、启动其他会话或向其发送消息，或编辑外部文档的工具。工单结束后，工具调用会被拒绝。

### 结果形状与评估上下文

路由结果使用 `{decision?, reason, ticket?}`。`orchestrator_route` 返回 `{results}`，保持条目顺序，并为每个条目添加 `trigger_id` 与 `kind`。无效或被拒绝的条目返回 `refused` 与一个理由，而不会中止批次。

设置与提示词保存返回已保存的配置。策略同步返回来源、允许列表大小，以及 `added` 与 `removed` 名称。

`orchestrator_eval` 返回上下文而非指令。评估指令位于 `runtime/admission`（`prompts/admission.md`），规则位于 `runtime/policy`。其上下文包括：

- 触发器文本，最多 4,000 个字符，以及图片 id 与批次中的其他触发器。
- 最多八个 `related_tickets`（打开的优先）与 `tickets_total`。
- 评估的 `policy_version`。
- 一个线程窗口：前五条消息，以及触发器两侧各五条。消息使用 `{id, from, at, text}`，通常限制为 400 个字符，两侧紧邻的两条为 1,200 个。被截断的消息包含 `chars`；图片引用使用 `images`。
- 其他已加载消息以 50 个字符的 `{id, from, preview}` 占位形式呈现。`orchestrator_eval_read` 按 id 展开它们。

工单卡片使用 `src/app/cards.ts` 中封闭的 `TICKET_STATES` 集合：一个打开的阶段（如 `person/review` 或 `working/queued`），或一个已结束的结果。确认无论通过接受、评估还是 `orchestrator_ack` 提交，都限制为 100 词。

### 读取资源

`src/app/resources.ts` 中的 `RESOURCES` 定义资源，并生成工具的 `resource` 描述。

| 资源 | 内容 |
| --- | --- |
| `tickets`, `triggers`, `threads`, `decisions` | 分页列表，形式为 `{items, next_offset}`；活动列表将最新的放在前面 |
| `decision/<id>` | 一个决策 |
| `thread/<key>` | 标签、工单、最近的决策与一页触发器 |
| `trigger/<id>` | 消息文本、被回复的触发器与相邻消息，不含 CI 运行 |
| `ticket/<id>` | 相关 id、来源批次触发器、线程，以及分派与输入的第一页 |
| 工单子资源 | `/assignments`, `/inputs`, `/assignment`, `/result`, `/report/<assignment id>`, `/transcript`, `/message/<n>`, `/input/<id>` |
| `settings`, `settings/<block>` | 修订版与摘要，或一个可保存的完整块 |
| `prompts`, `prompts/<revision>`, `prompts/current`, `prompts/defaults`, `prompt-preview/<id>` | 提示词配置与组装文本 |
| `models`, `models/<provider>` | 可用模型 |
| `feishu/<trigger id>/…`, `github/…` | 原始来源记录，在来源技能中描述 |

工单线程对仅上下文跟踪标记为 `context`，对来源绑定标记为 `bound`。分派页面最新的在前，并包含报告预览。使用 `next_offset` 继续列表。`/input/<id>` 接受输入的名称或 id。`settings` 完整包含小块，并汇总策略块与来源块。

来源资源包括消息邻域、`github/pulls/<n>/thread/<comment id>` 与 `github/commits/<sha>/checks`。

原始记录的消息以一种紧凑形状读取，`{id, from, at, text, reply_to?, path?, line?, url?}`，而非 GitHub 或飞书记录它们的形状。

执行器会话只读取其自身工单、其线程、到达它或其请求所持有的触发器、它使用过的提示词版本与原始记录，并且其页面省略它无法读取的内容的 id、决策与其他工单。

页面显示的每个 id 都经由这些资源之一读取，因此会话可以从一个对象走到下一个；没有任何东西据此读取的哈希（如评估的 id 或策略版本）不会出现在页面上。

文本页面默认 4,000 个 UTF-16 码元，最多 8,000 个；列表默认 20 项，最多 50 项。

较早版本的名称 `event/`、`task/` 与 `observation/` 仍然可以解析。

### 送达会话的消息

这些消息会被引导进主会话的回合：

| 消息 | 内容 |
| --- | --- |
| 候选 | 批次触发器卡片、线程、`related_tickets`、`tickets_total`、`delivered_to`、Issue/PR 链接引用的工单、`handed_back` 理由与下一步操作 |
| `follow_up` | 一条消息按其执行器所见的样子、`replies_to`、接收的工单，以及“执行器决策它，而主会话只能停止工作”的提醒 |
| `worker_report` | 工单卡片、来源触发器、状态与最多 600 个字符的摘要；被截断时含 `chars` 与读取指针 |
| `worker_attention` | 携带问题的工单卡片 |

其他通知在不唤醒主会话的情况下注入：`ticket_ended`、`settings_saved`、提示词保存、触发器重新入队、被放弃的订阅与上下文跟踪。设置通知会点名块、变更路径与 `read: settings/<block>`。主会话不会为它自己执行的保存、重新入队、取消订阅或挂接收到冗余通知。

工作者以内联方式接收分派与输入。第一条消息包括标题、最多 1,500 个字符的分派文本与来源触发器卡片。输入携带最多 600 个字符的触发器卡片与 `replies_to`，或纯输入文本。读取指针只出现在被截断的内容中。

### 仅面板操作

没有工具用于消除不可用决策、重新运行设置流程、刷新来源显示名称，或将执行器拥有的人工跟进发送到评估。最后一个操作会被 `orchestrator_trigger_requeue` 刻意拒绝。其他面板操作都有等价工具。

大多数内置指令位于 `prompts/*.md`，每行一句，由 `promptFile` 拼接。来源技能位于 `skills/dsh-superagent-*/SKILL.md`。工具描述与固定通知（如重启恢复备注）留在代码中。评估指令只位于 `prompts/admission.md`。

`tests/model-surface.spec.ts` 检查这些表面是否发生漂移。[004 提示词](004-prompts.md) 说明了团队可编辑的部件。

## 配置重载

除 `stateDir` 外，每个插件配置键都是易变的。面板的部署设置与 DeepSeek Harness 的插件管理器通过 DeepSeek Harness 的配置表单编辑它们；宿主写入 `cordis.patch.yml` 并就地更新值，dsh-superagent 在使用每个限制时读取它，因此变更无需重启即可生效。

更改了设置流程读取的来源字段（例如账号的 CLI）的设置保存，以及设置流程等待期间的任何保存，都会重启 dsh-superagent。DeepSeek Harness 的设置服务在该重启期间不提供该条目，因此在自身重启之后，dsh-superagent 会请求它再次读取该条目，已打开的表单也重新变为可编辑。

## 对照真实数据审查变更

将 `DSH_HOME` 指向临时目录并在那里创建新的配置档。从备份复制数据库，禁用所有来源，暂停处理并移除主会话 id。为 GitHub 与飞书 CLI 提供只读替身。

## 未决问题

- 信任：哪些触发器字段是被信任的（例如来源的行为者与线程成员身份），哪些不是（例如正文与引用）。
- 部署隔离：代理的配置档位于其自身固定版本的 DeepSeek Harness 安装上，这样在其他地方升级 DeepSeek Harness 不会破坏它。
