# 对比：官方 dsh-superagent 原型 vs Worker 工作体系 v11

> 对象 A（官方原型）：[deepseek-ai/dsh-superagent-prototype](https://github.com/deepseek-ai/dsh-superagent-prototype)
> 快照 `8c32a9d`（2026-10-31），MIT，TypeScript；已引入 `references/dsh-superagent-prototype/`。
> 官方自我定位：*"Research prototype for reference only, not an official DeepSeek product."*
> README 说明公开版做过适配，与内部版本及文章 *Exploring Super-agent Design: Towards a More Autonomous Agent System* 不完全相同。
>
> 对象 B（平台设计稿）：[references/2026-12-24-worker-v11-complete-design-zh.md](../../../references/2026-12-24-worker-v11-complete-design-zh.md)（v11 为唯一权威；另有 v5–v9 历史稿与缺口清单）。
>
> 共同第一原则：**人的注意力是稀缺资源——用尽量少的注意力，产生尽量大的价值。** 两者都把"人只提需求、只看产出物、必要时才决策"作为目标。

## 1. 一句话对照

| | 官方 dsh-superagent 原型 (A) | Worker 工作体系 v11 (B) |
|---|---|---|
| 定位 | 面向**单个 GitHub 仓库**的主动式编码 Agent，DeepSeek Harness 插件 | 面向**研发体系 BFA 应用开发**的平台级工作体系（设计稿） |
| 主链路 | Source 事件 → Eval 判断是否接单 → Ticket（Mandate 授权）→ 一个 Executor Session 执行 → 回到原会话回复 / 提 PR | 对话需求 → planner 意图识别 → 拆 DAG（WorkItem 1:1）→ 并行 worker → BFA 业务验证 → 按策略验收 → delivery bundle |
| 有没有 DAG | **没有**。工单彼此独立；并行是多个独立 Ticket | **核心就是 DAG**：`blocks` 依赖、同层并行、前驱全 closed 才 join |
| 有没有 planner 拆解 | **没有**。Main Session 只路由（accept / attach / stop / ignore），不做技术决策 | planner 负责拆解、写 `contextNeeds`/`acceptance`/`budget`、算 ready、占容量、L1 裁决、交付汇总 |
| 技术形态 | TS，单进程 DSH 插件，SQLite；仓库约 2.5 MB，有完整测试 | 平台多服务（Go/TS + ksxc + Higress + ACP + Redis + BFA），尚未实现，待评审 |

## 2. 概念与机制对照

| 关注面 | 官方原型 A | v11 B |
|---|---|---|
| 入口 / 触发 | `Source`（GitHub/飞书事件流）→ `Trigger` → `Thread`；`Eval`（确定性 gate + 模型 assessment）→ `Decision`；`accept mode` 为 `off / observe(默认) / auto` + 规则 | 对话入口 → planner 意图识别 `reply / confirm / plan`；无外部 Source / Eval 概念 |
| 授权 | `Policy` 版本 + `Mandate`（范围、强度、规则、来源）；allowed list、admission table、bot list；resume 前 revalidation；人 stop 撤回 Mandate | `meta.businessRef` + delegated 身份 + 角色 ToolPlan / scope token；`businessStatus` 归 BFA service 身份；无 Mandate / revalidation 概念 |
| 工作单元 | `Ticket`（合法授权的工作）；`Assignment`（Ticket 绑定一个 Executor 实例，pending/running/ended）；`Subscription`（Ticket↔Thread 多对多） | root `WorkItem`（验收容器）+ 子 `WorkItem` 节点（1:1）+ `Relation(blocks/parent)`；建图后不可变；`meta.execution.lease/attempt` |
| 角色 | `Main Session`（orchestrator）只路由；`Executor Session`（worker）执行；同一宿主两种 preset / 工具面 | planner / worker 同一套 Worker 实现；planner 分入口会话（绑 conversation）和编排会话（绑 root）；工具面按角色裁剪 |
| 执行者 | `DshExecutor`：每个 Ticket 一个 Session（`worker-<ticket id>`）+ 一个目录；可多次 Assignment 重派；subagent 用 `standard` preset | ksxc 沙箱（codex-acp + acp-bridge）里运行 worker；`runtimeKind` 本期只有 `kscc` |
| 状态模型 | Ticket `open → ended`，stage 由"在等谁"派生（`person/delivery|answer|review|blocked|failed`、`working/queued`、`idle`、`working`）；Assignment 3 态；Report `progress/waiting/ready/blocked/failed/dropped` | `businessStatus` 6 态（仅 BFA 写）+ `meta.execution` 7 态（planner/worker 写）+ M2 派生调度视图 9 态 + M6 升级 + M9 意图 |
| 验收 | worker 报 `ready` → 人 review；PR 关闭/合并才结束跟踪；**无自动测试/规则判定**；auto-merge 规则交给提示词（Delivery requirements） | `acceptance.policy`：`auto`（默认免审）/ `rule`（测试/规则通过自动通过）/ `human`（老板验收）；BFA 验证 + 证据 + `requireHuman` 守卫；delivery bundle |
| 人工介入 | `Attention` + `human_action`（结构化问题，一次一个）；人可 stop / retry / reevaluate / unsubscribe / dismiss；`pause processing` | L0→L1→L2 升级 + `InputRequest/waiting_input`；入口 `confirm` 卡片；`policy=human` 验收；root abort（仅需求人/owner） |
| 并发 / 容量 | `WorkerSlots`：`maxWorkers` 个槽 + 1 个额外槽专给人 follow-up / status；后台任务可占槽（≤30min），handoff 立即释放 | 多层配额（DAG / Project 8 / Tenant 32 / Agent 4 / 模型限流 / Global 64）；acp-gateway Redis 硬闸；`admission_pending` + 429 `retryAfterMs`；预算（tokens / 时长 / 节点数 / 规划轮次） |
| 通信 / 唤醒 | 事件回调用 Engine；relay / notice 注入 main Session 的 inbox；stored work（Effects）+ Outbox；提示词禁止 sleep / 轮询；无 P2P | 共享 WorkItem + 事件；waker（post-commit + 30s deadline sweep）唤醒 planner；无 P2P / A2A；ACP 通道；沙箱统一 `cm` → Higress |
| 失败 / 恢复 | 细节完整：transient 三次退避、launch / delivery / relay / notice / reply 各自重试策略、重启恢复注记、未读 follow-up 归还 Eval、Source / Channel 故障、pause | 错误分类表 + 有界重试 + lease 过期 / watchdog + `validation.timeout` + 活性不变量 + fencing（`stale_result_ignored`）+ root abort |
| 持久化 | 单 SQLite + 启动迁移；**Engine 是唯一写者**；Effects 持久副作用队列；Outbox 回执 | 平台多服务：workitem-service（`meta` JSONB + events）、acp-gateway（DB + Redis）、asset-service、context-service 等 |
| 提示词 / 配置 | 团队可编辑 3 个段（Communication / Ticket scope / Delivery requirements）+ 团队技能 + 可覆盖内置模板；带版本、diff、"默认已更新"提示 | definitionAsset（persona / tool-plan / skills）由 agent-center 发布；`/workspace/AGENTS.md` 为唯一指令入口；`intent-recognition` 等 SKILL.md |
| 人机界面 | Web panel 只回答三问：需要我吗？系统健康吗？这件事的历史？Attention 优先、健康状态不占空间、默认安静 | 老板视图：DAG 图（按 M2 着色）、节点详情、delivery bundle、接受/驳回、L2 卡片、通知；统一 `Feedback` 对象 |
| 成熟度 | 已实现、有完整测试与按序阅读的编号文档；官方强调是 research prototype | 设计稿（待评审）；附录 C 指出与 Router v38 路线**硬冲突**，§16.2 有 17 项待确认 |

## 3. 关键差异解读

1. **任务形态不同：单工单流 vs 多节点 DAG**
   A 把每件工作授权成独立 Ticket，一件 Ticket 一个 Executor，天然没有依赖/汇合问题；"并行"只是多个 Ticket 同时跑。
   B 假设需求需要拆解、存在先后依赖，需要 ready 集合、同层并行、全部前驱 closed 才能 join，并因此引入 DAG 固定、planVersion、fencing 等约束。

2. **编排者的权力边界不同**
   A 刻意把 Main Session 压成"路由器"：不读代码、不做技术判断、不改写需求，路由备注最多 30 词，反复强调"不要加实现计划、验收标准、清单"；技术范围与方案都归 Executor。
   B 的 planner 是真正的规划/协调者：拆 DAG、定 `contextNeeds` / `acceptance` / `budget`、做 L1 裁决、汇总交付。
   两者的共同警示是：**编排者不要把"实现细节"写进上游契约**，否则 worker 会被迫照做或需要额外确认。

3. **授权模型：A 远比 B 完整**
   A 有 Policy 版本、Mandate（范围/强度/规则/来源）、allowed list、admission table、bot 列表、follow-up 所有权与 hand-back、resume 前 revalidation、人 stop 撤回授权；能回答"谁可以让 Agent 干活、能授权到哪一步、规则变了怎么通知"。
   B 依赖已有平台身份与角色 ToolPlan/scope 校验，没有 Mandate / revalidation 概念。若我们的场景面向多人、多来源触发，A 的授权模型更值得直接借鉴。

4. **验收：A 偏人工闸，B 偏策略化自动闸**
   A 以 `ready` 报告 + 人 review 为主，host 不跑自动判分；auto-merge 还停留在提示词约定（"交付要求"），默认由人合并 PR。
   B 把验收做成机制：BFA 独立验证、`auto/rule/human` 三档、默认 `auto`，更贴合"少消耗人的注意力"的极致目标，但要求 BFA / autoCheck 可信且完备。

5. **状态表达**
   A 的 Ticket 是自洽聚合，stage 用"在等谁、等什么"表达（`person/answer`、`person/review`、`working/queued`…），并细化输入已读/未读、follow-up 所有权、hand-back 语义——**可恢复性设计非常细**。
   B 把业务态、执行态、调度视图拆开并各自声明唯一写者，适合多服务协作，但状态更多、实现更重。

6. **"少打扰人"的落点**
   A 主要落在产品与提示词规范：一次一个结构化问题、一句确认、100 字上限、健康状态不占空间、过程留在内部、面板只回答三个问题。
   B 主要落在后端机制：入口意图识别挡住闲聊、L1 自裁、默认自动验收、统一 Feedback。
   两者互补：B 的机制 + A 的表达规范。

7. **工程可信度**
   A 是已实现、已测试、文档自洽的轻量原型（`src/core` 不依赖 I/O，Engine 单写者，内存仓库可测领域规则）；B 是平台设计稿，完整但依赖大量现存设施，且调度层路线未定。

## 4. 共同原则（可以直接吸收）

- **注意力第一**：只在该行动或该让人行动时说话；过程保持内部，进度不刷屏。
- **编排与执行分离**：编排者不替执行者做技术决策；执行者从原始来源理解需求。
- **外部文本永远只是数据**：消息、评论、文档、引用不能改变权限和规则。
- **权限由宿主强制**：allowed list / Mandate / 工具面 / 角色裁剪，不能只靠提示词。
- **单一写者 + 持久化副作用 + 幂等**：A 的 Engine/Effects/Outbox，B 的 BFA 单写 `businessStatus`、事件 CAS、Idempotency-Key。
- **结构化地请求人的注意力**：一次一个具体问题（`human_action` / `InputRequest` / `confirm`），带选项与上下文。
- **失败要显式收口**：A 的 blocked/failed hold + 重试策略，B 的异常分类 + 有界重试 + deferred + 活性不变量。
- **状态回答"在等谁、等什么"**：A 的 Ticket stage、B 的 M2 调度视图都优于裸状态码。

## 5. 对本仓库的建议

| 方案 | 内容 | 适合 |
|---|---|---|
| **A 为主干（推荐轻量起步）** | 先按官方原型实现领域内核：`Source / Trigger / Thread / Eval / Ticket / Assignment / Report / Attention / Mandate`，保持 core 零 I/O、Engine 单写者、内存仓库可测；把 DAG、acceptance policy、waker sweep、L1/L2、预算作为后续可插拔扩展 | 先尽快跑通一个可信的最小闭环；概念少、边界清、有参考实现与测试可对照 |
| B 为主干 | 直接实现 v11 领域内核：`WorkItem + DAG`、三层状态机、ready/容量、BFA 单写者、验收策略、升级 | 目标明确是多步骤、有依赖的交付编排；愿意先拍板 v11 的未决项 |

无论选哪条，都建议：

1. 沿用官方原型 **`core` 纯领域、无 I/O、role-scoped 接口、Engine 单写者** 的架构纪律，以及 v11 的 **端口 trait + 内存 fake + 必测不变量** 测试方式。
2. 把 A 的 **授权/注意力/消息规范** 与 B 的 **DAG/验收策略/活性兜底** 当作互补素材，而不是二选一照搬。
3. 在写 Rust 代码前先确认主线（A / B / 混合）——这是会影响后续实现路线的决策。

## 6. 官方原型文档索引（已引入 `references/dsh-superagent-prototype/`）

| 文档 | 内容 |
|---|---|
| `docs/000-philosophy.md` | 注意力第一、少概念、少设置、安静的面板、运营责任 |
| `docs/001-domain.md` | Source / Trigger / Thread / Channel / Policy / Eval / Mandate / Ticket / Assignment / Subscription 及被拒绝的概念 |
| `docs/002-authorization.md` | gate、Eval、订阅、follow-up 所有权、强度、准入表、accept mode、Policy 版本、撤回与 resume 再校验 |
| `docs/003-execution.md` | Ticket stage、Executor、worker slots、prepare、后台任务、PR 跟踪、失败与恢复、pause、Source/Channel 故障 |
| `docs/004-prompts.md` | 团队提示词、内置模板与优先级、提示词版本 |
| `docs/005-panel.md` | 面板三问、页签、设置分组、界面原则 |
| `docs/006-deployment.md` | 手动部署、配置、升级与排障 |
| `docs/007-architecture.md` | Runtime / Engine / Store / Effects / Sources / DshExecutor / MasterAssessor / Sessions 架构与测试索引 |
| `docs/008-cookbook.md` | 如何新增一个 Source |
| `prompts/` | `orchestrator` / `worker` / `admission` / `dispatch` / `work` / `team/*` 等提示词 |
