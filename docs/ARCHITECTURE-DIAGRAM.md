# 架构图与组件数据流（Mermaid）

> 本文回答两个问题：系统由哪些组件构成？数据在这些组件之间**怎么流转、落在哪里**？
> 任务编排时序见 [SEQUENCE.md](SEQUENCE.md)；Worker Runtime 抽象（仅 ACP driver）见 [WORKER-RUNTIME.md](WORKER-RUNTIME.md)；ACP 协议细节见 [ACP-RUNTIME.md](ACP-RUNTIME.md)；文字版设计见 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)。

## 1. 组件与数据流总图

实线 = 正常主链路数据流；虚线 = 失败回退/条件路径；`[...]` = 数据落盘/数据库。Worker 执行只走 ACP driver：`acp-gateway → acp-bridge → ACP agent`。

```mermaid
flowchart LR
    USER["需求人 / 老板（浏览器）"]

    subgraph ACCESS["接入层"]
        WEB["Web SPA<br/>会话列表 / 卡片 / 工作台 / 工单视图<br/>（web-client 内嵌）"]
        IM["im-service :8081<br/>用户 / 会话 / 消息 / 触发规则 / WS 广播"]
    end

    subgraph ORCH["编排层"]
        ORCHV["agent-orchestrator :8082<br/>DAG 调度 / 重试退避 / 验收与返工<br/>Worker Runtime 注册表（仅 acp:*）"]
        REG["Worker Runtime SPI（orchestrator runtimes.rs）<br/>WorkerRuntime trait + RuntimeRegistry<br/>acp:opencode 默认；可注册 acp:dsh/acp:codex/acp:mock"]
        SWEEP["spawn_sweeper 安全网"]
    end

    subgraph CHANNEL["ACP 运行时驱动层"]
        GW["acp-gateway :8085<br/>planner 角色通道 + ACP worker runtime driver<br/>按 x-worker-agent/model 选适配器<br/>prompt 契约 / 工作区快照 / checks / deploy.json"]
        DEP["部署监管器（内置 gateway）<br/>解析 deploy.json → spawn 服务 → 健康检查 → /api/deployments"]
        BR["acp-bridge :8086<br/>自研 ACP v1 客户端桥 + 适配器注册表<br/>会话 / 权限决策 / tool trace / 超时 / runs"]
    end

    subgraph AGENTS["ACP Agent 进程（stdio JSON-RPC）"]
        OC_P["opencode acp<br/>planner agent（面向人，只决策）"]
        OC_W["opencode acp<br/>worker agent（默认 acp:opencode，真实工具）"]
        OTHER["dsh acp / codex ACP adapter / kode-acp 等<br/>（注册后为 acp:<agent>）"]
        MOCK["mock ACP agent（确定性测试）<br/>acp:mock：真实协议链路，不调用模型"]
    end

    subgraph WORKITEM["工单组件"]
        WI["workitem-service :8087<br/>WorkItem（root + task 1:1 DAG 节点）<br/>WorkItemRelation（parent / blocks）<br/>ready 集合 / 执行态 / 审计事件"]
    end

    subgraph DATA["产物 / 工作区 / 被部署应用"]
        AS["artifact-service :8084<br/>SHA-256 摘要 / blobs / 下载 URL"]
        WS[("per-root 工作区<br/>workspaces/&lt;root_id&gt;/<br/>源码 / 测试 / 前端 / deploy.json / deploy.log")]
        APP["被部署的 Web 服务<br/>例如 TodoList :18420"]
        SQLITE[("SQLite 数据库<br/>工作区 data/todos.db")]
    end

    USER -->|"① 单聊消息 / 群聊 @超级助手"| WEB
    WEB -->|"② REST：/api/bootstrap, POST /api/conversations/{id}/messages<br/>WS /ws：message.created / message.updated"| IM
    IM -->|"③ AgentTrigger + history[HistoryTurn]（最近 10 条）<br/>POST /api/triggers"| ORCHV
    ORCHV -->|"④ PlannerRequest（会话上下文 + 当前消息）<br/>POST /api/planner/decide"| GW
    GW -->|"⑤ AcpRunRequest(role=planner, cwd=planner工作区,<br/>auto_approve_permissions=false)"| BR
    BR -->|"⑥ ACP v1：initialize → session/new → session/prompt"| OC_P
    OC_P -->|"⑦ 流式 session/update + 决策 JSON（reply/confirm/plan + DAG）"| BR
    BR -->|"⑧ AcpRunResponse（output / stop_reason / sessionId）"| GW
    GW -->|"⑨ PlannerResponse（source=acp:opencode，校验/重试后的 decision + nodes + rationale）"| ORCHV

    ORCHV -->|"⑩ POST /api/workitems/plan<br/>root + N 个 task + deps → parent/blocks 关系"| WI
    WI -->|"⑪ WorkItemGraph：root/items/relations/ready_ids"| ORCHV
    ORCHV -->|"⑫ 按工单写入 execution/root 状态"| WI

    ORCHV -->|"⑬ ExecuteRequest{runtime?}（Worker Runtime SPI）"| REG
    REG -->|"⑬a acp:opencode（默认）；acp:codex / acp:dsh（可选）<br/>POST /api/worker/execute + x-worker-agent/model"| GW
    GW -->|"⑭ AcpRunRequest(role=worker, cwd=root工作区, auto_approve_permissions=true)"| BR
    BR -->|"⑮ ACP v1 session/prompt；session/request_permission 自动批准"| OC_W
    BR -.->|"⑮' 若适配器为其他 ACP agent"| OTHER
    OC_W -->|"⑯ 真实写入源码/测试/前端/deploy.json 并运行命令测试"| WS
    OC_W -->|"⑰ session/update：文本 / tool_call / tool_call_update"| BR
    BR -->|"⑱ AcpRunResponse（output + tool_calls trace + stop_reason）"| GW
    GW -->|"⑲ 运行前后 SHA-256 快照 diff 收集变更文件 → artifacts/checks<br/>+ trace → ExecuteResponse"| REG
    REG -->|"⑲a ExecuteResponse + attempts（失败 ACP runtime 落痕）"| ORCHV

    GW -->|"⑳ 若 deploy.json 新增/修改：spawn + 健康检查"| DEP
    DEP -->|"㉑ 以工作区为 cwd 启动/重启服务（日志 deploy.log）"| APP
    APP -->|"㉒ 持久化读写（SQLite 文件在工作区 data/）"| SQLITE
    DEP -->|"㉓ 健康检查结果 → Check「部署健康检查通过」+ trace「deploy」"| GW

    ORCHV -->|"㉔ POST /api/artifacts（节点产物）"| AS
    AS -->|"ArtifactMeta{sha256,url}"| ORCHV
    ORCHV -->|"㉕ AgentFeedback + Card::Work/Delivery<br/>POST /internal/agent/events"| IM
    IM -->|"message.created / message.updated（WS）"| WEB
    WEB -->|"㉖ GET /api/roots/{id}/tickets → 工单组件视图"| WI

    SWEEP -.->|"定时扫描 running root 重新调度"| ORCHV

    classDef store fill:#fff7ed,stroke:#d97706,color:#7c2d12;
    class WI,AS,SQLITE store;
    classDef ext fill:#eef2ff,stroke:#4f46e5,color:#1e1b4b;
    class OC_P,OC_W,OTHER,MOCK,APP ext;
```

## 2. 数据所有权与落盘位置

每个组件只写自己拥有的数据；跨组件只通过 HTTP/DTO 或 append/读接口。

```mermaid
flowchart TB
    subgraph SVC["服务 / 组件"]
        IM["im-service"]
        ORCH["agent-orchestrator<br/>（含 ACP runtime 注册表）"]
        WI["workitem-service<br/>（工单组件）"]
        GW["acp-gateway"]
        BR["acp-bridge"]
        AS["artifact-service"]
        OC["ACP agent（opencode / dsh / codex-acp / mock）"]
    end

    subgraph STORE["本地数据（默认路径，均在 .gitignore 内）"]
        IM_STATE["im-service/artifacts/data/state.json<br/>users / conversations / messages"]
        ORCH_ROOTS["agent-orchestrator/artifacts/data/roots.json<br/>RootWork + nodes + cards 状态"]
        ORCH_EVENTS["agent-orchestrator/artifacts/data/events.jsonl<br/>plan.decided / plan.failed / node.* / acceptance.* / worker.runtime_fallback"]
        WI_STATE["workitem-service/artifacts/data/state.json<br/>WorkItem（工单）+ WorkItemRelation（parent/blocks）"]
        WI_EVENTS["workitem-service/artifacts/data/events.jsonl<br/>workitem.created / relation.created / execution.updated / root.state_changed"]
        GW_RUNS["acp-gateway/artifacts/data/gateway-runs.jsonl<br/>planner/worker 角色 run 审计（含 agent/model）"]
        GW_DEPS["acp-gateway/artifacts/data/deployments.json<br/>部署记录（pid / port / url / status）"]
        BR_RUNS["acp-bridge/artifacts/data/runs.jsonl<br/>ACP 会话 run 审计（sessionId / stop_reason / tool_calls）"]
        WS_ROOT["acp-gateway/artifacts/workspaces/&lt;root_id&gt;/<br/>源码 / 测试 / deploy.json / deploy.log / data/*.db"]
        WS_PLANNER["acp-gateway/artifacts/workspaces/planner/&lt;conversation_id&gt;/"]
        AS_STORE["artifact-service/artifacts/data/<br/>index.json + files/（SHA-256 产物）"]
    end

    IM -->|"写：消息 / 会话 / 用户；广播 WS"| IM_STATE
    ORCH -->|"写：根任务、节点、卡片消息 id、验收状态"| ORCH_ROOTS
    ORCH -->|"追加：决策/调度/验收/回退事件"| ORCH_EVENTS
    ORCH -->|"HTTP 同步执行态 + root 状态（物化 plan）"| WI
    WI -->|"写：工单 + 关系 + ready；追加事件"| WI_STATE
    WI -->|"append-only 审计"| WI_EVENTS
    GW -->|"写：每次 planner/worker 运行记录"| GW_RUNS
    GW -->|"写：deploy.json 触发的部署记录"| GW_DEPS
    BR -->|"写：每次 ACP run 记录"| BR_RUNS
    GW -->|"创建/快照 diff 工作区（所有 acp:* runtime 共享）"| WS_ROOT
    GW -->|"planner 会话 cwd（只读决策，不放交付物）"| WS_PLANNER
    ORCH -->|"上传节点产物"| AS
    AS -->|"写：blobs + index"| AS_STORE
    OC -->|"真实写源码/测试/前端/deploy.json、创建 SQLite 文件"| WS_ROOT
```

## 3. 关键数据流说明

| # | 数据流 | 协议 / DTO | 发送方 → 接收方 | 产物 / 副产物 |
|---|--------|-----------|-----------------|---------------|
| ①-② | 用户消息 | `POST /api/conversations/{id}/messages` + WS | Web → im-service | 写 `state.json`，广播 `message.created` |
| ③ | 触发 | `AgentTrigger{trigger_id, conversation_kind, requester, text, history[]}` | im-service → orchestrator | 直聊全触发；群聊仅 @超级助手/@agent/@super-agent |
| ④-⑨ | Planner 决策 | `PlannerRequest` → `AcpRunRequest` → ACP v1 → `PlannerResponse` | orchestrator → gateway → bridge → ACP planner agent | 写 `plan.decided` / `plan.failed`、`gateway-runs.jsonl`、`runs.jsonl`；planner 权限请求被拒绝；无本地 planner 回退 |
| ⑩-⑪ | 工单物化 + DAG | `POST /api/workitems/plan{root, nodes[], deps}` → `WorkItemGraph` | orchestrator → workitem-service | 建 root 工单（验收容器）+ N 个子工单（1:1 DAG 节点）+ parent/blocks 关系；Kahn 成环校验；幂等；写 `state.json` + `events.jsonl` |
| ⑫ | 执行态同步 | `{status, attempt, result_summary, artifacts, checks}` / `{root_state, acceptance_state, ...}` | orchestrator → workitem-service | 工单状态 `idle/running/done/failed/cancelled`、attempt、结果摘要、产物元数据、检查；root 状态 `running/verifying/closed/failed/cancelled` |
| ⑬-⑲ | Worker 执行（仅 ACP） | `ExecuteRequest{instruction, dependencies, revision_note, runtime?}` → `RuntimeRegistry`（`acp:<agent>`）→ gateway → `AcpRunRequest(role=worker)`（`x-worker-agent`/`x-worker-model`）→ ACP → `ExecuteResponse{summary, artifacts, checks, trace}` | orchestrator → gateway → bridge → ACP worker agent | registry 选择 default/hint + 有序回退并记录 attempts；worker 在 `workspaces/<root_id>/` 真实读写文件/跑测试；gateway 快照前后 diff 收集新/改文件（≤16 个、≤512KB；跳过数据库/日志/二进制/空文件）为产物，解析 `summary/checks`，强制「产物文件已落盘」；运行时失败时 orchestrator 写 `worker.runtime_fallback` + `trace[runtime.fallback]` + `usage.executor +fallback` |
| ⑬a | 运行时注册表 | `GET /api/runtimes`；`WORKER_AGENT` / `WORKER_RUNTIME` / `WORKER_FALLBACK_RUNTIMES` / `WORKER_RUNTIMES_CONFIG`；`BRIDGE_AGENTS_CONFIG` | orchestrator → gateway；gateway → bridge | 内置 `acp:<WORKER_AGENT>`（默认 `acp:opencode`；测试 `acp:mock`）；配置可追加 `acp:dsh` / `acp:codex` / `acp:kode`；descriptor + 实时健康对外可见 |
| ⑳-㉓ | 部署 | `workspaces/<root_id>/deploy.json`（`start` 程序+参数、`port`、`health_url`、`env`）→ gateway 部署监管器 | gateway → 被部署服务 | spawn（无 shell，程序白名单 node/python/python3/cargo/rustc）、`deploy.log`、轮询健康检查；写 `deployments.json`；成功追加 trace `deploy` + check `部署健康检查通过`；失败变成失败检查触发节点重试 |
| ㉔ | 产物归档 | `POST /api/artifacts{root_id,name,media_type,content}` → `ArtifactMeta{sha256,url}` | orchestrator → artifact-service | 写 blobs + index.json；下载 URL 给交付卡 |
| ㉕-㉖ | 结果回写 IM + 工单视图 | `AgentFeedback{conversation_id, message_id?, kind, text, card}` → `/internal/agent/events`；`GET /api/roots/{id}/tickets` | orchestrator → im-service；Web → im-service 代理 → orchestrator → workitem-service | `message_id` 存在则原地更新卡片（Work/Delivery），否则新消息；WS 广播；前端展示工单号/工具 trace/交付物/验收按钮；工单视图返回 `WorkItemGraph` |

## 4. 失败回退与显式收口数据流

```mermaid
flowchart LR
    T["AgentTrigger"] --> ORCH["orchestrator"]
    ORCH -->|"POST /api/planner/decide"| GW["acp-gateway planner"]
    GW -->|"ACP planner 成功"| OK1["PlannerResponse source=acp:opencode"]
    GW -->|"不可达 / 502 / 输出非法重试后仍失败"| ERR1["planner 错误 → trigger 返回错误 + plan.failed 事件"]
    OK1 --> ROOT["校验/物化 root 工单 + N 子工单 + blocks 关系"]

    ROOT --> SCHED["run_root：ready 工单 → ExecuteRequest{runtime?}"]
    SCHED -->|"Worker Runtime SPI"| REG["RuntimeRegistry：解析 default/hint + fallbacks（仅 acp:*）"]
    REG -->|"acp:opencode（默认）/ acp:codex / acp:dsh"| GW2["acp-gateway worker（ACP driver）"]
    GW2 -->|"成功"| DONE["ExecuteResponse（done / checks / trace）"]
    GW2 -->|"不可达 / 超时 / 5xx / 4xx / 非法响应"| RERR["runtime 失败（attempts 记录）"]
    RERR -.->|"尝试下一个已注册 ACP runtime"| REG
    RERR -.->|"全部失败：事件 worker.runtime_fallback + trace runtime.fallback + usage +fallback"| NEXT2["节点失败 → 重试 / failed"]
    DONE --> CHK{"checks 全部 passed？"}
    CHK -->|"是"| NEXT["工单 done → ready 推进下一层"]
    CHK -->|"否 且 attempt < max"| RETRY["工单 idle + last_error → 退避重试"]
    RETRY --> SCHED
    CHK -->|"否 且 attempt 用尽"| FAILED["工单 failed → root failed（显式收口 + 通知用户）"]
    NEXT2 --> RETRY
    NEXT --> ALLDONE{"全部子工单 done？"}
    ALLDONE -->|"否"| SCHED
    ALLDONE -->|"是"| ACC{"验收策略 policy"}
    ACC -->|"auto"| CLOSED["root closed / accepted<br/>by=bfa:auto"]
    ACC -->|"rule"| CLOSED2["root closed / accepted<br/>by=bfa:rule:checks-passed"]
    ACC -->|"human"| VERIFY["root verifying / pending<br/>Delivery 卡：接受交付 / 驳回并返工"]
    VERIFY -->|"accept"| ACCEPTED["root closed / accepted<br/>by=user:&lt;name&gt;"]
    VERIFY -->|"reject + reason"| REWORK["重置产物/校验工单及下游 idle<br/>revision_note 写入 root → 重新调度"]
    REWORK --> SCHED
    VERIFY -->|"cancel"| CANCELLED["root/工单 cancelled<br/>旧 DAG 只读归档"]
```

- **Planner 没有本地回退**：ACP gateway/planner 失败即失败（`plan.failed`），不会悄悄用模板/直连模型生成计划。
- **Worker 回退只在 ACP runtime 之间**（例如 `acp:opencode → acp:codex`，需在 `WORKER_RUNTIMES_CONFIG` 注册并配置 `WORKER_FALLBACK_RUNTIMES`）；不回到任何本地 LLM loop。
- **确定性测试**：`-Deterministic` 注册 `acp:mock`（mock ACP agent），仍走真实 gateway/bridge/ACP 链路；不调用模型。
