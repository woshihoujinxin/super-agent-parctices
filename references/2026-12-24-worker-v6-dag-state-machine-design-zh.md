# Worker 工作体系 v6：DAG 驱动 · 状态机 · 组件 · 整体时序

> 日期：2026-12-24
> 状态：**设计稿（待评审）**
> 迭代自 [2026-12-24-worker-decision-execution-design-zh.md](2026-12-24-worker-decision-execution-design-zh.md)（v5：决策/执行两类 Worker + WorkItem 1:1 + 能力外部化）
> **下一步（v7：单一 Worker + 角色化，planner 自协调）**：[2026-12-24-worker-v7-single-worker-role-design-zh.md](2026-12-24-worker-v7-single-worker-role-design-zh.md)
> **最终以 v11 最终方案为准**：[2026-12-24-worker-v11-complete-design-zh.md](2026-12-24-worker-v11-complete-design-zh.md)
> **通道口径订正（v7 §3.4 / v11）**：本文时序图中 Worker（DW/EW）直呼 CS/WI 仅为示意；实际**沙箱侧一律 `cm` → Higress**，**acp-gateway 不装配上下文**，只有平台服务之间才 internal 直连。
>
> **本轮新增的三点思考**：
> 1. **目标**：研发体系本体 BFA 应用开发，解决研发体系的问题；最高目标是「**我只要提需求，只关注产出物是否符合要求**」（人人都是老板）。本轮先聚焦**项目维度上下文**——已由 context-service 保证（可用）。
> 2. **DAG 决定上下文**：任务拆解一定是 DAG；**DAG 实体确定时，就已经决定每个节点需要哪些上下文**；执行时再**动态按需获取**（CS `assemble(per_turn)` + `on_demand` refs）。
> 3. **并行 + 逐层升级**：DAG 确定后**可并行执行**（ready 集并发）；每个任务遇到「不知道如何决策」的环节，要有**逐层向上反馈的通路**（执行 Worker → 决策 Worker → 需求人/老板）。
>
> **本文集中回答四问**：参与的组件是什么？涉及哪些状态机？状态怎么流转？整体工作时序是什么？

---

## 0. 一页结论

### 0.1 四条主线

| # | 主线 |
|---|---|
| 1 | **决策 → 调度 → 执行** 三层：决策 Worker 产 DAG（节点 1:1 WorkItem）；调度器按 `blocks` 算 ready 并发派发；执行 Worker 执行单个 WorkItem |
| 2 | **DAG 定上下文**：DAG 节点带 `contextNeeds` 声明；执行时 CS `assemble(per_turn)` 按声明 + 作用域动态装配；引用式段执行中按需取 |
| 3 | **并行按 DAG 层**：同一时刻 `ready` 集内可并发（受 `maxParallel` 限流）；节点前驱全 `closed` 才 ready；同节点不并发（CAS 认领） |
| 4 | **逐层升级**：L0 执行 Worker 自决（先查上下文/知识/本体）→ L1 决策 Worker → L2 需求人/老板；每层留痕、超时与最大跳数受控；**老板只在验收产出物时介入** |

### 0.2 参与的组件（8 个）

| 组件 | 角色 | 拥有什么状态 | 不做什么 |
|---|---|---|---|
| **需求人 / 老板（验收人）** | 提需求、验收产出物、回答 L2 升级 | 无（人的决定） | 不参与中间派发/审批 |
| **workitem-service** | 项目级 WorkItem 事实源（`WorkItem` / `Relation` / `Event`） | **WorkItem `businessStatus`**（draft/open/fixing/verify/deferred/closed） | 不执行、不调度 |
| **BFA**（rd-full-deliver 等研发体系 BFA） | 本体 Action 规则：状态迁移守卫、验收留痕、证据要求 | 迁移规则（动作） | 不跑 Worker、不装配上下文 |
| **决策 Worker**（ACP 会话，`workerRole=decision`） | 拆 DAG、建 WorkItem+关系、声明上下文需求；承接 L1 升级 | ACP 会话/Run 状态 | 不执行节点、不写验收 |
| **调度器 WorkItem Dispatcher**（router-service / scheduler-service，待定） | 算 ready 集、并发派发、CAS 认领、重试/超时、升级路由 | 派发记录（可派生） | 不做上下文装配、不写业务状态 |
| **acp-gateway + acp-bridge** | Worker 生命周期（CreateSession/ensure/bridge/ready/session/prompt/cancel）、消息面、权限、产物、SSE；RunLedger 回报 | **ACP Session 6 态 / Run 8 态 / Binding 6 态**（+ `waiting_input` 🆕） | 不做业务状态机 |
| **执行 Worker**（ACP 会话，`workerRole=execution`，**ksxc**） | 装配并执行**单个 WorkItem**：上下文/工具/模型/技能；回传结果/产物/证据；发起升级 | 无独立状态机（用 ACP Run 态） | 不拆任务、不改 DAG、不自行验收 |
| **context-service** | 项目级上下文装配（`assemble` → 引用式 `ContextAssembly`） | 装配台账（`assemblyId` / `ExpiresAt`） | 不存正文、不装配 persona/tool_plan/skill/memory |
| **asset-service** | 产出物（artifact）与 plan artifact、definitionAsset | Artifact 4 态 | 不理解业务语义 |
| **Higress** | 模型 / 工具（`cm` → ToolPlan）/ 平台服务统一出口（runtime token ext-auth） | — | — |

> **与 task-service 完全无关**：任务事实源是 `workitem-service` 的 WorkItem+Relation；执行单元是 ACP Session/Run；验收走 WorkItem `verify→closed`（老板/BFA），不走 Task/Attempt 闭环。

---

## 1. DAG 决定上下文（DAG 实体确定 → 上下文需求确定）

### 1.1 DAG 计划 JSON（v6：补 `contextNeeds` / 并行 / 验收 / 升级）

```json
{
  "schemaVersion": "clawmate.task-dag/v1",
  "dagId": "dag_01J...",
  "goal": "接入差旅报销制度问答",
  "projectId": "prj_...",
  "requirementWorkItemId": "wki_root",
  "maxParallel": 4,
  "nodes": [
    {
      "nodeKey": "research",
      "title": "梳理差旅报销制度",
      "issueType": "requirement",
      "dependsOn": [],
      "contextNeeds": {
        "sources": ["project_spec", "ontology", "project_doc"],
        "readPolicy": "on_demand",
        "budgetTokens": 24000
      },
      "acceptance": { "type": "deliverable", "criteria": "列清住宿/交通/餐补标准" },
      "escalation": { "policy": "l1_then_owner", "maxHops": 2 }
    },
    {
      "nodeKey": "implement",
      "title": "实现报销问答技能",
      "issueType": "requirement",
      "dependsOn": ["research"],
      "contextNeeds": {
        "sources": ["project_spec", "codewiki", "project_issues"],
        "readPolicy": "on_demand",
        "budgetTokens": 32000
      },
      "acceptance": { "type": "deliverable", "criteria": "技能可被检索命中并给出带引用回答" },
      "escalation": { "policy": "l1_then_owner", "maxHops": 2 }
    }
  ],
  "edges": [
    { "from": "research", "to": "implement", "type": "blocks" }
  ]
}
```

**映射（v5 约束保留）**：`nodes[]` → WorkItem（`Idempotency-Key = dagId:nodeKey`）；`edges[]` → workitem-service `relations`（`source=from, target=to, relationType="blocks"`）；`nodeKey → workItemId` 写 plan artifact + 事件 payload。

**上下文声明怎么被消费**：

- `contextNeeds.sources` / `budgetTokens` → 写入 WorkItem 的 `attributes`（或 plan 引用）→ 调度器派发时放进 `prompt.params.clawmate.contextPolicy`；
- 执行 Worker 用 `scope{projectId, workItemId, agentId, userId}` + `message` + `workItem`（+ 可选 `definitionYaml`）调 CS `POST /v1/context:assemble(timing=per_turn)`；
- CS 只装配**项目级源**（`project_spec` / `project_issues` / `ontology` / `codewiki` ref / `project_doc` ref）+ `message`（+ definition 模式 `workitem.get` / `file` ref / `ontology.describe`）；
- `on_demand` 段只给 `Ref`，执行中按 `ref.reader` 现取；过期 410 → 重装。

> 注：context-service 不负责 `persona` / `tool_plan` / `skill` / `session_recent` / `memory`；前两者来自 `definitionAsset`（DefinitionKit），memory 暂走工具/连接器（P2）。

---

## 2. 状态机总览（谁拥有哪个状态）

| 状态机 | 归属 | 取值 | 谁推进 |
|---|---|---|---|
| **M1 WorkItem 业务状态** | workitem-service（规则归 BFA） | `draft / open / fixing / verify / deferred / closed` | 决策 Worker 建卡；调度器认领；执行 Worker 提交证据；验收人/BFA 验收 |
| **M2 DAG 节点执行态**（调度器派生视图） | 调度器（不落库，由 M1 + relations + ACP Run 派生） | `blocked / ready / running / waiting_input / verifying / done / failed` | 调度器/执行 Worker/升级链路 |
| **M3 DAG 计划状态** | plan artifact + workitem events | `planning / planned / executing / revising / completed / aborted` | 决策 Worker、调度器 |
| **M4 ACP Session 状态**（现有） | acp-gateway | `creating / active / suspended / closing / closed / failed` | acp-gateway |
| **M5 ACP Run 状态**（现有 + 🆕 `waiting_input`） | acp-gateway | `queued / dispatching / running / waiting_permission / waiting_input / cancelling / completed / failed / cancelled` | acp-gateway |
| **M6 升级状态** | WorkItem Event（`workitem_events`） | `idle / raised / routing_l1 / routing_l2 / answered / resumed / timed_out` | 执行 Worker、决策 Worker、调度器、需求人 |
| **M7 产物状态**（现有） | acp-gateway Artifact | `registered / ready / failed / skipped` | bridge/acp-gateway/asset-service |
| **M8 装配生命周期** | context-service | `active → expired(410) → reassemble` | 执行 Worker / acp-gateway |

**四个核心（本文重点展开）**：M1 / M2 / M3 / M6。

---

## 3. M1 WorkItem 业务状态机（workitem-service，BFA 规则）

```mermaid
stateDiagram-v2
    state "draft 草稿" as draft
    state "open 可执行" as open
    state "fixing 执行中" as fixing
    state "verify 待验收" as verify
    state "deferred 挂起/暂缓" as deferred
    state "closed 已关闭" as closed

    [*] --> draft
    draft --> open: 提交/确认
    open --> fixing: 调度器认领（CAS）
    fixing --> verify: 执行成功 + 产出物/证据齐
    fixing --> open: 执行失败（可重试，attempt+1）
    fixing --> deferred: 重试超限/阻塞/升级超时
    verify --> closed: 验收通过（老板/评估）
    verify --> open: 驳回（返工）
    open --> deferred: 暂缓
    deferred --> open: 恢复
    closed --> [*]
```

| 迁移 | 触发 | 谁执行 | 守卫 / 留痕 |
|---|---|---|---|
| `draft → open` | 决策 Worker 发布节点（或人工确认 DAG） | 决策 Worker（经 `workitems` 连接器）或 BFA | `Idempotency-Key = dagId:nodeKey` |
| `open → fixing` | 调度器认领（`expectedVersion` CAS） | 调度器（BFA claim / workitem PATCH） | 仅当所有 `blocks` 前驱 `closed` |
| `fixing → verify` | 执行 Worker 提交结果 + 产物 + 证据 | 执行 Worker（经 BFA action） | 产出物齐全（`artifactPolicy=strict` 时缺则失败） |
| `verify → closed` | 验收通过 | 需求人/老板（或评估服务 + 人） | 证据/引用可查；解锁后继节点 |
| `verify → open` | 驳回 | 需求人/老板 | 记录驳回原因；新 run |
| `fixing → open` | 执行失败可重试 | 调度器/执行 Worker | `attempt < maxAttempts` |
| `fixing → deferred` | 重试超限 / 升级超时 / 阻塞 | 调度器 / 升级链路 | 挂起并通知；不阻塞其他并行节点 |
| `open → deferred` / `deferred → open` | 暂缓 / 恢复 | 需求人 / 调度器 | 事件留痕 |

> **归属说明**：workitem-service 设计明确「BFA 负责状态迁移、Action 前置条件、人审、证据要求」（`services/workitem-service/docs/design.md` §4.2）；`open→fixing` 的认领与 `fixing→verify` 的提交建议走 BFA Action（带 `ActionAttemptID`）；若 BFA 暂未接，可由调度器/执行 Worker 用 `PATCH` + `expectedVersion` 先行（§10 待确认 1）。

**根需求 WorkItem**：作为 DAG 的父（`parent` 关系）；所有子节点 `closed` 后，根需求 `verify → closed`，即「老板验收产出物」。

---

## 4. M2 DAG 节点执行态（调度器派生视图）

> 不单独落库：`M2 = f(M1.businessStatus, relations, 活跃 ACP Run)`。调度器每轮读 WorkItem + relations + active runs 计算。

```mermaid
stateDiagram-v2
    state "blocked 阻塞（前驱未完成）" as blocked
    state "ready 就绪（可派发）" as ready
    state "running 执行中" as running
    state "waiting_input 等升级答复" as waiting_input
    state "verifying 待验收" as verifying
    state "done 已完成" as done
    state "failed 失败" as failed

    [*] --> blocked
    blocked --> ready: 前驱 blocks 全 closed 且 businessStatus=open
    ready --> running: 调度器 CAS 认领（open→fixing）+ ACP prompt
    running --> waiting_input: 升级/澄清（ACP run waiting_input）
    waiting_input --> running: 收到答复，resume
    running --> verifying: ACP run completed + 证据提交（fixing→verify）
    verifying --> done: 验收通过（verify→closed）
    verifying --> ready: 驳回（verify→open）
    running --> failed: ACP run failed / 超时且重试超限
    failed --> ready: 重试（fixing→open）
    failed --> blocked: 挂起/升级转 deferred
```

**与 M1 / M5 的映射**：

| M2 节点态 | M1 businessStatus | M5 活跃 Run | 说明 |
|---|---|---|---|
| `blocked` | `open`（或 `draft`） | 无 | 有 `blocks` 前驱未 `closed` |
| `ready` | `open` | 无 | 可被调度器认领 |
| `running` | `fixing` | `dispatching` / `running` | 执行中 |
| `waiting_input` | `fixing`（或 `deferred`） | `waiting_input` / `waiting_permission` | 等升级答复 / 权限审批 |
| `verifying` | `verify` | 无（run 已 completed） | 产出物待老板验收 |
| `done` | `closed` | 无 | 解锁后继节点 |
| `failed` | `fixing`（重试）或 `deferred`（超限） | `failed` | 按策略重试或升级 |

**并行语义**：同一时刻所有 `ready` 节点可并发派发，受 `maxParallel`（DAG 级 / 项目级）与执行层容量（沙箱池/agent 并发）约束；同节点只能有一个活跃 Run（`open→fixing` CAS 成功者拿派遣权）。

---

## 5. M3 DAG 计划状态 + M6 升级状态

### 5.1 M3 DAG 计划状态

```mermaid
stateDiagram-v2
    state "planning 规划中" as planning
    state "planned 已落库" as planned
    state "executing 执行中" as executing
    state "revising 修订中" as revising
    state "completed 完成" as completed
    state "aborted 中止" as aborted

    [*] --> planning
    planning --> planned: WorkItem+relations+plan artifact 落库
    planned --> executing: 首个节点被认领
    executing --> revising: 升级/变更触发重规划（改节点/加节点/改边）
    revising --> executing: 新 plan 版本生效
    executing --> completed: 全部节点 closed 且根需求验收通过
    planning --> aborted: 规划失败/被取消
    executing --> aborted: 老板取消
    completed --> [*]
    aborted --> [*]
```

- **「plan 版本」**：重规划产生 `planVersion`（plan artifact 新版本），WorkItem 只增不改身份（改由 `attributes`/新边），历史事件保留。
- **DAG 状态由 plan artifact + WorkItem 事件派生**；调度器不用额外表。

### 5.2 M6 逐层升级状态机（L0 → L1 → L2）

```mermaid
stateDiagram-v2
    state "idle 正常执行" as idle
    state "raised 已发起升级" as raised
    state "routing_l1 问决策 Worker" as routing_l1
    state "routing_l2 问需求人/老板" as routing_l2
    state "answered 已答复" as answered
    state "resumed 已恢复执行" as resumed
    state "timed_out 超时" as timed_out

    [*] --> idle
    idle --> raised: 遇到无法决策的环节
    raised --> routing_l1: 默认先问决策 Worker
    routing_l1 --> answered: L1 给出答案/局部调整
    routing_l1 --> routing_l2: L1 判定需老板/需求人决定
    routing_l2 --> answered: 需求人/老板答复
    answered --> resumed: 写入事件/attributes + 回答回到 Worker
    resumed --> idle: ACP run waiting_input→running
    routing_l1 --> timed_out: L1 超时
    routing_l2 --> timed_out: L2 超时
    timed_out --> routing_l2: 升一层（如可）
    timed_out --> [*]: 挂起 deferred（不阻塞其他节点）
```

**规则**：

| 规则 | 说明 |
|---|---|
| 先查再问 | 执行 Worker 升级前先查：`on_demand` 引用、知识库检索（`cm knowledge`）、本体（`ontology`）、`previous events`；查得到就不升级 |
| 逐层 | `L0 自决 → L1 决策 Worker（原 dagId owner）→ L2 需求人/老板`；不允许 L0 直接跳过 L1 问老板（`escalation.policy` 可配） |
| 跳数 | `maxHops = 2`（默认）；超过即 `timed_out → deferred` |
| 超时 | L1/L2 都有 TTL（可配，如 L1 5min / L2 24h）；超时升一层或挂起 |
| 并发不阻塞 | 单节点 `waiting_input` 不阻塞其他 ready 节点；它自己的后继保持 `blocked` |
| 留痕 | `workitem_events`：`escalation.raised` / `escalation.routed` / `escalation.answered` / `escalation.timed_out`，payload 含 level、question、answerRef、traceId |
| 答复落地 | 答复写入 `workitem_events` + 对应 `attributes`（或 `description` 追问记录），供后续重检查/重规划 |

---

## 6. M4 / M5 ACP 状态（现有 + 🆕）

**Session 6 态**：`creating → active → suspended → closing → closed / failed`。
**Run 8 态 + 🆕 `waiting_input`**：

```mermaid
stateDiagram-v2
    [*] --> queued
    queued --> dispatching
    dispatching --> running
    running --> waiting_permission
    waiting_permission --> running: 决策 approve
    waiting_permission --> failed: reject / 过期
    running --> waiting_input: 澄清/升级（🆕）
    waiting_input --> running: 答复，resume
    waiting_input --> failed: 超时（联动 deferred）
    running --> cancelling
    queued --> cancelling
    dispatching --> cancelling
    cancelling --> cancelled
    running --> completed
    running --> failed
    completed --> [*]
    failed --> [*]
    cancelled --> [*]
```

> `waiting_input` 是 v5 已提的 ACP 新状态（对应 `session/request_input`）；若本期不动 ACP 状态机，则用 `waiting_permission` 承载（不推荐——权限审计与澄清口径不同，§10 待确认 6）。

---

## 7. 整体工作时序（主链路）

```mermaid
sequenceDiagram
    autonumber
    participant BOSS as "需求人 / 老板"
    participant DW as "决策 Worker (ACP)"
    participant WI as "workitem-service"
    participant SCH as "调度器 (WorkItem Dispatcher)"
    participant ACP as "acp-gateway + bridge"
    participant EW as "执行 Worker (ksxc, ACP)"
    participant CS as "context-service"
    participant AS as "asset-service"
    participant HG as "Higress (模型/工具/连接器)"

    BOSS->>DW: 提需求 (root WorkItem / goal)
    DW->>CS: assemble(per_turn, scope + message=requirement)
    CS-->>DW: ContextAssembly (project_spec / ontology / codewiki ref ...)
    DW->>HG: 模型规划 DAG
    HG-->>DW: DAG JSON (nodes 1:1 WorkItem + contextNeeds + blocks edges)
    DW->>HG: cm workitems workitem_create × N（Idempotency-Key = dagId:nodeKey, status=draft→open）
    HG->>WI: POST /v1/projects/{projectId}/work-items
    WI-->>HG: workItemId[]
    DW->>HG: cm workitems relation_add（blocks：前驱→后继）
    HG->>WI: POST .../relations（成环检查）
    DW->>AS: 计划 artifact（dagId → workItemId / contextNeeds）
    DW-->>BOSS: DAG 计划就绪（节点 1:1 WorkItem）
    Note over SCH,WI: 调度循环（并行）
    SCH->>WI: 读 WorkItem + relations + active runs
    SCH->>SCH: 计算 ready 集（open 且前驱 blocks 全 closed）按 maxParallel 取
    par 并行派发 ready 节点
        SCH->>ACP: CreateSession(workerRole=execution) + prompts(WorkItem A, contextNeeds A)
        ACP->>ACP: Ensure + bootstrap(startup 装配) + bridge ready + session/new
        ACP->>EW: session/prompt(A: workItemId + assemblyRef + contextPolicy)
    and
        SCH->>ACP: CreateSession(workerRole=execution) + prompts(WorkItem B, contextNeeds B)
        ACP->>ACP: Ensure + bootstrap(startup 装配) + bridge ready + session/new
        ACP->>EW: session/prompt(B: workItemId + assemblyRef + contextPolicy)
    end
    rect rgb(240,248,255)
        Note over EW,CS: 每个执行 Worker 各自装配/执行
        EW->>CS: assemble(per_turn, scope.workItemId, workItem, budget)
        CS-->>EW: ContextAssembly (项目级段 + message + 引用；degraded)
        EW->>EW: ContextKit 物化（sections/workitem-wki.md）
        EW->>HG: ToolKit cm 工具 / ModelKit 模型（Higress）
        EW->>AS: ArtifactKit 产出物（bridge → ACP artifacts → asset-service）
        EW-->>ACP: session/update + 结果
        ACP-->>SCH: run 终态（RunLedger）
        SCH->>WI: 写证据/提交（fixing→verify）
    end
    BOSS->>WI: 验收产出物（verify→closed）
    WI-->>SCH: 事件：节点 closed → 后继变 ready
    SCH->>WI: 读 ready 集（下一层）
    Note over SCH,EW: 直到全部节点 closed → 根需求 verify → closed（老板验收最终产出物）
```

---

## 8. 升级时序（L0 → L1 → L2）

```mermaid
sequenceDiagram
    autonumber
    participant EW as "执行 Worker (L0)"
    participant CS as "context-service / 知识 / 本体"
    participant SCH as "调度器 (升级路由)"
    participant DW as "决策 Worker (L1)"
    participant BOSS as "需求人 / 老板 (L2)"
    participant WI as "workitem-service"
    participant ACP as "acp-gateway"

    EW->>CS: 先查：on_demand ref / 知识库 / 本体 / 历史事件
    CS-->>EW: 仍无法决定（信息缺口）
    EW->>ACP: session/request_input（question + options + 上下文）
    ACP-->>SCH: 事件 input.requested（WorkItem / run / level=L1）
    SCH->>WI: 事件 escalation.raised + run → waiting_input
    SCH->>ACP: 路由给决策 Worker（L1）
    ACP->>DW: session/prompt（升级问题 + WorkItem 上下文）
    DW->>CS: assemble(per_turn, 含 escalation 历史/节点上下文)
    DW->>DW: 能裁决？→ 答案 / 局部调整 DAG 节点
    alt L1 可裁决
        DW-->>SCH: 答案（decision / updated attributes）
        SCH->>WI: 事件 escalation.answered（level=L1）
        SCH->>ACP: 答复回传 → run resume（waiting_input→running）
        ACP-->>EW: 答复
        EW->>EW: 继续执行
    else L1 判定需老板决定
        DW-->>SCH: 升级到 L2（原因）
        SCH->>WI: 事件 escalation.routed（level=L2）
        SCH->>BOSS: 澄清卡片（问题 + 选项 + 背景）
        BOSS->>WI: 答复（经卡片 / workitem 事件）
        SCH->>WI: 事件 escalation.answered（level=L2）
        SCH->>ACP: 答复回传 → run resume
        ACP-->>EW: 答复 → 继续执行
    else 超时
        SCH->>WI: escalation.timed_out → fixing→deferred（不阻塞其他节点）
    end
```

**并发不阻塞**：节点 A `waiting_input` 时，调度器继续派发其他 `ready` 节点；A 的后继保持 `blocked`。

**升级示例**：

- 执行 Worker 不确定「住宿标准适用北京还是全公司」→ 先查 `project_doc`/知识库；查不到 → L1 决策 Worker 用 DAG 的 `acceptance`/`contextNeeds` 裁决；仍缺 → L2 老板回答一次（澄清卡片），答复写入 WorkItem 事件，执行恢复。

---

## 9. 失败 / 重试 / 取消 / 幂等（状态流转补充）

| 场景 | 状态流转 | 决策 |
|---|---|---|
| ACP run failed（可重试） | `fixing → open`（attempt+1），回 `ready` | 调度器重试；`attempt < maxAttempts`（默认 3） |
| ACP run failed（不可重试/超限） | `fixing → deferred` | 通知 + 可升级 L1/L2；不阻塞其他节点 |
| 产出物缺失（strict） | `fixing → open` 或 `deferred` | 执行 Worker 回报 `artifact_missing`；重试或挂起 |
| 驳回（老板） | `verify → open`（新 run） | 记录驳回原因 + 新 attempt |
| 取消（老板/调度器） | `running → cancelling → cancelled`；WorkItem `deferred` | ACP `session/cancel`；事件 `workitem.cancelled` |
| 并行超限 | `ready` 节点留在队列（不认领） | `maxParallel` + 调度器容量 |
| 重复派发 | CAS 失败（`expectedVersion` 冲突） | 只一个 dispatcher 赢得 `open→fixing` |
| 重复建卡/建边 | `Idempotency-Key = dagId:nodeKey`；建边前 `relation_list` 去重 | 幂等返回原 `wki_` |
| 上下文过期 | `assembly` 过期 → `410` → 重新 `assemble` | 执行 Worker 不缓存过期载荷 |

---

## 10. 待确认（收敛状态机落地）

1. **`open→fixing` / `fixing→verify` 的迁移通道**：走 BFA Action（`ActionAttemptID`）还是调度器/执行 Worker 直接 `PATCH`（`expectedVersion` CAS）？若走 BFA，需先接哪个 BFA。
2. **调度器归属**：`router-service` / `scheduler-service` / `workitem-service` 发事件？决定 ready 计算与派发谁拥有。
3. **升级 L1 的载体**：复用原决策 Worker 的 ACP 会话（按 `dagId` 找到），还是新开一个决策会话？升级时是否重新 `assemble`。
4. **升级超时/跳数默认值**：L1 超时、L2 超时、`maxHops`、是否允许 L0 直接问老板。
5. **并行上限与资源**：`maxParallel` 默认值、是否按 agent/项目/沙箱池限流。
6. **`waiting_input` 是否加入 ACP Run 状态机**：本期与 `session/request_input` 一起做，还是先用 `waiting_permission` 承载（不推荐，审计口径不同）。
7. **`verify→closed` 的验收主体**：老板人工 / 评估服务自动 + 人工终审 / 两者可配；自动评估是否复用 evaluation-service。
8. **`deferred` 与 `waiting_input` 语义边界**：等待答复期间 WorkItem 保持 `fixing` 还是切 `deferred`（影响看板展示与并行判定）。
9. **DAG 重规划（revising）**：改节点/加节点时是否新 `planVersion`、旧节点是否作废、是否影响已 `closed` 节点（默认不改已 closed）。
10. **根需求 WorkItem 的 `verify→closed`**：是否要求所有子节点 `closed` + 产出物汇总？由谁汇总（决策 Worker / 调度器）。
