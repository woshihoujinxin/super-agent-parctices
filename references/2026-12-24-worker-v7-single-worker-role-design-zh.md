# Worker 工作体系 v7：单一 Worker + 角色化（planner / executor），planner 自协调 DAG

> 日期：2026-12-24
> 状态：**设计稿（待评审）**
> 迭代自 [2026-12-24-worker-v6-dag-state-machine-design-zh.md](2026-12-24-worker-v6-dag-state-machine-design-zh.md)（v6 状态机/组件/时序）与 [2026-12-24-worker-decision-execution-design-zh.md](2026-12-24-worker-decision-execution-design-zh.md)（v5）
> **下一步（v8：planner↔worker 通信 / A2A / 完成感知）**：[2026-12-24-worker-v8-a2a-and-completion-design-zh.md](2026-12-24-worker-v8-a2a-and-completion-design-zh.md)
> **最终以 v11 最终方案为准**：[v11](2026-12-24-worker-v11-complete-design-zh.md)
> **状态归属订正（v11 §5.1/§10，已拍板）**：`businessStatus` 全部迁移归 **BFA（rd-delivery）**（含 `fixing→verify` 验证）；worker/planner 只写 `meta.execution`（执行态）与事件，不写 `businessStatus`。
> **术语**：本文的 `executor` = v8 起的 **`worker`**；本文的「进度触发器」= v8/v11 的 **waker / 唤醒**（合入 workitem-service post-commit 钩子，非独立服务）。
>
> **本版回答你的三点**：
> 1. **决策 / 执行 Worker 没有本质不同**——同一套技术实现，差别只在「这次让它在哪个环节按什么角色做事」（`planner` / `executor` 由提示词/技能决定，不是两个 runtime kind）。
> 2. **DAG 不需要单独存取**——节点 1:1 WorkItem、边用 workitem-service `relations`，DAG 就是 workitem-service 的数据视图（可视化后置）。
> 3. **planner 自己控制执行 Worker 启停、任务状态迁移、DAG 推进**——合理；去掉独立「调度器决策层」，planner 是协调者；但动作要走受控接口 + 四条护栏。

---

## 0. 一页结论

### 0.1 你的判断：合理，且更简洁

| 你的判断 | 结论 | 说明 |
|---|---|---|
| 决策/执行 Worker 无本质不同 | ✅ 成立 | 同一 Worker runtime：ACP Session + acp-bridge + ksxc + Worker Kit + Agent Adapter；**role 只是提示词/技能 + 入口条件** |
| 拆 DAG（1:1 WorkItem）不另存 DAG 图 | ✅ 成立 | DAG 节点 = WorkItem；边 = `blocks`/`parent` relations；**DAG 是 workitem-service 视图**，可视化直接投影 WorkItem+relations，无需 DAG 表 / plan artifact 存储 |
| planner 控制执行 Worker 启停 + 状态变更 + DAG 推进 | ✅ 成立（加护栏） | 去掉独立「调度器」决策层；planner 负责编排决策；**动作经连接器/接口**（`workitems` + ACP 控制面），受 4 条护栏约束 |

### 0.2 一条底座 + 三层边界

```
              一个 Worker 实现（ACP Session + bridge + ksxc + Worker Kit）
                       │  role 由提示词/技能决定
          ┌────────────┴─────────────┐
          ▼                          ▼
   planner 角色               executor 角色
   读 DAG 状态、算 ready、        执行一个 WorkItem：
   启停执行 Worker、            上下文/工具/模型/技能 → 结果/产物/证据
   请求状态迁移、推进、升级
          │
          ▼  动作经外部化载体（连接器 + 技能 + 人设）
   workitems 连接器（WorkItem/Relation/Event）
   acp 控制面（CreateSession/Prompt/Cancel/Close）
```

**三条边界不能越**：

1. **planner 不自己验收**：`verify → closed` 只由老板/验收人（或评估 + 人终审）决定。
2. **planner 不绕过 BFA 规则**：业务状态迁移走 `workitems` 连接器（`expectedVersion` CAS）或 BFA Action（`ActionAttemptID`）。
3. **planner 不管进程**：启停 Worker = 调 ACP 控制面（CreateSession/Prompt/Cancel/Close）；进程监督仍归 acp-bridge。

### 0.3 四条护栏（planner 自协调要成立）

| # | 护栏 | 做法 |
|---|---|---|
| 1 | **单活跃 planner** | 一个 root WorkItem 只允许一个 planner 会话：root WorkItem 认领（`assigneeId`/CAS）或复用 planner 会话；双写者由 CAS/幂等挡住 |
| 2 | **可恢复** | planner **不依赖内存状态**：DAG 状态全在 workitem-service（WorkItem + relations），planner 会话挂了，新会话读库即可继续 |
| 3 | **动作幂等** | 建节点 `Idempotency-Key = dagId/rootId:nodeKey`；启动 Worker 幂等键 `workItemId:attempt`；改状态必带 `expectedVersion`；ACP 消息 `Idempotency-Key` / `X-ACP-Message-Id` |
| 4 | **唤醒机制** | 平台保留**薄「进度触发器」**（不决策）：WorkItem 变化 / ACP run 终态 / 升级事件到达 → `session/prompt` 唤醒 planner；没有触发器时 planner 可轮询 `cm workitems`（成本高，不推荐） |

---

## 1. 一个 Worker，两种角色（不是两个 Worker 类型）

| 维度 | planner 角色 | executor 角色 |
|---|---|---|
| 底层实现 | **同一套**：ACP Session + acp-bridge + ksxc + Worker Kit + Agent Adapter | **同一套** |
| 角色切换 | `session/prompt` 的角色提示词 + 技能（`workitem-plan` / `plan-orchestrate`） | `session/prompt` 的角色提示词 + 技能（`workitem-execute`） |
| 输入 | root WorkItem + 进度事件 / 升级问题 | 一个 WorkItem（`wki_`）+ contextNeeds |
| 输出 | DAG（WorkItem+relations）、启停执行 Worker、状态迁移请求、升级答复 | 结果 + 产物 + 证据；升级请求 |
| 不做 | 不执行 WorkItem、不验收 | 不拆任务、不启停其他 Worker、不改 DAG |

> `workerRole` 不再是「两种 Worker 实体」的分类，只是本次调用/会话挂的**角色 profile**（提示词 + 技能 + 可用连接器权限）。同一镜像、同一模板、同一 `runtimeKind=kscc`、同一 `acp-bridge`。

**实现上**：

- 角色 profile 放在 `definitionAsset` / 配置里（`role: planner` / `role: executor`），随 `session/prompt` 的 `params.clawmate.role` 下发；或在 WorkItem / root 的 `attributes` 里声明；
- planner 的「可用工具」= `workitems` 连接器 + ACP 控制连接器（`acp_session_create` / `acp_run_prompt` / `acp_run_cancel` / `acp_session_close`，可复用/扩展 `cm delegate`）；
- executor 的「可用工具」= `workitems`（读/事件/证据）+ 业务连接器（knowledge/ontology/rd-delivery 等）+ 模型。

---

## 2. DAG 不单独存取

| DAG 元素 | 落点（现网） | 说明 |
|---|---|---|
| 根（需求） | **root WorkItem**（`wki_root`，`issueType=requirement`） | 需求入口；老板验收对象 |
| 节点 | **WorkItem**（`wki_...`，1:1） | 每个节点就是一个 WorkItem；`nodeKey` 仅在建卡幂等键/事件 payload 里出现 |
| 边（依赖） | `Relation(source=前驱, target=后继, relationType="blocks")` | 已有同项目校验 + `blocks` 成环检测（`service.go:330-340`） |
| 层次 | `Relation(..., relationType="parent")` | 需求 → 子需求/任务 |
| DAG 状态 | `f(root WorkItem, 子节点 businessStatus, relations)` 派生 | 不落表、不需要 plan artifact 存储 |
| 可视化 | 读 `workitem_list` + `relation_list`（workitem-service）直接画图 | 看板按 `blocks` 画 DAG、按 `businessStatus` 上色 |
| 审计 | `workitem_events`（创建/关系/状态/升级） | 已 append-only |

**`dagId` 可以不要**：直接用 `rootWorkItemId` 当 DAG 身份；若外部要引用，用 `rootWorkItemId` 即可。

---

## 3. planner 的控制面（合理，但要受控）

### 3.1 planner 控制动作表

| 控制动作 | 做什么 | 通道 | 守卫 / 幂等 |
|---|---|---|---|
| **建 DAG** | 建节点 WorkItem + `blocks`/`parent` 关系 | `workitems` 连接器（`cm workitems workitem_create` / `relation_add`） | `Idempotency-Key`；建边前 `relation_list` 去重；建完关系后成环检查由服务端守 |
| **算 ready** | 读 `workitem_list` + `relation_list`：`open` 且所有 `blocks` 前驱 `closed` | `workitems` 连接器 | 只读 |
| **启执行 Worker** | `open → fixing`（CAS 认领）→ ACP CreateSession(复用) + prompts(WorkItem, contextNeeds) | `workitems` + **ACP 控制连接器** | 幂等 `workItemId:attempt`；并发 ≤ `maxParallel`；认领失败不启 |
| **停执行 Worker** | `acp_run_cancel` / `session_cancel` / `session_close` | ACP 控制连接器 | 记 reason；受影响的 WorkItem 置 `deferred` 或重试 |
| **状态迁移** | `fixing → verify`（执行完成）、`fixing → open`（重试）、`fixing → deferred` | `workitems` 连接器 / BFA Action | 合法迁移；`verify → closed` **不归 planner**（老板/验收） |
| **DAG 推进** | 收到 `closed` → 算下一层 ready → 再启 Worker | `workitems` + ACP 控制连接器 | 层内并行、层间 `blocks` 约束 |
| **失败/重试/超时** | run failed → retry（`attempt<max`）或 `deferred`；超时回收 | `workitems` + ACP | 记 `attempt`、事件 |
| **升级答复（L1）** | 读升级问题 + 节点上下文，给出裁决或转 L2 | `workitems` 事件 + 答复回传（ACP `session/request_input` 回发） | 逐层、`maxHops`、超时 |
| **转 L2** | 向需求人/老板发澄清卡片 | 澄清卡片 / `run-notices` 通道 | 必须说明原因；答复落 `workitem_events` |

### 3.2 不能交给 planner 的（平台/人兜底）

| 事 | 归谁 | 原因 |
|---|---|---|
| `verify → closed`（验收） | **老板 / 验收人**（可叠加评估服务） | 「只关注产出物是否符合要求」——验收权归老板 |
| 业务规则校验（何时允许关闭、动作前置） | **BFA** | workitem-service 设计：业务规则归 BFA；planner 只能调其 Action |
| 进程监督 / 续跑 / 重连 | **acp-bridge**（supervisor/spool/liveness） | planner 只调 ACP 控制接口 |
| 并发配额 / 沙箱容量 | **acp-gateway + runtime-conductor** | planner 只声明 `maxParallel`，硬上限由平台兜底 |
| 双 planner 防护 | **workitem-service CAS / lease** | 防止两个 planner 同时启同一节点 |

### 3.3 风险与缓解

| 风险 | 缓解 |
|---|---|
| planner 会话挂了/卡死 | 状态全在 workitem-service → 进度触发器（或看门狗）新建/复用 planner 会话，从 DAG 状态继续；动作幂等不重复 |
| 两个 planner 同时跑 | 单活跃 planner：root WorkItem 认领 CAS（或复用同一 planner 会话 generation 校验）；认领失败一方退出 |
| planner 启太多 Worker | `maxParallel`（DAG/项目级）+ ACP gateway 容量硬上限；超出时只认领不启动 |
| planner 权限过大 | 只给两类连接器权限：`workitems`（只限本 root 子树）+ ACP 控制面（只限本 DAG 的 WorkItem）；全部动作落 `workitem_events` |
| planner 把 planner 角色当 executor 用 | 角色 profile 分离 + 技能/人设约束；验收/执行由不同 role 的会话承担 |

### 3.4 调用通道统一规则（回答「为什么有时直连、有时 cm」）

**没有「有时直连、有时 cm」——按调用方所在平面一刀切**：

| 调用方 | 被调方 | 通道 | 鉴权 |
|---|---|---|---|
| **沙箱内 Worker**（planner / executor，ksxc） | workitem-service / context-service / knowledge / ontology / BFA Action / ACP 控制面 | **一律 `cm <provider> <tool>` → 连接器 → Higress** | runtime token / delegation token（Higress ext-auth 注入身份） |
| **沙箱内 Worker** | 模型 | **Higress**（ksxc provider 配置 `KSCC_CONSOLE_BASE_URL`） | runtime token |
| **沙箱内 Worker** | 产物上传 | **bridge → acp-gateway → asset-service**（Worker 不直接调 asset） | bridge token + generation |
| **沙箱内 Worker** | 上下文装配 | **Worker 自己经 `cm context` 连接器调 CS**（startup / per_turn / on_demand 都由 Worker Kit / agent 发起）；acp-gateway 不装配上下文，只做会话/消息面 | runtime token / delegation（Higress ext-auth） |
| **平台服务**（acp-gateway / BFA / 进度触发器 / bootstrap） | context-service / workitem-service / asset-service / runtime-conductor | **集群内直连 internal HTTP**（服务间调用，不是 Worker） | internal token / X-Internal-Token |
| bridge | acp-gateway / runtime-conductor | 直连（消息面 / 控制面） | bridge token + generation / runtime token |

**两句话记住**：

1. **沙箱里不存在「直连内部服务」的通道**：Worker 所见只有 `cm` + 模型两扇门（再加 bridge 的消息面），全部经 Higress。
2. 文档里出现的「平台侧调 CS / 平台侧 PATCH workitem」——那是 **BFA / 触发器** 等服务间调用；**acp-gateway 不装配上下文**（只做会话/消息/产物），Worker 侧写同一个动作一律写 `cm ...`（`cm workitems workitem_update` / `cm context context_assemble`）。

> 为什么不让沙箱直连：沙箱不能持 internal token；Higress ext-auth 是统一身份注入 + 审计口；多 agent（ksxc / claude-code-acp / opencode）共享同一套凭据与调用面。

### 3.5 `cm` 怎么进入 ksxc（落地清单）

**现状**：`cm`（`runtime/cmcli`，Go）**只编进 hermes 镜像**（`runtime/hermes/Dockerfile.ks_clawmate_cubesandbox` 的 `cmcli-builder` stage → `/usr/local/bin/cm`）；`runtime/kscc/Dockerfile` **没有** `cm`；`kscc.yaml` 也**没有** `CM_TOOL_PLAN` / `KS_CLAWMATE_STATE_DIR` 等 env；ksxc 沙箱**没有** hermes 的 delegation broker。

**要做的 5 件事**：

| # | 事 | 具体 | 依据 |
|---|---|---|---|
| 1 | **镜像加 `cm`** | `runtime/kscc/Dockerfile` 增加 `cmcli-builder` stage（照抄 hermes）：`COPY libs/contracts/go ./libs/contracts/go` + `COPY runtime/cmcli ./runtime/cmcli` → `CGO_ENABLED=0 GOOS=linux GOARCH=${TARGETARCH} go build -ldflags "-s -w" -o /out/cm ./cmd/cm` → `COPY --from=cmcli-builder /out/cm /usr/local/bin/cm` → `RUN /usr/local/bin/cm --help` 校验 | `runtime/hermes/Dockerfile.ks_clawmate_cubesandbox:41-56` |
| 2 | **runtime spec 补 env** | `services/runtime-conductor/config/runtimes/kscc.yaml` 补：`CM_TOOL_PLAN=/opt/data/.clawmate/tool-plan.json`；`KS_CLAWMATE_STATE_DIR=/opt/data/.clawmate`；`KS_CLAWMATE_SKILLS_DIR=/home/node/.ksxc/skills`；`KS_CLAWMATE_RUNTIME_KIND=kscc`；`KS_CLAWMATE_RUNTIME_BOOTSTRAP=/opt/data/.clawmate/runtime-bootstrap.json`；`KS_CLAWMATE_RUNTIME_GATEWAY_URL=<Higress 网关根>`；`KS_CLAWMATE_ACP_GATEWAY_URL=<Higress 的 acp 控制路由>`；`KS_CLAWMATE_SESSION_BROKER_SOCKET=/opt/data/.clawmate/session-broker.sock`；per-session：`KS_CLAWMATE_USER_ID`、`HERMES_SESSION_KEY`（或给 cm 加 `KS_CLAWMATE_SESSION_KEY` 回退） | `runtime/cmcli/internal/config/config.go:33-55`、`:115-120`；`runtime/cmcli/internal/app/app.go:257,665` |
| 3 | **写 `tool-plan.json`** | Worker Kit bootstrap 把 definitionAsset 的 `ToolPlanDocument` 写到 `CM_TOOL_PLAN` 路径（对齐 hermes `agent_definition.py` 写 `/opt/data/.hermes/.clawmate/tool-plan.json`）；每会话/更新覆盖写。`cm` 读它渲染 `cm providers` / `cm <provider> <tool>`；服务端点都是 Higress `/mcp-servers/<name>` | `runtime/cmcli/internal/app/app.go:983,1170`；`agent_definition.py:60,691-696` |
| 4 | **补 delegation broker（关键缺口）** | `cm` 调 `access.type=delegated_identity` 的连接器（如 `workitems`）时要 **delegation token**：读 `KS_CLAWMATE_SESSION_BROKER_SOCKET`（默认 `/opt/data/.hermes/.clawmate/session-broker.sock`），发 `{"action":"delegation","sessionKey":..}`；还依赖 `HERMES_SESSION_KEY` env。hermes 里 broker 是插件进程内线程（`delegation_broker.py`），**ksxc 没有** → Worker Kit 需提供一个**最小 session-broker**（Unix socket 服务）：绑定本会话 actor（userId 来自 prompt/WorkItem）→ POST `{userId}` 到 `KS_CLAWMATE_DELEGATION_ISSUER_URL`（或 `<gateway>/rt/account/delegation-token`，`Authorization: Bearer <runtime token>`）→ 返回 `{ok, token, expiresAt, userId, tenantId, workspaceId}`（带缓存） | `runtime/cmcli/internal/app/app.go:255-283`；`runtime/hermes/plugins/platforms/ks_clawmate/delegation_broker.py:93-158` |
| 5 | **会话上下文文件** | `cm` 的 `ContextPath()` 读 `CM_CONTEXT_FILE` 或 session-key-contexts 目录；Worker Kit 启动/每次 prompt 时写会话上下文（sessionKey、userId、tenant/workspace、conversationId），供 `cm` 与 broker 共用 | `runtime/cmcli/internal/config/config.go:115-120`；`adapter.py:463-497` |

**两种 delegation 方案（选一）**：

- **方案 A（推荐）**：Worker Kit 内置 **session-broker**（上面的 #4），与 hermes 协议一致；`cm` 无需改。
- **方案 B（最小改动）**：平台在 `session/prompt` 时下发短 TTL delegation token（env 或文件），并给 `cm` 加一个 `KS_CLAWMATE_DELEGATION_TOKEN` 直读回退（改 `requestDelegationToken` 一处）；省 broker，但 token 刷新/多用户切换要平台管。

**actor 绑定**：`cm` 的 delegation token 需要一个 `userId`——planner 用**需求提出人**，executor 用**需求提出人/项目 owner**（同一 root 下一致）；系统动作（调度器认领等非人动作）如需可单独用 service 身份（避免伪造用户身份）。

**调用链（cm 在 ksxc 里）**：

```
ksxc 内 shell/cm
  └─ cm workitems workitem_list --json '{}'
       ├─ 读 CM_TOOL_PLAN → ToolPlan（server endpoint = Higress /mcp-servers/workitems）
       ├─ 取凭证：runtime token（X-Runtime-Token）或 delegation token（Authorization: Bearer）
       │     └─ delegation token ← Unix socket session-broker ← POST /rt/account/delegation-token（Bearer runtime token）
       └─ HTTP → Higress ext-auth（校验/注入身份）→ workitem-service
```

---

## 4. 状态机（v7 更新）

### 4.1 M1 WorkItem 业务状态（`businessStatus`）

```mermaid
stateDiagram-v2
    state "draft 草稿" as draft
    state "open 可执行" as open
    state "fixing 执行中" as fixing
    state "verify 待验收" as verify
    state "deferred 挂起/暂缓" as deferred
    state "closed 已关闭" as closed

    [*] --> draft
    draft --> open: planner 建卡即发布
    open --> fixing: planner 认领（CAS）+ 启 Worker
    fixing --> verify: executor 完成 + 产物/证据
    fixing --> open: planner 判定重试（attempt+1）
    fixing --> deferred: planner 判定超限/阻塞/挂起
    verify --> closed: 老板验收通过（或评估+人）
    verify --> open: 老板驳回（返工）
    open --> deferred: 暂缓
    deferred --> open: 恢复
    closed --> [*]
```

**谁触发（v7 变化）**：`open→fixing`、`fixing→verify`、`fixing→open`、`fixing→deferred` 由 **planner** 请求（经 `workitems` 连接器/BFA Action）；`verify→closed` 由**老板**；executor 只提交结果/产物/证据。

### 4.2 M2 DAG 节点执行态（planner/调度派生）

```mermaid
stateDiagram-v2
    state "blocked 阻塞" as blocked
    state "ready 就绪" as ready
    state "running 执行中" as running
    state "waiting_input 等答复" as waiting_input
    state "verifying 待验收" as verifying
    state "done 已完成" as done
    state "failed 失败" as failed

    [*] --> blocked
    blocked --> ready: 前驱 blocks 全 closed 且 status=open
    ready --> running: planner 认领（open→fixing）+ 启 Worker
    running --> waiting_input: 升级（ACP run waiting_input）
    waiting_input --> running: planner 答复 / 老板答复 → resume
    running --> verifying: executor 提交（fixing→verify）
    verifying --> done: 老板验收（verify→closed）
    verifying --> ready: 驳回（verify→open）
    running --> failed: run failed / 超时
    failed --> ready: planner 重试
    failed --> blocked: planner 挂起（deferred）
```

### 4.3 M3 DAG 状态（派生，不落库）

```mermaid
stateDiagram-v2
    state "planning 规划中" as planning
    state "planned 已落库" as planned
    state "executing 执行中" as executing
    state "revising 修订中" as revising
    state "completed 完成" as completed
    state "aborted 中止" as aborted

    [*] --> planning
    planning --> planned: 子 WorkItem + relations 已建
    planned --> executing: 首个节点 open→fixing
    executing --> revising: planner 调整节点/改边（新节点建卡）
    revising --> executing: 调整完成
    executing --> completed: 全部子节点 closed 且 root verify→closed
    executing --> aborted: 老板取消
    planning --> aborted: 规划失败
    completed --> [*]
    aborted --> [*]
```

**派生定义**：`M3 = f(rootWorkItem.businessStatus, nodes[].businessStatus, relations)`；无需单独的状态字段。

### 4.4 M4 / M5 ACP 状态（沿用）

- Session 6 态，Run 8 态 + `waiting_input` 🆕（见 v6 §6）；桥负责进程与至少一次投递。

### 4.5 M6 升级状态（L1 = planner 本身）

```mermaid
stateDiagram-v2
    state "idle 正常执行" as idle
    state "raised 已发起升级" as raised
    state "routing_l1 问 planner" as routing_l1
    state "routing_l2 问需求人/老板" as routing_l2
    state "answered 已答复" as answered
    state "resumed 已恢复执行" as resumed
    state "timed_out 超时" as timed_out

    [*] --> idle
    idle --> raised: executor 遇到无法决策的环节
    raised --> routing_l1: 先问 planner
    routing_l1 --> answered: planner 裁决（答复 / 调 attributes / 调整 DAG）
    routing_l1 --> routing_l2: planner 判定需老板决定
    routing_l2 --> answered: 老板答复（澄清卡片）
    answered --> resumed: 写 workitem 事件 + 答复回 Worker
    resumed --> idle: ACP run waiting_input→running
    routing_l1 --> timed_out: planner 超时
    routing_l2 --> timed_out: 老板超时
    timed_out --> [*]: 挂起 deferred（不阻塞并行节点）
```

---

## 5. 参与的组件（v7）

| 组件 | 角色 | 拥有状态 | 备注 |
|---|---|---|---|
| **需求人 / 老板** | 提需求、验收产出物、答 L2 | — | 只在 `verify→closed` 与 L2 介入 |
| **planner（Worker 的 role）** | 拆 DAG、算 ready、启停 executor、请求状态迁移、DAG 推进、L1 | ACP 会话/Run | 与 executor **同一实现**；动作经连接器 |
| **executor（Worker 的 role）** | 执行一个 WorkItem：装配 + 运行 + 产物 + 证据 + 升级请求 | ACP 会话/Run | **ksxc**；不启停其他 Worker |
| **acp-gateway + acp-bridge** | Worker 生命周期；Session/Run/Binding；消息面；权限；产物；SSE；RunLedger | M4/M5/M7 | planner 的「启停 Worker」就是调它 |
| **workitem-service** | WorkItem / Relation(`blocks`/`parent`) / Event | M1 | DAG 的**唯一事实源**（无独立 DAG 存储） |
| **BFA**（rd 体系） | 业务规则 / 状态迁移守卫 / 验收留痕 | 迁移规则 | planner 调 Action，不绕过 |
| **context-service** | 项目级上下文装配（`assemble` → 引用式） | M8 装配台账 | 只做项目级源 + message（+ definition 模式 workitem） |
| **asset-service** | 产物 / definitionAsset | M7 产物 | producer=bridge→ACP→AS |
| **Higress** | 模型 / 工具（`cm`）/ 平台服务统一出口 | — | runtime token ext-auth |
| **进度触发器（🆕 薄）** | 把 WorkItem 变化 / ACP run 终态 / 升级事件转成 `session/prompt` 唤醒 planner | — | **不决策**；可先由 router-service/scheduler-service 承担，或 planner 轮询兜底 |

> 没有独立「决策 Worker 服务」，也没有独立「调度器决策层」：planner 就是带 planner 角色的 Worker；调度=planner 的一个控制轮次；进度触发器只负责「叫醒」。

---

## 6. 整体工作时序（planner 自协调）

```mermaid
sequenceDiagram
    autonumber
    participant BOSS as "需求人 / 老板"
    participant PL as "planner（Worker role=planner, 沙箱）"
    participant WI as "workitem-service"
    participant TR as "进度触发器（薄）"
    participant ACP as "acp-gateway + bridge"
    participant EX as "executor（Worker role=executor, ksxc）"
    participant CS as "context-service"
    participant HG as "Higress（cm 连接器 / 模型）"
    participant AS as "asset-service"

    BOSS->>PL: 提需求（root WorkItem）
    Note over PL,CS: 沙箱侧一律 cm → Higress（不直连内部服务）
    PL->>HG: cm context context_assemble（per_turn, scope, message=需求）
    HG->>CS: /mcp-servers/context → assemble（ext-auth 注入身份）
    CS-->>HG: ContextAssembly（项目级 + message）
    HG-->>PL: 上下文
    PL->>HG: 模型规划 DAG
    HG-->>PL: DAG JSON（nodes + blocks edges + contextNeeds）
    PL->>HG: cm workitems workitem_create × N + relation_add（blocks/parent）
    HG->>WI: WorkItem + Relations（1:1；幂等 rootId:nodeKey）
    Note over PL,WI: planner 控制循环
    PL->>HG: cm workitems workitem_list + relation_list（算 ready）
    HG->>WI: 读 WorkItem + relations
    HG-->>PL: ready 集
    PL->>HG: cm acp acp_session_create（先申请容量/admission）
    HG-->>PL: sessionId（占槽）
    PL->>HG: cm workitems workitem_update（open→fixing, expectedVersion CAS）
    HG->>WI: 认领节点
    PL->>HG: cm acp acp_run_prompt（sessionId, workItemId, contextNeeds）
    HG->>ACP: 启 Worker（Prompt）
    ACP->>EX: session/prompt（workItemId/planVersion/attempt/contextNeeds）
    EX->>HG: cm context context_assemble（per_turn, scope.workItemId, workItem）
    HG->>CS: /mcp-servers/context → assemble（ext-auth）
    CS-->>HG: ContextAssembly（项目级段 + message + 引用）
    HG-->>EX: 上下文 → ContextKit 物化
    EX->>HG: cm context context_delivery_get（on_demand 取正文）
    HG->>CS: context deliveries（410 则重装）
    CS-->>HG: 载荷
    HG-->>EX: 正文
    EX->>HG: cm knowledge / cm 业务工具 / 模型（Higress）
    EX->>ACP: 产物（bridge POST artifacts）
    ACP->>AS: asset publish（asset-service）
    EX->>HG: cm workitems workitem_update（fixing→verify + 证据）
    HG->>WI: 状态/事件
    EX-->>ACP: session/update + 结果
    ACP-->>TR: run 终态事件
    TR->>PL: 唤醒（session/prompt：node 已 verify）
    PL->>HG: cm workitems workitem_list（读 ready / closed）
    HG->>WI: 查询
    alt 老板验收
        BOSS->>WI: verify→closed（验收产出物）
        WI-->>TR: 节点 closed 事件
        TR->>PL: 唤醒（下一层 ready）
        PL->>HG: cm acp acp_run_prompt（下一层 Worker, 并行 ≤ maxParallel）
    else 驳回
        BOSS->>WI: verify→open
        WI-->>TR: 事件
        TR->>PL: 唤醒（重派）
    end
    Note over PL,WI: 全部子节点 closed → 根需求 verify → closed（老板验收最终产出物）
```

**并发**：planner 一次控制轮次内按 `ready` 集顺序启多个 Worker（≤ `maxParallel`），由 ACP 会话各自隔离；某节点 `waiting_input` 时 planner 继续启其他 ready 节点。

---

## 7. 升级时序（executor → planner → 老板）

```mermaid
sequenceDiagram
    autonumber
    participant EX as "executor（L0, 沙箱）"
    participant HG as "Higress（cm 连接器 / 模型）"
    participant CS as "context / 知识 / 本体"
    participant ACP as "acp-gateway"
    participant PL as "planner（L1, 沙箱）"
    participant BOSS as "老板（L2）"
    participant WI as "workitem-service"

    EX->>HG: cm context_delivery_get / cm knowledge / cm ontology / 历史事件
    HG->>CS: 查询（经 ext-auth）
    CS-->>HG: 信息
    HG-->>EX: 仍无法决定
    EX->>ACP: session/request_input（question + options）
    ACP-->>PL: 事件（升级问题 + WorkItem 上下文）
    PL->>HG: cm workitems event_append（escalation.raised）
    HG->>WI: 事件 + run waiting_input
    PL->>HG: cm context context_assemble（per_turn, 含升级历史）
    alt planner 可裁决
        PL->>HG: cm workitems event_append（escalation.answered）
        PL-->>ACP: 答复 / 调整节点 attributes → resume
        ACP-->>EX: 答复 → 继续执行
    else 需老板决定
        PL-->>BOSS: 澄清卡片（问题 + 选项 + 背景）
        BOSS-->>PL: 答复
        PL->>HG: cm workitems event_append（escalation.answered, level=L2）
        HG->>WI: 事件
        PL-->>ACP: 答复 → resume
        ACP-->>EX: 继续执行
    else 超时
        PL->>HG: cm workitems workitem_update（fixing→deferred）
        HG->>WI: 状态
    end
```

---

## 8. 与 v6 的差异

| 项 | v6 | v7 |
|---|---|---|
| Worker 种类 | 决策 Worker / 执行 Worker（两类实体） | **一个 Worker 实现 + role（planner/executor）**，提示词/技能区分 |
| DAG 存储 | `dagId` + plan artifact + 计划状态 | **不另存**：DAG = WorkItem + relations 视图；`dagId` 可省（用 `rootWorkItemId`） |
| 调度决策 | 独立调度器 WorkItem Dispatcher | **planner 自己**（读库→算 ready→启停→迁移→推进）；平台只留薄「进度触发器」 |
| 状态迁移触发者 | 调度器 / 执行 Worker | **planner 请求**（`open→fixing`/`fixing→verify`/重试/挂起）；`verify→closed` 仍归老板 |
| 执行 Worker 启停 | 调度器调 ACP | **planner 经 ACP 控制连接器调**（`cm acp` / 复用扩展 `cm delegate`） |
| 护栏 | 未单列 | **单活跃 planner / 可恢复 / 动作幂等 / 进度唤醒**（§0.3） |

---

## 9. 待确认

1. **planner 与 executor 的角色 profile 怎么下发**：`session/prompt.params.clawmate.role` + 技能（`workitem-plan` / `workitem-execute`），还是 definitionAsset 里声明 `roles`？
2. **ACP 控制连接器**：新增 `acp` 连接器（`acp_session_create` / `acp_run_prompt` / `acp_run_cancel` / `acp_session_close`），还是扩展现有 `cm delegate`（`cm delegate coding-agent` + `cancel`）？
3. **单活跃 planner**：root WorkItem 的 `assigneeId` 认领 CAS，还是 planner 会话复用（同 root 只复用同一 session）？planner 挂了由谁重建会话（进度触发器 / 看门狗）？
4. **进度触发器归属**：`router-service` / `scheduler-service` / workitem-service 发事件后由谁转 `session/prompt`？本期是否先用 planner 轮询兜底（`cm workitems workitem_list`）？
5. **`open→fixing` / `fixing→verify` 的迁移通道**：Worker 经 `cm workitems workitem_update`（连接器，`expectedVersion` CAS），还是 BFA Action 连接器（`ActionAttemptID`）？
6. **planner 的权限范围**：`workitems` 写权限是否只限本 root 子树（按 root WorkItem 的 `parent` 关系 / attributes 校验）；`acp` 控制面是否只限本 DAG 的 WorkItem？
7. **升级 L1 = planner 的会话**：复用原 planner 会话（同 DAG），还是开一个子会话？升级时 planner 自己也要 `assemble` 上下文。
8. **`waiting_input` 进 ACP Run 状态机**（与 `session/request_input` 一起做），还是暂用 `waiting_permission` 承载。
9. **老板验收主体**：仅人工 / 评估服务自动 + 人工终审 / 可配？`verify→closed` 是否要求全部子节点 closed + 产出物汇总？
10. **DAG 可视化**：直接读 `workitem_list` + `relation_list` 渲染（按 `blocks` 布局）；`nodeKey`/`contextNeeds` 是否放 WorkItem `attributes`（需 Ontology schema 允许）？
