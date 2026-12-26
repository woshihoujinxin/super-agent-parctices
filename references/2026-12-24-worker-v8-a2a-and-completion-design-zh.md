# Worker 工作体系 v8：planner ↔ worker 通信、A2A 与「完成感知」闭环

> 日期：2026-12-24
> 状态：**设计稿（待评审）**
> 迭代自 [2026-12-24-worker-v7-single-worker-role-design-zh.md](2026-12-24-worker-v7-single-worker-role-design-zh.md)（v7：单一 Worker 实现 + planner / executor 角色 + planner 自协调 + 调用通道规则 + cm 进 ksxc）
> **下一步（v9：任务并行度与容量控制）**：[2026-12-24-worker-v9-parallelism-capacity-design-zh.md](2026-12-24-worker-v9-parallelism-capacity-design-zh.md)
> **最终以 v11 最终方案为准**：[v11](2026-12-24-worker-v11-complete-design-zh.md)
> **状态归属订正（v11 §5.1/§10，已拍板）**：`businessStatus` 全部迁移归 **BFA（rd-delivery）**；worker 完成只置 `meta.execution=done`；planner 不写 `businessStatus`（本文 §3 里「planner 置 fixing→verify」已废）。
>
> **本版回答**：
> 1. 两类角色统一叫 **planner / worker**（v7 的 executor = worker）。
> 2. planner 与 worker **要不要直接通信 / 要不要支持 A2A**？
> 3. **worker 执行完成 → planner 如何感知 → 如何更新 WorkItem 状态**（含两个 worker 并行完成的 join）。

---

## 0. 一页结论

| 问题 | 结论 |
|---|---|
| 命名 | **planner**（协调）+ **worker**（执行）；同一实现、角色由提示词/技能决定（v7） |
| 要不要直接通信 | **不要 P2P 直连**（沙箱之间不直连，不走 socket/直连 HTTP）；两者通过**共享事实源 + 事件**协作 |
| 主通道 | **workitem-service 是唯一事实源**：worker 写结果/证据/事件；planner 读 fact + 被事件唤醒；状态迁移经 `workitems` 连接器/BFA Action（带 CAS/幂等） |
| 要不要 A2A | **本期不引入 A2A 协议**；预留 **A2A 适配层（后期，经平台网关，不直连）**——用于跨 agent / 外部 Agent 协作（AgentCard / task / artifact 交换），内部 planner↔worker 继续共享状态 + 事件 |
| worker 完成 | worker 提交结果 + 产物 + 证据（BFA `submit` → `verify`，或写入事件由 planner 置 `verify`）；ACP run 终态；**进度触发器**唤醒 planner；planner 校验/推进 DAG（并行 join = 前驱 `closed`） |
| 为什么不 A2A 直连 | 双事实源（workitem + A2A 通道）会双写/丢更新；绕开工作项审计与验收权限；沙箱无内部网络；跨 agent 协作需要治理（白名单/留痕/人在关键节点） |

**一张图**：

```
worker 完成 ──▶ workitem（结果/产物引用/证据/事件）──▶ 进度触发器 ──▶ planner 唤醒
                                                              │
                                                              ├─ 读 workitem + relations（幂等、CAS）
                                                              ├─ 校验产出物/证据 → 置 verify / 重试 / 挂起
                                                              └─ 算 ready → 启下一层 worker（并行）
```

---

## 1. 命名与角色（统一）

| 角色 | 别名（v7） | 职责 | 输入 | 输出 |
|---|---|---|---|---|
| **planner** | decision worker | 拆 DAG、算 ready、启停 worker、推进 DAG、L1 升级裁决 | root WorkItem + 事件 | WorkItem/relations、worker 启停、状态迁移请求 |
| **worker** | executor | 执行**一个** WorkItem：装配 + 运行 + 产物/证据 + 升级请求 | 一个 WorkItem + contextNeeds | 结果/产物/证据、升级请求 |

- 同一个 Worker 实现（ACP Session + bridge + ksxc + Worker Kit + Adapter）；`role` 只是提示词/技能（`planner` / `worker`）+ 入口条件 + 可用连接器权限。
- 两者**都可以**是多个会话并行存在（一个 DAG 一个 planner；一个 WorkItem 一个 worker；同一时刻多个 ready worker 并行）。

---

## 2. 通信模型：三种方案对比

| 方案 | 形态 | 优点 | 问题 | 结论 |
|---|---|---|---|---|
| **A. P2P 直连**（worker ↔ planner 沙箱直连 socket/HTTP） | 两沙箱直接互调 | 延迟低 | 沙箱间网络隔离；无统一身份/审计；绕开 workitem 状态机；重试/顺序/幂等难保证；planner 多实例时路由难 | **不采用** |
| **B. A2A 协议（AgentCard + task/artifact/streaming）** | 标准协议层，planner 向 worker 发 task，worker 回状态/artifact | 标准、可跨 agent / 外部 Agent；语义清晰（task/status/artifact） | 本期仓库无 A2A 实现；引入协议层=新增面；若同时保留 workitem 会双事实源；A2A 规范仍在演进（已有文档建议第二阶段） | **不本期引入；预留适配层（P2，经平台网关）** |
| **C. 共享状态 + 事件**（workitem-service + 进度触发器） | worker 写 workitem（结果/证据/事件）→ 触发器唤醒 planner → planner 读状态推进 | 单一事实源；天然可恢复（planner/worker 挂了状态仍在库）；幂等/CAS 已有；审计统一（workitem_events）；与现有架构同构（workitem-service 已有） | 耦合到 workitem 模型；延迟 = 事件/轮询（秒级，可接受） | **✅ 主通道（本期）** |

### 2.1 推荐：C 为主，A2A 作为「协议适配层」后置

- **内部（planner ↔ worker，同平台）**：**共享 workitem 事实源 + 事件**（C）。
  - worker 不向 planner 发 RPC；planner 不向 worker 直连。
  - 任务下发 = `workitem` 从 `open→fixing` + ACP `session/prompt`（经 `cm acp` 控制连接器）；状态回传 = `workitem` 事件/状态（经 `cm workitems`）。
  - 两者都**经同一套外部化载体**（`workitems` / `acp` 连接器 + 技能 + 人设）交互——A2A 或内部事件都不改变连接器/鉴权/审计。
- **未来跨 agent / 外部 Agent**：加 **A2A 适配层**（放在平台网关，**不在沙箱间直连**）：
  - AgentCard 声明 agent 能力/端点（已有规划文档 `路径 B` 的 `endpoint.protocol=a2a`）；
  - A2A `task` ↔ **WorkItem** 映射（taskId = workItemId）；
  - A2A `artifact` ↔ **assetId**；
  - A2A streaming events ↔ `workitem_events` + `workitem_events` 推送；
  - 治理仍复用：协作白名单、`workitem_events` 留痕、`verify→closed` 人验收（A2A 不绕过）。

> 现有规划文档 `docs/product-space/.../05-异构Agent统一纳管/03-Agent间协作调度/03-路径B-A2A长期演进-第二阶段/01-方案设计.md` 明确：A2A 是第二阶段（规范稳定后）；**ACP 驱动单个 agent、A2A 解决 agent 间价值流转**——与本设计一致：本期 planner↔worker 用「共享状态 + ACP 下发」，不给内部链引入协议层。

### 2.2 为什么不建议本期用 A2A（不是 A2A 不好，是时机/边界不对）

| # | 理由 | 说明 |
|---|---|---|
| 1 | **双事实源** | 本体系事实源已经是 **WorkItem**（DAG 节点 1:1、`blocks` 边、`workitem_events` 审计、CAS/幂等已有）。再引入 A2A `Task`（有自己的 status/artifact/streaming）就要维护「WorkItem ↔ A2A Task」双向映射与状态同步 → 双写、丢更新、顺序/幂等都要重造。 |
| 2 | **绕治理/鉴权** | A2A 若走沙箱直连会绕开 Higress ext-auth、`workitem_events` 留痕、`verify→closed` 人验收。现有文档也写明企业 A2A 必须叠加「协作白名单 + 留痕可审计 + 人在关键节点」。 |
| 3 | **当前场景不需要** | planner→worker 下发 = workitem 认领 + `session/prompt`（已有）；worker→planner 回报 = workitem 状态/事件 + 唤醒（已有）；升级 = `session/request_input`（已有骨架）。A2A 带来的增量（AgentCard 发现、跨厂商远程 agent、独立 Artifact 协议）在本平台内部都用不上。 |
| 4 | **仓内 0 实现 + 规范仍演进** | 实勘：`grep a2a` 零命中；规划文档把 A2A 定为**第二阶段**（"路径 A 验证先行；A2A 规范仍在演进，过早绑定全栈有风险"）。现在做 = 新增协议适配器/AgentCard/流式映射/网关一大块工作，收益为 0。 |
| 5 | **复杂度/维护面** | planner 与 worker 是**同一套 Worker 实现**的两个角色（v7），共用 workitem、Higress、ACP——加 A2A 等于给一条已经最短的链路加协议层（AgentCard、task state machine、SSE 映射、鉴权、重试），违反"保持简单"。 |

**什么时候该用 A2A（不是永远不用）**：

- 跨**外部 Agent / 不同厂商 / 不同组织**协作（无法共享 workitem 状态、需要标准发现与远程调用）——对应已有规划 `路径 B`（AgentCard `endpoint.protocol=a2a`、外部 Agent 端点）。
- 那时**在平台网关加 A2A 适配层**（不在沙箱间直连）：`A2A Task ↔ WorkItem`、`A2A Artifact ↔ assetId`、`A2A streaming ↔ workitem_events`，治理继续复用（白名单/留痕/人验收）。
- 本设计已按此预留：**所有交互已外部化到 `workitems`/`acp` 连接器 + 技能 + 人设**，将来换 A2A 只动协议适配层，planner/worker 的语义与状态机不改。

---

## 3. 完成感知闭环（worker → workitem → planner）

### 3.0 先解释：为什么需要「进度触发器」来唤醒 planner

**根因：planner 是 ACP 回合制 agent，不是常驻守护进程。** ACP Session 的行为是「收到 `session/prompt` → 跑一个 turn → 结束等下一次」；turn 结束就空闲，不会自己监听到某个 worker 完成了。所以「worker 完成」必须先变成**某个事件**，再由某个东西**把事件翻译成一次 `session/prompt` 发给 planner**——这就是「进度触发器」的全部职责。它**不做任何决策**（不是调度器、不是 planner 的一部分），只是「叫醒」。

**三条可选路径对比**：

| 路径 | 做法 | 问题 | 结论 |
|---|---|---|---|
| ① worker 直接叫 planner | worker 调 `cm acp` 向 planner 会话发 prompt | worker 越权指挥 planner；多 worker 并发重复唤醒；planner 会话可能不在；绕过 workitem 事实源 | ❌ 不采用 |
| ② planner 自己轮询 | planner 在沙箱里循环 `cm workitems workitem_list` 等变化 | 每次循环都走模型/沙箱，**烧 token** + 延迟；空转也花钱；planner 挂了就没人盯 | ❌ 不默认采用（只作无触发器时的兜底） |
| ③ 平台侧薄唤醒器（**进度触发器**） | 监听 workitem 事件 / ACP run 终态 → `POST /v1/acp/sessions/{planner}/prompts`（事件 payload） | 需要一个能听事件的组件（不一定是新服务） | ✅ 推荐 |

**它可以是「已有服务里的一小段逻辑」，不必是新组件**：`workitem-service` 已有 outbox/事件；`acp-gateway` 本来就收 run 终态；`scheduler-service` 本来就有定时/循环——任选一处订阅并调 `acp-gateway` 的 prompt 即可。**它不做决策、不存状态**；真正决策仍归 planner。

**planner 的 turn 节奏（示意）**：

```mermaid
sequenceDiagram
    autonumber
    participant BOSS as 需求人
    participant ACP as acp-gateway
    participant PL as planner (ACP 会话)
    participant WI as workitem-service
    participant W as worker (ACP 会话)
    participant TR as 进度触发器

    BOSS->>ACP: 提需求（root WorkItem）
    ACP->>PL: session/prompt（turn 1：规划 DAG、建 WorkItem、启 worker）
    PL-->>ACP: turn 1 结束 → planner 空闲（不烧 token）
    ACP->>W: session/prompt（worker 执行 A）
    W->>WI: cm workitems workitem_update（完成/证据/事件）
    WI-->>TR: workitem 事件（verify / closed）
    W-->>ACP: run 终态
    ACP-->>TR: run 终态事件
    TR->>ACP: POST /v1/acp/sessions/{planner}/prompts（事件 payload: workItemId/event）
    ACP->>PL: session/prompt（turn 2：读状态、推进 DAG、启下一层）
    PL-->>ACP: turn 2 结束 → 空闲
```

**若 planner 会话不在/被回收**：触发器先 `CreateSession(reuse=true)` 复用/新建该 root 对应 planner 会话，再 prompt；planner 的 DAG 状态全在 workitem-service，所以新会话读库即可接续（v7 护栏 2「可恢复」）。

**结论**：不是「必须多一个服务」，而是「**ACP 是回合制，必须有人把外部事件变成 planner 的下一轮 prompt**」。**不单独建服务，直接合入已有服务**——推荐合进 **`workitem-service` 的 post-commit 钩子**（所有状态变化都在这里：worker 完成 `cm workitems workitem_update`、老板 `verify→closed`、planner 自己的推进、超时扫描都会提交 WorkItem 事件）：

- 钩子只做一件事：事务提交后，把「本 root 有变化」合并（debounce 200ms~1s）成一条 wake，调 `acp-gateway` 的 `POST /v1/acp/sessions/{plannerSessionId}/prompts`（带 `eventId` 幂等键 + `{rootWorkItemId, changed[]}`）。
- **不新增服务/不新增 MQ**：同进程 goroutine（或一张小 outbox 表，失败重试即可）；acp-gateway 侧只是普通的 session prompt。
- planner session 映射：root WorkItem 的 `attributes.plannerSessionId`（或 `conversationId = workitem:<rootId>` 反查 ACP session）；不存在则先 `CreateSession(reuse=true)` 再 prompt。
- 备选（若不想动 workitem-service 的领域边界）：合进 **`acp-gateway`**——它本来就有 session prompt API + worker run 终态事件（worker 完成/失败可直接唤醒）；老板 `verify→closed` 由调用方（console-bff/BFA）再调一次 acp-gateway 的 wake 接口。二选一，**不建第三个服务**。

### 3.1 两个 worker 并行完成的时序

```mermaid
sequenceDiagram
    autonumber
    participant W1 as "worker A（ACP 会话 1, ksxc）"
    participant W2 as "worker B（ACP 会话 2, ksxc）"
    participant HG as "Higress（cm 连接器）"
    participant WI as "workitem-service"
    participant ACP as "acp-gateway + bridge"
    participant TR as "进度触发器（薄）"
    participant PL as "planner（ACP 会话, 沙箱）"
    participant AS as "asset-service"

    Note over W1,W2: 并行执行（同一 ready 层）
    W1->>ACP: 产物（bridge POST artifacts）
    W2->>ACP: 产物（bridge POST artifacts）
    ACP->>AS: asset publish（worker A / worker B 的产物）
    W1->>HG: cm workitems workitem_update（写证据/结果引用 + execution_completed 事件）
    W2->>HG: cm workitems workitem_update（写证据/结果引用 + execution_completed 事件）
    HG->>WI: WorkItem 事件（CAS/幂等）+ 状态（fixing→verify 若由 BFA submit）
    W1-->>ACP: session/update + 结果
    W2-->>ACP: session/update + 结果
    ACP-->>TR: run 终态事件（worker A / worker B）
    WI-->>TR: workitem 事件（execution_completed / verify）
    TR->>PL: 唤醒 session/prompt（事件：A 完成、B 完成）
    PL->>HG: cm workitems workitem_list + relation_list（幂等重读）
    HG->>WI: 读两个 WorkItem + 前驱/后继
    PL->>PL: 校验产物/证据；并行 join（所有前驱 closed）
    PL->>HG: cm workitems workitem_update（需要时 fixing→verify；幂等）
    PL-->>TR: （可选）推进完成事件
    Note over PL,WI: 老板验收 verify→closed 后，触发器再唤醒 planner 启下一层
```

### 3.2 正式版：worker 完成 → 触发器 → planner（单 worker 版）

```mermaid
sequenceDiagram
    autonumber
    participant W as "worker（ACP 会话, ksxc）"
    participant HG as "Higress（cm）"
    participant WI as "workitem-service"
    participant ACP as "acp-gateway + bridge"
    participant TR as "进度触发器"
    participant PL as "planner"
    participant BOSS as "需求人 / 老板"
    participant AS as "asset-service"

    W->>ACP: 产物（bridge POST artifacts）
    ACP->>AS: asset publish（asset-service）
    W->>HG: cm workitems workitem_update（resultRef / artifactIds / evidence + 事件 execution_completed）
    HG->>WI: 写 WorkItem（expectedVersion CAS + 幂等事件）
    W-->>ACP: session/update + JSON-RPC response
    ACP->>ACP: run 终态（completed）
    ACP-->>TR: run 终态事件（runId, workItemId）
    WI-->>TR: workitem 事件（execution_completed / verify）
    TR->>PL: session/prompt 唤醒（事件 payload: workItemId, runId, resultDigest）
    PL->>HG: cm workitems workitem_get / workitem_list / relation_list
    HG->>WI: 读当前 WorkItem + 关系
    alt 产物/证据齐
        PL->>HG: cm workitems workitem_update（fixing→verify 若尚未 verify）
        Note over PL: 若自动验收通过则等/触发 BOSS；verify→closed 只归 BOSS
    else 缺产物/失败
        PL->>HG: cm workitems workitem_update（fixing→open 重试 / deferred）
    end
    BOSS->>WI: 验收 verify→closed（或驳回 verify→open）
    WI-->>TR: 节点 closed 事件
    TR->>PL: 唤醒（下一层 ready）
    PL->>ACP: cm acp（启下一层 worker，并行 ≤ maxParallel）
```

### 3.3 关键规则

| 规则 | 说明 |
|---|---|
| **单一事实源** | 状态只在 workitem-service；worker/planner 都不在内存维护 DAG |
| **worker 不直连 planner** | worker 只 `cm workitems` 写完成/事件 + ACP run 终态；不调 planner |
| **planner 不直连 worker** | planner 只 `cm acp` 启停会话 + `cm workitems` 推进；不向 worker 发 P2P 消息 |
| **完成感知 = 事实 + 唤醒** | 进度触发器（薄）听 `workitem` 事件与 ACP run 终态 → `session/prompt` 唤醒 planner；无触发器时 planner 轮询 `cm workitems`（不推荐） |
| **幂等** | worker 的 `workitem_update` 带 `expectedVersion`；事件带唯一 id；planner 被多次唤醒必须能重放（读库幂等） |
| **并行 join** | 每个 worker 独立完成 → planner 重读全部 WorkItem+relations；后继 ready 条件 = 前驱 `blocks` 全部 `closed` |
| **验收边界** | `verify→closed` 只由老板（或评估+人）——worker 与 planner 都不写；planner 只在 `fixing→verify` 或重试/挂起层操作 |
| **谁写 `fixing→verify`** | 推荐 worker 完成时通过 BFA `submit` Action（规则/留痕归 BFA）；若无 BFA Action，planner 被唤醒后 CAS 更新（**单一写者**，二选一） |

---

## 4. 状态流转更新（完成链路）

```
worker 执行完成
  ├─ 产物：bridge → ACP artifacts → asset-service（artifact: registered → ready）
  ├─ 证据：cm workitems workitem_update（attributes/event execution_completed）
  ├─ 状态：fixing → verify（BFA submit 或 planner CAS）
  └─ ACP Run：running → completed
      └─ 进度触发器 → planner 唤醒
            ├─ 校验产物/证据 → 保持 verify（等老板）/ 置回 open（重试）/ deferred（挂起）
            └─ 老板验收 verify→closed → 触发 planner → 启下一层 ready worker
```

**两个 worker 并行完成**：

- 两个 WorkItem 各自 `fixing → verify`；planner 不需要等「两个一起」才能记录完成，它按单事件更新；**join 只在依赖边生效时**：`C` 依赖 A、B（`A blocks C`、`B blocks C`）→ C 的 ready 条件要求 A、B **都** `closed`（不是都 `verify`）。
- 如果 A、B 中一个失败（`fixing→open` 重试或 `deferred`），C 继续保持 `blocked`；planner 继续推进其他独立分支（并行不阻塞）。

---

## 5. A2A 若要支持：最小映射（P2 预留）

| A2A 概念 | 本体系落点 | 说明 |
|---|---|---|
| AgentCard | planner / worker 的 role 声明（能力/输入输出/端点） | 可由 definitionAsset/角色 profile 派生 |
| Task（send task） | **WorkItem**（`wki_...`） | A2A taskId = WorkItem id；状态 = `businessStatus` |
| Task status | `workitem_get` | A2A 轮询/查询映射 |
| Artifact | `assetId`（asset-service） | A2A artifact 交换 = asset 引用 |
| Streaming events | `workitem_events` / ACP `session/update` | A2A SSE 映射 |
| Agent discovery/auth | `service-connector-service` + Higress ext-auth | 复用现有连接器/鉴权/审计 |

**A2A 适配层位置**：平台网关侧（如 `acp-gateway` 或独立 A2A adapter）做协议转换；**沙箱内不直连**；内部仍走 `cm` + workitem 事件。协作治理沿用：协作白名单（本体/岗位契约）、`workitem_events` 留痕、`verify→closed` 人工验收。

---

## 6. 与 v7 差异 & 待确认

| 项 | v7 | v8 |
|---|---|---|
| 命名 | decision / executor | **planner / worker**（v7 别名保留） |
| 通信 | 未明确「是否直连」 | 明确 **不 P2P 直连**；共享 workitem 状态 + 事件；A2A 只做 P2 协议适配层 |
| 完成信号 | 只说 executor 写证据 | 明确：产物→asset、证据/事件→workitem、run 终态→触发器→planner；并行 join 规则 |

**待确认**：

1. 唤醒合入点（**不单独建服务**）：workitem-service post-commit 钩子（推荐）还是 acp-gateway run 终态回调 + 调用方 wake？
2. `fixing→verify` 单一写者：BFA `submit` Action（推荐）还是 planner `cm workitems workitem_update`？
3. A2A 适配层是否立项（如对外部 Agent 开放）；本期只做预留不实现。
4. planner 被多事件同时唤醒的合并策略：去重窗口 / 串行队列（按 root WorkItem 串行）。
