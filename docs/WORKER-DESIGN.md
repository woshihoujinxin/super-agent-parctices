# Worker 工作体系：设计沉淀

> 状态：设计沉淀（参考方案已收敛）；**Planner 与 Worker 已作为两个真实 Agent 角色落地**：
> Planner 与 Worker 都只走 **ACP 运行时**（`acp-gateway` + `acp-bridge` + ACP agent）。Worker Runtime 抽象只保留 ACP driver：
> 默认 `acp:opencode`；`acp:dsh` / `acp:codex` 等通过 ACP 适配器 + runtime 配置接入；确定性测试使用 `acp:mock`（mock ACP agent，仍走真实 gateway/bridge/ACP 链路）。
> 不再有本地 LLM loop、`agent-runtime` 服务、独立 `worker-runtime` crate 或 CLI driver。详见 [WORKER-RUNTIME.md](WORKER-RUNTIME.md) 与 [ACP-RUNTIME.md](ACP-RUNTIME.md)。
> 其余内核（lease/CAS、独立 BFA 服务与 businessStatus 分权、容量准入/配额、L0–L2 升级链、长驻 ACP 会话、沙箱隔离等）尚未实现。详见 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md) 第 5 节。
> 权威来源：[references/2026-12-24-worker-v11-complete-design-zh.md](../references/2026-12-24-worker-v11-complete-design-zh.md)（v11 唯一权威，已合并并替代 v5–v10）
> 关联：[VISION.md](VISION.md) · [ARCHITECTURE.md](ARCHITECTURE.md) · [CONVENTIONS.md](CONVENTIONS.md)
> 外部对照：[SUPERAGENT-COMPARE.md](SUPERAGENT-COMPARE.md)（官方 `dsh-superagent-prototype` 对比）

本文只沉淀结论、约束与落到本仓库的取舍；原始论证与历史稿见 `references/`。

## 1. 为什么引入这套设计

`VISION.md` 的目标是"人类只输入需求、只验收产出物、必要时才做决策"。v11 把这句愿景展开成可执行的机制：

- **入口**：先识别消息是闲聊/问答（直接回复）、信息不足（先确认）还是任务（建 DAG）。
- **自主闭环**：planner 拆 DAG、派 worker、按事件唤醒、超时兜底、失败重试、逐层升级。
- **验收**：worker 完成不等于结束；BFA 适配器验证业务结果，按策略自动通过或交老板验收，最终给出交付汇总。
- **可追溯**：状态、事件、裁决理由、产物引用全留痕。

## 2. 一页架构

```text
用户提需求
  → planner【入口会话】：意图识别 reply / confirm / plan
  → planner【编排会话】：建 root + 子 WorkItem（DAG）+ blocks/parent + meta
  → 算 ready → 申请容量 → 启 worker
  → worker 自己装配上下文（cm ctx）+ 工具/模型/技能，执行一个 WorkItem
  → 产物 → asset；写 meta.execution=done + 证据/事件（不写 businessStatus）
  → BFA 适配器验证 → 写 businessStatus（fixing→verify→closed 或返工/挂起）
  → waker 唤醒 planner 推进下一层
  → 全部子节点 closed → planner 出 delivery bundle → 老板按策略验收
```

分层职责：

| 层 | 组件 | 负责 |
|---|---|---|
| 人 | 需求人 / 老板 | 提需求、看产出物、L2 澄清、`policy=human` 验收、取消任务 |
| 编排 | planner（Worker role=planner） | 入口意图识别；建图、算 ready、申请容量、启停 worker、L1 裁决、交付汇总 |
| 执行 | worker（Worker role=worker） | 执行单个 WorkItem；写 `meta.execution`、证据、产物、升级请求 |
| 事实源 | WorkItem + Relation + Event | DAG 唯一事实源；状态与事件留痕 |
| 唤醒 | waker（合入 workitem-service） | 只叫醒 planner：post-commit 事件 + 定时 sweep；不写状态 |
| 业务 | BFA 适配器（可插拔，如 rd-delivery） | 业务验证；`businessStatus` 唯一写者；无绑定走默认验收适配器 |
| 运行时 | ACP gateway/bridge、sandbox、Higress、CM、context/asset 服务 | 会话/能力/上下文/产物（本仓库暂以端口抽象，不直接实现） |

## 3. 核心模型

### 3.1 一个 Worker，两种角色

同一套实现，靠 agentId / 人设 / 技能 / ToolPlan 区分，不是两个 runtime。

| | planner | worker |
|---|---|---|
| 会话 | 入口会话（绑 conversation）+ 编排会话（绑 root WorkItem） | 一个 WorkItem 一个会话 |
| 输入 | 用户消息 / root + wake 事件 | 一个 WorkItem + contextNeeds |
| 工具面 | `workitems`（本子树读写，不可写 businessStatus）+ `acp` 控制 + `ctx` + 模型 | `workitems` 只读 + 提交自身结果 + `ctx` + 业务连接器；无 `acp` |
| 不做 | 不执行 WorkItem、不验收、不写 businessStatus | 不拆 DAG、不启停他人、不验收、不写 businessStatus |

### 3.2 DAG = WorkItem（点）+ Relation（边）

- 节点 1:1 = WorkItem；root WorkItem 是"验收容器 + DAG 根"，不执行；有子节点的为拆解容器，**叶子才是执行节点**。
- 边：`blocks`（执行依赖：前驱 closed 后继才 ready）+ `parent`（归属层级，不参与调度）。
- **不另存 DAG / plan artifact**；`planVersion` 建图时固定（本期恒 1），图读取用 `work-items:graph`。
- **建图后不可变**：运行期只允许同节点 `attempt+1` 重试；改需求/改范围/改验收标准 = **取消整个 root → 重新提需求（新 root / 新 DAG）**，旧 root 只读归档。
- 防晚到结果：`attempt + planVersion + expectedVersion` CAS；过时结果记 `stale_result_ignored`，不改状态、不推进 DAG。

关键 `meta` 字段（存 WorkItem JSONB，由 planner 建图时写入）：

| 字段 | 回答什么 |
|---|---|
| `intent` | root 的入口意图结论（仅 `plan` 产生 WorkItem） |
| `nodeKey` / `planVersion` / `maxParallel` | 幂等键、建图版本、DAG 软并发上限（默认 4） |
| `contextNeeds` | 需要哪些上下文源、哪些必选、缺失策略（`escalate` / 仅记 degraded） |
| `executor` | 声明执行者（`runtimeKind` / `agentId` / `skillHints`） |
| `acceptance` | `policy: auto/rule/human` + `criteria` + `autoCheck` |
| `escalation` / `budget` | 升级策略与超时；token/时长/节点数/规划轮次预算 |
| `execution` | 执行事实：`state`、`lease(owner/epoch/expiresAt)`、`attempt`、`runId`、`result` |
| `planner.sessionId` / `lastPlannerTurnAt` | waker 唤醒目标与活性探测 |
| `deliveryBundle` / `businessRef` | 交付汇总产物；可选的业务对象绑定 |

### 3.3 状态分权（最重要的约束）

| 字段 | 谁写 | 语义 |
|---|---|---|
| `businessStatus` | **仅绑定的 BFA 适配器**（无绑定 = 平台默认验收适配器） | 业务/协作态：`draft → open → fixing → verify → closed`，可 `deferred`、返工回 `open` |
| `meta.execution` | planner / worker | 执行事实：`idle → claimed → running → waiting_input → done / failed / cancelled` |
| `workitem_events` | 各写者 append-only | 审计与唤醒依据 |

- worker 干完只置 `meta.execution=done` + `execution_completed`；`fixing→verify` 的唯一写者是 BFA。
- planner 不写 `businessStatus`，只读业务态做推进判断；单活跃靠 `meta.execution.lease` CAS，不靠业务态。
- 业务状态迁移由事件触发：worker `execution_started` → BFA `open→fixing`；`execution_completed` → BFA 验证 → `fixing→verify`（不通过 `fixing→open` / `deferred`）；`verify→closed` 按验收策略。
- 无业务绑定时（`meta.businessRef` 缺省）用通用任务节点 `issueType=task`，仍可运行。

状态机（v11 §5）：

- M1 业务态（6 态）、M1-E 执行态（7 态）。
- M2 调度视图（派生）：`blocked / ready / admission_pending / running / waiting_input / validating / verifying / done / failed`。
- M6 升级：`idle → raised → routing_l1 → routing_l2 → answered → resumed`，超时 `timed_out → deferred`。
- M9 入口意图：`received → recognizing → replied | confirming | planning → handed_off`（会话级派生，不落 workitem）。
- ACP Session/Run、产物、装配状态由运行时组件维护；本仓库实现领域内核时只建模必要部分。

## 4. 运行机制

### 4.1 入口意图识别（回复 / 确认 / 建卡）

契约 `clawmate.intent/v1`：`decision = reply | confirm | plan` + `confidence/reason`，`plan` 时携带 DAG。

| 消息 | decision |
|---|---|
| 闲聊 / 问答 / 查资料 / 解释 | `reply`（不建 WorkItem） |
| 需要交付物 / 跨系统操作 / 多步执行 / 隔离环境 | `plan`（建 DAG） |
| 意图不明 / 缺关键信息 | `confirm`（最多 1–2 个具体问题，不先建 DAG） |

原则：宁问不猜；简单任务用 root + 1 个子节点的单节点 DAG；纯问答不建卡；用户可纠正（先 reply 后 plan / 先 plan 后 abort）；闲聊不进 workitem-service，只记会话事件。

### 4.2 唤醒与活性（不静默卡死）

- **没有 P2P、本期没有 A2A**：planner 与 worker 只通过共享 WorkItem + 事件协作。
- **waker 不写状态**：合入 workitem-service，事务 post-commit 触发（按 root debounce 300ms）→ 读 root `meta.planner.sessionId` → `POST prompts` 唤醒 planner；失败走 outbox 重试。planner 是回合制会话，不会自己轮询。
- **定时兜底**：同一 waker 每 30s sweep 非终态 root，对各状态设 deadline；即使事件丢失也能补唤。
- **活性不变量**：应执行的 WorkItem 在有限时间（sweep + debounce，默认 ≤60s）内被推进到下一步直至 `closed`；异常（BFA 验证超时 10min、worker 死、预算超限、缺上下文、升级超时等）必须在有限时间内**显式收口**到 `retry(有界) / escalate / deferred / failed / cancelled` 之一，不允许静默停滞。
- 兜底要点：`validating` 超时 → `validation.timeout` + 唤醒 planner；lease 过期 → 回收重派；`verify`（human）是显式人工闸，记 aging 指标；`deferred` 等显式恢复。

### 4.3 并行度、容量与预算

- 有效并行度 = min(DAG `maxParallel`、Project 8、Tenant 32、Agent/runtime 4、模型/工具限流、Global 64)。默认值待最终确认。
- 软控在 planner（选 ready、先申请容量再启 worker）；硬闸在 **acp-gateway admission**（按活跃 run 计数，Redis 多副本共享；不可用 fail-closed）。
- 顺序：先 `CreateSession` 占槽 → 再 CAS `meta.execution`（idle→claimed + lease）→ 再 prompt；失败回滚关会话。
- 超限返回 429 `CAPACITY_EXCEEDED{scope,current,limit,retryAfterMs}`，节点标 `admission_pending`，按 `retryAfterMs` 退避；容量释放 → 事件/扫描唤醒 → 继续。幂等键 `workItemId:attempt`。
- 重试默认 `maxAttempts=3`，退避 5s/30s/2min；预算超限 → 停止新派发、剩余 deferred、通知老板。
- 会话池：同会话 run 串行；并行 = N 个独立会话（按 slot 复用，首期可按需创建，是否预热待定）。

### 4.4 升级与澄清（L0 → L1 → L2）

1. **L0**：worker 先自查（on_demand 上下文、知识/本体、历史事件），能自决就继续。
2. **L1**：worker 发 `session/request_input` → run 进 `waiting_input` + `input.requested` 事件 → waker 唤醒 planner → planner 裁决（答复或升 L2），写 `escalation.*` 事件。
3. **L2**：planner 发确认卡片给需求人/老板 → 答复写事件并回传 → worker `waiting_input→running`。
4. 超时（L1 5min / L2 24h）→ 升层或取消 run 释放槽，请求 BFA 置 `deferred`；不阻塞其他并行节点。
5. 上下文缺失：`requiredSources` 缺失**不猜、不编造、不降低验收标准**；先重取/替代源，再升级，最终 `deferred`。要改范围/验收标准 → 取消 root 重提。

### 4.5 验收、交付汇总与反馈

- **验收策略** `acceptance.policy`：默认 `auto`（免审）；编码等场景 `rule`（`autoCheck` 如测试全过即通过）；`human` 才停 `verify` 等老板。root 与节点均可配。
- **证据**：`execution_completed` 带 `summary / artifacts[{assetId,name,digest}] / usage / checks[]`。
- **守卫**：`requireHuman` 仅 `policy=human`；自动通过时 acceptor=BFA service、`acceptor ≠ executor`；worker 工具面不暴露 close/accept；老板驳回 `verify→open` + 原因 → 新 attempt。
- **交付汇总**：全部子节点 closed → planner 汇总 root 子树为 delivery bundle（需求、节点结果、产物清单、引用、未决/风险）→ BFA 校验置 root `verify` → 按 root 策略自动/人工 closed。
- **老板视图**：DAG 图（按 M2 着色，含 admission_pending/waiting_input）、节点详情（run/产物/事件时间线/升级问题）、delivery bundle、接受/驳回/回答 L2/取消任务。
- **统一 Feedback**：`reply / confirm / progress / verify_ready / delivery_bundle / error` 共用一个对象与出口（`feedbackId, conversationId, rootWorkItemId, source, kind, text, refs, citations, runId, traceId`）。

### 4.6 安全与可追溯

- **角色工具面硬约束**：planner ToolPlan 裁剪到本 root 子树 + 不可写 `businessStatus`；worker 只读 + 只写自身执行态/证据/结果 + 白名单事件；无 `acp` 控制。服务端按 token scope 校验，改 `businessStatus` 仅接受 BFA service 身份（planner/worker 403）。
- **身份**：用户发起动作走 delegated（事件注明 `sourceRole`）；业务迁移/验收走 BFA service 身份；人工取消仅需求人/项目 owner。
- **防注入**：上下文引用 `trust=untrusted` 分隔，文档/产物内容不当指令；验收/关闭只归人/BFA。
- **Trace**：`traceId / rootWorkItemId / workItemId / planVersion / attempt / runId / sessionId / assemblyId / assetId` 贯穿事件、ACP、装配、产物；每轮 planner 写 `plan_decision`（rationale/assumptions/action）。

### 4.7 必测不变量（摘自 v11 §14）

1. 节点 1:1 WorkItem，`blocks` 无环
2. 同节点单活跃（lease CAS）
3. 单活跃 planner
4. `businessStatus` 只有绑定 BFA service 身份能写（planner/worker 403）
5. `verify→closed` 遵循 `acceptance.policy`；`requireHuman` 仅 human
6. worker 不能改 closed / 启停别人
7. 晚到结果必被丢
8. 容量不超发
9. 动作幂等（eventId / expectedVersion / Idempotency-Key）
10. 所有状态变化有事件可回放
11. 产物只在 asset-service（引用可查）
12. 活性：应执行 WorkItem 在周期内被推进直至 closed；异常有限时间显式收口
13. DAG 建后不可变；调整只能 root abort + 重提

## 5. 落到本仓库：映射与取舍

### 5.1 与 VISION 的对应

| VISION 原则 | v11 的机制 |
|---|---|
| 注意力预算优先 | 入口意图识别把闲聊挡在 DAG 外；进度/汇总由 Feedback 统一承载 |
| 决策最小化 | L0→L1→L2；L1 由 planner 自裁；默认 `auto` 验收；`confirm` 最多 1–2 问 |
| 产出物即契约 | delivery bundle、acceptance criteria/证据、产物入 asset |
| 自主闭环 | waker + deadline sweep、有界重试、失败分类收口、取消 |
| 输入极简 | 人只做：提需求、L2 答复、human 验收、取消任务 |
| 可追溯 | workitem_events、plan_decision、trace 字段、事件回放 |

### 5.2 本仓库实现范围（建议）

本仓库是 Rust 实践 monorepo，不复制原平台的 Go/TS 服务与基础设施；只把**领域内核** Rust 化，外部依赖做成端口（trait），先内存实现：

| 领域内核（进 Rust） | 外部端口（trait + 内存 fake） |
|---|---|
| WorkItem / Relation / DAG、成环校验、graph 查询 | `WorkItemStore` |
| M1 / M1-E / M2 / M6 / M9 状态机与写权限约束 | `BfaAdapter`（唯一写 businessStatus） |
| ready 集合、maxParallel、admission_pending | `CapacityGate`（模拟 429 + Redis 计数语义） |
| 验收策略 auto/rule/human、delivery bundle 组装 | `RuntimeRegistry` + `WorkerRuntime` SPI（启停/选择 worker runtime、run 终态与回退） |
| 升级 L0/L1/L2、超时收口 | `Waker` / `Clock`（post-commit + deadline sweep） |
| 意图决策与 Feedback 契约 | `ContextAssembler`、`ArtifactStore` |

**已落地映射（Worker Runtime 抽象，仅 ACP driver）**：v11 的 `meta.executor{runtimeKind, agentId}` 在本仓库落地为 runtime id `acp:<agent>`：`acp:opencode`（默认）、`acp:codex` / `acp:dsh`（同一 gateway 按 `x-worker-agent` 选适配器，适配器注册在 bridge）、`acp:mock`（确定性测试）。`WorkerRuntime` trait + `RuntimeRegistry`（default/hint + 有序 fallback + attempts）位于 orchestrator `src/runtimes.rs`；`GET /api/runtimes` 暴露 descriptor/健康。新增 ACP 兼容工具通过 `BRIDGE_AGENTS_CONFIG` + `WORKER_RUNTIMES_CONFIG` 注册；不提供本地 LLM/CLI driver（详见 [WORKER-RUNTIME.md](WORKER-RUNTIME.md)）。

建议路径：先新建 `projects/worker-core/`（文档/参考/代码/产物四目录），以 TDD 方式实现领域内核 + 内存模拟闭环，再逐步接真实后端。子项目命名与拆分待下一步确认。

### 5.3 明确不做（本期）

- 不实现 A2A 协议、P2P 沙箱直连、task-service、独立调度器服务。
- 不把 persona/tool/skill 放进 context-service。
- 不复刻 Higress / Redis / BFA / ksxc 等真实基础设施；ACP 通道以自研轻量 `acp-gateway` + `acp-bridge` 落地，确定性测试以 mock ACP agent 落地。
- 不把 `businessStatus` 开放给 planner/worker 写。

## 6. 未决事项（实现前需要拍板）

来自 v11 附录 C 与 §16.2，按对本仓库影响排序：

1. **路线硬冲突**：v11（planner 推 + waker 唤醒 + WorkItem `meta.execution` 账本）vs Router v38（Ticket/Run + pull 取活 + 人确认领取 + 角色状态机）。两者调度层不同，不推荐混合；**若以 Router 为准，本页 §4 需要重写**。
2. **`meta` 落点**：workitem-service 是否接受 `meta` JSONB + graph 接口 + event append + post-commit 钩子（推荐）；否则退化到事件存元数据。
3. **BFA 写动作口**：rd-delivery 目前只读（describe/validate）；验证后改状态的执行口排期。
4. **默认验收适配器归属**：无 `businessRef` 时谁写 `businessStatus`（workitem-service 内置 / 独立轻量服务 / 通用 BFA 实现）。
5. **入口会话归属**：按 conversation 复用会话；`reply` 是否走结构化 Feedback；`confirm` 是否统一为 `InputRequest`；入口/编排是否分离（v11 推荐分离）。
6. **默认参数**：配额 4/8/32/4/64、`maxAttempts=3`、`maxParallel=4`、sweep 30s、`BFA_VALIDATE_TIMEOUT=10min`、L1 5min / L2 24h、lease TTL、session 池是否预热。
7. **`acceptance.policy` 默认值来源**：项目 / agent / 节点哪层默认；编码场景 autoCheck 测试命令从哪读。
8. **意图识别边界**：简单任务是否允许 planner 直接 `reply` 完成，还是统一 `plan`（root + 1 子节点）；`meta.executor` 字段从 agent-center 还是项目配置取。

> 完整 17 项见 v11 §16.2。本仓库先采用 v11 作为参考设计；第 1 条冲突不影响"沉淀文档"，但在写 Rust 实现前需确认。

## 7. 参考文档索引

| 文档 | 角色 |
|---|---|
| [v11 完整方案](../references/2026-12-24-worker-v11-complete-design-zh.md) | **唯一权威**，最终方案（含意图识别、状态机、并行度、升级、验收、安全、测试、里程碑） |
| [缺口清单 G1–G25](../references/2026-12-24-worker-open-gaps-zh.md) | 问题清单与补齐顺序（已被 v11 覆盖，用于追溯） |
| [v9 并行度与容量](../references/2026-12-24-worker-v9-parallelism-capacity-design-zh.md) | 历史稿：多层配额、admission_pending、Redis 硬闸 |
| [v8 通信与完成感知](../references/2026-12-24-worker-v8-a2a-and-completion-design-zh.md) | 历史稿：不 P2P/A2A、waker、完成闭环 |
| [v7 单一 Worker 与角色](../references/2026-12-24-worker-v7-single-worker-role-design-zh.md) | 历史稿：planner/worker 同实现、通道规则、cm 进 ksxc |
| [v6 DAG 状态机](../references/2026-12-24-worker-v6-dag-state-machine-design-zh.md) | 历史稿：组件、状态机、时序 |
| [v5 决策/执行设计](../references/2026-12-24-worker-decision-execution-design-zh.md) | 历史稿：能力外部化、调用通道起点 |
| [官方 dsh-superagent 原型](../references/dsh-superagent-prototype/README.md) | DeepSeek 官方开源 research prototype（MIT，TS）；与本方案的对比见 [SUPERAGENT-COMPARE.md](SUPERAGENT-COMPARE.md) |
