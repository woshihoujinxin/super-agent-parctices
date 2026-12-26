# Worker 工作体系 · 缺口清单（Gap List）

> 日期：2026-12-24
> 状态：**待补齐清单**
> 对应设计：[v5 角色/能力](2026-12-24-worker-decision-execution-design-zh.md) · [v6 状态机](2026-12-24-worker-v6-dag-state-machine-design-zh.md) · [v7 单 Worker+角色/通道/cm](2026-12-24-worker-v7-single-worker-role-design-zh.md) · [v8 通信/完成感知](2026-12-24-worker-v8-a2a-and-completion-design-zh.md) · [v9 并行度](2026-12-24-worker-v9-parallelism-capacity-design-zh.md)
> **已补齐到完整方案 v11**：[2026-12-24-worker-v11-complete-design-zh.md](2026-12-24-worker-v11-complete-design-zh.md)
>
> 本文只列**还缺的设计项**（已定的不重复）。按优先级：P0 = 不补没法开工；P1 = 影响正确性/体验；P2 = 运维/成熟度。

---

## 0. 已覆盖（对照，避免重复）

- 角色模型（planner / worker 同一实现）、DAG = WorkItem + `blocks`/`parent` relations、WorkItem 1:1
- 生命周期（ACP Session / bridge / ksxc）、调用通道（沙箱侧 `cm` → Higress；平台侧 internal 直连）
- 状态机：WorkItem 业务状态 / 节点执行态 / DAG / ACP Session·Run / 升级 / 产物 / 装配
- 完成感知（workitem 事件 + 唤醒合入 workitem-service post-commit）
- 并行度与容量（多层配额 + admission_pending + 429/释放即唤醒）
- 能力外部化（connector + skill + persona）、`cm` 进 ksxc 的 5 步
- A2A 结论（本期不引入；预留 P2 适配层）

---

## 1. 数据与契约（P0）

| # | 缺什么 | 影响 | 建议 |
|---|---|---|---|
| G1 | **DAG 读取口**：`workitem-service` 只有按单个 WorkItem 的 `relation_list`；没有「按项目 / 按 root 读全量 WorkItem + relations（图）」的批量口 | planner 每轮算 ready 要 N+1 次查询；看板画 DAG 也拼不出 | 加只读 `GET /v1/projects/{projectId}/work-items:graph?rootId=`（返回 nodes + edges）或项目级 relations 列表 |
| G2 | **DAG 元数据落点**：`contextNeeds` / `acceptance` / `maxParallel` / `plannerSessionId` 放哪没定——`WorkItem.attributes` 要过 Ontology schema 校验（未知字段可能被拒） | 放 `attributes` 要么改 Ontology、要么被校验拒；放 `description` 不可查 | 定方案：①Ontology 新增 object/字段（最正）②workitem 新增 `planMeta JSONB` ③写 `workitem_events` payload + plan 查询口（退化） |
| G3 | **DAG 节点 `issueType` 未定**：复用 `requirement` 还是新增 `task`（Ontology object key） | 影响建卡校验、看板展示、BFA 动作映射 | 需求评审定；若新增 `task` 需 Ontology 发布 + BFA 支持 |
| G4 | **ACP 契约扩展未落**：`workerRole/role`、`session/prompt.params.clawmate`（workItemId/assemblyRef/contextNeeds）、`session/request_input`、`waiting_input` 状态、wake prompt 的事件 payload schema | 现在都是设计里的「🆕」，没有 wire 契约，双方没法并行开发 | 在 `libs/contracts` 定 TaskDAG v1、WorkItemMeta、WorkerEvent / WakeEvent、ACP prompt 扩展 schema + golden 测试 |
| G5 | **新连接器 / cm 工具清单**：`workitems`（CRUD+relations+events）、`context`（可选）、`acp` 控制面、BFA Action 工具；`cm` 进 ksxc（镜像/env/tool-plan/session-broker）未落地 | planner/worker 在沙箱内无法读写 workitem / 控制 ACP | 按 v7 §3.5 落地；先做 `workitems` + `cm` 进 ksxc（P0 最小闭环） |
| G6 | **事件/状态命名契约**：`execution_completed`、`escalation.*`、`capacity_blocked`、`planner_action` 等 eventType 未统一进契约；`workitem_events` 的 payload schema | 触发器、看板、审计各写各的 | 统一 eventType 表 + payload schema（放 `libs/contracts`） |

---

## 2. 调度与状态语义（P1）

| # | 缺什么 | 影响 | 建议 |
|---|---|---|---|
| G7 | **DAG 修订（revising）规则**：加/删节点、改 `blocks` 边、已 closed/运行中节点怎么处理、重规划后旧 run 的结果是否作废 | 现在只有状态图画了 revising，没有操作语义；改边可能造成「晚到结果覆盖新状态」 | 定规则：只增不改已 closed；修改前先 cancel 受影响 running worker；引入 `attempt/planVersion` fencing，stale 结果丢弃；重规划写 `plan_revised` 事件 |
| G8 | **失败分类 / 重试 / 超时 / 补偿**：错误 taxonomy（retryable/permanent/business）、退避、attempt 上限、planner 卡死 watchdog、worker run 超时回收、取消兄弟节点（DAG aborted）、空 DAG/无进展检测 | 未分类会盲目重试或直接失败；planner 卡死 DAG 不动；无进展（全部 blocked）无人发现 | 定义错误类表 + 重试策略（指数退避 + maxAttempts）；watchdog（planner inactivity、run duration、no-progress）；abort 时批量 cancel + release |
| G9 | **单活跃 planner 的存储与租约**：root WorkItem 怎么标 planner（`plannerSessionId`/assignee）、租约 TTL/续期、planner 挂掉由谁重建、waker 幂等/合并（eventId、debounce、串行队列） | 双 planner 双写 / 无人接管 | 在 WorkItem root 存 `plannerSessionId + lease`（或 session `conversationId=workitem:<rootId>` 反查）；租约到期允许接管；wake 用 `eventId` 幂等 + 合并窗口 |
| G10 | **预算 / 成本控制**：DAG/节点的 token 预算、时间预算（deadline）、最大节点数、最大规划轮次、模型成本上限；超预算熔断 + 通知 | "只提需求"模式下老板会关注成本；无上限可能烧钱 | 定 `budget {tokens, wallClockMs, maxNodes, maxPlanTurns}`；planner 建节点时分配；worker 汇报 usage；超限 deferred + 通知老板 |
| G11 | **沙箱池 / 会话策略**：并行需要 N 个会话；`reuse=true` 复用粒度（按 project/agent/session）、warm pool 预热与回收、会话空闲回收 | 冷启动慢、并行受沙箱创建速度限制 | 定「worker 会话池」：按 project×agent 预热 N（≤maxParallel）；空闲 TTL 回收；执行中不回收 |

---

## 3. 验收与人机交互（P1）

| # | 缺什么 | 影响 | 建议 |
|---|---|---|---|
| G12 | **验收机制（verify→closed）**：acceptance 标准怎么校验、老板/评估服务谁判、驳回语义（新 attempt 还是新 run）、验收证据 schema、auto-accept 规则 | "只关注产出物是否符合要求"的闭环缺核心验收面 | 定义 `acceptance` 检查项与证据；老板/评估服务（evaluation-service？）双轨；驳回记录原因 → 新 attempt；`requireHuman` 守卫（agent 不可 self-accept） |
| G13 | **根需求交付物汇总（delivery bundle）**：所有子节点 closed 后，给老板看什么？谁汇总（planner/汇总 artifact）？ | 老板只验收最终产出物——但没有最终 bundle 的生成与展示设计 | 定 `delivery` 汇总：聚合子节点 artifacts/结论清单 → 一个 delivery artifact / WorkItem 汇总；老板看 bundle 后 accept/reject |
| G14 | **BFA Action 接线表**：`open→fixing`、`fixing→verify`、`verify→closed` 分别走哪些 BFA action（或 workitem PATCH）；`ActionAttemptID` 谁生成；`rd-delivery` connector 目前只有 describe/validate（只读） | 迁移规则归 BFA，但实际写入动作没定义，无法实现「单一写者」 | 出具 transition → action/API 对照表；确认是否需要新建 BFA action 执行工具 / 扩 `workitems` connector |
| G15 | **老板视图 / 界面**：DAG 可视化（WorkItem+relations 投影）、节点态（含 admission_pending/waiting_input）、产物列表、升级问题卡片、接受/驳回入口、通知（IM/卡片） | 老板「只提需求」需要看得到进度、收得到提问与验收 | 定投影接口 + 页面：`workitem graph` + artifacts + events 时间线；通知走 card/IM；clarify 卡片复用 `agent-clarify` |
| G16 | **L2 澄清回复回传链路**：老板回答后如何把答案写回 WorkItem 并唤醒 planner/worker（卡片 → 后台 → 事件 → `session/prompt`） | 升级回路缺「答复落地」实现 | 复用 clarify card 机制：答复写 `workitem_events` + attributes；waker 唤醒 planner；planner `session/request_input` 回发 |

---

## 4. 安全与权限（P1）

| # | 缺什么 | 影响 | 建议 |
|---|---|---|---|
| G17 | **按角色的工具面硬权限**：planner 可用 `workitems` 写（仅本 root 子树）+ `acp` 控制（仅本 DAG）；worker 对 workitem 仅读 + 写自己证据，**不可改状态/关闭/启停他人**；skill/人设只是软约束 | 沙箱内 agent 可能越权改别的 WorkItem/启停别人的 worker | ToolPlan 按角色裁剪（planner 版 / worker 版）；服务端校验（connector 校验 token scope + workitem 归属）；`acp` 控制面校验 session 归属 |
| G18 | **系统身份 vs 委托身份**：planner 的认领/状态迁移、worker 的提交，是以需求人身份还是 service 身份；审计里的 actor | 用用户身份会伪造成「用户改的」；用 service 身份可能缺租户维度 | 定：用户发起的动作 = 委托用户身份；系统动作（认领/重试/挂起）= service 身份 + `X-Action-Attempt-Id`；审计区分 |
| G19 | **untrusted 内容 / prompt 注入防护**：CS 引用、项目文档、产物内容不能当指令；worker 不能因文档内容调用 `workitems` 关闭/验收 | 注入可导致越权动作 | 延续 CS `trust` 标注 + 引用正文分隔；验收/关闭只能人/BFA；worker 工具面不暴露 close；工具调用审计 |
| G20 | **跨项目/租户隔离**：planner/worker 只能操作本租户项目子树；`workitems`/`context` connector 的服务端作用域校验 | 跨项目泄漏/越权 | connector 期间强校验 tenant/project/root；引用读取按作用域；跨租户拒绝 |

---

## 5. 可靠性与可观测（P1/P2）

| # | 缺什么 | 影响 | 建议 |
|---|---|---|---|
| G21 | **端到端 trace 贯通**：`rootWorkItemId / workItemId / runId / sessionId / assemblyId / assetId / traceId` 在 workitem events、ACP events、CS、模型调用、artifact 之间串联 | 出问题无法归因「这个产物是哪个 run/哪次装配产的」 | 定 trace 字段规范 + 写入各事件；OTEL span：planner.turn / wake / worker.run / assemble |
| G22 | **planner 决策留痕（可解释）**：planner 为什么这样拆（DAG rationale、哪些假设、为什么驳回/重规划） | 老板/管理员复核「为什么这么干」需要理由 | 每次 planner turn 写 `plan_decision` 事件/plan artifact（goal → nodes rationale、放弃项） |
| G23 | **运维/故障恢复 runbook**：planner 卡死、worker 孤儿、waker 丢失、重复唤醒、晚到结果、acp-gateway 重启计数恢复、沙箱失联 | 无人值守会卡住 | 写 runbook + 定时巡检（no-progress、超时、孤儿 session 清理）；admission 计数多副本共享（放 DB/advisory lock 而非进程内存） |
| G24 | **灰度/回滚开关**：新链路 vs 现网 `cm delegate`/ACP 怎么并存、按什么开关切、values 三环境同步、connector 注册发布顺序 | 上线风险 | 定 env/feature toggle（如 `WORKER_MODE=off|shadow|on`）；发布顺序：connectors → cm/ksxc 镜像 → acp-gateway/waker → planner 启用 |
| G25 | **测试策略与验收矩阵**：fake workitem/acp/context 的集成测试、e2e（DAG 并行/join/升级/重试/修订/容量）、故障注入（planner kill、worker kill、429、事件丢失、重复唤醒、晚到结果）、golden 契约 | 没测试不敢滚动 | 列 test matrix + 必测不变量（幂等、单活跃 planner、fencing、预算、join） |

---

## 6. 建议补齐顺序（Top 6，先做能开工）

1. **G1/G2/G3**（DAG 读口 + 元数据落点 + issueType）——不然 WorkItem 上放不下 DAG 的语义
2. **G4/G5/G6**（契约 + 新连接器 + cm 进 ksxc）——不然沙箱内没法读写
3. **G9**（单活跃 planner 存储/租约/waker 合并）
4. **G14/G12/G13**（BFA 接线 + 验收 + 交付物汇总）——"老板只看产出物"的闭环
5. **G17/G18/G19/G20**（角色权限/身份隔离）——安全底线
6. **G7/G8/G10**（DAG 修订/失败重试/预算）——正确性与成本
