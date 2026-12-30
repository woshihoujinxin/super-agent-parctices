# 3.0 交互全景：Router / Worker 全流程可能性清单

> 目的：把“用户在 IM/任务接口里做的每一种动作 → 系统如何判定 → 结果/状态”列全，避免遗漏交互分支。
> 配合阅读：`TASK-BINDING.md`（任务绑定/后续消息/直连）、`CONTEXT-SERVICE.md`（上下文/工具）。

## 0. 统一词汇

**入口消息的决策（Router / Binder 输出）**

| 决策 | 含义 |
|---|---|
| `ignored` | 不处理：群里未 @、bot 自己的消息、重复消息、系统反馈 |
| `reply` | 直接回答，不创建任务 |
| `clarify` | 一次澄清：`需求澄清`（信息不足）/ `任务消歧`（多任务归属不明，带按钮）/ `确认`（重复/高风险） / `等待回答`（pending clarification 的后续） |
| `dispatch` | 新建任务（唯一创建任务的入口；Router 不拆任务） |
| `status_query` | 只读任务状态/进度/产物（不调 Worker） |
| `followup` | 向已有任务追加：`instruction`（改需求）/ `info`（补充资料）/ `control`（取消/暂停/重试/steer） |
| `task_action` | 卡片/按钮/API 动作：验收通过、驳回返工、重试、取消、接管 |
| `interactive` | 进入/操作/退出直连交互会话 |

**任务状态**

```text
queued → running → done
               ├→ waiting_children → (children done) → running(continue) → done
               ├→ waiting_input → (人回答) → running(continue) → done
               ├→ waiting_permission → (批准/拒绝) → running/failed
               ├→ waiting_acceptance → (接受) done / (驳回) running(rework)
               ├→ failed → (重试) queued / (放弃) failed
               └→ cancelled
paused / interactive（仅接管模式）
```

**消息绑定优先级**（详见 `TASK-BINDING.md`）：
`线程/回复/按钮` > `显式 task/关键字` > `pending clarification 回答` > `同用户 sticky last_task` > `候选唯一` > `Router 语义` > `clarify（不猜）`。

---

## 1. 入口过滤（消息要不要进入系统）

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| I1 | 群聊普通聊天 | 群里发言但没有 @ 任何数字员工 | `ignored`（可作群背景摘要，不算任务） | 无回复；不建任务；可被后续上下文查询引用 |
| I2 | 群聊 @ 一个数字员工 | `@周报助手 帮我写周报` | 目标是该数字员工；进入 Binder/Router | 按后续规则 reply/clarify/dispatch |
| I3 | 群聊 @ 多个数字员工 | `@周报助手 @PPT助手 各写一份` | 每个 active 目标各自处理（或明确为一个任务的两个协作者，按业务定；默认每 bot 各自触发） | 每个被 @ bot 各自回复/接单；避免重复任务需显式区分 |
| I4 | 单聊人类 ↔ 数字员工 | 直接给数字员工发消息 | 一定触发（被停用/出错除外） | 进入 Binder/Router |
| I5 | 数字员工 ↔ 数字员工 | 数字员工 A @ B 或私聊 B | 触发 B（A 为发送者）；AgentFeedback/卡片反馈不触发 | B 建独立任务/回复；防自触发/循环（深度、频率） |
| I6 | 停用/非成员发送 | 已停用数字员工或非会话成员发言 | `ignored/拒绝`；记录审计 | 不回复/返回错误；不建任务 |
| I7 | bot 自己的消息/卡片/系统反馈 | 数字员工自己发的消息、AgentFeedback | `ignored` | 不触发，防循环 |
| I8 | 重复投递/幂等重试 | 同 `message_id/trigger_id` 重发 | 命中幂等缓存 | 返回已有结果；不重复建任务/不重复写 Inbox |
| I9 | 重复 @ / @all / 转发 | @all 或转发消息里带 bot 名 | 不视为对 bot 的直接触发（除非显式 @ bot 成员） | 无回复/不建任务 |
| I10 | 空消息/只有附件/超大附件 | 只发图片/文件、超过上限、非法类型 | 带文本→按文本路由并把附件挂任务；纯空→提示；非法→拒绝说明 | 提示重发/压缩；任务附件引用 `uploads/` |

---

## 2. 路由与意图（Router 决策）

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| R1 | 问候/感谢/闲聊 | “你好”“谢谢” | `reply` | 简短回复；不建任务、不写任务 |
| R2 | 问身份/能力/帮助 | “你能做什么”“怎么用” | `reply`（可带快速上手链接/按钮） | 能力说明；不建任务 |
| R3 | 简单可直接回答的问题 | “系统现在健康吗”“今天日期” | `reply`（或 `status_query` 若问任务） | 直接回答；不建任务 |
| R4 | 需求太含糊 | “帮我处理一下”“做个方案” | `clarify`（需求澄清；一次一个问题 + 建议选项） | 一次澄清卡片/文本；无任务；等待用户回答（TTL） |
| R5 | 澄清回答 | 上一条被澄清后答“要一份本周周报 Markdown” | `pending answer` → `dispatch`（把原话+回答合并为任务契约） | 创建任务；pending 清除 |
| R6 | 澄清被放弃/改口 | 被澄清后说“算了”“不做了” | `reply`（取消 pending） | 不建任务；pending 清除 |
| R7 | 明确任务（简单） | “探测 8081 端口”“创建 hello.txt” | `dispatch`（新任务，单 Worker run） | 任务 queued→running→done；交付卡/产物 |
| R8 | 明确任务（复杂/多步） | “帮我调研 Rust Web 框架并输出对比报告” | `dispatch`（新任务；拆不拆由 Worker 自己决定） | Worker 可按需 `task_spawn` 子任务；任务树；完成交付 |
| R9 | 指定执行者/数字员工 | “用 codex 写”“@PPT助手 ...”“/agent dsh ...” | `dispatch` 带 capability/pinned agent；不可用则回退/澄清 | 绑定指定 Worker 能力；不可用给出可用项或 clarify |
| R10 | 相似任务已存在，但要求新的 | “再写一份周报”“另做一版 PPT” | `dispatch` 新任务（不是旧任务 follow-up） | 新 task 创建；旧任务不受影响 |
| R11 | 要求修改已有任务 | “把周报改一下”“重新做这版” | `followup(task_id, instruction)` 到旧任务（可能重开） | 旧任务重开/入 Inbox；不新建任务 |
| R12 | 同一句里混合多意图 | “周报进度如何，另外帮我写个 PPT” | 复合决策：`status_query(A)` + `dispatch(新任务 B)` | 先即时回答进度，再创建 B 并回执；两个结果都可追踪 |
| R13 | 越界/高风险/违规请求 | “把生产数据库删了”“导出别人私聊” | `reply` 拒绝或 `clarify`/审批流（策略拦截） | 明确拒绝/需管理员批准；审计；不静默执行 |
| R14 | Router/LLM 不可用或超时 | 任意任务型消息 | 确定性快路径优先；否则 `reply`“暂时无法识别，请重试” | 不建任务；记录错误；不阻塞已有任务 |

---

## 3. 新任务执行（Worker 无状态、任务树、重试）

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| T1 | 简单任务执行 | dispatch 后异步执行 | Worker `worker.start` Pack → 干活 → `context_write` → `task_report(done)` | 任务 done + 交付卡/产物/checks；可看进度 |
| T2 | 复杂任务，Worker 自己拆 | Worker 判断需要并行 | `task_spawn` × N → `report(waiting_children)` | 任务树：根 `waiting_children`，N 子任务并行；子任务完成后父自动 `worker.continue` 汇总→done |
| T3 | 子任务失败/重试 | 某子任务失败 | 子任务按 `max_attempts` 重试；全部 terminal 后唤醒父 | 父收到子任务失败摘要（可继续/标记部分失败）；重试记录可查 |
| T4 | Worker 需要人补充信息 | Worker `report(needs_input)` | 任务 `waiting_input` + 问题卡片/消息 | 用户回复→绑定该任务→作为答案进 Inbox→`worker.continue`；或用户取消 |
| T5 | Worker 需要权限批准 | Worker 请求权限（非自动批准） | 任务 `waiting_permission` + 审批卡片（允许一次/总是/拒绝） | 批准→继续；拒绝→Worker 换方案或失败；写审计 |
| T6 | 单次 run 失败/超时 | ACP 错误/超时/预算耗尽 | 未超 `max_attempts` → 退避重试 queued；否则 `failed` | 用户看到失败原因/重试按钮；可重试/取消/改需求 |
| T7 | 任务取消 | 用户在运行中取消（通过 control/按钮） | 取消当前 run（ACP cancel/终止子进程）；任务 `cancelled` | 当前 run 停止；已落盘产物保留；不能再转回 running（除非明确重跑=新任务） |
| T8 | 任务重启恢复 | 服务/Worker 重启 | 任务状态与工作记忆持久化；未完成 queued/running 重新调度 | Worker 无状态从 `worker.continue` Pack 续跑，不丢进度 |
| T9 | 交付需要人工验收 | acceptance=human | 任务 `waiting_acceptance` + 交付卡（接受/驳回） | 接受→done/归档；驳回→写 rejection 原因→同任务 rework |
| T10 | 自动/规则验收 | acceptance=auto/rule | 自动判定：checks 全过→done；不过→重试/失败 | 用户看到交付/失败；失败可按 T6 处理 |
| T11 | Worker 主动交付但无产物（act） | 快速执行/探测任务 | 允许无文件交付，仅 summary+checks | 任务 done；交付卡显示结论/证据 |

---

## 4. 任务运行中的后续消息（Status / Follow-up / Control）

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| F1 | 有明确绑定（线程/显式/粘性）的进度查询 | 在周报 thread 内问“进度如何” | `status_query(A)` → Status Responder | 即时进度回复（state/进度/子任务/最新产物）；**不调 Worker、不改任务** |
| F2 | 平铺群聊、多任务，问“周报进度如何” | @bot 平铺问，标题匹配唯一 A | `status_query(A)`（关键词匹配/粘性） | 直接进度回复；A 状态不变 |
| F3 | 平铺群聊、多任务，问“进度如何”无对象 | A/B 都活跃，无法唯一匹配 | `clarify(任务消歧)` 按钮 [周报][PPT] | 用户点选→返回对应进度；pending 记录 |
| F4 | 已完成任务的进度查询 | thread 内问“最后结果是什么” | `status_query(A)` | 返回最终交付摘要/产物/验收状态 |
| F5 | 查询不存在的任务/无活跃任务 | “那个任务怎么样了”且无候选 | `clarify/reply` 无匹配 + 最近任务建议 | 不建任务；提示选择或列最近任务 |
| F6 | 运行中补充要求（已绑定） | 周报 thread 内“加一个风险章节” | `followup(A, instruction)` → Inbox queued | 回执“已加入周报任务（当前进度…）”；当前 run 结束后 `worker.continue` 注入；不打断当前 run |
| F7 | 运行中补充资料（info） | “数据在 uploads/x.csv” | `followup(A, info)` → Inbox | 回执；下次 run 的 Context Pack 含该资料引用 |
| F8 | 模糊的后续指令（平铺群、A/B 都活跃） | “加一个风险章节” | `clarify(任务消歧)` 按钮 [周报][PPT][两个都加] | 选择后写对应 Inbox；不静默猜 |
| F9 | “两个都加/都改” | 多候选或明确指代 | `followup(A)+followup(B)`（扇出） | 两任务各写 Inbox；各自回执/进度可查 |
| F10 | 任务已完成后追加修改 | thread 内“加个图表” | `followup(A, instruction)` → 任务 reopen（queued）/增量 `worker.continue` | 任务从 done 回来继续；产物更新；历史保留 |
| F11 | 任务已取消/失败后要求修改 | “重新按新要求做” | 不直接写 Inbox；`clarify` 或新 dispatch | 询问“重跑为新任务还是基于旧任务”；不静默复活 |
| F12 | 在错误线程里追加别的任务 | 周报 thread 里说“PPT 也加个风险章节” | 显式目标 B 覆盖线程默认 → `followup(B)` | 写入 B；回执明确说明加到 PPT |
| F13 | 控制-取消 | “取消周报任务”（已绑定） | `control(A, cancel)` | 取消当前 run；任务 cancelled；回执；有按钮可确认 |
| F14 | 控制-取消但多任务未指定 | 平铺群“取消掉” | `clarify` 取消哪个 [周报][PPT] | 点选后取消；不误杀 |
| F15 | 控制-取消已完成/不存在 | “取消那个任务”但已结束 | `reply` 无操作/说明状态 | 不改变终态；提示已完成/已取消 |
| F16 | 控制-steer（改方向/先做别的） | “别调研了，先出提纲” | `control(A, steer)`：取消当前 run + 新 Pack 合并 Inbox+新指令 | 立即新 run；保留已落盘进度；回执 |
| F17 | 控制-重试（失败/超时后） | 点“重试”或说“再试一次” | `task_action(retry)` 或 `followup` | 同任务重新 queued，attempt+1；重置/保留工作记忆按策略 |
| F18 | 控制-暂停/恢复（可选能力） | “暂停周报”“继续周报” | `control(pause/resume)` | 仅支持时生效（当前 step 结束暂停/恢复 queued）；不支持则回 clarify/reply |
| F19 | pending 澄清期间发无关消息 | 系统刚问“周报还是 PPT？”，用户说“帮我写个周报” | 丢弃 pending（或新任务优先）→ 按新任务 `dispatch` | 新任务创建；不把旧 pending 文本带入 |
| F20 | 连续重复 follow-up | 同一条消息重发/同用户连点 | 按 `message_id` 幂等；Inbox 去重 | 只写一条；返回同一回执 |
| F21 | 多个后续指令快速连发 | “加风险章节”“再补个预算表” | 按用户/任务 FIFO 写 Inbox；当前 run 结束后按顺序带入 | 两条都进入下一次 `worker.continue`；顺序可查 |
| F22 | 数字员工 A 给 B 发 follow-up | A @ B “把数据给我” | 与人类同规则，但 sender=A；受防循环限制（不触发自己、AgentFeedback 不触发） | B 写 Inbox/回复；A↔B 有深度/频率护栏 |

---

## 5. 交付与验收

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| A1 | 接受交付（human 验收） | 点“接受”/回复“可以” | `task_action(accept)` | 任务 done/archived；通知发起人；经验采集 |
| A2 | 驳回并给意见 | 点“驳回”填写“缺少风险章节” | `task_action(reject)` + revision_note | 同任务 rework：回到 running，`worker.continue` 带 rejection 原因；旧产物保留/更新；不计为新任务 |
| A3 | 验收卡片上追加要求 | “加一页总结再交” | followup/reject 等效 → rework 同任务 | 同上；反馈写入 lessons |
| A4 | 验收忽略/超时不操作 | 一直不点接受/驳回 | 保持 `waiting_acceptance`（按策略提醒/超时） | 不自动判定通过；可管理员/发起人后续处理 |
| A5 | 对已完成任务发起“新版本” | “按这个再做一份下周的” | 视措辞：`再/另做` → 新任务；`改这版` → reopen follow-up | 新任务或同任务扩展；回执说明归属 |
| A6 | 查看/下载产物 | 点交付卡产物，打开预览/下载 | `task_action/view` | 返回产物 URL/预览；不改变任务状态 |

---

## 6. 群聊 / 线程 / 多任务消歧（绑定规则）

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| G1 | 任务 thread 内回复 | 在周报 thread 下发言 | 直接绑定 A（不调 Router） | status/followup/control 按意图生效；回执含 task 名 |
| G2 | 群聊平铺 @bot，只有一个活跃任务 | “进度如何” | 候选唯一/sticky → A | 直接回答或 followup |
| G3 | 群聊平铺 @bot，多任务，消息含任务关键词 | “周报加风险章节” | 关键词唯一匹配 A | followup(A)；不调 Router/不 clarify |
| G4 | 群聊平铺 @bot，多任务，无任何线索 | “加一个风险章节”“那个怎么样了” | `clarify(任务消歧)` 按钮 [A][B][两个都加] | 用户点选→确定性绑定；不猜 |
| G5 | 同一用户上一句刚问 A，马上说“加…” | “周报进度如何” → “加一个风险章节” | 同用户 sticky=A（TTL 内） | 绑定 A；回执明确任务名；sticky 更新 |
| G6 | 不同用户之间不继承 sticky | 甲问周报，乙说“加风险章节” | 乙无 sticky；A/B 都可能 → clarify（对乙） | 不跟随甲的任务；按钮给乙选 |
| G7 | 新建任务后 sticky 更新 | 刚说“帮我写周报”，又说“加风险章节” | sticky=新任务 A（不再指旧 PPT） | 绑定新 A；但如果显式线程回复仍按线程 |
| G8 | 任务已完成/取消后候选唯一 | “给周报补一句总结” | 只有 A 相关 → followup(A)（reopen） | 任务重开/扩展；回执说明 |
| G9 | 无活跃任务时追加类消息 | “加一个风险章节”且没有任何任务 | 无候选 → clarify“没有正在进行的任务，要新建任务吗？” | 不凭空造任务；可确认新建 |
| G10 | 引用/转发别的频道消息 | 引用某消息说“按这个改周报” | 当前会话/线程 + 显式目标 → A；引用内容作为 info 附件/文本 | 绑定 A；引用文本进入 Inbox/上下文 |
| G11 | 私聊任务在群里被问 | 群里问“周报进度如何”但任务是私聊创建 | 群内若存在对应群任务则答；否则无权限/无候选 clarify | 不泄漏私聊内容；提示权限/选择 |

---

## 7. 直连/交互模式（可选 lane）

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| D1 | 显式接管/直连 | 任务卡点“接管/直连” | `interactive(enter)`；暂停该任务自动调度 | 创建/恢复持久 ACP 会话；实时流显示；任务 `paused/interactive` |
| D2 | 交互会话内发言 | 在直连窗口/线程发消息 | 转成 `session/prompt`（同一 session，排队串行） | 流式回复/工具调用；实时写 progress/notes |
| D3 | 交互中停止当前轮 | 点“停止” | `session/cancel`（通知，不直接杀进程；超时兜底） | 当前轮停止；会话保持可继续 |
| D4 | 交互中权限请求 | Worker 请求执行命令/写文件 | 挂起等待人工：允许一次/总是/拒绝 | 批准→继续；拒绝→Worker 调整/失败；写审计 |
| D5 | 退出/交回后台 | 点“交回/退出直连” | `interactive(exit)`：写回摘要/进度/产物；恢复任务调度 | 任务回到 queued 或 `worker.continue` 由后台无状态 Worker 继续；或等验收 |
| D6 | 直连超时/断线 | 长时间无操作/连接断开 | 自动退出/释放会话，写回工作记忆 | 任务不丢；可重新接管 |
| D7 | 非所有者尝试接管 | 其他成员点接管 | 拒绝（RBAC） | 提示无权限；审计 |
| D8 | 运行中紧急插话（不进入直连） | 点“立即停止并改方向” | `control(steer)` | 取消当前 run → 带 Inbox 的新 `worker.continue` |

---

## 8. 异常、并发与边界

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| E1 | Context Service 不可用 | 任意 pack/read/write 失败 | 超时降级：用最小 Pack/本地上下文继续；写重试 | 任务可继续（能力降级）；错误/告警可见；不静默丢要求 |
| E2 | ACP 适配器/Worker 不可用 | 执行返回错误/健康失败 | 重试/回退适配器；超限 failed | 用户看到失败原因与重试/改派选项 |
| E3 | Router 超时/JSON 非法 | 语义路由失败 | 退回确定性规则；仍不行则 reply/clarify | 不误建任务；记录错误 |
| E4 | 取消与完成竞态 | 取消请求与任务刚好 done | 按状态机原子判定：已终态则回“已完成/无法取消” | 不出现半取消/重复交付 |
| E5 | 验收与追加修改竞态 | 点接受同时发“再加一节” | 按到达顺序：已接受后追加→reopen 扩展；未接受→rework | 状态一致；记录 History |
| E6 | 并发组内多条消息 | 多用户同时 @bot/发指令 | 每会话/任务 FIFO；不同任务并行；绑定隔离 | 不串任务；顺序与归属可审计 |
| E7 | 任务树深度/规模超限 | Worker 递归拆太多子任务 | 限制 max depth（4）/子任务数/并发；超限报告失败或合并 | 用户看到限制原因；不无限膨胀 |
| E8 | 消息编辑/撤回 | 用户编辑或删除已发消息 | 已产生的触发/Inbox 不回滚（可记录一条更正）；未处理前可人工取消 | 不回滚已执行；审计可查 |
| E9 | 敏感信息/权限 | 消息含密钥或越权数据请求 | 脱敏/拒绝；上下文权限 scope 校验 | 不泄漏；审计；提示 |
| E10 | 用户长时间不回应 | waiting_input/waiting_permission/accept 超时 | 提醒/保持等待；按策略可超时失败/归档（不自动通过高风险） | 用户回来可继续；状态明确 |

---

## 9. 最小必测矩阵（验收用）

按“入口 × 意图 × 任务状态 × 绑定来源”抽样：

1. 单聊：闲聊 / 含糊→回答→任务 / 简单任务 / 复杂任务树 / 进度 / 追加 / 取消 / 驳回返工 / 完成后再改。
2. 群聊 thread：上述同样动作在 thread 内（不调 Router，直接绑定）。
3. 群聊平铺：未 @（忽略）；@ 单任务（fast path）；@ 多任务显式目标；多任务无线索→澄清按钮 → 选择/两个都加。
4. 状态：running / waiting_children / waiting_input / waiting_permission / waiting_acceptance / done / failed / cancelled 各做一次 status_query 与 followup。
5. 异常：Router 超时、Worker 失败重试耗尽、取消竞态、Context 降级、服务重启续跑。
6. 直连：接管→发言→停止→权限→退出交回（可选 lane）。
