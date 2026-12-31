# Super Agent 3.0 交互设计全集（合并版）

> 本文档把交互评审所需的全部内容合并为一个自包含文件：9 个交互模型（M0–M8）、模型判定树与绑定规则、每个模型的决策变量与建议默认、12 个必须拍板的高影响问题、任务绑定/后续消息/直连 Worker 方案、全链路场景全景表（场景→用户行为→系统判定→结果）、全量问题库 Q1–Q90。
>
> 原分散文档保留在 `docs/versions/3.0/`：`INTERACTION-REVIEW.md`、`INTERACTION-MODELS.md`、`INTERACTION-MODEL.md`、`INTERACTION-QUESTIONS.md`、`TASK-BINDING.md`。

## 目录

1. **评审摘要**：9 个交互模型总览、判定树、每个模型关键问题、12 个高影响决策、覆盖核对（原 `INTERACTION-REVIEW.md`）
2. **各模型决策变量与建议默认**（原 `INTERACTION-MODELS.md` §3）
3. **任务绑定与后续消息（含与 Worker 直连方案）**（原 `TASK-BINDING.md`）
4. **交互场景全景表**：每个场景 → 用户行为 → 系统判定 → 结果（原 `INTERACTION-MODEL.md`）
5. **全量问题库 Q1–Q90**（原 `INTERACTION-QUESTIONS.md`）

---

# 一、评审摘要：9 个交互模型 + 关键问题 + 12 个决策

> 用途：一页式评审材料。把全链路问题清单（Q1–Q90）收敛成 **9 个交互模型（M0–M8）** 与 **12 个必须拍板的高影响问题**；回答这些问题/选择建议默认项，就能把交互场景的模型规则定死。
>
> 配套文档：
> - 问题库（完整 Q1–Q90）：[INTERACTION-QUESTIONS.md](INTERACTION-QUESTIONS.md)
> - 模型与决策变量（含建议默认）：[INTERACTION-MODELS.md](INTERACTION-MODELS.md)
> - 场景全景（场景→用户行为→结果）：[INTERACTION-MODEL.md](INTERACTION-MODEL.md)
> - 任务绑定/后续消息/直连：[TASK-BINDING.md](TASK-BINDING.md)

---

## 1. 9 个交互模型总览

任何消息/动作都能落到以下某个模型或模型间的一次转换。

| 模型 | 一句话 | 核心问题（Q 编号） | 进入条件 | 结果/产出 | 下一步 |
|---|---|---|---|---|---|
| **M0 入口守卫** | 这条消息/事件要不要进入系统 | Q7–Q15 | 任意 IM/API 消息、回调、bot 消息 | `ignored` 或确定 target（会话/线程/数字员工） | M1–M7 |
| **M1 直达应答** | 不建任务，直接回答 | Q16,Q22,Q25,Q26 | 闲聊/身份/帮助/系统状态/可直接回答 | 文本回复（可带快速上手/建议按钮）；无任务 | 结束 |
| **M2 澄清填空** | 信息不足/目标不清，一次问清 | Q17,Q18,Q37,Q58,Q59 | Router 判断 vague/缺槽位/pending 回答 | 一个问题+选项；`pending`（TTL） | 回答→M3/M4/M5；放弃→结束 |
| **M3 任务派发与执行** | 新建任务，无状态 Worker 自主执行/自拆子任务（无 DAG） | Q1–Q5,Q39–Q49 | Router `dispatch`、M2 回答确认 | Task `queued→running→（子任务树/重试）→done/failed/cancelled` | M5（需人）、M4（后续）、M8 |
| **M4 任务绑定与后续** | 绑定到已有任务：状态查询/追加修改/控制 | Q27–Q38,Q50–Q62 | target 能确定（线程/显式/sticky/唯一候选/澄清回答） | `status_query`（不调 Worker）/ `followup`（Inbox）/ `control`（cancel/steer/retry）+ 回执 | M3（continue）、M5、M6（歧义）、结束 |
| **M5 人工介入与验收** | Worker 等人回答/批权限/验收交付 | Q43,Q51,Q63–Q66 | Worker `needs_input`、权限请求、acceptance=human/rule | `waiting_input / waiting_permission / waiting_acceptance`；接受/驳回→rework/拒绝→失败 | M4、M3（continue/rework）、结束 |
| **M6 多任务/多角色消歧与扇出** | 群聊平铺多任务/多 bot/多候选时确定归属或扇出 | Q8,Q24,Q29–Q38 | M4/M3 前发现多候选且无线程/显式目标 | 澄清按钮 `[A][B][两个都加]`；sticky/关键词；fan-out 写多任务 Inbox | M2/M4/M3/结束 |
| **M7 直连交互会话（可选）** | 人进入同一个 ACP 会话实时多轮协作/接管 | Q78–Q84 | 用户显式“接管/直连”且有权限/任务允许 | 持久 ACP 会话 + 流式事件 + `session/prompt/cancel` + 人工权限；任务 paused/interactive | 退出→M3/M5/M4；断线→M8 |
| **M8 异常、恢复与并发** | 横切所有模型的失败/超时/竞态/重启/配额 | Q69–Q77,Q85–Q90 | 上游失败、Router/Worker/Context 异常、取消竞态、重启、并发/超限 | 降级/有界重试/明确 failed/幂等/审计/告警 | 回原模型或终态 |

### 模型判定树

```text
M0 入口守卫:
  bot 自己 / AgentFeedback / 重复 message_id / 停用或无权限发送者 -> ignored
  群聊未 @ 数字员工 -> ignored（可作背景，不建任务）
  @ / 私聊 / 数字员工触发 -> target 已知，进入绑定查找

绑定查找（M4/M6）:
  pending 澄清存在 -> 解析回答（按钮/短答） -> M2 结论 或 M5（needs_input）
  线程/引用/按钮/显式 task/关键词 -> target 确定 -> M4(status/followup/control) / M5(accept/reject/answer)
  无 target（平铺群/无线索）:
    Router:
      闲聊/身份/可直接回答 -> M1
      需求含糊/缺信息 -> M2
      需实际干活 -> M3 dispatch（疑似重复 -> M2 确认）
      多候选任务 -> M6 澄清/扇出
      无法确定/低置信 -> M2 clarify（不猜）

M7: 显式“接管/直连” -> M7，暂停自动调度
M8: 任意环节异常/超时/竞态 -> M8 策略处理后回原模型或终态
```

**绑定优先级（跨 M4/M6/M7 共享规则）**：
`线程/回复/按钮` > `显式 task/关键字` > `pending clarification 回答` > `同用户 sticky last_task（TTL）` > `唯一候选` > `Router 语义` > `先澄清，不猜`。

---

## 2. 每个模型必须回答的关键问题

### M0 入口守卫

- 群聊是只处理 @ 数字员工，还是监听全部消息？（Q7,Q13）
- @ 多个数字员工是各自独立任务还是合并？（Q8）
- 数字员工互触发防循环规则？停用/无权限成员怎么反馈？幂等键是什么？（Q9–Q11）
- 空消息/仅附件/超大附件/编辑撤回怎么处理？（Q12,Q14,Q15）

### M1 直达应答

- 哪些问题算“可直接回答”（闲聊/身份/帮助/系统状态/可直接答）？（Q16,Q25,Q26）
- 越权/高风险请求怎么拒绝？是否附快捷按钮？（Q22,Q26）

### M2 澄清填空

- 一次问几个问题？是否必须只问一个？选项从哪来？（Q17）
- pending 存哪、TTL 多久？用户答非所问/说“算了”/开新任务怎么办？（Q18,Q59）
- 多 pending 并存怎么处理？澄清超时怎么办？（Q17,Q59）

### M3 派发与任务树

- 无状态定义：每次 run 新会话，ACP resume 是否只作可选优化？（Q1–Q5）
- Worker 何时拆子任务？深度/数量/并发/预算上限？（Q39,Q40,Q76）
- 子任务部分失败/取消时父任务怎么收口？（Q41）
- 重试次数/退避/是否保留工作区？超时/预算/适配器故障怎么办？（Q44,Q45）
- 服务重启后如何恢复 running 任务、如何幂等？（Q46,Q47）
- checks 未过/无产物时谁判交付合格？（Q49,Q51）

### M4 任务绑定与后续

- 绑定优先级与 sticky 规则？（Q27–Q32）
- 运行中追加需求：本轮结束后生效（下一 run worker.continue）还是立即 steer 打断？（Q52,Q48）
- Inbox 模型/排序/幂等/消费确认/撤回？（Q53,Q54）
- done 后追加：同任务 reopen 还是新建？时限？（Q55,Q32）
- failed/cancelled 后追加：确认后重跑旧任务/新建/拒绝？（Q56）
- status_query 返回哪些字段、是否完全不调 Worker、等待类状态如何附行动按钮？（Q50,Q51）
- 控制 cancel/steer/暂停是否二次确认？多候选如何澄清？（Q60）
- 取消 vs 完成竞态、验收 vs 追加竞态怎么保证状态一致？（Q61）
- 每条消息的回执标准（谁回、在哪回、是否 @ 发起人）？（Q62）

### M5 人工介入与验收

- needs_input 如何呈现与绑定回答？超时？（Q42）
- 权限请求哪些必须人工？允许一次/总是/拒绝作用域？（Q43）
- 验收策略 auto/rule/human？human 超时怎么办？（Q63）
- 驳回必填原因、返工上限、rework 边界？（Q64）
- “再做一个” vs “改这版”怎么判定？（Q65）
- 产物预览/下载权限与有效期？（Q66）

### M6 多任务/多角色消歧

- 候选范围（活跃 + 最近终态）如何界定？（Q28,Q32）
- 无线索多候选是否必须澄清、不猜？（Q24,Q58）
- 不同用户 sticky 是否隔离？（Q30）
- 线程默认 vs 显式目标覆盖？（Q31,Q37）
- “两个都加/都取消”扇出部分失败怎么办？（Q24）
- 多数字员工同时 @ 怎么归属？私聊/群权限如何隔离？（Q8,Q34,Q35）

### M7 直连交互（可选）

- 是否开放、谁可接管、进入时当前 run 暂停还是取消？（Q78,Q79）
- 忙时排队还是打断、是否允许多客户端？（Q80）
- 权限请求是否仍自动批准？（Q81）
- 退出/断线/超时如何写回与交回后台？单任务单 runner 锁？（Q82）
- 并发上限、审计隐私、无任务能否直连？（Q83,Q84）

### M8 异常、恢复与并发

- Router/Worker/Context/网络失败时用户看到什么、能否重试？（Q69,Q23）
- Context 降级用缓存吗？保留策略？（Q70）
- 权限校验在哪几层？无状态 Worker 的凭证/token？（Q71）
- 敏感信息脱敏/编辑撤回是否清除？（Q72）
- 审计覆盖哪些字段、能否回放？（Q73）
- 幂等防重复副作用（重试/重启/spawn/写入）？（Q74）
- 并发/排队/超载反馈？预算计量？（Q75,Q76）
- 指标（路由准确率/误绑率/澄清率/追加延迟/成功率/成本）怎么评？（Q77）

---

## 3. 12 个必须拍板的高影响问题

按对模型影响从大到小：

| # | 需要你拍板的问题 | 影响模型 | 建议默认 | 相关 Q |
|---|---|---|---|---|
| 1 | 群聊触发：只 @ 数字员工，还是监听全部群消息？ | M0/M6 | 只 @ 数字员工；未 @ 不建任务 | Q7,Q8,Q13 |
| 2 | 含糊需求：先澄清一次，还是尽量直接派发？ | M2 | 先澄清一次（一次一问 + 建议选项） | Q16,Q17 |
| 3 | 多候选无线索：必须澄清按钮，还是允许 Router 猜最高分？ | M6 | 必须澄清，绝不静默猜 | Q24,Q58 |
| 4 | sticky 粘性：TTL/按用户隔离/新建任务是否更新？ | M4/M6 | 按 `(conversation,sender)`，TTL 15–30 分钟，新建任务更新 | Q29–Q32 |
| 5 | 运行中追加：不打断当前 run，还是允许 steer 立即取消重跑？ | M4 | 默认不打断：写 Inbox，当前 run 结束后 `worker.continue` 注入；紧急才 steer | Q52,Q48 |
| 6 | 进度查询：Status Responder 直接答、完全不调 Worker？ | M4 | 是；读任务状态/进度/子任务/产物直接回答 | Q50,Q51 |
| 7 | done 后追加：同任务 reopen 还是新建？时限多久？ | M4 | 同任务 reopen `worker.continue`；默认 TTL 内可追加 | Q55,Q32 |
| 8 | failed/cancelled 后追加：重跑旧任务/新建/拒绝？ | M4 | 先澄清确认，不静默复活旧任务 | Q56 |
| 9 | 任务树限制：深度/子节点/并发/预算？ | M3 | 深度≤4、每任务子节点≤8、并行≤4、预算按任务 | Q4,Q39,Q40,Q76 |
| 10 | 人工介入：auto/rule/human 验收、权限范围、验收超时？ | M5 | 默认 auto（checks 全过）；高风险权限必须人工；验收超时保持+提醒 | Q43,Q63,Q64 |
| 11 | 直连/接管：是否开放、谁可开、暂停/取消、退出交回？ | M7 | 默认关闭；显式接管；单任务单 runner；退出写回并交回后台 | Q78–Q84 |
| 12 | 多数字员工/多 @：各自独立任务还是合并协作？ | M0/M6 | 各自独立处理；同任务多协作者需显式规则 | Q8,Q34 |

---

## 4. 问题库 → 模型覆盖核对

| 问题区（INTERACTION-QUESTIONS.md） | 覆盖模型 |
|---|---|
| Q1–Q6 角色/边界/状态 | M3,M5,M7 全局 |
| Q7–Q15 入口/过滤/触发 | M0 |
| Q16–Q26 意图路由/澄清 | M1,M2,M3,M6 |
| Q27–Q38 绑定/群聊/消歧 | M4,M6 |
| Q39–Q49 Worker/任务树/重试 | M3 |
| Q50–Q62 后续消息/状态/控制 | M4 |
| Q63–Q68 交付/验收/经验 | M5 |
| Q69–Q77 异常/权限/审计/度量 | M8 + 各模型交叉 |
| Q78–Q84 直连交互 | M7 |
| Q85–Q90 覆盖验证/测试 | 全部模型验收 |

---

## 5. 下一步怎么用这份文档

1. 先逐条拍板 §3 的 12 个问题（或直接接受“建议默认”）；
2. 按 `INTERACTION-MODELS.md` §3 把每个模型的决策变量选项写下（形成配置表）；
3. Q1–Q90 中剩余未定项转为测试用例/验收清单（Q85–Q90 用于覆盖核对）；
4. 用确定性 mock 把 9 个模型的主路径/分支跑通，再与真实模型灰度对比。

---

# 二、各模型决策变量与建议默认

以下为每个模型的决策变量、可选项与建议默认（详细版本见原 INTERACTION-MODELS）。

> 回答这些问题（建议直接把选项写死）即可确定该模型的唯一行为。

## M0 入口守卫
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| 群聊触发策略 | 仅 @ 数字员工（建议）/ 监听全部群消息 / 仅 thread 回复 | Q7,Q8,Q13 |
| 多 @ / 多数字员工 | 每个被 @ 的 bot 各自处理（建议）/ 合并为一个任务 | Q8 |
| 数字员工互触发 | 允许但限制链深/频率；自己/feedback 不触发（建议） | Q9 |
| 无权限/停用发送者 | 忽略+审计；`ignored`/明确错误（建议明确错误给人类，忽略 bot） | Q10 |
| 幂等键 | `message_id`（+`trigger_id`）；重复返回原结果（建议） | Q11 |
| 空/仅附件/非法附件 | 带文本→挂附件进入路由；空/非法→明确错误（建议） | Q12,Q14 |

## M1 直达应答
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| 可直接回答的范围 | 闲聊/身份/帮助/系统健康/读状态（建议） | Q16,Q25,Q26 |
| 是否附按钮 | 帮助类附「快速上手/最近任务」；普通回复不附（建议） | Q26 |
| 合规/越权请求 | 明确拒绝 + 不建任务；审计（建议） | Q22 |

## M2 澄清填空
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| 一次问几个 | 一次一个具体问题 + 2–4 个建议选项（建议） | Q17 |
| pending 存储/TTL | 按 `(conversation, sender)` 存；TTL 10–30 分钟（建议） | Q18,Q59 |
| 答案解析 | 选项/短答/自由文本都收；新任务或“算了”丢弃 pending（建议） | Q18,Q59 |
| 多 pending 并存 | 同用户同会话最多 1 个 router-clarify（任务 needs_input 优先） | Q59 |
| 澄清超时 | 过期丢弃不自动建任务；用户再说时重新路由（建议） | Q17,Q59 |

## M3 派发与任务树
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| 无状态定义 | 每次 run 新会话；ACP resume 仅可选优化，不作权威（建议） | Q2 |
| 子任务拆分 | Worker 自主 `task_spawn`；无预生成 DAG（建议） | Q39 |
| 限制 | 深度≤4、每任务子节点数≤8、并行≤4、预算按任务/子任务（建议） | Q4,Q40,Q76 |
| 子任务失败 | 子任务自身重试；父任务在全部 terminal 后收口（可汇总部分失败）（建议） | Q41 |
| 失败重试 | 默认 2 次退避；手动重试=同任务 attempt+1（建议） | Q44 |
| 预算/超时/适配器 | 超时/预算耗尽→failed（保留进度）；适配器故障→回退再失败（建议） | Q45 |
| 交付合格判定 | checks 全过 + 人/策略验收；无 checks 允许 act 结论交付（建议） | Q51,Q63 |

## M4 任务绑定与后续交互
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| 绑定优先级 | 线程/显式 > pending > sticky > 唯一候选 > Router > 澄清（建议） | Q27–Q32 |
| sticky | 按 `(conversation,sender)`；TTL 15–30 分钟；新建任务更新（建议） | Q29–Q32 |
| status_query 实现 | Status Responder 读状态/进度/子任务/产物/行动提示；**不调 Worker**（建议） | Q50,Q51 |
| 追加生效时机 | 不打断当前 run；写 Inbox，当前 run 结束后 `worker.continue` 注入（建议） | Q52–Q54 |
| Inbox | 每任务 FIFO；`queued→delivered→consumed`；同 message 幂等；steer 优先（建议） | Q53,Q54 |
| done 后追加 | 同任务 reopen `worker.continue`（版本/历史保留）（建议） | Q55 |
| failed/cancelled 后追加 | 先确认「重跑旧任务/新建」；不静默复活（建议） | Q56 |
| control | cancel/steer 需按任务确认；多候选先澄清；完成后 cancel 无操作（建议） | Q60,Q62 |
| 回执 | 每条绑定消息必回（哪个任务/已排队/何时生效）；原 thread 回（建议） | Q62 |

## M5 人工介入与验收
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| needs_input | Worker 提问→waiting_input；用户答案绑定该任务 resume；超时保持/提醒（建议） | Q42 |
| 权限 | 高风险操作**必须人工**（允许一次/总是/拒绝）；低风险可按策略自动（建议） | Q43 |
| 验收策略 | 默认 auto（checks 全过）；可指定 rule/human；human 需明确（建议） | Q63 |
| 驳回 | 原因必填→同任务 rework（保留旧产物+写 lesson）；设返工上限（建议） | Q64 |
| 验收超时 | 保持 waiting_acceptance + 提醒；不自动算通过（建议） | Q63 |
| 再做一个/改一下 | “再/另做”=新任务；“改这版/重做”=同任务 rework/重开（建议） | Q65 |

## M6 多任务/多角色消歧
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| 候选来源 | 活跃任务（含 waiting_*）+ 最近 N 分钟终态任务；按 thread/项目/数字员工过滤（建议） | Q28,Q32 |
| 无线索多候选 | **必须澄清**，不猜；按钮 [A][B][两个都加]（建议） | Q24,Q58 |
| sticky 跨用户 | 不共享，按用户隔离（建议） | Q30 |
| 线程 vs 显式 | 显式目标覆盖线程默认；都无→sticky；再→唯一候选（建议） | Q31,Q37 |
| 集合指代 | “两个都加/都改”→扇出；部分失败分别回执（建议） | Q24 |
| 多数字员工 | @多个 bot 各自处理；同一任务多协作者需显式创建规则（建议） | Q8,Q34 |
| 隐私 | 私聊任务不在群里暴露；跨频道查询按项目/成员权限拒绝/提示（建议） | Q35 |

## M7 直连交互
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| 开关/权限 | 默认关闭；仅任务所有者/管理员显式开启；审计（建议） | Q78 |
| 进入时调度 | 暂停自动 runner；等当前 step 或取消当前 run（可配置，建议等待/取消二选一） | Q79 |
| 输入排队 | 同一 session 串行 prompt；忙时排队；紧急停止用 session/cancel（建议） | Q80 |
| 权限 | 不自动批准，转人工审批卡片（建议） | Q81 |
| 退出/断线 | 摘要写回 progress/notes；交回后台 `worker.continue` 或待验收；单任务单 runner 锁（建议） | Q82 |
| 资源/隐私 | 每任务 1 个直连会话；每用户/全局上限；对话脱敏与保留（建议） | Q83 |
| 无任务直连 | 默认不允许；引导先建任务（建议） | Q84 |

## M8 异常/恢复/并发
| 变量 | 可选项（建议默认） | 相关问题 |
|---|---|---|
| Context 故障 | 超时降级最小 Pack；写重试；不阻塞任务（建议） | Q70 |
| Router 故障 | 确定性绑定优先；否则 reply/clarify 不误建任务（建议） | Q23,Q69 |
| Worker/适配器故障 | 回退适配器/有界重试；超限 failed+可重试（建议） | Q45 |
| 取消/完成竞态 | 状态机原子迁移；终态优先，回明确结果（建议） | Q61 |
| 重启恢复 | 任务树+Inbox+Context 工作记忆持久化；无状态续跑；幂等（建议） | Q46,Q47 |
| 并发/公平 | 每会话/任务 FIFO；任务并行；全局配额与排队反馈（建议） | Q75 |
| 审计 | 原始消息、绑定理由、Router 决策、Inbox 消费、审批、取消、接管全记录、可回放（建议） | Q73 |
| 指标 | 路由准确率/误绑率/澄清率/追加延迟/成功率/返工/成本；离线回放+灰度（建议） | Q77 |

---

# 三、任务绑定与后续消息（含与 Worker 直连方案）

> 问题：群聊/单聊里同时有多个任务（“帮我写周报”“帮我写 PPT”），随后又问“周报进度如何”——第一句和第三句是同一个任务，怎么路由回同一个 Worker？需要路由吗？
>
> 结论：**需要的是“消息 → 任务（task_id）”的绑定/路由，不是“消息 → 同一个 Worker 进程”的路由。** Worker 是无状态的，任何一次 Worker 调用只要拿到同一个任务的 Context Pack 就等价于“同一个 Worker”。而且“进度如何”是状态查询，**不需要打扰正在运行的 Worker**，直接从任务状态/进度记忆回答即可。

### 1. v2 现状（为什么会困惑）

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

### 2. 3.0 设计：按“任务”绑定，而不是按“Worker 进程”

#### 2.1 三类消息

| 类型 | 例子 | 处理 |
|---|---|---|
| `new_task` | “帮我写周报”“帮我写 PPT” | 新建独立任务（task A / task B） |
| `status_query` | “周报进度如何” | **直接读任务 A 的状态与 progress/children 回答**；不调用 Worker（0 成本），不改任务状态 |
| `instruction / info / control` | “周报加一个风险章节”“先别做 PPT 了”“补充数据在 uploads/x.csv” | 绑定到任务后，写入任务 **Inbox**；若 Worker 正在运行，排队等当前 run 结束/下一次 `worker.continue` 时注入；若任务已完成则重新调度一次 `worker.continue` 扩展；`cancel` 直接终止任务 |

#### 2.2 绑定优先级（最短路径 + 最确定优先）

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

#### 2.3 无状态 Worker 怎么“收到”后续消息？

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

#### 2.4 群聊多话题：按 Thread + Task 隔离

- **绑定键 =（conversation_id, thread_root_id, task_id）**，不是整个群：
  - 每个任务从自己的卡片/发起消息所在 thread 生长；后续在该 thread 内回复（含“进度如何”）自动归属该 task，不经过 Router。
  - 普通群聊消息没有 @数字员工 时不进入系统（保持 v2 的安静原则）；若开了“监听群内所有消息”的配置，也只能作为会话背景摘要，不自动新建任务。
  - Worker 的 Context Pack 只带：本任务契约、本任务 inbox、发起 thread 的必要上下文、项目上下文、相关经验——**不把整个群的所有讨论灌给每个 Worker**。
  - 多个任务同时在同群运行：每个 task 有独立 inbox/progress/workspace，互不串台；Router Pack 给 active_tasks 列表只用于消歧。

#### 2.5 示例（三句话）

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

### 3. 需要的接口/数据模型增量（下一步实现）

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

### 4. 什么时候不需要 Router

- 明确线程回复 / 引用卡片 / task id / 按钮操作（查看进度、取消、验收）→ 代码直接映射，不花 LLM 调用；
- 单聊或任务线程里只有一个活跃任务 → 默认绑定（除非消息明显在提新任务，如“再帮我写个 PPT”）；
- 纯状态查询且只有一个匹配任务 → Status Responder 直接答；
- 只有“群聊平铺、多个活跃任务、语义不清（如‘那个怎么样了’）”才走 Router 分类或 clarify。

### 5. 结论

- 需要**任务级绑定/路由**，不需要“路由回同一个 Worker 进程/会话”；v3 Worker 无状态，绑定同一个 `task_id` 即可。
- “周报进度如何”：若绑定到 task A → **直接由任务状态/进度记忆回答**，不触发 Worker，也不新建任务；如未绑定/无 @，按群聊安静规则不触发。
- 真正要修改任务（加需求/补充资料/返工）→ 绑定 task A → 写 Inbox → 当前 run 结束后自动 `worker.continue` 注入；不打断正在运行的 Worker。
- v2 目前没有这套绑定/Inbox，所以三句话会变成三次独立 Planner 触发（且群聊无 @ 不触发）；这正是 v3 要补的关键能力。

### 6. 如果确实需要与 Worker 直连

先区分三种“直连”，不要混成一个：

| 需求 | 例子 | 推荐做法 | 是否破坏无状态 |
|---|---|---|---|
| **A. 实时旁听（只读）** | 想看 Worker 正在读什么文件/跑什么命令/卡在哪 | 流式事件通道：任务事件 SSE/WS + bridge live 快照；Worker 的 progress/decisions 写回 Context Service，前端订阅任务事件 | 否 |
| **B. 实时插话/打断（控制）** | “周报别调研了，先出提纲”“取消 PPT” | 默认走 Task Inbox；紧急用 **Control lane**：`cancel` 当前 run → 用包含 inbox 的新 `worker.continue` Pack 重跑；或拆短 run（checkpoint）让插话在一个 step 内生效 | 否（仍是每次新 run） |
| **C. 真·直连交互会话（配对/调试/接管）** | 人要和同一个 ACP 会话多轮对话、实时看流、审批权限、随时接管 | 新增可选 **Interactive Worker Session**：持久的 ACP 连接 actor + WebSocket/IM thread 双向通道 | 是（仅此模式；与默认任务执行隔离） |

#### 6.1 技术约束（ACP 的真实能力）

- ACP 一个 session 同一时刻只能有 **一个 `session/prompt` 请求在进行**；过程中通过 `session/update` 流式通知（文本/思考/工具调用），通过 `request_permission` 请求权限。
- 支持 `session/cancel` 通知取消当前 turn（是否及时停止取决于适配器）；`session/load` / `session/resume` 用于在新进程恢复会话。
- 我们现在 `acp-bridge` 的 `run_acp_with_live` 是**一次 HTTP run = 一个子进程 + 一个 prompt**；`cancel` 目前是结束连接/终止子进程，**不是**“对同一连接发 session/cancel 后继续下一轮”。
- 所以“直连”有两种实现层级：
  1. **不改造 bridge（推荐先做）**：只读 live + Inbox/Control（B/A），不追求向运行中的 prompt 塞文本；
  2. **改造成持久会话（C）**：在 bridge 增加 session actor / 双向通道。

#### 6.2 B（实时插话）的推荐实现：Inbox + Control lane

1. 消息进入 Task Inbox（`instruction/info`），Status Responder 立即回执；当前 run 不被普通插话打断。
2. **紧急控制**：`POST /api/v3/tasks/{id}/control {action: "cancel"|"steer"|"pause"}`：
   - `cancel`：调 gateway/bridge 取消当前 run（记录取消原因），任务置 `cancelled` 或等待重排；
   - `steer`：取消当前 run → 把 Inbox 里未处理消息 + 用户最新指令合并进新的 `worker.continue` Pack → 立即启动新 run（如果原 run 留下工作区文件/进度，Pack 的 progress/evidence 会带上，不丢进度）。代价是当前 turn 已做但未落盘的思考丢失；所以 Worker 规范要求“边做边写 progress/证据/落盘”。
3. **降低插话延迟**：让 Worker 的 run 变短——每完成一个子任务/阶段就 `context_write` + `task_report`，由 Runner 检查 Inbox；有插话就在下一 run 注入。任务树（`task_spawn`）天然鼓励把长活拆成短 run。
4. 只读实时层：`Task Runner` 提供 `GET /api/v3/tasks/{id}/events`（SSE/WS），聚合 context-service 的 progress/记忆写入、子任务状态变化、ACP live 工具调用（从 bridge `/api/acp/live/{run_id}` 轮询转发）。IM 卡片/演示台订阅它即可“看着 Worker 干活”。

#### 6.3 C（真·直连交互会话）的设计草案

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

#### 6.4 什么情况下值得做 C

- 需要人机配对完成复杂调试/探索（探索步骤不可预知，计划/任务拆分失效）；
- Worker 卡住需要人实时接管看日志、改方向、批权限；
- 客服/专家工作台需要实时看 Worker 每一步并随时插话；
- 反之：普通“提需求 → 等交付物”的异步任务不需要 C，B 的 Inbox + 只读 live 已足够，保持无状态的可替换/可重放优势。

### 7. 多个活跃任务时，“加一个风险章节”到底加到哪？

场景：群里同时有 task A（周报，运行中）和 task B（PPT，运行中），用户只说“加一个风险章节”，没有说加到哪个任务。**原则：能确定就确定，不能确定就一次问清，绝不静默猜。**

#### 7.1 消歧优先级（确定性越强越优先）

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

#### 7.2 澄清卡片（结构化、一次问清）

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

#### 7.3 用户粘性（sticky）的更新与边界

- 状态存在任务绑定存储：`(conversation_id, sender_id) -> { last_task_id, last_task_at }`；
- 任何消息明确指向/查询/修改某 task（线程回复、显式目标、按钮、status_query、followup）后更新；
- 新建任务会更新该用户的 sticky 到新任务（避免“刚说写周报，又说加风险章节”被误绑到旧 PPT），但显式线程回复仍按线程优先；
- TTL 过期后不再默认绑定，退回 Router/clarify；
- 群聊按**用户**独立 sticky，不是整个群共享：甲刚问过周报，乙说“加风险章节”时乙的 sticky 为空 → 乙会被问清，而不是跟甲的周报走。

#### 7.4 例子

| 上下文 | 用户说 | 判定 |
|---|---|---|
| 在 task A（周报）thread 内 | 加一个风险章节 | 直接 task A（线程优先，不调 Router） |
| 群里平铺，上一句（同一用户）刚问“周报进度如何” | 加一个风险章节 | sticky = A（周报）→ task A；回执中注明“已加到周报任务” |
| 群里平铺，没有上文，A/B 都在运行 | 加一个风险章节 | 两个都合理 → clarify 卡片给 [周报][PPT][两个都加] |
| 群里平铺，B（PPT）已取消/完成归档 | 加一个风险章节 | 只剩 A 活跃 → task A（候选唯一） |
| 群里平铺 | “PPT 加一个风险章节” | 显式目标 → task B，不调 Router |
| 群里平铺，pending 在问 A/B | 用户点 [周报] | pending 解析 → task A，不再调 Router |
| 群里平铺，甲刚问周报，乙说“加一个风险章节” | 乙无 sticky、A/B 都可能 | clarify（按乙的视角提问），不跟甲走 |

---

# 四、交互场景全景表（场景 → 用户行为 → 系统判定 → 结果）

> 目的：把“用户在 IM/任务接口里做的每一种动作 → 系统如何判定 → 结果/状态”列全，避免遗漏交互分支。
> 配合阅读：`TASK-BINDING.md`（任务绑定/后续消息/直连）、`CONTEXT-SERVICE.md`（上下文/工具）。

### 0. 统一词汇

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

### 1. 入口过滤（消息要不要进入系统）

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

### 2. 路由与意图（Router 决策）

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

### 3. 新任务执行（Worker 无状态、任务树、重试）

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

### 4. 任务运行中的后续消息（Status / Follow-up / Control）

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

### 5. 交付与验收

| ID | 场景 | 用户行为 / 输入 | 系统判定 | 结果（用户可见/状态） |
|---|---|---|---|---|
| A1 | 接受交付（human 验收） | 点“接受”/回复“可以” | `task_action(accept)` | 任务 done/archived；通知发起人；经验采集 |
| A2 | 驳回并给意见 | 点“驳回”填写“缺少风险章节” | `task_action(reject)` + revision_note | 同任务 rework：回到 running，`worker.continue` 带 rejection 原因；旧产物保留/更新；不计为新任务 |
| A3 | 验收卡片上追加要求 | “加一页总结再交” | followup/reject 等效 → rework 同任务 | 同上；反馈写入 lessons |
| A4 | 验收忽略/超时不操作 | 一直不点接受/驳回 | 保持 `waiting_acceptance`（按策略提醒/超时） | 不自动判定通过；可管理员/发起人后续处理 |
| A5 | 对已完成任务发起“新版本” | “按这个再做一份下周的” | 视措辞：`再/另做` → 新任务；`改这版` → reopen follow-up | 新任务或同任务扩展；回执说明归属 |
| A6 | 查看/下载产物 | 点交付卡产物，打开预览/下载 | `task_action/view` | 返回产物 URL/预览；不改变任务状态 |

---

### 6. 群聊 / 线程 / 多任务消歧（绑定规则）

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

### 7. 直连/交互模式（可选 lane）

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

### 8. 异常、并发与边界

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

### 9. 最小必测矩阵（验收用）

按“入口 × 意图 × 任务状态 × 绑定来源”抽样：

1. 单聊：闲聊 / 含糊→回答→任务 / 简单任务 / 复杂任务树 / 进度 / 追加 / 取消 / 驳回返工 / 完成后再改。
2. 群聊 thread：上述同样动作在 thread 内（不调 Router，直接绑定）。
3. 群聊平铺：未 @（忽略）；@ 单任务（fast path）；@ 多任务显式目标；多任务无线索→澄清按钮 → 选择/两个都加。
4. 状态：running / waiting_children / waiting_input / waiting_permission / waiting_acceptance / done / failed / cancelled 各做一次 status_query 与 followup。
5. 异常：Router 超时、Worker 失败重试耗尽、取消竞态、Context 降级、服务重启续跑。
6. 直连：接管→发言→停止→权限→退出交回（可选 lane）。

---

# 五、全量问题库（Q1–Q90）

> 用法：这份清单从用户发出第一条消息到任务结束/追加/验收/直连/异常的全链路，把**必须回答或明确默认策略**的问题全部列出。
> 用途：① 产品/架构评审逐条确认；② 转成测试用例/E2E 场景；③ 实现时作为 checklist，避免交互分支漏实现。
> 配套：`INTERACTION-MODEL.md`（场景→行为→结果全景）、`TASK-BINDING.md`（绑定/后续/直连）、`CONTEXT-SERVICE.md`。

### A. 角色、边界与状态（Q1–Q6）

1. Router 的决策集合是否只有 `reply / clarify / dispatch / followup / status_query / control`？遇到复合消息是否允许一次返回多个动作？
2. Worker“无状态、无人设”的边界：是否允许 ACP `session/resume/load` 仅作为传输层优化（非权威状态）？换 Worker 进程/换适配器后必须等价吗？
3. 数字员工的岗位/人设/口吻放在哪里（组织资料 ctx？任务契约？Skill？）？谁能修改？Worker 应默认读取还是按需读取？
4. Worker 自拆任务树：允许的最大深度（建议 4）、单任务子节点数、并发上限、总预算（时间/token/费用）分别是多少？超限如何收口？
5. 任务状态集合是否就是 `queued / running / waiting_children / waiting_input / waiting_permission / waiting_acceptance / done / failed / cancelled`？是否支持 `paused`？各自允许的操作是什么？
6. 哪些状态是终态？完成后多久还能“追加/重开”？failed/cancelled 可否被 follow-up 复活，还是必须新建/确认？

### B. 入口、过滤与触发（Q7–Q15）

7. 群聊里**没有 @ 数字员工**的普通消息是否完全忽略？是否可以/需要作为“会话背景”被后续 @ 引用？如果团队要监听的群怎么配置？
8. 群聊里 @ 了**多个数字员工**（如 @周报助手 @PPT助手）怎么处理：每个 bot 各接一份任务，还是汇总成一个任务？会否重复建任务？谁负责合并？
9. 单聊人类↔数字员工是否每条消息都触发？数字员工↔数字员工触发规则是什么？如何防 A↔B 互相触发无限循环？
10. 发送者停用、非群成员、被移出群、无项目权限时：静默忽略还是明确告知？发到哪个会话？是否审计？
11. 重复投递/网络重发/用户连点：幂等键是 `message_id` 还是 `trigger_id`？命中后返回原结果还是提示“处理中”？
12. bot 自己的消息、卡片反馈、按钮回调、系统通知：如何统一排除触发？按钮回调走哪个入口（不算用户消息）？
13. @all、转发消息里出现 bot 名、引用消息里带 @：算不算触发/绑定？如何避免误触发？
14. 空文本、仅附件、超大附件、不支持类型、上传失败：分别返回什么？附件如何关联到任务/上下文？
15. 消息编辑/撤回如何处理？已触发/已入 Inbox 的消息能否撤回或追加更正？未处理的 pending 如何失效？

### C. 意图路由与澄清（Q16–Q26）

16. Router 如何区分 `reply / clarify / dispatch`？是否设置信度阈值？低置信度时默认澄清还是尝试作答？
17. 需求含糊时一次问几个问题？是否强制只问一个？建议选项从哪来（模板/历史/模型）？用户不回答会怎样（TTL/提醒）？
18. Router 澄清的 pending 存在哪里、TTL 多久？用户下一句是答案、是“算了”、还是完全新任务，怎么分别处理？
19. 如何判定“新任务” vs “修改已有任务”：例如“再写一份周报” vs “把周报改一下/重新做一版”？是否需要显式措辞规则表？
20. 同一句混合多意图（“周报进度如何，另外写个 PPT”“加个风险章节再取消 PPT”）如何拆分？动作执行顺序与失败补偿是什么？
21. 用户明确指定执行者/数字员工/agent（“用 codex 写”“@PPT助手”“/agent dsh”）：可用性/未知 agent/不适配任务时怎么处理？
22. 高风险/越权/违规请求（删生产库、读别人私聊、导出密钥）由哪层拦截？回复什么？哪些动作必须走人工审批？审批被拒后如何？
23. Router 超时、输出非法 JSON、模型不可用：确定性 fallback 是什么？如何保证不误建任务、不静默吞消息？
24. 多候选任务时如何打分/设阈值？“两个都加”“都取消”“全部”等集合指代如何解析？部分成功/失败如何回执？
25. 系统状态类问题（“服务正常吗”）与任务状态查询如何区分？哪些走纯读工具、哪些走 Router？
26. 用户发“你好/谢谢/你是谁/怎么用”等：回复内容、是否附带快捷入口（快速上手/最近任务）由谁定义？

### D. 任务绑定、群聊与消歧（Q27–Q38）

27. 任务绑定的权威键是什么：`conversation_id + thread_root_id + task_id`？是否支持跨频道/跨会话引用同一任务？
28. 群聊平铺、多活跃任务、无任何线索（“加一个风险章节”）时的澄清卡片候选如何排序/展示？最多几个候选？包含哪些状态信息？
29. 同用户 sticky `last_task` 的 TTL 多久？何时更新（提问/进度/追加/新建）？换群/私聊是否隔离？服务重启是否保留？
30. 不同用户的 sticky 是否隔离？甲刚问过周报、乙说“加风险章节”应跟甲还是重新澄清？
31. 新建任务是否更新该用户 sticky？显式 thread 回复与 sticky 冲突时谁优先？显式任务名覆盖 thread 默认吗（在周报 thread 里说“PPT 加风险章节”）？
32. 任务完成后多久内“追加类”消息默认绑定旧任务？超过多久改为新建/澄清？
33. 在任务 A 的 thread 里讨论别的任务 B，是否允许？如何判定是 B 的修改还是 A 的讨论内容？
34. 多数字员工在同一群/同一任务中协作时：任务归属谁？@ 两个 bot 是双任务还是同任务多协作者？角色/权限如何分？
35. 私聊任务在群里被问/群任务在私聊被问：可见性与权限如何校验？会不会泄漏私聊内容/产物链接？
36. 引用/转发/跨频道消息作为输入时，引用内容归属哪个任务？原文里的附件/链接怎么进入任务上下文？
37. 用户手动输入 task_id/卡片链接来定位任务：是否支持？如何校验存在与权限？找不到时回复什么？
38. 用户混淆任务（“那个加风险章节”）：确定性绑定失败后何时调 Router，何时直接澄清？澄清回答的短文本（“周报”“第一个”“两个都加”“都不是”）如何映射？

### E. Worker 执行、任务树与重试（Q39–Q49）

39. Worker 何时/如何拆子任务（task_spawn）？拆分的粒度/数量/深度限制？是等待子任务还是 fire-and-forget？
40. 多个子任务并行时的并发限制/公平性/资源预算？子任务能指定不同 Worker/数字员工/项目吗？跨项目权限如何收敛？
41. 子任务部分失败/取消时：父任务是继续汇总、标记部分失败、自动重试还是失败？子任务产物/证据如何并入父任务？
42. Worker `needs_input`：问题如何呈现（卡片/文本/选项）？用户回答如何绑定该任务？答非所问/超时/多任务 pending 如何区分？
43. Worker 权限请求：哪些操作必须人工批准？允许一次/总是/拒绝的作用域（本轮/本任务/本会话/永久）？拒绝后 Worker 必须如何继续？
44. 自动重试策略：次数/退避/幂等；是否保留上次工作区/产物/进度？attempt 如何展示？手动“重试”与自动重试是否等价？
45. 超时/预算耗尽/ACP 适配器不可用/API 限流/进程崩溃：降级适配器还是直接 failed？用户可做哪些动作（重试/改派/取消）？
46. 服务重启/Worker 挂掉后 running 任务如何恢复？如何避免重复执行/重复付钱/重复写产物？
47. 无状态 Worker 的长任务如何 checkpoint（progress/evidence/文件落盘节奏）？Context Service 故障时怎么继续/降级？
48. 取消/暂停/恢复/steer 的语义：立即终止 vs 当前 step 后生效？已产出的文件/进度/子任务如何保留？取消后能恢复吗？
49. Worker 报告 `done` 但 checks 未过/无产物：系统是否接受？由谁判定交付合格（Worker/规则/人）？

### F. 运行中后续消息、状态查询与控制（Q50–Q62）

50. 进度查询应返回哪些信息：state、百分比、阶段、已用时、子任务进度、最近产物、阻塞原因（等人/等权限）？由模板生成还是 LLM？
51. 进度查询是否绝对不调用 Worker？对 `waiting_input/waiting_permission/waiting_acceptance` 的“进度如何”是否直接附上行动按钮？
52. 运行中追加需求何时生效：当前 run 结束后 / 下一次 `worker.continue` / 立即 steer？回执如何措辞避免用户误以为立刻生效？
53. Task Inbox 数据模型：字段、排序、幂等键、状态（queued/delivered/consumed/answered）、消费者确认、过期/清理？
54. 多条后续指令快速连发如何保证顺序？steer 与普通 instruction 的优先级？用户能否撤回/编辑已进 Inbox 尚未消费的指令？
55. 任务 done 后追加修改：reopen 同任务继续还是新建任务？旧交付/验收/产物如何保留？版本号/历史怎么展示？
56. 任务 failed/cancelled 后追加要求：直接重跑旧任务、新建任务、还是先澄清确认？谁承担重置成本？
57. 无活跃任务时“加一个风险章节”：是直接新建任务、回“没有任务”、还是澄清“要新建吗”？
58. 模糊追加且多活跃任务的澄清卡片：选项是否含“两个都加/都改/新建任务”？TTL 多久？用户不点超时怎么办？
59. 用户回答 pending 澄清（按钮/短文本/自由文本）如何解析？答错、答非所问、多个 pending 并存怎么处理？
60. 控制指令（取消/暂停/重试/steer）是否需要二次确认？取消运行中任务如何防误操作？多任务未指定时如何选？
61. 取消/完成竞态、验收/追加竞态、快速连发/乱序：如何保证状态一致（原子状态迁移/锁/幂等/事件排序）？
62. 后续消息的“回执”标准：每条消息是否都回？谁回（Router/Status Responder/Runner）？在哪里回（原 thread/DM）？是否 @ 发起人？

### G. 交付、验收与经验（Q63–Q68）

63. 验收策略 auto/rule/human 何时决定？human 验收超时/无人处理怎么处理（提醒/保持/超时失败/自动关闭）？谁有权验收（发起人/群成员/管理员）？
64. 驳回必须填原因吗？驳回=同一任务 rework 的边界；用户其实想“新做一版”如何识别？返工次数上限/无限返工如何防？
65. “再做一个/另做一版” vs “改这版”如何判定？交付后追加的边界（多久内算修改、多久算新任务）？
66. 产物预览/下载/链接的权限与有效期：群/私聊/跨团队/外部如何隔离？失效或删除后的行为？
67. 经验库自动采集：何时触发（根任务终态/子任务/取消/失败）？是否需人工发布？反面教材如何标记？DM/私聊如何脱敏？
68. 经验引用/复用/反馈如何归因（RootWork.experience_refs → reuse/success）？用户能否关闭采集/删除经验？

### H. 异常、权限、审计与度量（Q69–Q77）

69. 每类错误（Router 失败、Worker 失败、Context 失败、网络超时、取消）用户看到什么文案？是否可重试？谁被告警？
70. Context Service/上游（im/orchestrator/experience）不可用时的降级：允许用缓存吗？缓存 TTL/一致性/过期策略？哪些能力必须禁用？
71. 权限校验在哪几层（入口成员检查、Router scope、Context token、Worker 工具、交付产物）？无状态 Worker 拿什么凭证访问 Context/任务工具？凭证作用域/过期？
72. 敏感信息（密钥/token/私有消息/客户数据）如何脱敏、隔离、保留？消息编辑/删除会否从上下文/Inbox/经验中清除？
73. 审计覆盖哪些交互字段：原始消息、绑定/target 选择理由、Router 决策、澄清与回答、Inbox 消费、控制/取消、接管、权限审批、交付/验收？能否回放？
74. 幂等与重复副作用：重复触发、取消重试、重启恢复、task_spawn 重试、Context 写入重试，如何保证只生效一次/可去重？
75. 并发限制与排队：每用户/会话/群/项目/全局的任务并发、Worker 并发、直连会话并发？超载时如何反馈/排队/拒绝？
76. 成本/预算：每次任务/子任务/重试/steer 如何计量？超预算通知谁？能否暂停/降级模型/停止？
77. 指标与验收：如何计算路由准确率、误绑率、澄清率/澄清成功、状态查询占比、后续消息延迟、成功率、返工率、人工介入、成本？用什么离线回放/AB 验证？

### I. 直连/交互模式（Q78–Q84）

78. 直连/接管的触发条件：哪些角色可以？任务必须处于什么状态（running/waiting_input/任意）？是否需要管理员开关/审批？
79. 进入直连时当前自动 run/子任务/排队 Inbox 如何处理：等待当前 step、取消当前 run、还是暂停队列？任务状态如何显示？
80. 直连会话中用户再发消息：Worker 正忙时排队还是立即打断？ACP `session/cancel` 的时机与确认？同一会话能否多客户端同时连接？
81. 直连中权限请求如何呈现/审批？是否仍允许自动批准？超时/无人响应怎么处理？
82. 退出直连/断线/超时：会话摘要/进度/产物如何写回？交回后台 Worker 用 `worker.continue` 还是等验收？如何避免两个执行者同时写同一任务？
83. 直连的并发/资源限制与审计隐私：每任务/每用户/全局会话上限？完整对话如何存储/脱敏/保留？其他群成员/管理员能否旁观？
84. 是否允许无任务直接开启直连会话（纯聊天/即时协作）？若允许，如何沉淀成任务/经验/审计？若不允许，如何引导先建任务？

### J. 覆盖验证（Q85–Q90，用于把清单变成可执行测试）

85. 上述每条问题是否都有明确“默认答案 + 谁能改 + 可观测行为”？未定的如何标记为 open question？
86. 是否有一张“输入消息 → 决策/绑定 → 任务状态迁移”的状态机/决策表可自动生成测试？
87. E2E 场景矩阵是否覆盖：单聊/群 thread/群平铺/未 @/多 bot/多任务消歧/所有任务状态 ×（status/followup/control/accept/reject）？
88. 异常与竞态（Router 超时、Worker 失败重试、取消竞态、重启恢复、Context 降级、并发指令）是否每个都有测试？
89. 直连模式是否 coverage：进入/消息/停止/权限/退出/断线/越权/并发上限？
90. 是否有可重复的确定性回放（mock executor） + 真实模型灰度对比（成功率/误绑率/澄清率/追加延迟/成本）？

