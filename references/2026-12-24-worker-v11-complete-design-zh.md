# Worker 工作体系 v11（最终版）：完整方案（planner / worker · DAG 驱动 · 研发体系 BFA）

> 日期：2026-12-24
> 状态：**最终方案（待评审）**
> **唯一权威文档**：合并并替代 v5–v10；本文已含完整方案（原 v10）+ planner 入口意图识别 / 统一反馈通路 / 子 agent 执行者声明。旧 v10 文件已删除，不再单独维护。
> 关联：[v7 角色/通道/cm](2026-12-24-worker-v7-single-worker-role-design-zh.md) · [v8 通信/完成感知](2026-12-24-worker-v8-a2a-and-completion-design-zh.md) · [v9 并行度](2026-12-24-worker-v9-parallelism-capacity-design-zh.md) · [v6 状态机](2026-12-24-worker-v6-dag-state-machine-design-zh.md) · [缺口清单 G1–G25](2026-12-24-worker-open-gaps-zh.md) · [context-service 契约](../../context-assembly/02-装配契约与服务.md) · [workitem-service 设计](../../../services/workitem-service/docs/design.md)

---

## 0. 目标、范围与一句话架构

### 0.1 目标

- **场景**：研发体系本体 BFA 应用开发，解决研发体系问题。
- **最高目标（人人都是老板）**：需求人**只提需求、只验收产出物**（是否符合要求）；中间拆解、派发、执行、重试、升级全部由系统完成。
- **本轮上下文**：先聚焦**项目维度上下文**——由 `context-service` 的 `assemble` 统一装配项目级源：`project_spec`（项目背景/已发布知识/成员）、`project_issues`（任务摘要）、`project_doc`（项目文档引用）、`codewiki`（绑定仓库文档树引用）、`ontology`（平台本体摘要），加上每轮 `message`；单源缺失/不可用显式记 `degraded`（`not_bound` / `source_unavailable`），不静默。**项目知识空间**由 `context-service` 负责创建、访问范围与 agent 检索绑定同步（`knowledge-space:ensure|sync`），**不直接进 `assemble`**，由 agent 经 `knowledge` 工具检索；**人设/工具/技能不在 CS**（走 definitionAsset）。
- **支撑形态**：**任务拆解必为 DAG**；DAG 节点 **1:1 = WorkItem**；DAG 确定即决定每个节点的上下文需求，执行时动态按需获取；DAG 同层 ready 节点**并行**；遇不会决策的环节**逐层向上反馈**（worker → planner → 老板）。

### 0.2 一句话架构

```
用户提需求（入口 planner 先做意图识别：直接回复 / 需要用户确认 / 计划模式建卡，见 §3.7）
  → planner（Worker role=planner，ACP 会话）拆 DAG：建 root + 子 WorkItem（1:1）+ blocks/parent 关系 + contextNeeds 声明（meta）
  → planner 算 ready、申请容量、启 worker（ACP 会话，role=worker，ksxc）
  → worker 自己经 cm ctx 装配项目上下文（Higress）+ 工具/模型/技能（Higress/cm），执行，产物→asset，证据+execution=done→workitem（不写 businessStatus）
  → BFA（rd-delivery）业务验证 → 写 businessStatus fixing→verify → 按 acceptance.policy 自动通过（默认 auto / 编码 rule 测试通过）或人工验收（human）
  → 全部子节点 closed → planner 出交付汇总 → BFA 校验后把根需求置 verify → 按 policy 自动 closed（默认）或老板验收（human）
```

### 0.3 明确的非目标 / 边界

| 不做 | 原因 |
|---|---|
| **task-service（Task/Attempt 闭环）** | 本机制与 task-service 完全无关；事实源是 workitem-service 的 WorkItem+Relation，执行单元是 ACP Session/Run |
| **A2A 协议（本期）** | 内部 planner↔worker 用共享 workitem + 事件；A2A 仅预留 P2 网关适配层（跨外部 Agent） |
| **P2P 沙箱直连** | 沙箱内一律 `cm` → Higress；平台服务之间 internal 直连 |
| **worker 自验收 / 自关闭** | `verify→closed` 只归老板（或评估+人）；`requireHuman` 守卫 |
| **把 persona/tool_plan/skill/memory 塞进 context-service** | CS 只做项目级源 + message（+ definition 模式 workitem）；人设/工具/技能来自 definitionAsset；memory 暂走工具/连接器 |
| **独立「调度器/进度触发器」服务** | planner 自协调；唤醒是合入 `workitem-service` post-commit 的一小段钩子 |

---

## 1. 参与组件与职责

> **通用性术语约定**：本文的 **BFA = 绑定的 BFA 适配器**（可插拔）。研发体系场景当前实现是 `rd-delivery`；**没有绑定业务适配器时**，`businessStatus` 由平台内置默认验收适配器按 `acceptance.policy` 推进。DAG 核心（workitem-service / planner / worker / acp-gateway）**不依赖任何具体 BFA 或业务 Ontology**；业务差异只存在于适配器（校验、状态迁移、业务连接器）与 definitionAsset 里。

| 组件 | 职责 | 拥有状态 | 备注 |
|---|---|---|---|
| **需求人 / 老板** | 提需求、**验收产出物**、答 L2 澄清 | — | 只在 `verify→closed` 与 L2 介入 |
| **planner**（Worker role=planner） | 两个会话（§3.6）：**入口 intake**（绑 conversation，意图识别：reply（直接回复）/ confirm（需要用户确认）/ plan（计划模式建卡））与 **orchestrator**（绑 root WorkItem，拆 DAG、算 ready、申请容量/启停 worker、推进 DAG、L1 裁决、交付汇总） | ACP 会话/Run | 与 worker 同一实现（ksxc+ACP bridge+Worker Kit）；角色由提示词/技能决定 |
| **worker**（Worker role=worker） | 执行**一个** WorkItem：装配（上下文/工具/模型/技能）+ 执行 + 产物/证据 + 升级请求 | ACP 会话/Run | 同实现；不启停他人、不关闭/验收 |
| **acp-gateway + acp-bridge** | Worker 生命周期（CreateSession/Ensure/Ready/session/new/prompt/cancel/close）、消息面、权限、产物、SSE、**admission 容量硬闸**、RunLedger | M4 Session 6 态 / M5 Run 8 态（+ `waiting_input`）/ M7 产物 | 现有面扩展 |
| **workitem-service** | WorkItem / Relation(`blocks`/`parent`) / Event 事实源；**DAG 唯一事实源**；**waker 钩子宿主** | 存储 `businessStatus`（迁移由绑定的 BFA 适配器写） | 需新增：`meta` 字段、graph 读写口、事件 append、post-commit 唤醒；**不认识具体业务** |
| **BFA 适配器**（可插拔；研发场景本期 = `rd-delivery`） | 业务验证（测试/规则/证据）+ 绑定的 `businessStatus` 迁移；验收留痕；无业务绑定时由平台默认验收适配器按 `acceptance.policy` 执行 | 业务状态迁移规则 | planner/worker 不写 `businessStatus`；绑定的 BFA 适配器验完 `execution_completed` 后改状态；**DAG 核心不依赖具体 BFA** |
| **context-service** | 项目级上下文装配（`assemble` → 引用式 `ContextAssembly`） | M8 装配台账（`ExpiresAt`/410） | 已可用（项目级源 + message） |
| **knowledge-service / ontology / CodeWiki** | 知识库/本体/代码解读 | — | 经 CS 或 `cm` 连接器 |
| **asset-service** | 产物、delivery bundle、definitionAsset | M7 产物（与 acp artifact 对齐） | 产物经 bridge→ACP→AS |
| **Higress** | 模型 + `cm` 工具/连接器 + 平台服务统一出口（ext-auth） | — | 沙箱唯一出口 |
| **进度唤醒（waker）** | 合入 **workitem-service**（不独立服务）：① post-commit 事件触发；② deadline sweep 定时兜底（30s）→ 合并 debounce → 调 acp-gateway 给 planner 发 `session/prompt` | — | 不决策、不存状态、不推进状态机；保证活性（§7.1） |

---

## 2. 领域模型：WorkItem DAG 与元数据落点（补齐 G1/G2/G3）

### 2.0 先看懂：DAG 图 = WorkItem（点）+ Relation（边），不另存一份 DAG

**这一节不是讲"怎么画图/拓扑算法"，而是回答：DAG 存在哪、每个字段落到哪里。** 标题里的「元数据落点」= 元数据存在哪个字段/哪张表。

**例子**：需求 =「生成本周周报」

```text
原始需求（root wki_1，老板验收对象，不执行）
├─ 任务1 wki_2 收集数据        （拆解容器：还有子任务，不派 worker）
│   ├─ 1.1 wki_6 收集差旅数据  （叶子 · 可执行 · 不可再分）
│   └─ 1.2 wki_7 收集报销数据  （叶子 · 可执行 · 不可再分）
├─ 任务2 wki_3 汇总分析        （叶子 · 可执行）
├─ 任务3 wki_4 撰写周报        （叶子 · 可执行）
└─ 任务4 wki_5 审核发布        （叶子 · 可执行）

执行依赖（blocks，带执行顺序）：
  1.1 (wki_6) --①--> 任务2 (wki_3)
  1.2 (wki_7) --②--> 任务2 (wki_3)
  任务2 (wki_3) --③--> 任务3 (wki_4)
  任务3 (wki_4) --④--> 任务4 (wki_5)
```

**DAG 示意（mermaid）**：

```mermaid
flowchart TD
    R["原始需求（root wki_1）<br/>生成本周周报 · 老板验收，不执行"]
    T1["任务1 wki_2：收集数据<br/>拆解容器（有子任务，不派 worker）"]
    T2["任务2 wki_3：汇总分析<br/>叶子 · 执行节点"]
    T3["任务3 wki_4：撰写周报<br/>叶子 · 执行节点"]
    T4["任务4 wki_5：审核发布<br/>叶子 · 执行节点"]
    T11["1.1 wki_6：收集差旅数据<br/>叶子 · 执行节点"]
    T12["1.2 wki_7：收集报销数据<br/>叶子 · 执行节点"]
    R -.->|"拆解（parent）"| T1
    R -.->|"拆解（parent）"| T2
    R -.->|"拆解（parent）"| T3
    R -.->|"拆解（parent）"| T4
    T1 -.->|"拆解（parent）"| T11
    T1 -.->|"拆解（parent）"| T12
    T11 -->|"blocks ① 第一批（可与 ② 并行）"| T2
    T12 -->|"blocks ② 第一批（可与 ① 并行）"| T2
    T2 -->|"blocks ③ 第二批（等 ①② 都 closed）"| T3
    T3 -->|"blocks ④ 第三批"| T4
```

> **读图**：
> - **最上层** = 原始需求 root（老板验收对象，不执行）；**下一层** = 拆解出的任务；**再下一层** = 子任务，一层层直到**不可再分**；
> - **虚线 `拆解（parent）`** = 归属/层级，不表示执行顺序；**有子任务的节点只作拆解容器（不派 worker）**，**没有子任务的叶子才是执行节点**（`meta.execution` 只挂在叶子）；
> - **实线 `①..④`** = `blocks` 依赖，**箭头序号 = 执行顺序（批次）**：① 和 ② 是第一批（**可并行**），两者都 `closed` 后 T2 才 ready → ③ 做 T3 → ④ 做 T4（T4 完成后才出根交付）；
> - `parent` 关系供 `graph_get` 查子树，**不参与 ready 调度**；**执行 DAG 只看 `blocks` 边**（无环）。节点状态看 `businessStatus` + `meta.execution`；
> - **任务生命周期内 DAG 固定**：任务调整统一走「取消当前任务（root abort）→ 重新提需求（新 root / 新 DAG）」。

- **点** = 每条 WorkItem（`wki_2`、`wki_3` 是执行节点；`wki_1` 是 root/需求容器）；
- **边** = Relation 表里的两条关系：`parent`（谁属于哪个需求）、`blocks`（谁依赖谁）；
- **画图** = `GET /v1/projects/{projectId}/work-items:graph?rootWorkItemId=wki_1` 一次返回 `{nodes:[...], edges:[...]}`，前端按关系画节点和箭头；
- **任务生命周期内 DAG 固定**：root + 子 WorkItem + relations + 声明在建图时一次确定；任务调整 → **取消当前任务（root abort）→ 重新提需求（新 root / 新 DAG）**；没有单独的 `dag_id` 表，也没有 plan artifact；`planVersion` 固定为建图版本（本期恒 1，不递增）；
- **节点颜色/推进** = 看节点 `businessStatus`（业务态，BFA 写）和 `meta.execution`（执行态，planner/worker 写，§5）。

**字段分三层（一眼分清）**：

| 字段 | 回答什么 | 谁写 |
|---|---|---|
| `businessStatus` | 业务/协作状态（open/fixing/verify/deferred/closed）：open→fixing→verify 由任务/验收驱动；语义由绑定的 BFA 适配器解释 | **绑定的 BFA 适配器**（唯写者；研发场景 = rd-delivery；无业务绑定时由平台默认验收策略推进） |
| `meta.execution` | 执行上到哪一步（idle/claimed/running/waiting_input/done/failed/cancelled）+ lease/attempt/result | planner / worker |
| `meta` 其余字段 | DAG 声明与配置：`contextNeeds` / `executor` / `acceptance` / `escalation` / `budget` / `intent` / `planVersion` / `planner.sessionId` / `deliveryBundle` / **`businessRef`（可选，绑定业务适配器）** | planner（建图时写入，任务生命周期内固定）；`acceptance.policy` 可人工配置 |
| `attributes` | 可选业务/扩展字段（无业务绑定时只做基础校验；绑了 BFA 适配器才按其 Ontology 校验） | 需求人 / 业务适配器 |
| `workitem_events` | 追加式审计（谁在什么时候改了什么） | 各写者（事件留痕） |

### 2.1 模型

| DAG 元素 | 落点 | 说明 |
|---|---|---|
| 根（任务入口） | **root WorkItem**（`wki_root`，`issueType=task`，通用任务节点） | 老板验收对象 / DAG 容器；`parent` 指向它的子项构成 DAG 子树；**root 不派 worker、不是执行节点**（没有 `meta.execution`）；业务轨迹：`open`（等子节点）→ `verify`（BFA 适配器/默认策略校验 delivery bundle）→ `closed`（老板验收或策略自动）；**可选 `meta.businessRef` 绑定业务对象，不绑定也能跑** |
| DAG 节点 | **WorkItem**（1:1） | 节点身份 = `workItemId`；`nodeKey` 仅用于幂等键/事件 payload；**有子节点的 = 拆解容器（不派 worker）**，**无子节点的叶子 = 执行节点** |
| 边（依赖） | `Relation(source=前驱, target=后继, relationType="blocks")` | 语义「前驱 blocks 后继」= 后继依赖前驱；现有成环检查守住 |
| 层次 | `Relation(source=子, target=父, relationType="parent")` | 子节点挂 root（或上层任务）；同有环检查 |
| DAG 身份 | `rootWorkItemId`（**不另设 `dagId`**） | 不再单存 DAG / plan artifact；可视化读 graph 接口 |
| **DAG/执行元数据** | **WorkItem `meta` JSONB**（新增，服务端只做 JSON/大小校验） | `intent`（根）/ `contextNeeds` / `executor` / `acceptance` / `escalation` / `budget` / `planVersion` / `nodeKey` / `plannerSessionId`（根）/ `deliveryBundle`（根）/ `businessRef`（可选） |
| 业务扩展字段 | `WorkItem.attributes`（可选；绑 BFA 适配器时由该适配器按其 Ontology 校验） | 不绑定业务时可为空/仅通用字段；DAG 元数据**不进** attributes |
| 审计 | `workitem_events`（append-only） | 现有 + 新增事件类型（§4.1） |

### 2.2 通用任务节点：不绑定 BFA / Ontology

**原则：DAG 是纯任务拆分与调度层，不耦合任何业务 BFA / Ontology。** BFA 是**可插拔适配器**（研发场景 = rd-delivery，只是第一个实现）。

- **节点类型**：一律用**通用任务节点** `issueType=task`（平台内置通用类型，workitem-service 基础字段校验即可）；**不要求 Ontology object `task`，也不要求 `schemaRef/schemaDigest`**。root 也是通用任务节点（任务容器 / 验收对象）。
- **业务怎么接**：需要接业务时，在节点/根 `meta.businessRef` 声明绑定：
  ```jsonc
  "businessRef": { "adapterId": "rd-delivery", "objectType": "requirement", "objectId": "req_..." }
  ```
  - **绑了适配器**：该适配器（如 rd-delivery/BFA）订阅 WorkItem 事件，按自己的 Ontology/业务规则校验 `attributes` 业务字段，并负责 `businessStatus` 的迁移；
  - **没绑适配器**：DAG 照样运行；`businessStatus` 按平台默认 `acceptance.policy`（`auto`/`rule`）推进，没有业务字段也能执行（纯通用任务）。
- **`schemaRef/schemaDigest` 是可选业务扩展**：只有业务适配器需要时，由适配器按自己的 Ontology 校验并记录版本锁；**DAG 核心不依赖**。
- **`attributes` vs `meta`**：
  - `attributes` = 可选业务/扩展字段；没绑业务适配器时只做基础 JSON/大小校验；
  - `meta` = DAG/执行/编排元数据（`contextNeeds`/`executor`/`acceptance`/`execution`/`intent`/`planVersion`/`businessRef`...），workitem-service 只校验合法 JSON/大小，**不校验业务字段**。
- **为什么这样分**：DAG 的图结构（WorkItem + `parent`/`blocks` + 调度/执行 meta）对所有业务一致；业务语义（需求/缺陷/本体字段）只存在于绑定的 BFA 适配器里。接第二个业务 = 写第二个适配器，不改 DAG 核心、不改 workitem-service 调度逻辑。

**排除了什么**：不再要求「DAG 子任务复用 `issueType=requirement`」「每个节点必须有 `schemaRef+schemaDigest`」「`attributes` 必须走 Ontology 校验」——这些是研发 BFA 场景的业务要求，不是通用 DAG 机制的一部分。

### 2.3 WorkItem `meta` schema（新增）

```jsonc
// root WorkItem meta
{
  "nodeKey": "root",
  "planVersion": 1,   // 建图版本；本期固定 1；
  "maxParallel": 4,
  "intent": { "decision": "plan", "reason": "…", "confidence": 0.9, "sourceConversationId": "conv_..." },
  "businessRef": { "adapterId": "rd-delivery", "objectType": "requirement", "objectId": "req_..." },  // 可选：不绑业务也能跑
  "acceptance": { "policy": "auto | rule | human", "criteria": ["验收标准"], "reviewer": "requirement_owner" },
  "budget": {
    "maxTokens": 200000,
    "maxWallClockMs": 86400000,
    "maxNodes": 32,
    "maxPlanTurns": 8
  },
  "planner": {
    "sessionId": "sess_...",         // waker 唤醒目标
    "planVersion": 1,   // 建图版本；本期固定 1；
    "lastPlannerTurnAt": "2026-12-24T10:00:00Z",
    "leaseUntil": "2026-12-24T10:01:00Z"
  },
  "deliveryBundle": { "assetId": "ast_...", "generatedAt": "..." }
}

// node WorkItem meta
{
  "nodeKey": "research",
  "planVersion": 1,   // 建图版本；本期固定 1；
  "attempt": 1,
  "maxAttempts": 3,
  "contextNeeds": {
    "sources": ["project_spec", "ontology", "project_doc"],
    "requiredSources": ["ontology"],        // 缺失则不能自决：升级 + 挂起；不编造
    "onMissing": "escalate | defer",        // 必缺默认 escalate；非 required 缺失记 degraded 继续
    "readPolicy": "on_demand",
    "budgetTokens": 24000
  },
  "acceptance": {
    "policy": "auto | rule | human",   // 默认 auto（免审）；编码场景 rule（测试通过自动通过）；human=需老板验收
    "criteria": ["列清住宿/交通/餐补标准"],
    "autoCheck": { "kind": "tests", "passWhen": "all-pass" },  // policy=rule 时必填；也可以是其它 BFA 校验
    "reviewer": "requirement_owner"    // 仅 policy=human 时生效
  },
  "escalation": { "policy": "l1_then_owner", "maxHops": 2, "l1TimeoutMs": 300000, "l2TimeoutMs": 86400000 },
  "executor": { "runtimeKind": "kscc", "agentId": "agt_...", "templateRef": "env:...", "skillHints": ["skill-creator"] },
  "execution": {
    "state": "idle | claimed | running | waiting_input | done | failed | cancelled",
    "lease": { "owner": "planner", "epoch": 3, "expiresAt": "2026-12-24T10:01:00Z" },
    "attempt": 1,
    "runId": "run_...",
    "result": { "summary": "…", "artifacts": [{ "assetId": "ast_…", "name": "report.html" }], "usage": { "promptTokens": 0, "completionTokens": 0 }, "checks": [] }
  },
  "lastError": null
}
```

> **执行态 vs 业务态分层（重要）**：`businessStatus` 只由**绑定的 BFA 适配器**（研发场景 = rd-delivery；未绑业务时由平台默认验收策略）按业务规则迁移；`meta.execution` 是**执行事实**（planner/worker 写）；`WorkItem.attributes` 是**可选业务字段**（仅在绑了 BFA 适配器时按其 Ontology 校验），DAG 元数据一律进 `meta`。**DAG 核心不认识 BFA/业务 Ontology**。

### 2.4 workitem-service 新增接口（补齐 G1/G6）

| 方法 | 路径 | 用途 | 权限 |
|---|---|---|---|
| 🆕 GET | `/v1/projects/{projectId}/work-items:graph?rootWorkItemId=wki_...` | 一次返回 root 子树 `{nodes: WorkItem[], edges: Relation[]}` | 项目成员读 |
| 🆕 POST | `/v1/projects/{projectId}/work-items/{workItemId}/events` | 追加自定义事件（`escalation.*` / `plan_decision` / `capacity_blocked` 等） | 写权限（见 §11） |
| 🆕 PATCH | `.../work-items/{workItemId}` 支持 `meta` 字段 | 写 DAG 元数据（与 `expectedVersion` CAS 一同） | 写权限 |
| 🆕 GET | `.../work-items/{workItemId}/events`（现有） | 读事件（已有） | 现有 |
| 现有 | `POST/GET/PATCH .../work-items`、`POST/GET .../relations` | 创建/查询/关系（已有） | 现有 |
| 🆕 内部 | 事务 outbox / post-commit hook | 写完成后投递唤醒（§7） | 内部 |

> **若 workitem-service 暂不接受加 `meta` 字段**（兜底）：元数据写入 `workitem_events` payload（`plan_meta` 事件），graph 接口返回「最近 meta 事件合并」；代价是查询更复杂。**推荐前者**（一列 JSONB）。

---

## 3. 角色、Worker Kit 与能力外部化

### 3.1 一个 Worker，两种角色

| | planner | worker |
|---|---|---|
| 实现 | ACP Session + acp-bridge + ksxc + Worker Kit + Agent Adapter | 同一套 |
| 角色开关 | **启动时指定 agentId**（agent-center 的 planner agent）+ `params.clawmate.role="planner"` + 技能：入口会话 `intent-recognition`（+ `workitem-plan`），编排会话 `plan-orchestrate` + `workitem-plan` | **启动时指定 agentId**（agent-center 的 worker agent）+ `params.clawmate.role="worker"` + 技能 `workitem-execute` |
| 工具面 | `workitems`（读写本子树）+ `acp`（控制本 DAG）+ `ctx` + 模型 | `workitems`（读 + 只写自己证据）+ `ctx` + 业务连接器 + 模型；**无 `acp` 控制** |
| 输入 | root WorkItem + wake 事件 | 一个 WorkItem + `contextNeeds` |
| 产出 | WorkItem/relations、启停 worker、状态迁移请求、L1 裁决、delivery bundle | 结果/产物/证据、升级请求 |
| 不做 | 不执行 WorkItem、不验收、不写 `businessStatus` | 不拆 DAG、不启停他人、不写 `businessStatus`（不能置 verify/closed；见 §11 权限） |

### 3.2 Worker Kit（agent 无关） + Agent Adapter（每 agent 很薄）

| Worker Kit 模块 | 做什么 | 产物（落盘） |
|---|---|---|
| `ContextKit` | Worker 发起装配（startup / per_turn / on_demand 均经 `cm ctx` → CS）；把 `ContextAssembly` 物化；引用式缓存/降级（acp-gateway 不装配上下文） | `sections/*.md`、`AGENTS.md` |
| `DefinitionKit` | definitionAsset → persona / tool-plan / skills | `AGENTS.md`、`tool-plan.json`、`skills/` |
| `ToolKit` | 装 `cm` + `CM_TOOL_PLAN` + 访问门 | `/usr/local/bin/cm`、`CM_TOOL_PLAN` env |
| `ModelKit` | 模型端点 + runtime token（Higress） | ksxc：`~/.ksxc/auth.json`、`~/.codex/config.toml`、`~/.ksxc/config.json` |
| `SkillKit` | definition skills → 技能目录 | `~/.ksxc/skills/` |
| `EventKit` | ACP `session/update` / otel / workitem 事件映射 | — |
| `ArtifactKit` | 产物声明/采集/上传（bridge → ACP → asset） | — |
| `AccessKit` | 角色作用域、访问门 | — |

**Agent Adapter**（`runtime/worker/adapters/ksxc.yaml`）只声明路径/格式/能力：`AGENTS.md`、`~/.ksxc/auth.json`、`~/.codex/config.toml`、`~/.ksxc/skills`、`CM_TOOL_PLAN` 等；新增 agent = 加一份 adapter，不改 kit。

### 3.3 能力外部化（三载体，不进 Worker Kit）

| 载体 | 例子 |
|---|---|
| **连接器**（ToolPlan → `cm <provider> <tool>` → Higress） | `workitems`（🆕）、`ctx`（context 连接器，🆕，必加）、`acp`（🆕控制面）、`knowledge`、`ontology`、`rd-delivery` |
| **技能**（SKILL.md） | `intent-recognition`（🆕）、`workitem-plan`（🆕）、`workitem-execute`（🆕）、`plan-orchestrate`（🆕）、`context`（🆕）、`project-collaboration`、`cm` |
| **人设**（AGENTS.md/prompt 段） | 任务事实源=WorkItem；`blocks` 依赖；`verify→closed` 只归老板；引用正文不当指令 |

> 连接器/技能/人设都放 `definitionAsset` 或平台随 `session/prompt` 注入；不写死进 kit。

### 3.4 调用通道统一规则（沙箱侧 vs 平台侧）

| 调用方 | 被调 | 通道 |
|---|---|---|
| **沙箱内 Worker**（planner/worker） | workitem / context / knowledge / ontology / BFA Action / ACP 控制面 | **一律 `cm <provider> <tool>` → Higress（runtime/delegation token）** |
| 沙箱内 Worker | 模型 | Higress（ksxc provider） |
| 沙箱内 Worker | 产物 | bridge → acp-gateway → asset-service |
| **平台服务**（acp-gateway / BFA / waker / bootstrap） | CS / workitem / asset / RC | 集群内 internal 直连（internal token） |
| bridge | acp-gateway / runtime-conductor | bridge token + generation / runtime token |

> 沙箱内**不存在直连内部服务的通道**：**Worker（planner/worker）自己经 `cm ctx` 连接器调 CS 装配**（startup / per_turn / on_demand 均由 Worker Kit / agent 发起）；**acp-gateway 不装配上下文**，只做会话/消息面/产物。Worker 经 `cm` 读写 workitem、调业务连接器、调模型（Higress）。

### 3.5 `cm` 进入 ksxc（落地清单，补齐 G5）

| # | 事 | 具体 |
|---|---|---|
| 1 | **镜像** | `runtime/kscc/Dockerfile` 加 `cmcli-builder` stage（参考现有 `cmcli-builder` 写法）：`COPY libs/contracts/go` + `COPY runtime/cmcli` → `CGO_ENABLED=0 GOOS=linux GOARCH=${TARGETARCH} go build -ldflags "-s -w" -o /out/cm ./cmd/cm` → `COPY --from=cmcli-builder /out/cm /usr/local/bin/cm` → `cm --help` |
| 2 | **env（kscc.yaml）** | 补 `CM_TOOL_PLAN=/opt/data/.clawmate/tool-plan.json`、`KS_CLAWMATE_STATE_DIR=/opt/data/.clawmate`、`KS_CLAWMATE_SKILLS_DIR=/home/node/.ksxc/skills`、`KS_CLAWMATE_RUNTIME_KIND=kscc`、`KS_CLAWMATE_RUNTIME_BOOTSTRAP=/opt/data/.clawmate/runtime-bootstrap.json`、`KS_CLAWMATE_RUNTIME_GATEWAY_URL`（Higress 根）、`KS_CLAWMATE_ACP_GATEWAY_URL`、`KS_CLAWMATE_SESSION_BROKER_SOCKET=/opt/data/.clawmate/session-broker.sock`；per-session：`KS_CLAWMATE_USER_ID`、`KS_CLAWMATE_SESSION_KEY`（统一用 `KS_CLAWMATE_SESSION_KEY`；`cm` 仅兼容回退旧的 `HERMES_SESSION_KEY`，新代码不依赖它） |
| 3 | **tool-plan.json** | Worker Kit bootstrap 把 definitionAsset 的 `ToolPlanDocument` 写 `CM_TOOL_PLAN`；`cm` 读它生成 `cm providers` / `cm <provider> <tool>` |
| 4 | **delegation broker（关键缺口）** | `cm` 调 `delegated_identity` 连接器 → 读 `KS_CLAWMATE_SESSION_BROKER_SOCKET` 发 `{action:"delegation", sessionKey}`（sessionKey 来自 `KS_CLAWMATE_SESSION_KEY`）；ksxc 沙箱没有 broker → **Worker Kit 提供最小 session-broker**（Unix socket；绑本会话 actor；POST `{userId}` 到 `KS_CLAWMATE_DELEGATION_ISSUER_URL` 或 `<gateway>/rt/account/delegation-token`，Bearer runtime token；返回 `{ok,token,expiresAt,userId,tenantId,workspaceId}`）；备选：平台下发短 TTL token + `cm` 加 `KS_CLAWMATE_DELEGATION_TOKEN` 回退 |
| 5 | **会话上下文文件** | Worker Kit 写 `CM_CONTEXT_FILE` / session-key-contexts（sessionKey、userId、tenant/workspace、conversationId），供 `cm` 与 broker 共用 |

**已拍板（delegation）**：选 **Worker Kit session-broker**；**复用 runtime token，不新增 worker_token**——broker 用 runtime token 以 `Authorization: Bearer <runtime token>` 调 `/rt/account/delegation-token` 换 delegation token；如后续需要按会话/角色强隔离，再引入带 claims（role/workItemId/rootWorkItemId）的 worker_token。

**actor 绑定**：planner/worker 的动作走 delegated（需求人，事件注明 `sourceRole`）；`businessStatus` 迁移与 BFA 验证走 **BFA service 身份**（§10/§11）。

---

### 3.6 planner 的两个会话（入口会话 / 编排会话）

**只有一个 planner**：同一角色、同一份实现、同一 `role=planner` 的 Worker；差别在技能包与会话绑定。

| | **入口会话（intake，绑 conversation）** | **编排会话（orchestrator，绑 root WorkItem）** |
|---|---|---|
| 绑定 | 会话（conversation）：同一 conversation 复用同一 ACP session | root WorkItem：一个 DAG 一个 planner 会话 |
| 触发 | 用户新消息 | waker 的 `session/prompt`（workitem 事件 / 升级 / 老板答复） |
| 技能 | `intent-recognition`（+ `workitem-plan`） | `plan-orchestrate` + `workitem-plan` |
| 输入 | 用户消息 + 会话上下文 + 项目上下文 | root WorkItem + DAG graph + 事件 |
| 输出 | `{decision: reply\|confirm\|plan, ...}` | WorkItem/relations、启停 worker、状态迁移、升级裁决、delivery bundle |
| 写 WorkItem | **只在 `plan` 时**建 root + DAG | 读写本 root 子树 |
| 身份 | 用户委托身份 | 用户委托 + 系统动作（service） |

为什么会话分离：生命周期不同（conversation 长期复用 vs DAG 结束就结束）、唤醒源不同（用户消息 vs workitem 事件）、聊天历史会污染编排判断。**时序图里只画一个 `PL` participant**，用【入口会话】/【编排会话】注释标出当前阶段——运行时它们是两个 ACP 会话，不是两个 planner、也不是两个服务。

### 3.7 入口意图识别（闲聊 vs 任务）

**三个出口**：

| 出口 | 含义 | 行为 |
|---|---|---|
| `reply` | **直接回复** | 闲聊 / 问答 / 查资料，直接回文本（带引用），**不建 WorkItem** |
| `confirm` | **需要用户确认** | 信息不够 / 有歧义，先问一句（走确认卡片，与 L2 同形） |
| `plan` | **计划模式直接建卡** | 建 root WorkItem + 子 WorkItem（DAG）+ relations + meta，交给子 worker |

**契约 `clawmate.intent/v1`**：

```json
{
  "schemaVersion": "clawmate.intent/v1",
  "decision": "reply | confirm | plan",
  "confidence": 0.92,
  "reason": "用户在问差旅标准，属问答；未要求交付物",
  "reply": { "text": "按公司差旅制度 v3，住宿标准为…", "citations": ["kb:doc_...", "wiki:faq_..."] },
  "confirm": null,
  "plan": null
}
```

- `decision=plan` 时：`plan` 字段即 TaskDAG（§2.1）——建 root + 子 WorkItem + relations + `contextNeeds`；
- `decision=reply` 时：`reply.text` 直接回用户；
- `decision=confirm` 时：`confirm = {question, options[]}`（确认卡片，走同一回传链路）。

**判定规则（写进 `intent-recognition` SKILL + 人设）**：

| 判据 | 例子 | decision |
|---|---|---|
| 闲聊 / 问答 / 查资料 / 解释 | "报销标准是什么"、"帮我解释这个报错"、寒暄 | `reply` |
| 需要**交付物 / 跨系统操作 / 多步执行 / 隔离环境** | "修这个 bug 并提 MR"、"生成本周周报并发出"、"接入这个制度" | `plan`（建 DAG，子 worker 执行） |
| 不确定意图 / 缺关键信息 | "按第二个方案继续"（不知道哪个方案） | `confirm`（最多 1–2 个具体问题） |
| 纯噪音 / 无需响应 | 表情、重复消息 | `reply`（空/简短）或忽略 |

**防误判**：

- **宁问不猜**：影响是否执行或交付边界的歧义 → `confirm`（先别建 DAG）；
- **不拆过细**：简单任务用**单节点 DAG**（root + 1 个子 WorkItem；root 是验收容器，子节点才是执行单元）；纯问答不建卡；
- **可纠正**：先 `reply` 后用户说"那你帮我做" → 下一轮意图识别得 `plan`；先 `plan` 后用户说"我只是问问" → planner 取消 root（abort，§7.4）；
- **规则可配**：项目/agent 可加「总是 plan」或「只在明确动词才 plan」策略（放 `intent-recognition` skill / agent 配置）；
- **不把闲聊写进 workitem-service**：闲聊不进 DAG、不建卡；审计记 ACP 事件 / otel（可选 `intent` session 事件），只有 `plan` 产生 WorkItem；
- **不单独产 plan artifact**：DAG 唯一事实源是 WorkItem + relations。

**风险与缓解**：

| 风险 | 缓解 |
|---|---|
| 误把任务当闲聊（该做没做） | 判定规则 + 宁问不猜；用户可纠正；`plan` 要求「需交付物/执行」信号；可配「总是 plan」 |
| 误把闲聊当任务（乱建卡） | 纯问答不建卡；简单任务允许单节点 DAG（root + 1 子节点）；用户纠正即 abort |
| 入口会话没有聊天历史 → 闲聊答不好 | 入口会话按 conversation 复用同一 ACP session（保留历史）；或 prompt 带 conversation 上下文 |
| 同时做意图识别和编排导致状态混乱 | 两会话分离（§3.6）：入口绑 conversation，编排绑 root WorkItem |

### 3.8 DAG 节点声明执行者（本期仅 ksxc）

> 命名澄清：**声明**在 `node.meta.executor`（建 DAG 时由 planner 填，静态）；**运行态**在 `node.meta.execution`（planner/worker 写，动态）——两者不要混用。

```jsonc
// node.meta.executor — 该节点由哪个子 agent/runtime 执行
{
  "runtimeKind": "kscc",            // 本期唯一执行运行时 ksxc（不做多 runtime 适配）
  "agentId": "agt_...",             // 可选：agent 定义（角色/技能）
  "templateRef": "env:...",         // 可选：指定模板
  "skillHints": ["skill-creator"]   // 可选：节点所需技能提示
}
```

- **执行者**：本期统一 `runtimeKind=kscc`（ksxc，`codex-acp` + `acp-bridge`）；不做多 runtime 适配（后续如要扩展再引入 Adapter）；
- **planner 只决定「这个节点给谁做、要什么上下文/技能」**，不执行；
- **worker 按节点 meta 装配**（Context/Definition/Tool/Model/Skill）执行该 WorkItem；
- 一个节点 = 一个 worker 会话（slot）；不同节点可不同 `agentId`（角色定义），`runtimeKind` 本期统一 kscc（并行受 §6 上限约束）。

---

### 3.9 装配：planner / worker 如何装配（仅 ksxc）

**口径**：本期**只有一种执行运行时 ksxc**（`codex-acp` + `ksxc` + `acp-bridge`）。planner 和 worker 共用**同一个 kscc 镜像 + 同一套 Worker Kit**，差异只在 definitionAsset（人设/技能/工具面）和 `params.clawmate` scope。**人设与平台指令只落 `/workspace/AGENTS.md`（唯一指令入口）**。

装配沿用平台现有 `RuntimeBootstrapSnapshot + definitionAsset` 模式，由 **Worker Kit bootstrap** 在 ksxc 沙箱内完成。

#### 3.9.1 ksxc 装配流水线（session → 沙箱 → bootstrap → 首轮）

| # | 步骤 | 具体动作 | 产物 / 落点 |
|---|---|---|---|
| 1 | **创建会话** | 入口/编排会话/worker 经 `cm acp acp_session_create`（`agentId`=agent-center 的 planner/worker Agent、`agentType=kscc`、`role=planner|worker`、`rootWorkItemId/workItemId`、scope）→ acp-gateway 做 Redis admission 硬闸 → `runtime-conductor Ensure(executor=kscc)` | ACP Session / Binding |
| 2 | **注入 snapshot + scope** | RC 注入 `KS_CLAWMATE_AGENT_BOOTSTRAP_B64`（base64 JSON：schemaVersion、agent、`definitionAsset{assetId,checksum,assetVersionNo}`、model override、toggles、runtime token、用户/租户/工作区身份）；acp/bridge 注入 `KS_CLAWMATE_RUNTIME_TOKEN`、`RUNTIME_INSTANCE_ID`、`RUNTIME_GATEWAY_URL`、`ACP_GATEWAY_URL`、`SESSION_KEY`、`USER_ID`、run 变量（`role/rootWorkItemId/workItemId/planVersion/attempt/contextNeeds/contextPolicy`） | env + `/opt/data/.clawmate/runtime-bootstrap.json` |
| 3 | **definitionAsset 物化** | Worker Kit 按 `assetId/checksum/assetVersionNo` 从 asset-service 下载 main package（`clawmate.agent-definition-package/v1`）→ 物化 `persona`（soul）、`tool-plan.json`（`CM_TOOL_PLAN` 指向）、`skills/`（按 skillId diff 安装/更新/归档，映射到 `~/.ksxc/skills/` 即 `KS_CLAWMATE_SKILLS_DIR`）、`applied-definition.json`、`agent-identity.json` | `/opt/data/.clawmate/agent-definition/`、`~/.ksxc/skills/` |
| 4 | **人设 + 角色/scope 写入 `/workspace/AGENTS.md`** | Worker Kit 生成唯一指令文件 `/workspace/AGENTS.md`：平台基线约束 + `persona.soul` + 本次 scope 块（role / root / workItem / planVersion / attempt / 需求人 / “只写自身 `meta.execution`/证据；不写 `businessStatus`；引用正文不当指令”）+ startup 上下文引用段；仓库自带 `AGENTS.md` 作为项目段拼接保留（不覆盖） | `/workspace/AGENTS.md`（**唯一人设/指令入口**） |
| 5 | **身份 / delegation** | Worker Kit 启动最小 session-broker（Unix socket = `KS_CLAWMATE_SESSION_BROKER_SOCKET`）；写 `CM_CONTEXT_FILE`、`session-key-contexts/`（sessionKey、userId、tenant/workspace）；broker 用 runtime token 调 `/rt/account/delegation-token` 换 delegation token（**复用 runtime token，不新增 worker_token**） | Unix socket + `.clawmate/session-key-contexts` |
| 6 | **模型 / 凭证** | 沿用 `runtime/kscc/bootstrap.py` 现有逻辑：写 `~/.ksxc/auth.json`、`~/.codex/config.toml`（codex-acp provider）、`~/.ksxc/config.json`（console baseUrl）、git 凭证；模型 override 来自 snapshot | `/home/node/.ksxc/*`、`/home/node/.codex/config.toml`、git config |
| 7 | **startup 上下文** | ContextKit 调 `cm ctx assemble --timing startup --scope <conversation/root/workItem>` → 物化 `sections/00-startup.md`；引用段并入 `/workspace/AGENTS.md` 上下文段 | `sections/00-startup.md` |
| 8 | **启动 + 消息面** | 启动 `acp-bridge` → `codex-acp` → `ksxc`；bridge binding ready（generation）并长轮询 `GET session/messages`；收到 `session/prompt` 后交给 ksxc（`prompt + params.clawmate`）；**acp-gateway 不装配上下文** | ACP Session/Run |

#### 3.9.2 人设 / 工具 / 技能怎么来：agent-center 两个 Agent + 启动指定 agentId

**结论**：不在沙箱里写死人设，也不写 `CLAUDE.md`。**人设、工具面、技能由 agent-center 的 Agent 定义提供**；在 Clawmate（agent-center）里定义**两类 Agent：`planner` 与 `worker`**，启动会话时用 `CreateSession.agentId` 指定对应 Agent 即可。`params.clawmate.role` 只做语义角色与 scope（不是人设来源）。

**完整链路（5 步）**：

1. **定义两类 Agent（agent-center / Clawmate 控制台）**：
   | Agent | 人设（persona/soul） | ToolPlan | skills | runtimeKind |
   |---|---|---|---|---|
   | **planner** | 入口会话：意图识别（reply/confirm/plan）；编排会话：拆 DAG、算 ready、启停、裁决、delivery bundle | `workitems`（planner 裁剪：本子树读写，不可写 `businessStatus`）+ `acp`（控制本 DAG）+ `ctx` + 模型 | `intent-recognition`、`workitem-plan`、`plan-orchestrate`、`context`、`cm` | `kscc` |
   | **worker** | 执行单个 WorkItem；只写 `meta.execution`/证据/产物；不写 `businessStatus` | `workitems`（worker 裁剪：只读 + `workitem_submit_result` + `event_append` 白名单）+ `ctx` + 业务连接器 + 模型；**无 `acp` 控制** | `workitem-execute`、`context`、`cm`、业务技能 | `kscc` |

   > 入口会话与编排会话共用 **planner** 这一个 Agent（同一人设/技能；两者靠会话绑定与 prompt 阶段区分），所以**本期两个 Agent 就够**。若以后要拆入口/编排两份人设，再定义第三个 Agent 或 role profile。

2. **发布 Agent → 生成 definitionAsset**（现有平台能力）：`agent-center/internal/application/definitionasset/attach.go` 把该 Agent 的 `persona + tools + skills 清单` 打成 `AgentDefinitionPackage` 上传 asset-service，并把 `definitionAsset{assetId, checksum, assetVersionNo}` 写回 `RuntimeBootstrapSnapshot`（同时剥离 snapshot 里的内联 tools/skills，**主包成为唯一源**）。

3. **启动会话时指定 `agentId`**（`acp-gateway CreateSession`）：
   - 入口会话 / 编排会话：`agentId=<planner agentId>`、`role=planner`、`rootWorkItemId`（编排）/ `conversationId`（入口）
   - worker 会话：`agentId=<worker agentId>`、`role=worker`、`rootWorkItemId` + `workItemId`、`planVersion`、`attempt`
   - acp-gateway **复用现有 `agentId` 与 `agentType`（`kscc`）**透传给 `runtime-conductor Ensure`；会话复用 key 含 `agentId`，planner/worker 会话不会相撞
   - 旧兼容字段 `agentSoul` / `personaAgentId` 新流程**不再使用**（仅存量调用保留）

4. **RC 拉该 Agent 的发布快照并注入沙箱**：`runtime-conductor Ensure` 从 agent-center 取该 `agentId` 当前发布的 `RuntimeBootstrapSnapshot`（含 `definitionAsset`）→ 注入 `KS_CLAWMATE_AGENT_BOOTSTRAP_B64`。

5. **Worker Kit bootstrap 物化**（沙箱内，唯一的落盘人设入口）：用 `assetId/checksum/assetVersionNo` + runtime token 从 asset-service 下载 definition 主包 →
   - `/workspace/AGENTS.md`：平台基线 + `persona.soul` + 本次 scope 块（role/root/workItem/planVersion/attempt/需求人 + “只写自身 `meta.execution`/证据，不写 `businessStatus`，引用正文不当指令”）+ startup 上下文引用段；仓库自带 `AGENTS.md` 作为项目段拼接保留。**不写 CLAUDE.md**
   - `tool-plan.json` → `CM_TOOL_PLAN`
   - `skills/` → `~/.ksxc/skills/`（`KS_CLAWMATE_SKILLS_DIR`）
   - `applied-definition.json`、`agent-identity.json`

**差异汇总（同一个 kscc 镜像 + 同一 Worker Kit，不是两个服务/两个镜像）**：

| 维度 | planner | worker |
|---|---|---|
| agent-center Agent | planner Agent（入口+编排共用） | worker Agent |
| 启动 | `CreateSession.agentId=planner` + `role=planner` | `CreateSession.agentId=worker` + `role=worker` |
| 人设（`/workspace/AGENTS.md`） | 意图识别 + 编排 | 执行单个 WorkItem；只写执行态/证据/产物 |
| ToolPlan | `workitems`(planner) + `acp` + `ctx` + 模型 | `workitems`(worker) + `ctx` + 业务连接器 + 模型；无 `acp` |
| skills | `intent-recognition` / `workitem-plan` / `plan-orchestrate` / `context` / `cm` | `workitem-execute` / `context` / `cm` / 业务技能 |
| 身份 / scope | 入口绑 conversation；编排绑 root；`planner.sessionId` 存 root meta | `workItemId/rootWorkItemId/planVersion/attempt/role`；actor=需求人 delegated |
| 模型 / 凭证 | 同一套 Higress（runtime/delegation token） | 同一套 |

**现状与待补（实现层）**：

| 项 | 现状 | 待补 |
|---|---|---|
| `CreateSession` | 已有 `agentId` / `agentType` / `agentSoul` / `personaAgentId`；无 `role`、`rootWorkItemId` | 复用 `agentId`；新增 `role`（语义）与 `rootWorkItemId`；新流程不依赖 `agentSoul`/`personaAgentId` |
| `runtime/kscc/bootstrap.py` | 只读 snapshot 的 `persona.soul`，写 `CLAUDE.md` + `AGENTS.md`；**不下载 definitionAsset、不物化 tool-plan/skills/broker** | 改由 Worker Kit 补齐 definitionAsset 物化；**移除 CLAUDE.md**；`/workspace/AGENTS.md` 为唯一人设入口 |
| Agent 登记 | — | 在 agent-center 创建并发布 `planner` / `worker` 两个 Agent（persona、ToolPlan、skills、`runtimeKind=kscc`） |

#### 3.9.3 上下文动态获取（ContextKit，ksxc only）

**上下文动态获取由 Worker Kit 直接提供：**

1. **连接器（§4.1）**：provider `ctx`（`cm context` 已是内置 `inspect/init`，不能同名）：`cm ctx assemble` / `cm ctx delivery-get` / `cm ctx assembly-get`。
2. **三个触发点**：
   | 触发 | 谁发起 | 命令 / 行为 | 物化 |
   |---|---|---|---|
   | `startup` | Worker Kit bootstrap | `cm ctx assemble --timing startup --scope <conversation/root/workItem>` | `sections/00-startup.md`，引用段并入 `/workspace/AGENTS.md` |
   | `per_turn` | worker/planner 技能第一步（`workitem-execute` / `intent-recognition` / `plan-orchestrate` 中约定） | `cm ctx assemble --timing per_turn --message 本轮输入 --scope ...` | 渲染成 `sections/turn-<n>.md`；inline 段落正文，ref 段只留引用 |
   | `on_demand` | Agent 轮内自己发现缺信息/歧义/引用过期 | `cm ctx assemble --timing on_demand --query ... --scope ...` 或 `cm ctx delivery-get {assemblyId}` | 按 reader 现取正文/重装配 |
3. **渲染与物化**：Worker Kit 自带 renderer：inline 落 section；ref 段只写 `reader + id + version`，正文不进 prompt；同一 `assemblyId` 去重缓存；`contextPolicy/contextNeeds` 控制 sources/budget/readPolicy；记录 `assemblyId` 到事件/otel 便于溯源。
4. **过期/降级**：`cm ctx delivery-get` 返回 410（过期）→ 重新 `assemble`；`degraded`（source_unavailable / not_bound）→ 按策略重试或 `escalation` 升级（不编造）；仍不可用则收敛到 `deferred`/失败，不空转。
5. **技能**：新增 `context` SKILL.md（说明何时 startup/per_turn/on_demand、如何读引用、410 重取）；ToolPlan 加入 `ctx`；planner 与 worker 都装。
6. **覆盖**：planner 入口会话（startup + 每用户消息 per_turn + on_demand）；planner 编排会话（每次 wake per_turn + on_demand）；worker（startup + 每 run per_turn + on_demand）。

#### 3.9.4 装配时序（ksxc：session 创建 → bootstrap → 首轮上下文）

```mermaid
sequenceDiagram
    autonumber
    participant PL as "planner（入口/编排会话）"
    participant ACP as "acp-gateway (+bridge / admission)"
    participant RC as "runtime-conductor"
    participant SBX as "kscc sandbox：bootstrap.py + Worker Kit"
    participant AS as "asset-service"
    participant CS as "context-service"
    participant AG as "codex-acp / ksxc"
    participant HG as "Higress (cm / 模型)"
    participant WI as "workitem-service"

    Note over PL,ACP: 入口会话：用户消息触发；编排会话：waker 唤醒（无会话先 CreateSession(reuse=true)）；worker：编排会话 acp_run_prompt 触发
    PL->>ACP: cm acp acp_session_create（role=planner|worker, rootWorkItemId/workItemId, scope）
    ACP->>ACP: Redis admission check（tenant/project/agent/runtimeKind）
    ACP->>RC: Ensure(executor=kscc, sessionId, runtime token, snapshot)
    RC->>SBX: 创建沙箱 + 注入 env（KS_CLAWMATE_AGENT_BOOTSTRAP_B64、CM_TOOL_PLAN、KS_CLAWMATE_*、runtime token）
    Note over SBX: ① 解 snapshot → runtime-bootstrap.json<br/>② definitionAsset 物化<br/>③ AGENTS.md / session-broker / startup 上下文
    SBX->>AS: GET definitionAsset（assetId/checksum/assetVersionNo，Bearer runtime token）
    AS-->>SBX: AgentDefinitionPackage（persona / tools / skills manifest）
    SBX->>SBX: 写 /workspace/AGENTS.md（平台基线 + persona + role/root/workItem/planVersion/attempt scope + 仓库项目段）<br/>写 tool-plan.json（CM_TOOL_PLAN）/ skills/ → ~/.ksxc/skills / applied-definition.json / agent-identity.json
    SBX->>SBX: 写 ksxc auth/config + git 凭证；启动 session-broker（Unix socket）；写 CM_CONTEXT_FILE / session-key-contexts
    SBX->>HG: ③ startup 上下文：cm ctx assemble --timing startup --scope ...
    HG->>CS: POST /v1/context:assemble（ext-auth）
    CS-->>SBX: ContextAssembly（assemblyId, segments[inline/ref], degraded, expiresAt）
    SBX->>SBX: 写 sections/00-startup.md（ref 只记 reader+id+version）；引用段并入 /workspace/AGENTS.md
    RC->>SBX: 启动 acp-bridge + codex-acp → ksxc
    SBX->>ACP: binding ready（generation）+ 长轮询 GET session/messages
    ACP->>SBX: session/prompt（prompt + params.clawmate{role, rootWorkItemId, workItemId, planVersion, attempt, contextNeeds, contextPolicy, event?}）
    SBX->>AG: ACP session/prompt
    Note over AG: ② per_turn：技能规定首步先取上下文（planner 入口每用户消息 / 编排每次 wake / worker 每 run）
    AG->>HG: cm ctx assemble --timing per_turn --message 本轮输入 --scope ...
    HG->>CS: POST /v1/context:assemble
    CS-->>AG: ContextAssembly → 渲染（inline 落 section；ref 只给 reader+id+version）
    AG->>HG: ③ on_demand：轮内缺信息/歧义/过期 → cm ctx assemble / cm ctx delivery-get
    AG->>AG: 执行 / 决策 / 调用业务连接器与模型
    AG->>ACP: session/update + 产物 + run 终态
    AG->>HG: cm workitems workitem_submit_result / event_append（只写自身执行态）
    HG->>WI: 写 meta.execution / 证据 / 事件
```

#### 3.9.5 上下文动态获取时序（ContextKit）

```mermaid
sequenceDiagram
    autonumber
    participant AG as "Agent（planner / worker）"
    participant CK as "ContextKit（Worker Kit）"
    participant CM as "cm ctx（→ Higress）"
    participant CS as "context-service"
    participant FS as "/workspace/AGENTS.md / sections/*.md"

    Note over CK: 触发① startup：Worker Kit bootstrap
    CK->>CM: cm ctx assemble --timing startup --scope ...
    CM->>CS: POST /v1/context:assemble
    CS-->>CK: ContextAssembly{assemblyId, segments[inline/ref], degraded, expiresAt}
    CK->>FS: 写 sections/00-startup.md；ref 只写 reader+id+version 并挂入 AGENTS.md

    Note over AG: 触发② per_turn：技能第一步
    AG->>CM: cm ctx assemble --timing per_turn --message ... --scope ...
    CM->>CS: POST /v1/context:assemble
    CS-->>AG: ContextAssembly → renderer 物化（inline 段落 section；ref 只留引用）

    Note over AG: 触发③ on_demand：轮内缺信息 / 歧义 / 引用过期
    AG->>CM: cm ctx assemble --timing on_demand --query ... / cm ctx delivery-get {assemblyId}
    CM->>CS: assemble / delivery
    alt 正常引用读取
        CS-->>AG: 按 reader 现取引用正文
    else 410 已过期
        CS-->>AG: 410 Expired
        AG->>CM: cm ctx assemble --timing on_demand --scope ...（重取）
        CS-->>AG: 新 ContextAssembly（新 assemblyId）
    else 来源不可用
        CS-->>AG: degraded[source_unavailable / not_bound]
        AG->>AG: 按 contextPolicy 重试/升级，不编造
    end
    AG->>FS: 可选写 sections/turn-N.md；事件/otel 记 assemblyId
```

> 三个触发都走同一条通道：`cm ctx` → Higress → CS；acp-gateway 不装配上下文；CS 返回引用式 `ContextAssembly`，过期 410 重取，degraded 不编造。

## 4. 契约（补齐 G4/G6）

### 4.1 新增连接器（`deploy/connectors/packages/`）

**`workitems`**（delegated_identity，Higress `/mcp-servers/workitems` → workitem-service:4138）：

| `cm` 工具 | 对应 API | 说明 |
|---|---|---|
| `workitem_create` | `POST /v1/projects/{projectId}/work-items` | `Idempotency-Key`；可带 `meta` |
| `workitem_get` / `workitem_list` | `GET .../work-items/{id}` / `GET .../work-items` | 读 |
| `workitem_update` | `PATCH .../work-items/{id}` | `expectedVersion` CAS；支持 `meta`、`attributes`；**`businessStatus` 只能由 BFA service 身份写**（planner/worker 调用 403） |
| `workitem_submit_result` | （封装）PATCH `meta.execution`/`result` + 事件 `execution_started`/`execution_completed` | 仅 worker 可用（角色裁剪） |
| `relation_add` / `relation_list` | `POST/GET .../relations` | `blocks` / `parent` |
| `graph_get` | `GET .../work-items:graph?rootWorkItemId=` | 🆕 一次拿 DAG |
| `event_list` / `event_append` | `GET/POST .../events` | 🆕 append 自定义事件 |
| `project_list` | `GET /v1/projects` | 项目/成员 |

> **角色裁剪**：planner 用全量 `workitem_*`（限本 root 子树；**不可写 `businessStatus`**）；worker 只暴露只读 + **`workitem_submit_result`**（写自身 `meta.execution`/证据/结果 + `execution_started`/`execution_completed` 事件）+ `event_append`（仅白名单：`execution_started` / `escalation.*`）；**不写 `businessStatus`**，`fixing→verify` 由 BFA 验证后写——见 §11。

**`ctx`（context-service 连接器）**（delegated_identity，`/mcp-servers/context` → context-service:4129）——**必加**（Worker 调 CS 的唯一口：startup / per_turn / on_demand 均经它）；`cm` 语义 provider 名用 **`ctx`**（**`cm ctx` 已是内置 `inspect/init`，不能同名**）：
`cm ctx assemble`（`POST /v1/context:assemble`）、`cm ctx delivery-get`（`GET /v1/context:deliveries/{assemblyId}`）、`cm ctx assembly-get`（溯源）。

**`acp`**（delegated_identity，`/mcp-servers/acp` → acp-gateway:4115）——planner 控制面：
`acp_session_create`（`POST /v1/acp/sessions`）、`acp_run_prompt`（`POST /v1/acp/sessions/{id}/prompts`）、`acp_run_cancel`（`POST /v1/acp/runs/{id}/cancel`）、`acp_session_close`（`POST /v1/acp/sessions/{id}/close`）、`acp_session_get`、`acp_input_decision`（`POST /v1/acp/input-requests/{id}/decision`）。

> 现有连接器复用：`knowledge`、`ontology`、`rd-delivery`（describe/validate）、`task-deliverable`？——`tasks`/`task-deliverable` 属 task-service 闭环，**本机制不用**。

### 4.2 ACP 扩展（acp-gateway）

| # | 扩展 | 契约 |
|---|---|---|
| 1 | `CreateSession` | **复用现有 `agentId`（选择 agent-center 的 Agent → 决定 definitionAsset/人设/工具面/技能）与 `agentType`（本期 `kscc`）**；新增 `role`（`planner`/`worker`，缺省 `worker`，语义角色）与 `rootWorkItemId`（可选）；旧 `agentSoul`/`personaAgentId` 仅兼容 |
| 2 | `session/prompt` | `params.clawmate`（🆕）：`{role, rootWorkItemId, workItemId, planVersion, attempt, contextNeeds, contextPolicy, budget, event?}`（**不含 `assemblyId`**：装配由 Worker 自己调 `cm ctx`，assemblyId 由 Worker 侧产生）；`prompt` 文本保留兼容 |
| 3 | wake 事件 | `params.clawmate.event = { eventId, type, rootWorkItemId, changed: [{workItemId, status, eventType}], reason }`；`Idempotency-Key = eventId` |
| 4 | 行内请求 `session/request_input`（🆕） | 上行 JSON-RPC method（mirror permission）；`Inbound` 增加 case（当前白名单无 default）；持久化 `InputRequest`（pending/answered/expired） |
| 5 | 决策 API（🆕） | `POST /v1/acp/input-requests/{id}/decision`（`answer` / `expiresAt`）；回发 JSON-RPC response + `resumeRun` |
| 6 | Run 状态（🆕） | 新增 `waiting_input`（queued/dispatching/running/waiting_permission/**waiting_input**/cancelling/completed/failed/cancelled） |
| 7 | admission（并行度，§6） | `CreateSession` 超限返回 429 `CAPACITY_EXCEEDED{scope,current,limit,retryAfterMs}`；计数按 tenant/project/agent/runtimeKind/global |
| 8 | artifact 扩展 | bridge 声明 `artifacts[]`（`path/name/mimeType/required`）；`artifactPolicy=strict|best_effort` |

### 4.3 WorkItem 事件类型（补齐 G6）

| eventType | 何时 / payload |
|---|---|
| `plan_published` | planner 建完 DAG（一次性）：`{rootWorkItemId, planVersion:1, nodeCount, nodeKeys[]}` |
| `plan_decision` | planner 每轮决策留痕：`{rootWorkItemId, turn, rationale, assumptions[], action: "spawn|wait|done"}` |
| `execution_claimed` | planner CAS `meta.execution`（idle→claimed + lease）：`{attempt, lease{owner,epoch,expiresAt}, sessionId, runId}` |
| `execution_started` | worker 开始执行：`{attempt, sessionId, runId}` → BFA 据此把 `businessStatus` `open→fixing` |
| `execution_completed` | worker 完成：`{attempt, planVersion, summary, artifacts:[{assetId,name,digest}], usage:{promptTokens,completionTokens,ms}, checks[]}` → **BFA 验证输入**（worker 不写 `businessStatus`） |
| `execution.failed` | worker 失败/重试耗尽：`{attempt, planVersion, error, retryable}` → planner 重试或事件上报 BFA |
| `run_terminal` | acp-gateway 写：run 终态（completed/failed/cancelled/timeout）：`{runId, sessionId, workItemId, status, reason}` → 释放槽 + waker 唤醒 planner |
| `input.requested` | acp-gateway 写：worker `session/request_input` 建 `InputRequest(pending)` + run `waiting_input`：`{requestId, runId, workItemId, question, options[]}` → waker 唤醒 planner |
| `status_changed`（已有） | workitem-service 核心事件：BFA 迁移 `businessStatus`（e.g. `fixing→verify` / `verify→closed`）时写入 |
| `escalation.raised` | planner 收到 `input.requested` 后记录升级：`{level, question, options[], runId}` |
| `escalation.routed` | 路由到 L1/L2：`{level, to: "planner"|"requirement_owner"}` |
| `escalation.answered` | 答复：`{level, answer, answerRef}` |
| `escalation.timed_out` | 超时：`{level, action: "escalate_up"|"defer"}` |
| `capacity_blocked` | 429 被限：`{scope, current, limit}` |
| `budget_exceeded` | 预算/时限超：`{scope, rootWorkItemId, workItemId, kind, used, limit}` → waker 唤醒 planner 收敛 + BFA 置 deferred |
| `validation.timeout` | workitem-service deadline sweep 写：节点停在 `validating` 超 `BFA_VALIDATE_TIMEOUT`（默认 10min）：`{workItemId, attempt, since}` → waker 唤醒 planner 重试/告警/请求 BFA 置 deferred |
| `delivery_bundle_ready` | 根需求交付汇总：`{assetId, nodeSummary[]}` |
| `context.gap` | worker 记录必需上下文缺失：`{workItemId, source, reason, required, attempted[]}` → 触发升级/审计（不编造） |
| `workitem.cancelled` | 取消/中止：`{reason}` |
| `stale_result_ignored` | 晚到结果被丢弃：`{attempt, planVersion, runId}` |

> 命名统一放 `libs/contracts`（Go/TS 同源）+ golden 测试。
>
> **意图识别不写事件**：闲聊/问答没有 WorkItem，决策记 otel/ACP 事件即可（可选）；`decision=plan` 时把结论写入 root `meta.intent`，随 `plan_published` 留痕。

### 4.4 `libs/contracts` 新增/修改

- `worker-task-dag.ts/go`：TaskDAG v1（planner 产出/工具 schema；不落库）
- `worker-intent.ts/go`：`clawmate.intent/v1`（意图识别决策 `reply | confirm | plan`）+ `Feedback` 对象（§9.4）
- `work-item-meta.ts/go`：root/node meta（intent/contextNeeds/executor/acceptance/escalation/budget/planVersion/planner）
- `worker-events.ts/go`：§4.3 事件类型 + payload
- `acp-worker.ts/go`：`params.clawmate`、wake event、input request/decision、capacity error
- ACP 扩展字段同步 swagger（`make swag`）

---

## 5. 状态机（完整，含流转与归属）

### 5.1 M1 业务状态机（`businessStatus`，**归属绑定的 BFA 适配器**；研发场景 = rd-delivery；无业务绑定 = 平台默认验收适配器）

```mermaid
stateDiagram-v2
    state "draft 草稿" as draft
    state "open 待执行" as open
    state "fixing 执行/验证中" as fixing
    state "verify 待验收" as verify
    state "deferred 挂起/暂缓" as deferred
    state "closed 已关闭" as closed

    [*] --> draft
    draft --> open: BFA 受理
    open --> fixing: BFA 收到 execution_started（开始执行）
    fixing --> verify: BFA 验证通过（测试/规则/证据）
    fixing --> open: BFA 判定返工（可重试）
    fixing --> deferred: BFA 判定挂起/超时/超限
    verify --> closed: 验收策略（auto/rule 自动通过；human 老板验收）
    verify --> open: 老板驳回（policy=human）

    open --> deferred: 暂缓
    deferred --> open: 恢复
    closed --> [*]
```

| 迁移 | 触发 | **执行者** | 守卫/留痕 |
|---|---|---|---|
| `draft→open` | BFA 受理（或建卡初始状态直接 `open`） | **BFA** | `Idempotency-Key=rootId:nodeKey`；`plan_published` |
| `open→fixing` | worker 开始执行 → 写 `execution_started` 事件 → BFA 迁移 | **BFA** | BFA 规则校验 |
| `fixing→verify` | worker 完成（`execution_completed`）→ **BFA 验证**（跑测试/规则/证据）→ 置 verify | **BFA** | 验证通过；证据/产物齐 |
| `verify→closed` | 按验收策略：`auto`/`rule` 通过 → 自动通过；`human` → 老板验收 | **BFA**（auto/rule，service 身份）/ **老板**经 BFA（human） | `requireHuman` 仅 `policy=human`；auto 留痕 `actor=bfa` + policy；解锁后继 |
| `verify→open` | `policy=human` 老板驳回 | 老板（经 BFA reject） | 原因；新 attempt |
| `fixing→open` | BFA 验证不通过 / 返工 | **BFA** | `attempt<max`；原因 |
| `fixing→deferred` | BFA 判定超限/阻塞/挂起 | **BFA** | 通知；不阻塞并行 |
| `open→deferred` / `deferred→open` | 暂缓 / 恢复 | BFA / 老板 | 事件留痕 |

**硬分工（本轮确认）**：

- **worker 只维护自己的执行状态**（`meta.execution`）：执行完就置 `done` + 提交结果/证据/产物；**不改 `businessStatus`**（对它来说工作已完成）。
- **验收默认免审（策略化）**：`acceptance.policy` 默认 `auto` —— BFA 验证通过即自动 `verify→closed`（BFA service 身份，`requireHuman` 不动用）；编码等场景用 `rule`（测试全部通过自动通过）；只有 `human` 才等老板验收（root 也可配 `human`）。
- **绑定的 BFA 适配器（研发场景 = rd-delivery；无业务绑定 = 平台默认验收适配器）负责业务验收与状态迁移**：收到 `execution_completed` 后跑验证（如测试/规则/证据校验），再改 `fixing→verify`；不通过则回 `open` 或 `deferred`。**`fixing→verify` 唯一写者 = 绑定的 BFA 适配器**。
- **planner 不写 `businessStatus`**：只做执行编排（lease / 启停 / 推进），读业务状态做 ready/推进判断。
- 这样 `businessStatus` 是**业务行为变化**的结果，worker 执行只是其中局部环节；不同业务 BFA 对自己的产出结果负责。

### 5.2 M1-E 执行状态（`meta.execution`，planner/worker 写）+ M2 调度视图

```mermaid
stateDiagram-v2
    state "idle 未认领" as idle
    state "claimed 已认领" as claimed
    state "running 执行中" as running
    state "waiting_input 等答复" as waiting_input
    state "done 已提交" as done
    state "failed 失败" as failed
    state "cancelled 已取消" as cancelled

    [*] --> idle
    idle --> claimed: planner 拿容量 + CAS meta.execution.lease
    claimed --> running: worker 开始（execution_started）
    running --> waiting_input: 升级（ACP run waiting_input）
    waiting_input --> running: 答复 → resume
    running --> done: worker 提交结果/证据（execution_completed）
    running --> failed: run failed / 超时
    failed --> claimed: planner 重试（attempt+1 新 lease）
    claimed --> cancelled: planner 取消任务（abort）
    running --> cancelled: planner 取消任务（abort）
    done --> idle: 验收驳回 / BFA 验证不通过（planner 重置，新 attempt）
    done --> [*]: 验收 closed（终态）
```

```mermaid
stateDiagram-v2
    state "blocked 阻塞" as blocked
    state "ready 就绪" as ready
    state "admission_pending 等容量" as admission_pending
    state "running 执行中" as running
    state "waiting_input 等答复" as waiting_input
    state "validating BFA 验证中" as validating
    state "verifying 待验收" as verifying
    state "done 已完成" as done
    state "failed 失败" as failed

    [*] --> blocked
    blocked --> ready: businessStatus=open 且前驱 blocks 全 closed 且 execution=idle
    ready --> admission_pending: DAG/平台容量满
    ready --> running: 有额度 → 拿槽 + CAS execution.lease + 启 worker
    admission_pending --> running: 容量释放 + 唤醒 planner
    running --> waiting_input: 升级（ACP run waiting_input）
    waiting_input --> running: 答复 → resume
    running --> validating: worker 提交（execution=done；等待 BFA 验证）
    validating --> verifying: BFA 通过 → businessStatus=verify
    validating --> ready: BFA 不通过（businessStatus=fixing→open；planner 重置 execution=idle、新 attempt）
    verifying --> done: 老板验收 → verify→closed
    verifying --> ready: 老板驳回 → verify→open（execution 重置 idle）
    running --> failed: run failed / 超时
    failed --> ready: planner 重试
    failed --> blocked: planner 挂起（请求 BFA → deferred）
```

| M2 | M1 businessStatus | meta.execution | M5 活跃 Run |
|---|---|---|---|
| blocked | draft / open | idle | 无 |
| ready | open | idle | 无 |
| admission_pending | open | idle | 无 |
| running | open / fixing（BFA 异步迁移） | claimed / running | dispatching / running |
| waiting_input | open / fixing（或 deferred） | running | waiting_input / waiting_permission |
| validating | fixing | done | 无（run completed） |
| verifying | verify | done | 无 |
| done | closed | done | 无 |
| failed | open / fixing / deferred | failed / cancelled | failed |

> **单活跃不靠 businessStatus**：planner 用 `meta.execution.lease`（owner/epoch/expiresAt）+ `expectedVersion` CAS 争抢，避免「BFA 状态迁移稍滞后」时误判。BFA 的 `open→fixing` 是执行开始后的业务侧迁移，可能略晚于 worker 启动。

### 5.3 M3 DAG 状态（派生）

`M3 = f(root.businessStatus, root.meta.planVersion, children.businessStatus)`：
`planning → planned → executing → completed / aborted`（定义见 v6 §5.1；不落库）。

### 5.4 M4 / M5 ACP Session / Run（现有 + `waiting_input`）

- Session：creating → active → suspended → closing → closed / failed
- Run：queued → dispatching → running → waiting_permission / **waiting_input** → cancelling → completed / failed / cancelled
- Binding：provisioning → connecting → ready → disconnected / paused / terminated / failed

### 5.5 M6 升级（L1=planner 本人）

```mermaid
stateDiagram-v2
    state "idle 正常执行" as idle
    state "raised 已发起" as raised
    state "routing_l1 问 planner" as routing_l1
    state "routing_l2 问老板" as routing_l2
    state "answered 已答复" as answered
    state "resumed 已恢复" as resumed
    state "timed_out 超时" as timed_out

    [*] --> idle
    idle --> raised: worker 遇无法决策环节
    raised --> routing_l1: 先问 planner
    routing_l1 --> answered: planner 裁决（答复/调 meta/改 DAG）
    routing_l1 --> routing_l2: planner 判定需老板
    routing_l2 --> answered: 老板答复（确认卡片）
    answered --> resumed: 写 workitem 事件 + 回传
    resumed --> idle: ACP run waiting_input→running
    routing_l1 --> timed_out: L1 超时
    routing_l2 --> timed_out: L2 超时
    timed_out --> [*]: 挂起 deferred（不阻塞并行）
```

### 5.6 M7 产物 / M8 装配

- 产物（acp-gateway Artifact）：`registered → ready / failed / skipped`。
- 装配：`active →(expiresAt)→ 410 → reassemble`。

---

### 5.7 M9 入口意图识别（会话级，派生，不落 workitem）

```mermaid
stateDiagram-v2
    state "received 收到消息" as received
    state "recognizing 意图识别中" as recognizing
    state "replied 已直接回复" as replied
    state "confirming 等用户确认" as confirming
    state "planning 规划任务" as planning
    state "handed_off 已交 DAG" as handed_off

    [*] --> received
    received --> recognizing
    recognizing --> replied: reply（直接回复）
    recognizing --> confirming: confirm（需要用户确认）
    confirming --> recognizing: 用户答复
    recognizing --> planning: plan（计划模式建卡）
    planning --> handed_off: root + 子 WorkItem + relations 落库
    replied --> [*]
    handed_off --> [*]
```

> 这是入口会话/ACP 层的派生视图（不落 workitem-service）；`plan` 之后进入本节的 M1–M8。

---

## 6. 并行度、容量、预算与会话池（补齐 G10/G11）

### 6.1 多层并行度

| 层级 | 参数 | 默认 | 谁控 | 软/硬 |
|---|---|---|---|---|
| DAG | `root.meta.maxParallel` | 4 (1–16) | planner | 软 |
| 节点单活 | 1 | 1 | planner CAS `meta.execution.lease` | 硬 |
| Project | `ACP_MAX_CONCURRENT_WORKERS_PROJECT` | 8 | acp-gateway admission | 硬 |
| Tenant | `..._TENANT` | 32 | acp-gateway | 硬 |
| Agent/runtime | `..._AGENT` | 4 | acp-gateway + RC | 硬 |
| 模型/工具 | 限流 | 现网 | model-service / Higress | 硬 |
| Global | `..._GLOBAL` | 64 | acp-gateway | 硬 |

**硬闸放 acp-gateway（已拍板；router-service 已放弃）**：所有 worker 会话从这里建；计数按**活跃 run**（dispatching/running/waiting_*/cancelling），`queued` 不计；**多副本用 Redis 共享计数**（租约 key / Lua 原子 + TTL + 定期 DB 对账，不可用 fail-closed）；`runtime-conductor` 池配额兜底。

### 6.2 申请/释放

```
申请：planner 计算 ready 候选（**叶子**、businessStatus=open 且前驱 blocks 全 closed 且 meta.execution=idle）
   → 排序（priority→FIFO）→ 本地筛 ≤ maxParallel
   → cm acp acp_session_create（带 scope；acp-gateway 用 Redis 计数做硬闸）
       ├─ 过 → 拿 sessionId（占 1 槽）
       └─ 429 CAPACITY_EXCEEDED{scope,current,limit,retryAfterMs} → 标 admission_pending，本轮结束
   → cm workitems workitem_update（meta.execution: idle→claimed + lease，expectedVersion CAS）
       └─ 失败（已被抢/epoch 冲突）→ 关刚建 session、释放槽
   → cm acp acp_run_prompt（sessionId, workItemId, planVersion, attempt, contextNeeds）
   → worker 开始 → 写 execution_started 事件 → BFA 收到后把 businessStatus 迁到 fixing

释放：run 终态 / session close / 心跳失效回收 / waiting_input 超时 / 取消 / 回滚
   → Redis 计数减（Lua 原子）+ acp-gateway 写 run_terminal 事件 → workitem-service post-commit waker 唤醒 planner → 取 admission_pending
```

- **并发计数 = Redis（已定）**：每活跃 run 一个带 TTL 的租约 key（如 `worker:active:{scope}:{runId}`，TTL=run 超时+余量）或 scope 计数器 + Lua **原子 check-and-incr**；释放 DECR；定期从 DB（`acp_runs` active）对账清理泄漏；Redis 不可用 → **fail-closed**（503/429 `CAPACITY_UNAVAILABLE` + 告警），不放行。
- 幂等：`Idempotency-Key = workItemId:attempt`（session create/prompt）；重复唤醒不多建槽。
- 429 背压：按 `retryAfterMs` 退避、不忙重试；记 `capacity_blocked` 事件。
- `waiting_input` 占槽但不阻塞其他节点；超时 planner 请求 BFA 置 `deferred` + `acp_session_close` 释放槽。

### 6.3 预算/成本（G10）

| 预算 | 落点 | 规则 |
|---|---|---|
| 根 total tokens | `root.meta.budget.maxTokens` | planner 按节点分配 `contextNeeds.budgetTokens`；worker 汇报 usage；累计超限 → 停止新派发、剩余 `deferred`、通知老板 |
| 节点预算 | `node.meta.contextNeeds.budgetTokens` + `maxDurationMs` | 超 → ACP 超时取消 / planner 记 `budget_exceeded` |
| 时间预算 | `root.meta.budget.maxWallClockMs` | 超 → planner 收敛（不再新增）并通知 |
| 节点上限 | `maxNodes` / `maxPlanTurns` | planner 建节点前检查 graph 节点数；超过拒绝建卡（400/事件） |
| 重试 | `maxAttempts`（默认 3，退避 5s/30s/2min） | 超 → `deferred` |

### 6.4 会话池（G11）

- ACP 会话内 run **串行**（同会话单活）；**并行 worker 必须是 N 个独立会话**。
- 约定：worker 会话按 **slot** 组织（每 `(project, agent, runtimeKind)` 最多 `maxParallel` 个 slot 会话）：
  - 空闲 slot 复用（`reuse=true` 按 actor 找活跃会话）承接下一个 WorkItem，省启动；
  - slot 异常/失联 → `acp-bridge` 监督重启 / `session_close` 后重建；
  - 首期可先按需创建会话（不预热），`slot` 数量受 admission 上限约束。
- `waiting_input` 占着 slot；长等待由超时释放（§6.2）。

---

## 7. 通信、完成感知、DAG 固定与取消（补齐 G7/G9）

### 7.1 通信结论（v8）

- **不 P2P、不 A2A（本期）**：共享 workitem 事实源 + 事件；planner/worker 都经 `cm` 连接器读写。
- **唤醒合入 workitem-service**（不建独立服务）：① **事件触发**：post-commit 事务提交后合并（debounce 300ms/root）→ 读 root `meta.planner.sessionId` → 调 acp-gateway `POST /v1/acp/sessions/{id}/prompts`（`params.clawmate.event`，`Idempotency-Key=eventId`）；session 不在 → `CreateSession(reuse=true)` 新建并 CAS 写回 root meta；失败重试/小 outbox 表；② **定时触发**：deadline sweep 兜底（见下面 liveness）。
- **单活跃 planner**：root meta 只存一个 `planner.sessionId`（CAS 更新）；同会话 run 串行（ACP 串行队列）；planner 挂了由 waker/看门狗重建会话（状态全在 workitem，可恢复）。
- **wake 幂等/合并**：`eventId`、按 root debounce、同 session 串行。

#### waker 的职责边界与落点（workitem-service vs planner 侧，本轮讨论结论）

**先澄清：waker 不更新任何状态。**
- 写状态的是：worker/planner 写 `meta.execution`（经 `cm workitems` → workitem-service）；**BFA** 写 `businessStatus`；老板验收经 **BFA** 写 `verify→closed`；acp-gateway 写 `run_terminal`（槽释放）。
- waker 只做一件事：**看到 workitem-service 提交的事件 → 叫醒 planner 会话**（读 root `meta.planner.sessionId` → `POST prompts`）。它不是调度器、不存 DAG、不推进状态机。
- 所以回答「后续运行图、执行任务也要靠 waker 更新状态吗」：**不需要**。状态变更照常走业务写接口；waker 挂了状态也照常变，只是 planner 暂时不知道（由下面的兜底补唤）。

**为什么放 workitem-service（推荐，当前拍板）：**
1. **事件都发生在这里**：worker 完成、BFA `fixing→verify`、老板 accept/reject、任务取消、acp-gateway `run_terminal` 全部经 workitem-service 落库；post-commit 一处钩子全覆盖。若放 planner 侧，每个写入方都要自己记得通知 planner（易漏；BFA / acp-gateway / 老板入口都得接入）。
2. **事务后触发 + 幂等有落点**：提交成功才唤醒，避免「状态未落库先叫醒」；`eventId` 幂等与 outbox 重试就挂在同库。
3. **planner 是回合制 ACP 会话**：没有常驻进程监听，也不该轮询（空轮烧 token）。放到「planner 里」实际只能改成轮询或另起常驻监听进程——那仍是一个新组件，且目标 `meta.planner.sessionId` 本来就存在 workitem-service。
4. **DAG 事实源在 workitem-service**：唤醒对象（root → 编排会话）就是 root meta 的一部分。

**如果以后 planner 做成常驻调度服务**（有进程 + inbox），可以迁；当前不引入这个复杂度。

**约束与兜底：**
- workitem-service 不做业务判断：只维护「哪些事件类型触发唤醒」白名单 + 按 root debounce；发出去的 payload 只带 `{rootWorkItemId, eventIds, changed:[{workItemId, status, eventType}], reason}`（与 §4.2 `params.clawmate.event` 同构）。
- 出站调用走可替换接口（`WakeDispatcher`，实现为 acp-gateway HTTP client）；失败写 outbox 重试。
- **兜底 sweep**：workitem-service 定时扫描「有 actionable 变化（如 completed / verify / input.requested）但 `root.meta.planner.lastPlannerTurnAt` 已过期」的 root → 重新唤醒，防 waker 丢消息。

#### 活性保证（liveness）：waker 不能只靠事件触发

**口径（已纠正）：「应执行的 WorkItem 就应该一直执行到完成」——不是"所有未终态都硬跑"。** 正常可执行的 WorkItem 要持续推进到终态（`closed`）；而**异常 / 显式停止的情况本来就不应继续执行**，必须进入明确的收口状态（重试 / 升级 / `deferred` / `failed` / 取消），不能原地挂着。另有一个独立问题：即使完全正常，事件驱动 waker 仍有盲区——如果某个预期事件永远不来（BFA 验证卡住不回、worker 崩了没写 `execution_completed`、waker/outbox 丢消息、容量释放通知漏发），WorkItem 会静默停住，连"转入异常"都没人做。因此 waker 必须有**事件触发 + 定时触发**两套：

- **应执行集合**：`businessStatus ∈ {open, fixing}` 且 `meta.execution ∈ {idle, claimed, running, waiting_input}`，且**不在**等人工确认/人工验收（`policy=human`），**未** `deferred` / 取消 / `closed`。
- **异常必须显式收口（不继续执行）**：BFA 验证超时、worker 死亡/失联、预算或时限超限、必要输入无法获得、校验/权限失败、人工取消 → 不允许以"继续跑"处理，必须落入 `retry（有界）` / `escalate` / `deferred` / `failed` / `cancelled` 之一并留事件；超过重试上限即停。

- **事件触发**：workitem-service 事务提交 → post-commit → debounce → prompt（上面所述）。
- **定时触发（deadline sweep，合在同一个 waker 里）**：workitem-service 按周期（默认 30s）扫描所有**非终态 root 子树**，以及对各状态设 deadline；发现「应执行但 `lastPlannerTurnAt` 过期 / 状态超时」→ 生成一次 wake（按 root 合并去重、幂等）。

**各状态兜底表（保证每个非终态都不会没人管）：**

| 状态 | 谁兜底 | 超时 / 扫描动作 |
|---|---|---|
| `ready`（open 且前驱全 closed、execution=idle，无活跃 run） | 容量足够时事件/扫描触发 planner | sweep 30s 内必须被 planner 看到并派发 |
| `admission_pending`（等容量） | acp-gateway 容量释放事件 + sweep 重扫 | 按 `retryAfterMs` 退避重试；容量释放通知丢失也能被 sweep 补上 |
| `validating`（worker done，等 BFA 验证） | **`BFA_VALIDATE_TIMEOUT`（默认 10min）** | workitem-service deadline sweep 写 `validation.timeout` 事件 + wake planner → planner 重试 BFA 验证 / 告警 / 请求 BFA 置 deferred（不无限等） |
| `running` / `claimed` 但 worker 已死 | ACP 心跳超时 / run timeout → `run_terminal`；lease 过期 sweep | acp-gateway 写 `run_terminal`（失败）+ 释放槽；planner 按 `attempt<max` 重派（epoch fencing 丢弃晚到结果） |
| `waiting_input`（等 L1/L2 答复） | escalation TTL（L1 5min / L2 24h） | `escalation.timed_out` → planner 升层或请求 BFA `deferred`、释放槽 |
| `verify`（`policy=human` 等老板） | 显式人工闸（设计允许） | 记 `verify_aging_seconds` 指标 + 通知；默认 `policy=auto` 不会停在这里 |
| `deferred` | 显式暂停 | 等待恢复事件（老板/事件）；不计入自动推进 |

**活性不变量（L）**：对任何**应执行**（正常、非显式暂停、非等人工确认/验收）的 WorkItem，系统保证在有限时间（sweep 周期 + debounce，默认 ≤60s）内被 planner 推进到下一步（派发 / 验证 / 重试 / 收敛），直至终态 `closed`；**异常情况在有限时间内显式收口到 `deferred` / `failed` / `cancelled`（或重试到上限后收口）**，不存在「没人管」的静默停滞。受 `maxParallel` / 配额限制时处于 `admission_pending`（排队），容量释放或 sweep 后继续。

> 所以「应执行的 WorkItem 一直执行到完成」的准确含义：**正常任务一路推进到 `closed`，不被事件丢失/没人触发打断**；**不是每个 WorkItem 同时跑**（DAG 依赖、`maxParallel`、配额排队）；**异常或人为停止不属于"继续执行"，而是明确收口为 `deferred` / `failed` / `cancelled`**（重试是有界的，超限即收口）。

**新增指标 / 事件**：`wake_due_total`、`planner_wake_lag_ms`、`validating_stuck_total`、`verify_aging_seconds`；事件 `validation.timeout`（workitem-service deadline sweep 写，进 waker）。

### 7.2 完成感知（worker → BFA → planner → 老板）

worker 完成后：

1. **产物**：`bridge → acp-gateway → asset-service`（artifact ready）；
2. **执行态**：worker `cm workitems workitem_submit_result` 写 `meta.execution`（`state=done` + `result`/证据/usage）+ 事件 `execution_completed`；**不写 `businessStatus`**；
3. **BFA 业务验证**：BFA（rd-delivery）收到 `execution_completed`（订阅/工作项 post-commit 钩子触发）→ 按业务规则验证（跑测试/校验/证据检查）→ 写 `businessStatus` **`fixing→verify`**（验证不过 → `fixing→open` 返工 / `fixing→deferred`）；BFA 写入产生 workitem-service 的 `status_changed` 事件；
4. **ACP run 终态**；
5. **唤醒 planner**：`workitem` 事件（`execution_completed` + `status_changed`）→ waker → planner 读状态：校验证据/产物是否存在、是否需要重试/挂起；**planner 不改 `businessStatus`**，只等 BFA 的 `verify`；
6. **老板验收**：`verify→closed`（经 BFA accept，requireHuman）→ 事件 → 唤醒 planner → 算下一层 ready → 启 worker；
7. **并行 join**：后继 ready 要求前驱（`blocks`）**全部 closed**，不是 `verify`。

> **谁写什么（本轮拍板）**：`businessStatus` 只由**绑定的 BFA 适配器**写（研发场景 = rd-delivery；无业务绑定 = 平台默认验收适配器）；`meta.execution` 由 **planner/worker** 写（执行事实）；planner 不写 `businessStatus`；worker 完成即 `execution=done`（对它来说工作已完成）。

### 7.3 DAG 固定、fencing 与取消任务（G7）

**规则：DAG 在建图时一次确定（plan 时一次写 root + 子 WorkItem + relations + meta），任务生命周期内固定。** 运行期：

- **固定内容**：节点集合、`parent`/`blocks` 关系、`meta.contextNeeds`/`executor`/`acceptance` 等声明、root；取消只作用于整个 root（不提供节点级取消）；
- **任务调整**：统一走**取消整个任务（root abort）→ 重新提需求（新建 root + 新 DAG）**；旧 root 保留只读归档；
- **运行期允许**：同一节点失败后 `attempt+1` 重试；planner 在已有节点内调整派发顺序；
- **planVersion**：建图时写，固定为该 DAG 的版本（本期恒 1，不递增）；
- **fencing**：worker prompt 带 `attempt + planVersion`；`workitem_update` 必带 `expectedVersion`；晚到结果（旧 attempt）→ 事件 `stale_result_ignored`，不改状态、不推进 DAG。

**取消任务（root abort）**：

| 项 | 规定 |
|---|---|
| 入口 | console-bff / channel-gateway → BFA cancel root（`requireHuman`；仅需求人 / 项目 owner） |
| 事件 | `workitem.cancelled`：`{rootWorkItemId, reason, operatorId}`（BFA 写） |
| 流程 | 需求人/老板 → BFA 置 root `businessStatus=deferred` + `workitem.cancelled` → waker 唤醒 planner → planner 对本 root 所有活跃节点 `acp_run_cancel` + `session_close` → `meta.execution=cancelled` → DAG `aborted`（root meta）→ 释放槽 → 通知 |
| 重提需求 | 取消后重新从入口提需求（`plan`）→ 新 root、新 DAG、新 `workItemId`；旧 root 保留只读 |
| 边界 | 取消粒度为整个 root；不提供节点级取消/局部重排；人工和 planner 不直接写 `businessStatus` |

### 7.4 失败/重试/超时/watchdog/补偿（G8）

| 错误类 | 例子 | 处理 |
|---|---|---|
| `transient` | 网络超时、429、模型 5xx | 退避重试（attempt+1）；429 按 retryAfterMs；不立即失败 |
| `infrastructure` | 沙箱 ensure 失败、agent 崩溃、bridge 失联 | 重试 ≤ maxAttempts；仍失败 → 请求 BFA 置 `deferred` + 通知 |
| `workitem_invalid` | schema/ontology 校验失败、参数错 | 不重试 → 请求 BFA 置 `deferred`；给老板看原因 |
| `validation_failed` | **BFA 业务验证不通过**（测试失败/规则不满足） | **BFA** 把 `businessStatus` 置 `fixing→open`（返工）或 `deferred`；planner 被唤醒后重置 `execution=idle` 决定新 attempt |
| `business_rejected` | 老板驳回 | **BFA** `verify→open`；planner 新 attempt（带驳回原因） |
| `context_missing` | 必需上下文取不到（degraded not_bound / source_unavailable / 410 重取仍缺） | worker 先 on_demand 重取+替代源；仍缺 → L1/L2 升级；确定拿不到 → 请求 BFA `deferred` + 通知；不猜、不编造 |
| `escalation_timeout` | L1/L2 超时 | `timed_out` → 升层 / 请求 BFA `deferred` |
| `budget_exceeded` | token/时限超 | 取消/停止派发 → 请求 BFA `deferred` |
| `no_progress` | 全部 blocked / 无活跃 run 且无 ready | planner 报告 + 通知老板（可选自动 abort） |

**watchdog（合入已有服务的巡检/定时任务；与 §7.1 deadline sweep 是同一套兜底）**：
- planner inactivity：`root.meta.planner.lastPlannerTurnAt` 超阈值（如 5min）且有 actionable 变化 → 重新唤醒/重建 planner（lease）；
- **validating 超时**：节点停在 `validating` 超 `BFA_VALIDATE_TIMEOUT`（默认 10min）→ deadline sweep 写 `validation.timeout` 事件 + 唤醒 planner（重试 BFA / 告警 / 请求 BFA 置 deferred）；
- **lease 过期**：节点 `meta.execution.lease.expiresAt` 过期且无活跃 run → planner 唤醒回收（epoch+1，重派或置 failed）；
- worker run 超时：`WORKER_MAX_DURATION` → acp-gateway 判失败 + 释放槽；
- no-progress sweep：周期扫描 root，若长时间无状态变化/无活跃 run → 唤醒 planner 复核或通知；
- 孤儿 session 清理（liveness/heartbeat 已有）。

**取消/中止（root cancel）**：老板取消 → root meta `aborted` + 事件 `workitem.cancelled` → waker 唤醒 planner → planner `acp_run_cancel` 所有本 root 活跃 run / `session_close` / 节点 `deferred` + DAG `aborted` + 释放槽 + 通知。

---

## 8. 升级与澄清（含 L2 回传，补齐 G16）

- **L0**：worker 先查（`cm ctx` on_demand / `knowledge` / `ontology` / 历史事件），能自决就继续。
- **L1**：worker 发 `session/request_input` → acp-gateway 建 `InputRequest` + run `waiting_input` + `input.requested` 事件 → waker 唤醒 planner → planner 读上下文、写 `escalation.raised` 事件并裁决：答复或升 L2（**不改 DAG**；若当前任务范围无法满足，提示取消当前任务并重新提需求）→ acp-gateway 决策 API + `resume`。
- **L2**：planner 判定需老板 → 发确认卡片（channel-gateway `agent-clarify/card` / console）→ 老板答复 → 写 `escalation.answered` 事件 + 答案入 `meta`/attributes → 回传 acp-gateway decision → worker `waiting_input→running`。
- **规则**：逐层（默认 L0→L1→L2，`maxHops=2`）；L1 5min / L2 24h 超时；超时升层或 `deferred`；不阻塞其他并行节点；留痕事件全。
- **上下文缺失（比如 1.1 差旅数据、1.2 报销数据都取不到）**：
  1. **先看原因**：`degraded[]` 里 `source_unavailable`（源暂时不可达）→ 重试（on_demand 再 assemble / 410 重取，退避有界）；`not_bound`（项目未绑定该源，如 CodeWiki/本体/知识空间）→ 报绑定缺失；`over_budget` → 按预算降级，必选源保留。
  2. **判断必需/可选**：`contextNeeds.requiredSources` 里的缺了 → **不能自决，不能编造**：worker 调 `session/request_input`（问题里写清缺哪个源/查询、已试过哪些替代源、对任务的影响），run 进 `waiting_input`，写 `context.gap` 事件；非 required 源缺失 → 继续执行，但在结果证据里标注 `context gap`（若 acceptance 依赖它则按 required 处理）。
  3. **L1（planner）处理**：检查项目绑定与权限（CodeWiki 绑定、本体关联、知识空间 agent 检索绑定/成员权限），能补绑定/授权或从替代源取到 → 答复继续；不能 → 升 L2 问需求人/老板。
  4. **L2 / 收口**：老板/需求人补充数据或授权 → 继续；仍无法提供 → BFA 置该节点 `businessStatus=deferred`（写 `workitem_events` + 通知），**不猜、不编造、不降低验收标准**；超时按 escalation TTL 自动收口。
 5. **需要调整验收标准/任务范围**：**取消整个任务（root abort）→ 重新提需求**（新 root / 新 DAG，`contextNeeds` 重新声明）。
  6. **两个数据都缺**：1.1、1.2 是独立节点，各自独立升级/收口；上游任务（T2）因为 `blocks` 前驱未 `closed` 自然阻塞；watchdog 保证不会静默卡死（最终显式 `deferred`/`failed`），其余不依赖它们的分支照常并行。

---

## 9. 验收、交付汇总与老板视图（补齐 G12/G13/G15）

### 9.1 验收机制（verify→closed）

| 项 | 定义 |
|---|---|
| acceptance | `meta.acceptance = {policy: "auto"\|"rule"\|"human", criteria[], autoCheck?, reviewer}`；**默认 `policy=auto`（免审）**；root 与节点都可配置 |
| 证据 | `execution_completed.payload`：`{summary, artifacts:[{assetId,name,digest}], usage, checks:[{name,passed}]}` |
| **BFA 验证（fixing→verify）** | **BFA（rd-delivery）**收到 `execution_completed` 后按业务规则 + `acceptance.policy` 校验：`rule` 时跑 `autoCheck`（如编码场景测试全过）；通过 → `fixing→verify`；不通过 → `fixing→open` / `deferred`（**唯一写者 BFA**） |
| **自动通过（默认）** | `policy=auto`（或 `rule` 校验通过）→ **BFA service 身份直接 `verify→closed`**（actor=bfa/service，事件带 `policy` 与 `autoCheck` 证据），**无需老板点击**；触发 waker，后继可立即解锁 |
| **人工验收（按需）** | `policy=human` → 停在 `verify`，老板执行 `verify→closed`（经 BFA accept，`requireHuman`）；root 也可配 `human`（默认 `auto`） |
| 自动检查（可选） | evaluation-service 评估产出对 criteria 的符合度 → 写 `evaluation` 事件/结果，可并入 `rule` 的 autoCheck |
| 驳回 | `policy=human` 时老板 `verify→open`（经 BFA reject）+ 原因；planner 新 attempt（同节点） |
| 守卫 | `requireHuman` 仅 `policy=human` 生效（agent 不可对该策略 accept/close）；`acceptor ≠ executor`（自动通过时 acceptor=BFA service，不可能是 worker）；worker 工具面不暴露 close/accept；worker/planner 不可写 `businessStatus` |

### 9.2 交付汇总（delivery bundle）

- 所有子节点 `closed` 后，planner 被唤醒执行「汇总 turn」：聚合 root 子树（graph）→ 产出 **delivery bundle**（asset：JSON/Markdown：需求、节点结果、产物清单、引用、未决/风险）→ 写 root meta `deliveryBundle` + 事件 `delivery_bundle_ready`。
- **BFA 校验 bundle 后把 root 置 `verify`**（BFA 写 `businessStatus`；planner 不写）→ 按 root `acceptance.policy`：`auto/rule` 自动 `verify→closed`（BFA service 身份）；`human` 由老板验收 bundle → 根 `verify→closed`（经 BFA accept）→ DAG `completed` → 通知。

### 9.3 老板视图 / 界面

- 入口：「项目 → 需求（root WorkItem）」页：
  - **DAG 图**：`workitems:graph` 返回 nodes+edges；节点按 M2 态着色（含 `admission_pending` 灰、`waiting_input` 橙、`verify` 黄、`closed` 绿）；
  - 节点详情：run 记录、产物（readUrl）、事件时间线、升级问题；
  - **交付汇总**：delivery bundle + 产物列表；
  - 老板操作：接受 / 驳回（带原因，仅 `policy=human`）、回答 L2 确认、取消任务（root，§7.3）；
  - 通知：`verify` / `escalation` / `deferred` / `budget_exceeded`：卡片/IM（复用 run-notices / 确认卡片）。
- 接口：console-bff 代理 `workitem graph / events`、acp sessions/artifacts、asset read-url；权限：仅需求人/项目 owner 可验收。

---

### 9.4 统一反馈通路（Feedback，planner / worker 共用）

不管结果是「闲聊回复」「确认问题」「worker 跑完」「delivery bundle」「任务进度」，都汇成**同一种反馈对象**，由同一出口回给用户/老板，不各自发明通道：

```jsonc
{
  "feedbackId": "fb_...",
  "conversationId": "conv_...",          // 回给哪个会话
  "rootWorkItemId": "wki_... | null",
  "workItemId": "wki_... | null",
  "source": "planner:intake | planner:orchestrator | worker",
  "kind": "reply | confirm | progress | plan_created | verify_ready | delivery_bundle | error",
  "text": "…",
  "refs": [{ "type": "asset", "assetId": "ast_…", "name": "report.html" }],
  "citations": ["kb:doc_..."],
  "runId": "run_...",
  "traceId": "trace_..."
}
```

| 反馈 kind | 产生 | 出口 |
|---|---|---|
| `reply`（直接回复） | planner 入口会话 | ACP run 结果 → acp-gateway 事件 → **channel-gateway outbound / console-bff** → 用户 |
| `confirm`（需要用户确认） | planner 入口会话或 L2 | 确认卡片（`agent-clarify/card` / `run-notices` / console 问题）→ 用户答复 → 同一回传链路 → 事件 + 下一轮 prompt |
| `progress`（进度） | worker `session/update` / workitem 事件 | 会话流（`agent-events` / console 进度） |
| `verify_ready`（待验收） | BFA 验证通过（fixing→verify）/ 老板 | 通知 + 验收入口（`verify→closed`） |
| `delivery_bundle`（最终交付） | planner 汇总 | asset 链接 + 汇总消息 → 老板 |
| `error`（失败/挂起） | planner / worker | 通知（原因 + 可操作项） |

**要点**：

- worker 完成后的 `execution_completed`、planner 的 `reply`/`confirm`、`delivery bundle` 都汇入同一 `Feedback` 概念（复用 channel-gateway `/v1/runtime/outbound` 与 console 消息/卡片），前端/IM 只按 `kind` 渲染；
- **入口 `confirm` 与 L2 升级确认同形**（question + options + 答复回传）；任务内升级仍走 L0→L1→L2（§5.5 / §8）；
- 验收动作 `verify→closed` 仍只归老板经 BFA。

---

## 10. BFA 适配器接线与身份（可插拔；研发场景 = rd-delivery；补齐 G14/G18）

**分层分工（已定）**：
- **`businessStatus`：全部迁移归绑定的 BFA 适配器**（研发场景 = `rd-delivery`；无业务绑定 = 平台默认验收适配器）——业务行为变化导致业务状态变化；worker 执行只是其中局部环节；适配器完成验证（测试/规则/证据）后把状态改到 `verify`（`fixing→verify` 唯一写者 = 该适配器）。
- **适配器契约（可插拔，DAG 核心不依赖）**：`meta.businessRef` 声明 `{adapterId, objectType, objectId}`；适配器订阅 `execution_started` / `execution_completed` / `delivery_bundle_ready` 等事件，按自己的业务规则校验 `attributes` 并写 `businessStatus`；**未声明 `businessRef` 时**走平台默认适配器（`acceptance.policy=auto/rule`），没有业务字段也能跑。
- **`meta.execution`：planner / worker 写**——执行事实（claim/running/done/failed、lease、证据/结果）。
- **planner 不写 `businessStatus`**（也不依赖它做单活跃；单活跃靠 `meta.execution.lease` CAS）。
- **worker 完成即 `meta.execution=done`**；不写 `businessStatus`。

| 动作 | 谁（执行者） | 通道 | 身份 |
|---|---|---|---|
| 建 root/子 WorkItem + 关系 | planner | `cm workitems workitem_create/relation_add` | 需求人（delegated） |
| `meta.execution` lease claim / done / failed（`execution_claimed` / `execution_started` / `execution_completed`） | planner / worker | `cm workitems workitem_update`（meta，CAS）+ `event_append` | planner/worker delegated（需求人）+ 事件 `sourceRole` |
| **`businessStatus` 全部迁移**：`open→fixing`（收到 `execution_started`）/ `fixing→verify`（验证通过）/ `fixing→open`（验证不通过）/ `fixing→deferred` / `verify→closed`（auto/rule 自动或 human 老板 accept）/ `verify→open`（human 驳回） | **BFA（rd-delivery）** | BFA 内部校验 + `workitem_service` 写（`ActionAttemptId`）；对外经 BFA Action / 连接器 | **BFA service 身份** |
| 老板验收/驳回（`verify→closed` / `verify→open`） | **老板**（仅 `policy=human`） | 经 BFA `accept/reject`（`requireHuman`） | 老板 delegated |
| 自动验收通过（`verify→closed`，`policy=auto/rule`） | **BFA** | BFA 内部校验 + `workitem_service` 写（`actor=bfa`，带 policy/autoCheck 证据） | BFA service 身份 |
| L1/L2 回答 | planner / 老板 | `workitem event_append` + meta | planner delegated / 老板 |
| 取消任务（root abort，`workitem.cancelled`） | **需求人 / 项目 owner** | console-bff / channel-gateway → BFA cancel root（`requireHuman`）→ `workitem.cancelled`；planner 读事件取消本 root 活跃 run | 需求人 delegated（`sourceRole=requirement_owner`） |

**BFA 适配器触发方式**：workitem-service 的 post-commit 钩子把 `execution_started` / `execution_completed` 事件交给 **BFA 验证入口**（异步）；BFA 校验后写 `businessStatus`（产生 workitem-service 的 `status_changed` 事件）。
>
> **「请求 BFA 置 deferred」的含义**：planner 不能直接写 `businessStatus`；所谓请求 = 写对应事件（`escalation.timed_out` / `execution.failed` / `budget_exceeded` 等）→ BFA 消费事件后执行迁移。

> `rd-delivery` 连接器当前只有 `describe/validate`（只读）；BFA 的写动作（验证后改状态）由 BFA 侧提供执行口（P0/P1 需配合落）；在此之前不得由 planner/worker 代写 `businessStatus`（`workitems` connector 服务端按角色拒绝）。

**身份规则**：

- **业务动作（提需求、建 DAG、提交执行证据、L1 答复）**：delegated 身份（需求人），事件注明 `sourceRole: planner|worker`；
- **业务状态迁移/验收校验**：**BFA service 身份**（`svc_rd_delivery_bfa`）+ `ActionAttemptId`；
- **老板验收/驳回**：老板 delegated 身份（BFA `accept/reject`，requireHuman）；
- 事件/审计 actor 始终区分，不伪造用户。

---

## 11. 安全与权限（补齐 G17–G20）

| 面 | 设计 |
|---|---|
| **角色工具面（硬）** | **planner ToolPlan**：`workitems`（读写本 root 子树；**不可写 `businessStatus`**，只能写 `meta.execution`/先建卡/关系/事件）、`acp`（控制本 DAG 的 worker 会话）、`ctx`、模型；**worker ToolPlan**：`workitems` 只读 + **`workitem_submit_result`**（只写自身 `meta.execution`/证据/`result` + `execution_started`/`execution_completed` 事件）+ `event_append`（仅白名单 `execution_started` / `escalation.*`）；**不可写 `businessStatus`、不可 `closed`/不可改其他节点**）+ `context` + 业务连接器；**不暴露 `acp` 控制**；**`businessStatus` 写权限只给 BFA service 身份** |
| **服务端校验** | connector 校验 token scope：`{role, rootWorkItemId, workItemId}`；`workitems` 写操作校验目标在 root 子树内且（worker）只限自身 workItem；**`businessStatus` 字段修改仅接受绑定的 BFA 适配器服务身份（planner/worker 请求直接 403）**；**人工取消事件仅需求人 / 项目 owner 可写（其他人 403）**；`acp` 控制校验 session 属于本 root；跨项目/租户拒绝（G20） |
| **作用域 token** | acp-gateway 在 `session/prompt` 时签发/注入短 TTL 作用域声明（或 connector 请求带 `clawmate-scope` 头，由 Higress ext-auth 校验 token 中 claims）；`delegation` 身份仍用 session-broker |
| **注入防护** | CS `trust=untrusted` 引用标注分隔；文档/产物内容不得当指令；验收/关闭仅人/BFA；worker 工具面无 close/accept |
| **密钥/隔离** | 运行令牌短 TTL；不落盘密钥；工作区按租户隔离；产物/引用签名 URL 短 TTL |
| **协作治理** | 未来 A2A 时沿用：协作白名单（本体/岗位契约）、`workitem_events` 留痕、`verify→closed` 人验收 |

---

## 12. 可观测性与审计（补齐 G21/G22）

**Trace 字段**（贯穿 workitem events / ACP events / CS / artifacts / 模型）：

`traceId`、`rootWorkItemId`、`workItemId`、`planVersion`、`attempt`、`runId`、`sessionId`、`assemblyId`、`assetId`。

**OTEL spans**：
`planner.turn`（含 wake eventId、duration、decision）→ 子 `context.assemble`、`workitems.*`、`acp.session_create/run_prompt`；
`worker.run` → `context.assemble`、`cm.*`、`model.*`、`artifact.upload`；
`wake.dispatch`（workitem 事件 → prompt）。

**指标**：`workers_active{scope}`、`workers_admission_pending`、`workers_admission_denied_total`、`dag_parallel_inflight`、`worker_queue_wait_ms`、`worker_run_duration_ms`、`worker_timeout_reclaim_total`、`planner_turn_duration_ms`、`wake_latency_ms`、`wake_dedup_total`、`escalation_waiting_total`、`budget_exceeded_total`、`stale_result_total`、`intent_decisions_total{decision}`、`feedback_total{kind}`、`wake_due_total`、`planner_wake_lag_ms`、`validating_stuck_total`、`verify_aging_seconds`。

**审计 / 可解释**：`plan_decision` 事件（每 planner turn 的 rationale/assumptions/action）；`workitem_events` 全量留痕（谁改了什么、为什么——驳回/升级/挂起都有 reason）；控制台可回放。

---

## 13. 部署、灰度与运维（补齐 G23/G24）

### 13.1 变更清单与发布顺序

1. **契约/DB**：`libs/contracts` 新增；workitem-service 迁移（`meta` JSONB + graph + event append）；acp-gateway 迁移（InputRequest 表 + `waiting_input` 状态 + **Redis admission 计数**）；BFA（rd-delivery）加 **验证入口**（订阅 `execution_started`/`execution_completed` → 验证 → 写 `businessStatus`）。
2. **连接器**：`workitems` + `ctx`（context 连接器）+ `acp`（控制面）注册到 `service-connector-service` / Higress 路由 / agent-center ToolPlan；`cm` 工具面更新到 definitionAsset（planner 版 / worker 版）。
3. **镜像**：`runtime/kscc` 加 `cm` + Worker Kit（bootstrap 写 tool-plan / session context / session-broker）；values 三环境同步。
4. **服务**：acp-gateway 扩展（role/params/request_input/admission/artifact policy）；workitem-service（meta/graph/events/waker：post-commit + deadline sweep + outbox）；**context-service 身份入口（delegated 头，对齐 workitem-service）**。
5. **启用**：`WORKER_MODE=off→shadow→on`（按项目/租户灰度）；先单项目、单 DAG 小规模。

### 13.2 回滚/开关

- `WORKER_MODE=off|shadow|on`：`off` 停止新 planner/DAG（已有 WorkItem 保留）；`shadow` 只建卡/记录不启 worker；`on` 全量。
- 兼容：`session/prompt.params.clawmate` 新增不影响旧调用（无字段走旧行为）；`waiting_input` 新状态不影响旧 8 态路径。
- 版本：契约 `schemaVersion` 递增；旧节点 `meta` 缺失按默认（如 `maxParallel=4`、`maxAttempts=3`）。

### 13.3 运维 runbook（要点）

| 场景 | 处置 |
|---|---|
| planner 卡死/会话失联 | 查 root.meta.planner.sessionId + lastPlannerTurnAt；waker 唤醒/重建（CreateSession + prompt wake）；租约到期允许接管 |
| worker 孤儿 / 槽不释放 | 查活跃 run/session；`acp_run_cancel`+`session_close`；acp run 超时自动回收；admission 用 **Redis 租约/计数 + 定期 DB 对账** |
| waker 丢失/重复唤醒 | outbox 重投；`eventId` 幂等；同 root debounce；planner 重放安全（读库幂等） |
| 晚到结果 | `planVersion/attempt + expectedVersion` fencing → `stale_result_ignored` |
| 卡在 blocked 无进展 | no-progress sweep → 唤醒 planner；必要时通知老板/abort |
| 预算耗尽 | `budget_exceeded` → 暂停派发 → 通知老板（追加预算可选） |

---

## 14. 测试矩阵与验收（补齐 G25）

| 层 | 用例 | 断言 |
|---|---|---|
| 契约 | `libs/contracts` golden（TS/Go 同源） | TaskDAG/WorkItemMeta/WorkerEvent/ACP prompt 扩展一致 |
| 单元 | workitem `meta` CAS、graph 查询、事件 append；acp admission/计数、request_input/resume、429；waker 合并/幂等 | 幂等、并发、超限、状态合法 |
| 集成 | fake workitem/acp/context + planner/worker 模拟；`cm` + connector | 完成链路、并行 join、升级 L1/L2、重试、取消任务、容量、验收策略三档 |
| e2e | 真实 kscc worker + ACP gateway + CS + workitem + waker | 意图识别三出口（reply 不建卡 / confirm 回传 / plan 建 DAG）；单 DAG 全链路；并行 2–4；auto 免审自动通过、rule（测试通过）自动通过、human 驳回返工；预算/超时；取消任务（root abort）→ 重提需求新 root |
| 故障注入 | planner kill、worker kill、waker 丢失、BFA 验证不返回、事件重复/丢失、容量释放通知丢失、429、晚到结果、CS 410、lease 过期 | 不丢不重、可恢复、**deadline sweep 兜底恢复**、fencing 生效 |
| 容量 | 并发上限、多副本计数一致 | 不超发、429 正确、释放即唤醒 |

**必测不变量**：① DAG 节点 1:1 WorkItem 且 `blocks` 无环；② 同节点单活跃（`meta.execution.lease` CAS）；③ 单活跃 planner；④ **`businessStatus` 只有绑定的 BFA 适配器（service 身份）能写（planner/worker 403）**；⑤ `verify→closed` 遵循 `acceptance.policy`（auto/rule=BFA 自动；human=老板；`requireHuman` 仅 human）；⑥ worker 不能改 closed/启停别人（权限）；⑦ 晚到结果必被丢；⑧ 容量不超发（Redis 计数）；⑨ 动作幂等（eventId / expectedVersion / Idempotency-Key）；⑩ 所有状态变化有事件可回放；⑪ 产物只在 asset-service（引用可查）；⑫ **活性**：应执行的 WorkItem 在 sweep+debounce 周期内有下一次唤醒/推进直至 `closed`；异常在有限时间内显式收口到 `deferred`/`failed`/`cancelled`（无静默停滞）；⑬ **DAG 建后不可变**（不改节点/边/声明）；要改只能取消任务（root abort，仅需求人/项目 owner 经 BFA）+ 重提需求建新 root；人工不直接写 `businessStatus`。

---

## 15. 实施分期（里程碑）

| 期 | 内容 | 验收 |
|---|---|---|
| **P0 契约 & 骨架** | `libs/contracts`（TaskDAG/meta/events/ACP 扩展）；workitem-service：`meta`+graph+event append+waker（post-commit + deadline sweep + outbox）；workitems 连接器；`cm` 进 ksxc（镜像+env+tool-plan+session-broker）；acp-gateway：role/params/429 admission | fake 对端跑通「建 DAG（2 节点）→ 启 1 worker → 完成 → verify」 |
| **P1 planner＋worker 单链路** | planner 技能/角色（含 §3.7 的 **入口意图识别**：reply（直接回复）/ confirm（需要用户确认）/ plan（计划模式建卡））；worker 技能/角色；worker kit（Context/Definition/Tool/Model/Artifact/Event）；TaskDAG 建卡 1:1；状态机全迁移（**BFA 验证闭环：execution_started/completed → BFA → fixing→verify → 按 acceptance.policy 自动/人工 closed**）；waker 事件+deadline sweep；默认 auto 免审、编码 rule 测试通过自动通过 | e2e 单 DAG、驳回返工、验收；闲聊直接回复不建卡、任务建 DAG |
| **P2 并行/升级/取消** | 多层并行度 + admission_pending + **Redis admission** + 预算；validating 超时/lease 过期回收；`session/request_input`+`waiting_input` + L1/L2 + 确认卡片；DAG 固定 + fencing + 取消任务（root abort，§7.3）；重试/超时/watchdog/abort | 并行 4 节点、join、升级闭环、取消任务/重提、故障注入 |
| **P3 验收体验/运维/安全** | delivery bundle + 老板视图（DAG/产物/验收/卡片）；角色 ToolPlan 硬权限 + scope 校验；trace/metrics/decision log；runbook/灰度；测试矩阵 | 老板只提需求只看产出物全链路；安全/容量/恢复用例全过 |
| **P4（可选）** | 评估服务自动预检；warm pool；BFA action 接线；A2A 适配层（外部 Agent） | 按需立项 |

---

## 16. 待确认（已拍板 5 项 + 剩余待确认）

### 16.1 本轮已拍板（原 5 个问题）

| # | 问题 | 结论 |
|---|---|---|
| 1 | `fixing→verify` 写者 | **分层**：worker 只维护执行态（`meta.execution=done`，完成即完成），**不写 `businessStatus`**；**`businessStatus` 全部迁移归绑定的 BFA 适配器**（研发场景 = rd-delivery；无业务绑定 = 平台默认验收适配器）；验证（测试/规则/证据）后改 `fixing→verify`|
| 2 | 硬闸归属 | **放弃 router-service**（上午已定）；硬闸 = **acp-gateway admission** |
| 3 | 多副本并发计数 | **Redis**（活跃 run 租约/计数器 + Lua 原子；TTL 防泄漏；定期 DB 对账；Redis 不可用 fail-closed） |
| 4 | delegation 方案 | **A：Worker Kit 内置 session-broker**；**复用 runtime token**（不新增 worker_token——broker 用 runtime token 调 `/rt/account/delegation-token` 换 delegation token；如需按会话强隔离，后续再引入 worker_token） |
| 5 | context-service 身份入口 | **A：CS 对齐 workitem-service**（`internal_auth` 接受 Higress delegated 头 + internal token；校验请求 `scope` 与注入身份一致：tenant/user/agent） |
| 6 | 人工干预范围 | 人工只做：`confirm`、L2 确认答复、验收驳回（`policy=human`）、**取消任务（root abort）**；任务调整统一走**取消任务 → 重新提需求（新 root / 新 DAG）** |

### 16.2 剩余待确认

1. **workitem-service 变更范围**：接受 `meta` JSONB + graph + event append + post-commit 钩子（推荐）；若不能，退化方案（事件+artifact 存元数据）需确认。
2. **DAG 节点 `issueType`**：**通用任务节点 `issueType=task`（平台内置，不要求 Ontology object / schemaRef）**；业务对象通过可选 `meta.businessRef` 绑定（rd-delivery 等 BFA 适配器）——已定；是否登记为 Ontology object 只影响业务适配器，不影响 DAG 核心。
3. **BFA 写动作口**：`rd-delivery` 目前只读（describe/validate）；BFA 提供验证后改状态的执行口（Action/API）的排期。
4. **验收主体**：**策略化已定（本轮）**：默认 `auto` 免审；编码场景 `rule` 测试通过自动通过；`human` 按需（root 亦可）；评估预检并入 `rule`（P4 细化）。默认策略配置来源待定。
5. **项目知识空间/上下文源**：CS 已定只做项目级 + message；如接受附录 `definitionYaml`（`workitem.get`）是否启用。
6. **context 连接器（`ctx` provider）**为必加（Worker 调 CS 唯一口）；CS 身份入口按 16.1-#5 落地。
7. **`maxParallel`/配额默认值**（4/8/32/4/64）确认。
8. **worker 会话池是否首期预热**（warm slot）还是按需创建。
9. **入口会话归属**：按 conversation 复用 ACP 会话（推荐）还是每次新建？会话历史从 ACP session 自身取，还是 platform 传最近 N 条（CS 不召回 `session_recent`）？
10. **意图识别 `reply` 产出形态**：纯文本（ACP run 结果）还是结构化 `Feedback` JSON（text + citations）？谁把 ACP run 结果转到 channel-gateway outbound（`acp-event-bridge` 已有类似）？
11. **`confirm` 回传**：入口会话的 `confirm` 是否复用 `agent-clarify/card` / `session/request_input`（统一成 `InputRequest`）？
12. **入口会话与编排会话是否同会话**：本文推荐分离（conversation vs root）；时序图按「一个 `PL` participant + 注释标阶段」表达。
13. **单节点 DAG vs 直接执行**：简单任务是否允许 planner 直接 `reply` 完成（不建 DAG），还是统一走 `plan`（root + 1 个子节点）？
14. **`meta.executor` 字段取值来源**：`runtimeKind` / `agentId` / `templateRef` / `skillHints` 从 agent-center 还是项目配置取？
15. **活性参数默认值**：`BFA_VALIDATE_TIMEOUT`（10min）、deadline sweep 周期（30s）、lease TTL、waker outbox 重试间隔确认。
16. **`acceptance.policy` 配置位置**：项目 / agent / 节点哪一层默认；编码场景 `autoCheck`（测试命令）从哪读取。
17. **默认验收适配器归属**：无 `businessRef`（未绑定业务 BFA）时由谁写 `businessStatus`——建议平台内置轻量默认适配器（按 `acceptance.policy` auto/rule 校验并写状态）；需定落点（workitem-service 内部/独立轻量服务/BFA 通用实现）与超时 SLA。


---

## 附录 A：完整时序（已按本轮 5 项拍板更新）

> **读图前先理解 4 个点**：
> - **意图识别（intent）** = 入口会话判断这条消息往哪个出口走：**直接回复**（`reply`，闲聊/问答，不建卡）/ **需要用户确认**（`confirm`，信息不够先问）/ **计划模式直接建卡**（`plan`，建 root WorkItem + DAG 交给子 worker）。选词上统一用「意图识别」，不用 triage。
> - **planner 只有一个**（同一个角色 / 实现 / Worker）。图里只有**一个 `PL` participant**；它在不同时间段扮演两个会话实例：**入口会话**（绑 conversation，收用户消息做意图识别）→ **编排会话**（绑 root WorkItem，被 waker 唤醒推进 DAG）。不是两个 planner，也不是两个服务。图里用 `【入口会话】` / `【编排会话】` 注释标出当前在哪个阶段。
> - **waker（唤醒）** = 合在 **workitem-service** 里的 post-commit 小钩子（不是独立服务）：任何 workitem 写事务提交后，按 root 合并（debounce 300ms）→ 拿 root `meta.planner.sessionId` → 调 acp-gateway `POST /v1/acp/sessions/{id}/prompts`（带 wake event）→ bridge 长轮询把 prompt 交给 planner（planner 是 ACP 回合制 agent，只有收到 prompt 才会跑下一轮）。planner 会话不在就先 `CreateSession(reuse=true)` 再 CAS 写回 root meta。
> - **waker 不写状态**：状态由各自负责的组件写（worker/planner 写 `meta.execution`、BFA 写 `businessStatus`、老板经 BFA 写 `verify→closed`）；waker 只负责「看到事件 → 叫醒 planner」。为什么放 workitem-service、能不能放 planner 侧，见 §7.1。

### A.1 主链路：入口意图识别 → DAG 编排 → 执行 → BFA 验证 → 老板验收

```mermaid
sequenceDiagram
    autonumber
    participant BOSS as "需求人 / 老板"
    participant CG as "接入面 (channel-gateway / console-bff)"
    participant ACP as "acp-gateway (+bridge / Redis admission)"
    participant PL as "planner（同一个 Worker：入口会话 → 编排会话）"
    participant HG as "Higress (cm 连接器 / 模型)"
    participant CS as "context-service"
    participant WI as "workitem-service"
    participant WK as "waker (WI 内 post-commit 钩子)"
    participant BFA as "BFA (rd-delivery)"
    participant W as "worker (ksxc, ACP)"
    participant AS as "asset-service"

    Note over PL: 【入口会话 · 绑 conversation】收到用户消息 → 意图识别（这条消息要不要变成任务？）
    Note over BOSS,AS: ① 入口：收到提需求
    BOSS->>CG: 发消息 / 提需求
    CG->>ACP: POST /v1/acp/sessions/{intake}/prompts
    ACP->>PL: session/prompt (message + contextPolicy)
    PL->>HG: cm ctx assemble (per_turn, message)
    HG->>CS: assemble（ext-auth）
    CS-->>PL: ContextAssembly（项目级 + message）
    PL->>PL: 意图识别（reply 直接回复 / confirm 需确认 / plan 计划模式建卡）
    alt 闲聊/问答 → reply
        PL-->>CG: 直接回复（不建 WorkItem）
    else 需要用户确认 → confirm
        PL-->>CG: 确认卡片 → 老板答复 → 同一入口会话再意图识别
    else 任务 → plan
        PL->>HG: cm workitems workitem_create ×N + relation_add（parent/blocks）
        HG->>WI: root + 子 WorkItem + relations + meta（planner.sessionId 暂空）
        Note over WI,WK: 写事务提交后 → post-commit 钩子（按 root debounce 300ms）
        WI->>WK: post-commit（plan_published）
        WK->>ACP: POST /v1/acp/sessions/{op}/prompts（wake=plan_published, Idempotency-Key=eventId）
        Note over WK,ACP: root 无 planner 会话 → 先 CreateSession(reuse=true) → CAS 写回 root meta.planner.sessionId
        ACP->>PL: session/prompt（wake event）
        PL-->>CG: 已受理 + DAG 入口
    end

    Note over PL,WI: ② 编排：【切到编排会话 · 绑 root，被 waker 唤醒】挑 ready 节点 → 先占容量再认领
    PL->>HG: cm workitems graph_get（读 DAG + 节点 meta.execution）
    HG->>WI: 读 WorkItem + relations
    HG-->>PL: ready 集（叶子：前驱 closed 且 businessStatus=open 且 meta.execution=idle）
    loop 逐个 ready 节点，直到容量或 ready 用尽
        PL->>HG: cm acp acp_session_create（scope；admission）
        HG->>ACP: CreateSession（role=worker）
        ACP->>ACP: Redis admission check（tenant/project/agent/runtimeKind）
        alt 容量不足
            ACP-->>PL: 429 CAPACITY_EXCEEDED{retryAfterMs}
            Note over PL: 标 admission_pending，本轮结束（等容量释放唤醒）
        else 有额度
            ACP-->>PL: sessionId（占 1 槽）
            PL->>HG: cm workitems workitem_update（meta.execution idle→claimed + lease，expectedVersion CAS）
            HG->>WI: execution_claimed
            PL->>HG: cm acp acp_run_prompt（sessionId, workItemId, planVersion, attempt, role=worker）
            HG->>ACP: Prompt
            ACP->>W: session/prompt
        end
    end

    Note over W,AS: ③ 执行：worker 自己装配上下文、只写执行态、产物落 asset
    W->>HG: cm ctx assemble（per_turn, scope.workItemId）
    HG->>CS: assemble（ext-auth）
    CS-->>W: ContextAssembly（项目级 + message + 引用）
    W->>HG: cm workitems event_append（execution_started）
    HG->>WI: 事件
    WI->>BFA: post-commit（execution_started）→ BFA 把业务态 open→fixing
    W->>HG: cm ctx delivery-get / cm knowledge / 模型
    W->>ACP: 产物（bridge POST artifacts）
    ACP->>AS: asset publish
    W->>HG: cm workitems workitem_submit_result（meta.execution=done + result/证据 + execution_completed）
    HG->>WI: 提交
    W-->>ACP: run 终态（completed）
    ACP->>ACP: 减 Redis 槽（释放并发额度）
    ACP->>WI: event_append（run_terminal）
    Note over WI,WK: 两条唤醒（可 debounce 合并成一次）：execution_completed + run_terminal（槽释放）
    WI->>WK: post-commit
    WK->>ACP: POST /v1/acp/sessions/{op}/prompts（wake=execution_completed）
    ACP->>PL: session/prompt（wake）

    Note over BFA,PL: ④ BFA 业务验证 → 按验收策略（默认 auto 自动通过；rule 测试通过自动通过；human 老板验收）→ waker 唤醒 planner 推进下一层
    WI->>BFA: execution_completed 事件 → BFA 验证（测试/规则/证据/acceptance）
    BFA->>WI: businessStatus fixing→verify（通过；否则 fixing→open / deferred）
    alt policy = auto / rule 通过（默认免审）
        BFA->>WI: verify→closed（BFA service 身份自动通过，事件带 policy/autoCheck）
        WI->>WK: post-commit（status_changed closed）
        WK->>ACP: POST /v1/acp/sessions/{op}/prompts（wake=status_changed）
        ACP->>PL: session/prompt（wake）
        PL->>HG: cm workitems graph_get → 下一层 ready 节点
        PL->>PL: 回到 ② 循环（并行 ≤ dag.maxParallel）
    else policy = human（老板验收）
        WI->>WK: post-commit（status_changed verify）
        WK->>ACP: POST /v1/acp/sessions/{op}/prompts（wake=status_changed）
        ACP->>PL: session/prompt（wake）
        PL->>HG: cm workitems graph_get
        Note over PL: planner 不改 businessStatus，等老板
        BOSS->>CG: 验收产出物（accept / reject）
        CG->>BFA: accept / reject（requireHuman）
        BFA->>WI: verify→closed（或 verify→open）
        WI->>WK: post-commit（status_changed closed / open）
        WK->>ACP: POST /v1/acp/sessions/{op}/prompts（wake=status_changed）
        ACP->>PL: session/prompt（wake）
        PL->>HG: cm workitems graph_get → 下一层 ready 节点
        PL->>PL: 回到 ② 循环（并行 ≤ dag.maxParallel）
    end
    Note over PL,WI: 全部子节点 closed → PL 产出 delivery bundle → BFA 校验置 root verify → 按 root policy：auto/rule 自动 closed；human 老板 accept → closed
```

**A.1 主链路的唤醒 = 3 类事件 + 定时兜底**（其余都是被唤醒后的动作；A.2 的 `input.requested`、A.3 的 `workitem.cancelled` 等也是同样机制：事件 → waker → prompt）：

| 触发 | 谁写事件 | waker 做什么 | planner 被唤醒后干什么 |
|---|---|---|---|
| ① 计划发布 `plan_published` | 入口 planner 建完 DAG | 找到/创建 root 绑定的编排会话 → 发 prompt | 读图、算 ready、派发首批 worker |
| ② 执行完成 / run 终态 | worker 写 `execution_completed`；acp-gateway 写 `run_terminal`（槽释放） | 合并 debounce 后发 prompt | 读图、复核、等 BFA 验证；若容量释放则派 `admission_pending` 节点 |
| ③ 业务态变更 `status_changed` | BFA 写 `fixing→verify` / `verify→closed`（auto/rule 自动或 human accept）/ `verify→open` | 发 prompt | 读图；有 next ready 就派发，全部 closed 就出交付包等 BFA 校验 |
| ④ 超时/停滞兜底 | workitem-service deadline sweep（无新事件也触发） | 合并 debounce 后发 prompt | 补派 ready、重试 admission_pending、处理 validating 超时、回收过期 lease |

> 为什么必须「唤醒」：planner 是 ACP 会话（回合制 agent），**不会自己轮询**；只在收到 `session/prompt` 时跑一轮。平台把「workitem 有变化」转成一次 prompt。waker 不是独立服务，就合在 workitem-service 的 post-commit + deadline sweep 里；worker 与 planner 之间**没有点对点通信**（v8）。

---

### A.2 升级澄清：worker（L0）→ planner（L1）→ 老板（L2）

**一句话**：worker 遇到自己定不了的问题 → 举手（`session/request_input`，run 停在 `waiting_input`，仍占 1 槽）→ 先由 planner 答（L1）；planner 也定不了 → 问老板（L2）；超时都没答 → 取消 run、释放槽，由 **BFA** 把工单置 `deferred`（planner 不能直接改业务态）。

**为什么绕 acp-gateway 一圈**：worker 与 planner 没有点对点通道。worker 只跟 acp-gateway 说「我要 input」，acp-gateway 记 `InputRequest(pending)` + 写 `input.requested` 事件，waker 再唤醒 planner；planner 答复走 `acp_input_decision` → bridge 回发 → worker `resume`（`waiting_input→running`）。

```mermaid
sequenceDiagram
    autonumber
    participant W as "worker (L0)"
    participant HG as "Higress (cm)"
    participant ACP as "acp-gateway"
    participant OP as "planner (L1)"
    participant BOSS as "老板 (L2)"
    participant WI as "workitem-service (+waker)"
    participant BFA as "BFA"

    W->>HG: 先查：cm ctx delivery-get / cm knowledge / cm ontology / 历史事件
    HG-->>W: 仍无法决定
    W->>ACP: session/request_input（question + options）
    ACP->>ACP: InputRequest(pending) + run waiting_input + input.requested 事件
    ACP->>WI: 写事件 input.requested
    WI->>ACP: waker POST prompts（event: input.requested）
    ACP->>OP: session/prompt（升级问题 + WorkItem 上下文）
    OP->>HG: cm workitems workitem_get + cm ctx assemble（含升级历史）
    HG->>WI: 读
    HG-->>OP: 上下文
    OP->>HG: cm workitems event_append（escalation.raised）
    HG->>WI: 事件
    alt L1 planner 可裁决
        OP->>HG: cm workitems event_append（escalation.answered, level=L1）
        OP->>HG: cm acp acp_input_decision（answer）
        HG->>ACP: Decision（JSON-RPC response 回发）
        ACP-->>W: 答复 → resume（waiting_input→running）
    else L1 判定需老板
        OP-->>BOSS: 确认卡片（经 channel-gateway / console）
        BOSS-->>OP: 答复
        OP->>HG: cm workitems event_append（escalation.answered, level=L2）
        OP->>HG: cm acp acp_input_decision（answer）
        HG->>ACP: Decision
        ACP-->>W: 答复 → resume
    else 超时（L1/L2 TTL 到）
        OP->>HG: cm acp acp_run_cancel + acp_session_close（释放槽）
        OP->>HG: cm workitems event_append（escalation.timed_out）
        HG->>WI: 事件
        WI->>BFA: post-commit → BFA 置 businessStatus deferred
    end
```

> 读图注意：**箭头方向 = 谁调用谁**；`WI->>ACP: waker POST prompts` 是「workitem 变了 → 叫醒 planner」的唯一通道；planner 收到 wake 后做的一切（读图、写事件、下决定）都是被唤醒后的动作。

---

### A.3 失败重试 / 老板驳回 / 取消任务（root abort）

**一句话**：三类异常各有收口 ——

| 场景 | 谁触发 | 结果 | 谁改业务态 |
|---|---|---|---|
| worker 失败/超时 | acp-gateway run 终态 | 释放槽；planner 读到 failed 后重派（`attempt+1`）；超限就上报 | `attempt < max` 时工单保持 `fixing`；超限由 BFA 置 `deferred` |
| 老板驳回（仅 `policy=human`） | 老板在验收卡片点 reject | `verify→open`，worker 重做 | **BFA** |
| 取消任务（root abort） | 需求人 / 老板点取消 | BFA 置 `deferred` + `workitem.cancelled` → waker 唤醒 planner → 本 root 所有活跃节点取消 run/关会话/释放槽，`meta.execution=cancelled`，DAG `aborted`；旧 root 只读；要改需求就重新提需求（新 root） | **BFA** |

> **DAG 在建图时一次确定**；任务调整 → 取消当前任务（root abort）→ 重新提需求（新 root / 新 DAG）。

```mermaid
sequenceDiagram
    autonumber
    participant W as "worker (ACP)"
    participant ACP as "acp-gateway"
    participant WI as "workitem-service (+waker)"
    participant OP as "planner"
    participant BFA as "BFA"
    participant BOSS as "老板"
    participant CG as "console-bff / channel-gateway"
    participant HG as "Higress (cm)"

    Note over W,ACP: 失败/超时
    W-->>ACP: run failed / 超时（run timeout）
    ACP->>ACP: 减 Redis 槽（释放并发额度）
    ACP->>WI: event_append（run_terminal: failed）
    WI->>ACP: waker POST prompts（event: execution failed）
    ACP->>OP: session/prompt（wake event）
    OP->>HG: cm workitems workitem_get（读 meta.execution/attempt/planVersion）
    alt attempt < maxAttempts
        Note over OP: 若 worker 崩溃未写 failed，先结算 running/claimed→failed；再 attempt+1
        OP->>HG: cm workitems workitem_update（meta.execution: failed→claimed, attempt+1, 新 lease）
        OP->>HG: cm acp acp_session_create + acp_run_prompt（重派）
    else 超限
        OP->>HG: cm workitems event_append（execution.failed, retry_exhausted）
        HG->>WI: 事件
        WI->>BFA: post-commit → BFA 置 deferred 并通知老板
    end

    Note over BOSS,BFA: 老板驳回（仅 policy=human）
    BOSS->>BFA: reject（requireHuman）
    BFA->>WI: businessStatus verify→open（status_changed）
    WI->>ACP: waker POST prompts（event: verify→open）
    ACP->>OP: session/prompt（wake event）
    OP->>HG: cm workitems workitem_update（meta.execution 重置 idle；新 attempt）
    OP->>OP: 回到 ready 派发（新 attempt）

    Note over BOSS,OP: 取消任务（root abort；需求人/老板）
    BOSS->>CG: 取消任务（root）
    CG->>BFA: cancel root（requireHuman；仅需求人/项目 owner）
    BFA->>WI: root businessStatus=deferred + 事件 workitem.cancelled
    WI->>ACP: waker POST prompts（event: cancelled）
    ACP->>OP: session/prompt（wake event）
    OP->>HG: cm workitems graph_get（列本 root 活跃节点）
    OP->>HG: cm acp acp_run_cancel ×N + acp_session_close ×N（释放全部槽）
    OP->>HG: cm workitems workitem_update ×N（meta.execution=cancelled）
    OP->>OP: DAG aborted（root meta）
    Note over BOSS,OP: 任务调整：重新从入口提需求 → 新 root + 新 DAG（新 workItemId）；旧 root 只读归档
```

## 附录 B：本方案落点文件索引

| 主题 | 文件 |
|---|---|
| WorkItem/Relation/Event | `services/workitem-service/internal/domain/workitem/entity/model.go`、`internal/application/workitem/service.go` |
| ACP Session/Run/Prompt/Inbound/Permission | `services/acp-gateway/internal/application/app.go`、`control.go`、`permission.go` |
| acp-bridge（supervisor/spool/outbox/artifacts） | `runtime/acp-bridge/pkg/bridge/` |
| context-service 装配 | `services/context-service/internal/application/assembly/service.go`、`definition.go` |
| kscc/ksxc 运行时 | `runtime/kscc/Dockerfile`、`runtime/kscc/bootstrap.py`、`services/runtime-conductor/config/runtimes/kscc.yaml` |
| `cm`（cmcli） | `runtime/cmcli/internal/config/config.go`、`internal/app/app.go` |
| 连接器规范 | `deploy/connectors/packages/<pack>/connector.yaml + openapi.*` |
## 附录 C：与 leiweizhen 最新设计（Router 路线，2026-12-24 评审稿 v38）的冲突对照

> 对照基线：`origin/main` `b9c3e9663`（2026-12-24）的 `docs/architecture/router-service-routing-solution.md`（v38）、`router-service-design.md`，以及 `c81dfc780` 的 `workitem-service :claim`、acp-gateway/routerclient 代码。**尚未合并任何一方；下列冲突需拍板。**

| 主题 | 本方案 v11 | leiweizhen v38 | 冲突级别 |
|---|---|---|---|
| Router | **已放弃**；硬闸 = acp-gateway admission（Redis），无 Ticket/Run 账本 | Router 核心：Ticket / Run / 槽位 / Watchdog；channel-gateway 发 Intent → Router 记账投放 → ACP | **硬冲突**（二选一） |
| 建卡 / 入口 | 入口 planner `plan` 直接经 `workitems` 建 root+子节点；无"领取" | BFA/workitem-service 建卡；**人确认领取**（待认领→进行中）后才发 Intent/Ticket/Run；拆解 Worker 按本体提 WorkItem 树，BFA 落库 | **硬冲突**（谁建卡、是否人确认领取） |
| 执行触发 | planner 推 `acp_run_prompt`；worker 由 ACP prompt 唤醒；waker 推进 | Worker 从 ACP **pull 取活**；ACP 向 Router 回报 claim/complete | **硬冲突**（push vs pull） |
| 调度对象 | WorkItem `meta.execution` lease/attempt + 事件；无 Ticket | 独立 Ticket/Run 台账（Ticket ≠ DAG 树；返工预算、`waiting_human`） | **结构冲突**（账本/对象） |
| 状态与验收 | `businessStatus` 通用六态（open/fixing/verify/deferred/closed）；BFA 唯一写者；默认 auto 免审 / 编码 rule 测试通过 / human；worker 只写 `meta.execution` | 角色状态（待认领/进行中/待测试/待合并/已合并/已上线，枚举待与本体对齐）；人确认领取、合并/上线授权；QA 打回计返工；BFA/workitem-service CAS 领取（`:claim`） | **部分冲突**（状态词汇 + 人闸；可映射但需统一） |
| 上下文通道 / 身份 | 沙箱 `cm ctx` → Higress → CS；CS 接受 delegated + internal token | Worker → context-service 只读 `POST /v1/context:assemble`（未提 `cm`/Higress 通道） | 需对齐（通道与身份入口） |
| 完成感知 | workitem-service post-commit waker + deadline sweep；无 Router forward | Router Watchdog（dispatched 120s / running 1800s）；ACP claim/complete | **架构冲突**（同 Router 项） |
| 局部一致 | WorkItem 事实源；拆解产生 WorkItem 树；BFA 负责业务状态；上下文只读引用；worker 只执行；人只做关键决策；证据沉淀事实源 | 同左 | 一致 |

**结论**：v11 与 leiweizhen v38 **不是可简单并存的细节差异，而是调度层路线不同**：

- 若以 v11 为准：需要明确 `router-service`（及 main 上已提交的 `:claim` / acp routerclient）退役/绕过方案；worker 改为 ACP push prompt；不引入 Ticket/Run。
- 若以 leiweizhen v38 为准：v11 的 §6 并行度/硬闸、§7 通信/waker、§10 建卡/身份、A.1/A.2/A.3 都要改写为 `Intent → Ticket/Run → pull/claim` 模型，并引入"人确认领取"与角色状态机。
- 混合方案（保留 Router 做容量/台账 + 保留 planner/DAG/waker）代价最大：两套调度账本（Ticket/Run 与 WorkItem meta.execution）会互相打架，**不推荐**。


