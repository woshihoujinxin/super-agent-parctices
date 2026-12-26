# Worker 工作体系 v9：任务并行度与容量控制

> 日期：2026-12-24
> 状态：**设计稿（待评审）**
> 迭代自 [2026-12-24-worker-v8-a2a-and-completion-design-zh.md](2026-12-24-worker-v8-a2a-and-completion-design-zh.md)（v8：planner/worker 通信、A2A、完成感知）
> **完整方案（v11，补齐全部缺口）**：[2026-12-24-worker-v11-complete-design-zh.md](2026-12-24-worker-v11-complete-design-zh.md)
> **状态归属订正（v11 §5.1/§10）**：`businessStatus` 全归 BFA；worker 只写 `meta.execution`；本文 M2 图里 `提交（fixing→verify）` 已改为 `validating（BFA 验证）→ verifying`。
>
> **本文回答**：任务并行度怎么控——有哪些维度、谁来控（软/硬）、状态怎么流转、容量不够怎么办、参数默认值、监控。

---

## 0. 一页结论

1. **并行度是多层嵌套的，不是只有一个 `maxParallel`**：
   `有效并行度 = min(DAG 内剩余并发, Project 配额, Tenant 配额, Agent/runtimeKind 配额, 模型/工具配额, 全局安全阀)`。
2. **软控在 planner，硬控在平台**：
   - planner 负责「按 DAG 的 `maxParallel` 选 ready 节点、先申请容量再启 worker」；
   - 硬闸在 **acp-gateway admission**（按 tenant / project / agent / runtimeKind 计活跃 worker 数）+ **runtime-conductor 沙箱配额** + **模型/工具侧限流**；超限直接拒绝（429）并给 `retryAfterMs`，planner 不硬闯。
3. **容量不够的状态**：M2 节点态新增 `admission_pending`（逻辑 ready，但等容量）；WorkItem 仍是 `open`（不提前 `fixing`，避免占坑）。
4. **特殊点**：
   - 同节点**单活跃**由 workitem-service `expectedVersion` CAS（`open→fixing`）硬保证；
   - `waiting_input`（等升级答复）的 worker **仍占一个并发槽**（会话/沙箱在跑），但**不阻塞其他节点**；长等待可配 `waitingTimeout` 转 `deferred` 释放槽；
   - 并行 worker 需要**多个 ACP Session**（同会话 run 串行）；会话可跨 WorkItem 复用（省启动），但并发必须独立 session。
5. **容量释放即唤醒**：run 终态 / session 关闭 → admission 计数减 → 唤醒 planner（合入已有服务的 post-commit 钩子，见 v8）→ 从 `admission_pending` 取下一个。

---

## 1. 并行度维度与归属

| 层级 | 维度/参数 | 默认建议 | 谁控 | 软/硬 | 怎么生效 |
|---|---|---|---|---|---|
| **DAG** | `dag.maxParallel`（在 DAG JSON / root WorkItem `attributes`） | 4（1..16） | **planner** | 软（planner 自守） | planner 每轮只启 ≤ 剩余额度 的 ready 节点 |
| **节点** | 同 WorkItem 同时只允许 1 个活跃 run | 1 | **workitem-service** | **硬** | CAS `open→fixing`（`expectedVersion`）；失败者不启 worker |
| **项目** | `project.maxConcurrentWorkers` | 8 | **acp-gateway admission** | **硬** | 创建 worker 会话/run 时计数，超限 429 |
| **租户** | `tenant.maxConcurrentWorkers` | 32 | **acp-gateway admission** | **硬** | 同上（跨项目合计） |
| **Agent / runtimeKind** | `agent.maxConcurrentWorkers`（按 `agentId` 或 `runtimeKind=kscc`） | 4 | **acp-gateway + runtime-conductor** | **硬** | 同上 + 沙箱池配额 |
| **模型** | 模型并发 / token 配额 | 平台现值 | **model-service / Higress** | **硬** | 429/限流由模型网关返回 |
| **工具** | 连接器/工具并发 | 按 provider | **Higress / 连接器** | **硬** | 限流错误 → worker 记录、planner 可重试 |
| **全局** | `global.maxConcurrentWorkers`（安全阀） | 64 | **acp-gateway** | **硬** | 同上 |

> **为什么硬闸放 acp-gateway**：它是所有 Worker 会话的创建入口（`CreateSession`/`Prompt`），活跃计数准确且原子（DB/内存计数 + 行锁），不需要新服务；`runtime-conductor` 的沙箱配额继续兜底层（池满）。

---

## 2. 状态流转更新（M2 增加 `admission_pending`）

```mermaid
stateDiagram-v2
    state "blocked 阻塞" as blocked
    state "ready 就绪" as ready
    state "admission_pending 等容量" as admission_pending
    state "running 执行中" as running
    state "waiting_input 等答复" as waiting_input
    state "verifying 待验收" as verifying
    state "done 已完成" as done
    state "failed 失败" as failed

    [*] --> blocked
    blocked --> ready: 前驱 blocks 全 closed 且 businessStatus=open
    ready --> running: 有额度 → planner 认领（CAS）+ 启 worker
    ready --> admission_pending: DAG 满 / 平台配额满
    admission_pending --> running: 容量释放 + 唤醒 planner → 认领 + 启 worker
    running --> waiting_input: 升级（ACP run waiting_input）
    waiting_input --> running: 答复 → resume
    running --> verifying: 提交（fixing→verify）
    verifying --> done: 老板验收（verify→closed）
    verifying --> ready: 驳回（verify→open）
    running --> failed: run failed / 超时
    failed --> ready: planner 重试（fixing→open）
    failed --> blocked: planner 挂起（deferred）
```

**映射**：

| M2 态 | WorkItem `businessStatus` | 说明 |
|---|---|---|
| `blocked` | `open`/`draft` | 前驱 `blocks` 未全 `closed` |
| `ready` | `open` | 逻辑就绪、有额度可立即启 |
| `admission_pending` | `open` | **不提前 `fixing`**（不占坑）；等 DAG/平台额度 |
| `running` | `fixing` | CAS 认领成功后 |
| `waiting_input` | `fixing`（或 `deferred`） | 占槽；不阻塞并行节点 |
| `verifying` | `verify` | 等老板验收 |
| `done` | `closed` | 解锁后继 |
| `failed` | `fixing`（重试）或 `deferred`（超限） | 按策略 |

> `admission_pending` 是**派生态**（不落库）：`open` + 前驱已 `closed` + `estimated slots` 不足。planner 每轮重算，不需要额外表。

---

## 3. 容量申请与释放（谁计数、怎么拒、怎么等）

### 3.1 申请顺序（planner 控制轮次内）

```
1. 读 workitem_list + relation_list（幂等） → 算 ready 候选
2. 排序候选：priority(high>medium>low) → created_at(FIFO) → workItemId
3. 本地筛：当前 DAG 活跃 worker 数 < dag.maxParallel
4. 申请容量（硬闸）：cm acp acp_session_create（携带 tenant/workspace/project/agent/runtimeKind）
     ├─ 通过 → 得到 sessionId（占用 1 槽）
     └─ 429 CAPACITY_EXCEEDED { retryAfterMs, scope, current, limit } → 该节点标记 admission_pending，本轮不再试
5. CAS 认领：cm workitems workitem_update（open→fixing, expectedVersion）
     └─ 失败（被别人认领/版本冲突）→ 关闭刚建的 session，释放槽
6. 下发：cm acp acp_run_prompt（sessionId, workItemId, contextNeeds, assemblyRef）
7. 若第 5/6 步失败：回滚（workitem fixing→open）+ 释放槽 + 记事件
```

**两步顺序的理由**：先拿容量（占槽）再 CAS 认领，避免「认领成功但没容量」导致 `fixing` 空转；CAS 失败只是偶发（双 planner/重试），关掉刚建的 session 即可。
**幂等**：session 创建/ prompt 带 `Idempotency-Key = workItemId:attempt`；重复唤醒不会多建槽。

### 3.2 释放（谁减计数）

| 事件 | 释放动作 |
|---|---|
| ACP run 终态（completed/failed/cancelled） | acp-gateway 减该 scope 活跃计数（worker 槽释放） |
| session close / worker 被回收（liveness/heartbeat 失效） | 同上；孤儿会话清理 |
| `waiting_input` 超时 → planner 置 `deferred` 并关闭 worker 会话 | 释放槽（不无限占） |
| 老板取消 / planner 停 worker（`cm acp acp_run_cancel` / `session_close`） | 同上 |
| 认领/下发失败回滚 | 立即释放（同一控制轮次内） |

**释放即唤醒**：计数减 → 触发（合入 workitem-service post-commit 或 acp-gateway run 终态钩子，见 v8 §3.0）→ `session/prompt` 唤醒 planner → 从 `admission_pending` 取下一个。

### 3.3 Admission 拒绝语义（acp-gateway）

```json
// CreateSession（workerRole=worker/planner）超限时
HTTP 429
{
  "ok": false,
  "code": "CAPACITY_EXCEEDED",
  "scope": "project:prj_xxx",
  "current": 8,
  "limit": 8,
  "retryAfterMs": 5000
}
```

- 任何 scope 维度（tenant / project / agent / runtimeKind / global）超限都返回 429，带 `scope` 方便 planner 记录；
- admission 计数维度 = **活跃 run 数**（`dispatching/running/waiting_permission/waiting_input/cancelling` 计占槽；`queued` 不计，等 planner 真正启动才算）或 **活跃 session 数**（推荐按**活跃 run**，因为 session 可复用、一个 session 同一时刻只跑一个 run）；
- 计数实现：DB 聚合（`acp_runs` 按 session→session 的 tenant/workspace/project/agent 维度）或进程内计数器 + 行锁；后者快、重启需重建（从 DB 初始化）。

---

## 4. 调度策略（顺序 / 公平 / 防饿死）

| 规则 | 说明 |
|---|---|
| **优先级** | WorkItem `priority`：high > medium > low；同优先级按 `createdAt` 升序（FIFO） |
| **关键路径（可选增强）** | 下游依赖越多/越长的节点优先（`blocks` 度）——先解除阻塞能最大化整体并行度 |
| **公平** | 多 root/项目共享 Tenant 配额时，按 root 轮转（每轮每 root 最多取 1）或加权（按优先级） |
| **防饿死** | 同一节点等待超过 `starvationBoostMs`（如 10min）→ 临时提一级优先级；或按 age 加权 |
| **并发上限动态** | `dag.maxParallel` 可在 DAG 修订（revising）时调整；平台配额 env/config 热更新（chart values） |
| **背压** | 429 时 planner **不忙重试**：按 `retryAfterMs` 退避；连续 429 ≥N 次 → 记录 `capacity_blocked` 事件；等唤醒/定时再试 |
| **等待不烧 token** | `admission_pending` 时 planner 结束本轮（不轮询）；由容量释放/定时唤醒 |

---

## 5. `waiting_input` 与槽位（容易踩的点）

- worker 升级/澄清（`session/request_input`）时 run 处于 `waiting_input`：**会话仍活着、仍占槽**（沙箱/模型上下文都在**）。
- 规则：
  - `waiting_input` **不阻塞其他 ready 节点**（planner 继续启其他分支）；
  - 但并发槽被占 → 给每节点设 `escalationTimeout`（L1/L2 TTL，见 v6 §5.2）；超时 → planner 置 `deferred` + `acp_run_cancel`/`session_close` → **释放槽**；
  - 若要更激进：`waiting_input` 期间可把会话 **suspend/pause**（runtime-conductor 支持 pause）→ 但恢复成本/状态保持需要评估（v5/v6 已有 pause/resume 条目），**本期先不做**，只做超时释放。

---

## 6. 参数建议（可配项）

| 参数 | 默认 | 归属 |
|---|---|---|
| `dag.maxParallel` | 4（范围 1–16） | DAG JSON / root WorkItem attributes |
| `ACP_MAX_CONCURRENT_WORKERS_TENANT` | 32 | acp-gateway env（chart values，三环境同步） |
| `ACP_MAX_CONCURRENT_WORKERS_PROJECT` | 8 | 同上 |
| `ACP_MAX_CONCURRENT_WORKERS_AGENT` | 4 | 同上 |
| `ACP_MAX_CONCURRENT_WORKERS_GLOBAL` | 64 | 同上 |
| `WORKER_MAX_DURATION` | 30–45 分钟 | ACP run timeout（超时回收槽） |
| `WORKER_MAX_ATTEMPTS` | 3 | planner 重试上限（超限 deferred） |
| `ESCALATION_L1_TIMEOUT` | 5 min | planner 升级 |
| `ESCALATION_L2_TIMEOUT` | 24 h | 老板澄清 |
| `STARVATION_BOOST_MS` | 10 min | 调度提权 |
| 沙箱池配额 | runtime-conductor 现值 | 底池 |

> 参数默认值与现有是否冲突：acp-gateway 已有 `ACP_PERMISSION_TIMEOUT`（10m）、`ACP_HEARTBEAT_TIMEOUT`（60s）等；新增并发 env 走 chart values 三环境同步（`check-values-consistency.mjs`）。

---

## 7. 监控与看板

| 指标 | 说明 |
|---|---|
| `workers_active{scope}` | 当前活跃 worker 数（tenant/project/agent/runtimeKind） |
| `workers_admission_pending` | 等待容量的节点数（看板展示「排队中」） |
| `workers_admission_denied_total` | 429 次数（按 scope，容量告警） |
| `dag_parallel_inflight` | 每 DAG 在跑 worker 数 vs `maxParallel` |
| `worker_queue_wait_ms` | ready → started 的等待时长（直方图） |
| `worker_run_duration_ms` | 执行时长（超时/回收） |
| `worker_timeout_reclaim_total` | run 超时回收槽次数 |
| `escalation_waiting_total` | 等升级答复占槽数/时长 |

**控制台建议**：DAG 视图里节点态加 `admission_pending`（灰色「排队中」）；租户/项目维度展示 `active/limit` 进度条与 429 次数。

---

## 8. 时序：容量满时（parallelism gate）

```mermaid
sequenceDiagram
    autonumber
    participant PL as "planner（ACP 会话）"
    participant HG as "Higress（cm）"
    participant WI as "workitem-service"
    participant ACP as "acp-gateway（admission）"
    participant W as "worker（ACP 会话）"

    PL->>HG: cm workitems workitem_list + relation_list
    HG->>WI: 读状态/关系
    HG-->>PL: ready 候选（A、B、C）
    Note over PL: dag.maxParallel=2；当前已有 1 个在跑 → 只剩 1 个槽
    PL->>HG: cm acp acp_session_create（worker A，project=prj_x）
    HG->>ACP: CreateSession
    ACP-->>HG: 429 CAPACITY_EXCEEDED（project current=8 limit=8 retryAfterMs=5000）
    PL->>PL: A 记 admission_pending（事件 capacity_blocked）；本轮结束
    Note over ACP: worker X 完成 → run 终态 → 释放 1 槽
    ACP-->>PL: 容量释放唤醒（post-commit/run 终态 → session/prompt）
    PL->>HG: cm workitems workitem_update（A: open→fixing CAS）
    HG->>WI: 认领
    PL->>HG: cm acp acp_session_create + acp_run_prompt（worker A）
    HG->>ACP: CreateSession + Prompt
    ACP->>W: session/prompt
```

---

## 9. 与 v7/v8 的衔接 & 待确认

| 项 | 说明 |
|---|---|
| 与 v7 差异 | v7 只提 `maxParallel`（一句）；v9 给出**多层维度 / 硬闸归属 / admission_pending 状态 / 申请-释放流程 / 拒绝语义 / 参数 / 监控** |
| 与 v8 差异 | v8 只讲完成唤醒；v9 明确**释放即唤醒**（run 终态/容量减计数 → 唤醒 planner 取 queued） |
| 硬闸归属 | **待确认**：acp-gateway admission（推荐，所有 session 入口）还是复用 router-service 的 `FixedConcurrency` + `runs:releasable`（已有容量放行门）——若要复用，planner 启 worker 前先过 router 放行门；但 router 现在只管 conversation/acp 执行体，扩展成本需评估 |
| 计数口径 | 待确认：按**活跃 run**（推荐）还是活跃 session；`queued` 是否计入（建议不计，等实际启动才算） |
| `waiting_input` 占槽 | 本期：占槽 + 超时释放；是否需要 suspend 释放槽（后期） |
| 配额来源 | env（chart values）硬编码默认 + 后续接租户/项目配置中心？先 env |

**待确认清单**：

1. 硬闸放 **acp-gateway** 还是复用 **router-service 容量放行门**（哪个改动最小）？
2. 并发默认值（tenant/project/agent/global）与 `dag.maxParallel` 默认值确认。
3. `waiting_input` 期间是否允许 suspend 释放槽（本期先超时释放）。
4. 关键路径提权是否需要（先按 priority + FIFO 即可）。
5. 配额是否需要租户级可配（控制台）还是 env 统一默认。
