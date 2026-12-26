# 任务编排时序：对话 → ACP Planner 拆解 → 工单组件 + DAG → ACP Worker 执行 → 验收

> 组件拓扑与数据落盘位置见 [ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md)（Mermaid 架构图 + 数据流）；Worker Runtime 抽象（仅 ACP driver）见 [WORKER-RUNTIME.md](WORKER-RUNTIME.md)。
>
> 这张时序图与你给的时序图一致的三条主线：**任务编排 / 任务拆解（工单组件 + DAG）/ 执行**。
> 区别只在实现映射：外部平台组件（Higress/context-service/BFA/asset-service/ksxc）替换为本仓库的 Rust 服务；
> Planner 与 Worker 都是 **ACP agent**（默认 `acp:opencode`，经 `acp-gateway → acp-bridge → ACP agent`）；没有本地 LLM/确定性 runtime 或 CLI driver。
> 确定性测试把 `scripts/mock-acp-agent.mjs` 注册为 ACP 适配器（`acp:mock`），仍走真实 gateway/bridge/ACP 链路。
> **工单组件（workitem-service）与 `blocks` 关系构成的 DAG 是显式的一等组件**。

## 1. 主链路时序（已实现并跑通）

```mermaid
sequenceDiagram
    autonumber
    participant BOSS as 需求人 / 老板
    participant IM as im-service :8081
    participant ORCH as agent-orchestrator :8082
    participant WR as ACP RuntimeRegistry（acp:*）
    participant PL as planner ACP agent（opencode / mock）
    participant GW as acp-gateway :8085（planner 通道 + ACP worker driver）
    participant BR as acp-bridge :8086
    participant WI as 工单组件 workitem-service :8087
    participant W as worker ACP agent（acp:opencode / acp:mock）
    participant AS as artifact-service :8084

    Note over BOSS,IM: ① 入口：发消息（单聊 / 群里 @超级助手）
    BOSS->>IM: 发消息
    IM->>IM: 落库消息 + 截取最近 10 条对话历史
    IM-->>BOSS: WebSocket message.created
    IM->>ORCH: POST /api/triggers（AgentTrigger + history）
    ORCH->>GW: POST /api/planner/decide（PlannerRequest）
    GW->>BR: POST /api/acp/runs（role=planner, cwd=planner会话工作区, 拒绝工具权限）
    BR->>PL: ACP session/new + session/prompt（历史 + 当前消息 + 决策规则）
    PL-->>BR: 决策 JSON（reply / confirm / plan: title, acceptance, nodes[key, deps, instruction]...）
    BR-->>GW: AcpRunResponse（output, stop_reason, tool_calls, acp_session_id）
    GW-->>ORCH: PlannerResponse（source=acp:<agent>，校验/重试）
    alt planner 不可用 / 输出非法且重试后仍失败
        ORCH->>IM: 记录 plan.failed，trigger 返回错误（不创建工单；无本地 planner 回退）
    else 闲聊 / 问答 → reply
        ORCH->>IM: POST /internal/agent/events → Agent 直接回复（不建工单/DAG）
    else 信息不足 → confirm
        ORCH->>IM: Confirm 卡片（问题 + 可点击 hints）
    else 任务 → plan（拆解 + 建工单 + 建 DAG）
        ORCH->>ORCH: 归一 key/kind + validate_plan（唯一 key、依赖存在、无环）
        ORCH->>WI: POST /api/workitems/plan（root + N 个 task 节点 + deps）
        WI->>WI: 校验无环；创建 root 工单（验收容器）+ N 个子工单（1:1 DAG 节点）
        WI->>WI: 写 relations：parent（root→子工单）+ blocks（前驱→后继 = DAG 边）
        WI-->>ORCH: WorkItemGraph（root/items/relations/ready_ids，工单号 WO-0001..）
        ORCH->>IM: 推送 Work DAG 卡（根工单号 + 子工单号 + 节点 instruction + 状态）
        Note over WI: 工单与 blocks 关系是任务/依赖的事实源；DAG 由「工单 + relations」推导
    end

    Note over ORCH,W: ② 调度循环：ready = 所有 blocks 前驱工单 done 且自身 idle
    loop 直到所有子工单 done / failed / cancelled
        ORCH->>ORCH: 取 ready 节点（≤ max_parallel），attempt += 1
        ORCH->>WI: POST /api/workitems/{id}/execution {status:running, attempt}
        ORCH->>WR: runtimes.execute(ExecuteRequest{runtime?})（解析 default/hint + fallbacks）
        WR->>GW: POST /api/worker/execute（acp:opencode；x-worker-agent / x-worker-model）
        GW->>GW: 准备 per-root 共享工作区，运行前 SHA-256 快照
        GW->>BR: POST /api/acp/runs（role=worker, cwd=工作区绝对路径, 自动允许权限）
        BR->>W: ACP session/new + session/prompt（任务工单详情 + 契约）
        W->>W: 真实写文件 / 运行命令测试（工具调用流经 ACP session/update）
        W-->>BR: 最终回复（末尾 JSON: summary + checks）
        BR-->>GW: AcpRunResponse（output + tool_calls trace + stop_reason）
        GW->>GW: 运行后快照 diff → artifacts；解析 summary/checks；强制「产物已落盘」检查
        opt 工作区新增/修改 deploy.json（部署节点）
            GW->>GW: 部署监管器：停止旧进程 → spawn(start) → 轮询 health_url/port
            GW->>GW: 结果并入 checks（部署健康检查通过）+ trace[deploy] + output.deployment
        end
        alt runtime 通道失败（不可达 / 超时 / 5xx / 4xx / 非法响应）
            WR->>WR: attempts 记录失败；若配置了下一个已注册 ACP runtime 则重试
            Note over WR: 全部失败时 orchestrator 写 worker.runtime_fallback + trace[runtime.fallback] + usage +fallback
        end
        GW-->>WR: ExecuteResponse（summary/artifacts/checks/trace/deployment，executor=acp-worker:<agent>）
        WR-->>ORCH: RuntimeExecution（response + runtime + attempts）
        ORCH->>AS: POST /api/artifacts（上传产物，得到 SHA-256 下载 URL）
        ORCH->>WI: POST /api/workitems/{id}/execution {status:done, attempt, result_summary, artifacts, checks}
        Note over WI: ready 集合随 blocks 前驱状态自动推进到下一层工单
        ORCH->>IM: 原地更新 Work DAG 卡（节点状态 + 工具 trace）
        alt 节点 checks 失败 / executor 失败且仍有剩余 attempt
            ORCH->>WI: 工单执行态 idle + last_error；退避后重试
        end
    end

    Note over ORCH,IM: ③ 汇总交付 + 验收
    ORCH->>ORCH: 汇总 bundle（同名产物取最新、checks、各工单摘要）
    alt acceptance=auto / rule 且检查全过
        ORCH->>WI: POST /api/roots/{root}/state {root_state:closed, acceptance_state:accepted}
        ORCH->>IM: Delivery 卡（交付物下载链接，已交付）
    else acceptance=human
        ORCH->>WI: POST /api/roots/{root}/state {root_state:verifying, acceptance_state:pending}
        ORCH->>IM: Delivery 卡（待验收：接受交付 / 驳回并返工）
        BOSS->>ORCH: POST /api/agent/actions accept
        ORCH->>WI: root state closed / accepted → IM 更新交付卡
        Note over BOSS,ORCH: 若 reject：重置产物/校验工单及其下游为 idle（POST .../execution {reset:true}），
        Note over BOSS,ORCH: revision_note 带入下一轮 worker prompt，重新执行后再待验收
    end
```

## 2. 工单组件（`workitem-service`）数据与 DAG 推导

| 概念 | 落点 | 说明 |
|------|------|------|
| 根工单 | `WorkItem{kind:"root", code:"WO-0001"}` | 验收容器 + DAG 根；`root_state / acceptance_state / acceptance_by / revision_note` |
| 子工单 | `WorkItem{kind:"task", code:"WO-0002"..}` | 与 DAG 节点 1:1（`node_key`：`collect/draft/...`）；执行态 `idle/running/done/failed/cancelled`、`attempt`、结果摘要、产物、检查 |
| 归属边 | `WorkItemRelation{kind:"parent", from_id:root, to_id:child}` | 表达层级 |
| 依赖边 | `WorkItemRelation{kind:"blocks", from_id:前驱, to_id:后继}` | **DAG 的边**；物化时 Kahn 成环校验；不可变 |
| ready 集合 | `GET /api/roots/{id}/graph → ready_ids` | 自身 `idle` 且所有 `blocks` 前驱 `done` 的子工单 |
| 事件 | `events.jsonl` | `workitem.created / relation.created / execution.updated / root.state_changed`，append-only |
| 状态 | `state.json` | 进程内 `RwLock` 写入，每次变更落盘 |

API：`POST /api/workitems/plan`（幂等物化）、`GET /api/roots/{root_id}/graph`（DAG 视图 + ready）、
`GET /api/workitems?root_id=`、`GET /api/workitems/{id}`、`POST /api/workitems/{id}/execution`（running/done/failed/idle/cancelled/reset）、
`POST /api/roots/{root_id}/state`、`GET /api/events?root_id=`、`GET /health`。
UI 工作台通过 `im-service → orchestrator → workitem-service` 的 `GET /api/roots/{id}/tickets` 展示
「工单组件 · WorkItem + blocks DAG」：每张工单的 `WO-xxxx`、状态、`blocks 前驱`、依赖边与 ready 集合。

## 3. 与外部平台的映射

| 你时序图里的组件 | 本仓库实现 | 备注 |
|------------------|-----------|------|
| 接入面 channel-gateway / console-bff | `im-service` + `web-client` | 单聊/群聊、@触发、WebSocket 卡片、工作台 |
| planner（入口会话 + 编排会话） | `acp-gateway` + `acp-bridge` + ACP planner agent（默认 `opencode acp`；测试 `mock`） | planner 面向人；一次调用一个 ACP 会话 + history 上下文；无本地 planner 回退 |
| 工单组件 workitem-service（工单 + blocks 关系 + waker） | **`workitem-service :8087`** + orchestrator `spawn_sweeper` | 工单/关系/执行态/ready/事件已落地；调度循环当前由 orchestrator 本地 DAG 状态驱动并双写工单组件（ready 计算在工单组件中同样可查） |
| 调度器（算 ready、占容量、派 worker） | `agent-orchestrator` 调度循环 | ready + max_parallel + 重试退避；容量准入/租约尚未实现 |
| acp-gateway / acp-bridge / ksxc | `acp-gateway` + `acp-bridge` + ACP agent | 自研 ACP v1 客户端桥；`BRIDGE_AGENTS_CONFIG` 注册 opencode / dsh / codex ACP adapter / kode 等 |
| worker（执行单个 WorkItem） | **Worker Runtime SPI（仅 ACP）** → `acp:<agent>` | orchestrator `RuntimeRegistry` 选择 `acp:opencode`（默认）/ `acp:dsh` / `acp:codex` / `acp:mock`（测试）；ACP agent 在 per-root 工作区真实写文件/跑测试并回传产物与 checks/trace |
| BFA + 验收策略 | orchestrator finalize/acceptance + worker checks | 尚无独立 BFA 服务与 `businessStatus` 单写者；`auto/rule/human` 策略与人工 accept/reject/cancel 已实现 |
| asset-service | `artifact-service` | SHA-256 + 下载 URL |
| context-service / Higress | — | ACP agent 自带工具与上下文；未引入外部上下文装配服务 |

## 4. 失败与返工时序（摘要）

- **Planner 不可用 / 输出非法**：gateway 对输出自动重试；仍失败返回错误 → orchestrator 记录 `plan.failed` 并让 trigger 失败（不创建未校验的工单）。**没有本地 LLM/启发式 planner 回退**。
- **Worker runtime 通道失败（不可达 / 超时 / 5xx / 4xx / 非法响应）**：`RuntimeRegistry` 按 `WORKER_FALLBACK_RUNTIMES` 在已注册的 ACP runtime 之间回退（例如 `acp:opencode → acp:codex`，需先配置），`attempts` 记录失败项；orchestrator 写 `worker.runtime_fallback` 事件、trace `runtime.fallback`、`usage.executor +fallback`；无可用 runtime 时节点失败进入重试。
- **Worker checks 未通过 / 未产出文件 / refusal**：**不切换 runtime**；工单执行态置 `idle`（`last_error` 记录原因），按 `ORCH_MAX_ATTEMPTS` 退避重试；用尽则 `failed`，root 失败并通知用户。
- **人工驳回**：root `running/rejected`；产物/校验类工单及其下游 `reset → idle`；其余无产物上游工单保持 `done`；`revision_note` 传入后续工单执行；全部重跑后 root 回到 `verifying/pending`，再次由人接受或驳回。
- **取消**：root `cancelled`；所有 `idle/running` 工单 `cancelled`，旧 DAG 只读归档，需要变更时重新发起新 root（新工单 + 新 DAG）。

## 5. 验证证据

- `cargo test -p acp-bridge`（5 tests）：mock ACP agent 握手/权限/trace/超时/HTTP API/run 记录 + PATH/Windows `.cmd` 启动规范化。
- `cargo test -p acp-gateway`（18 tests）：planner prompt/解析/重试、worker prompt/工作区快照/产物/checks/trace、`x-worker-agent/model` 按请求路由、deploy 真实 Node 服务健康/停止/失败日志。
- `cargo test -p agent-orchestrator`（14 tests）：domain（acceptance/DAG/ready）、planner gateway-only 映射与错误、ACP RuntimeRegistry 默认/配置/按请求路由/回退/错误映射/`GET /api/runtimes`。
- `cargo test -p workitem-service`（5 tests）：工单物化/幂等、成环/未知依赖拒绝、执行态驱动 ready、reset 返工、root 状态/事件/重启持久化、非法更新拒绝。
- `pwsh scripts/e2e-smoke.ps1`（`-Deterministic` = mock ACP agent 经真实 gateway/bridge）：**68 项检查**（健康 + `/api/runtimes` 仅 `acp:mock` + bridge 适配器；reply/confirm/plan；research 4 节点 DAG、产物下载与工单关系；人工验收驳回修订/接受；群聊规则；事件与工单审计）。
- `pwsh scripts/verify-interactions.ps1`（mock ACP 栈）：**51 项检查**（三种交互模式、三种会话场景、三种验收 auto/rule/human、人工状态 pending→rejected→accepted、动作 accept/reject/cancel、工单同步）。
- `node scripts/ui-check.mjs`（mock ACP 栈 + 真实 Chrome）：**28 项检查** + 6 张截图（DAG 卡/工单面板/planner 溯源/trace chips/人工驳回返工/Confirm 提示）。
- `pwsh scripts/verify-opencode.ps1 -NoBuild`（真实 opencode）：校验 `/api/runtimes` 仅 `acp:opencode`（无本地回退）、planner 动态 DAG 物化为工单 + blocks 关系、全部节点由 `acp-worker:opencode` 执行、产物下载与 workspace 一致、无 `runtime.fallback`/`worker.runtime_fallback`。
