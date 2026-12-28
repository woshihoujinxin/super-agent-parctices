# 架构与流程

本文是系统结构与运行流程的**唯一权威说明**：概念定义、静态分层、进程/组件数据流、Planner 与 Worker 的组件数据流图和时序图、回退与验收状态机。其他文档不重复这些内容：

- 上下文 SPI / 原生会话 / 注入细节 → [CONTEXT-LAYER.md](CONTEXT-LAYER.md)；执行模式/拆解质量/上下文类型学最佳实践 → [BEST-PRACTICES.md](BEST-PRACTICES.md)
- ACP 协议、gateway/bridge 端点、worker 监督细节 → [ACP-RUNTIME.md](ACP-RUNTIME.md)
- 业务对象、完整 API、持久化、配置、测试证据 → [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)

## 1. 一句话与设计原则

**人在 IM 提需求/验收；orchestrator 把任务作为 `AgentJob` 交给 `AgentRegistry`；`AcpAgent` 通过 ACP driver 调用真实 ACP 适配器进程；执行产生的共享上下文、产物与状态回写，驱动下一轮规划、返工与交付。**

- 中心抽象是 **Agent**（不是 Worker）：Planner 和 Worker 都是 `AgentDefinition` 执行的 job role。
- **Agent 实现只保留 ACP**（`AcpAgent`），不自研 LLM/tool-loop、本地 runtime 或 CLI driver；确定性测试用 `mock` ACP 适配器进程走真实 ACP 链路。
- **共享上下文**权威在 orchestrator（`contexts.json` + `RootWork.shared_context`）；gateway 只负责物化到工作区 `AGENT_CONTEXT.md` 并注入 prompt。
- 所有外部产物（文件、checks、部署记录、工单、事件）必须可核对、可下载、可恢复；长任务可观测、可取消、可断点续跑。

## 2. 概念词典

| 概念 | 精确定义 | 容易混淆的点 |
|---|---|---|
| **Agent（抽象）** | `projects/agent::Agent`：`descriptor()`、`health()`、`execute(&AgentJob) -> AgentOutcome`，负责一次 job 的执行 | 不是服务，不是 Worker 的同义词，不依赖 ACP/HTTP |
| **AgentDefinition** | `GET /api/agents` 的 `definitions` 元素：`id`、`role: planner\|worker`、`runtime`（`acp:<agent>`）、`agent`、`model?`、`instructions`、`shared_context` | 是“角色配置”；同一个 `acp:opencode` 绑定可以有 planner 和 worker 两个定义 |
| **AgentJob** | `Planner(PlannerRequest)` 或 `Worker(ExecuteRequest)` | role 只描述“这次让 Agent 做什么” |
| **AgentOutcome** | `Planner(PlannerResponse)` 或 `Worker(ExecuteResponse)`，必须与 job role 匹配 | Registry 发现 role 不匹配按协议错误处理 |
| **AgentCatalog** | orchestrator 启动时根据配置生成的 `planner:<agent>` + 每个注册 agent 的 `worker:<agent>` 定义集合 | 与 `AgentRegistry`（可执行实例池）不同：前者是“岗位表”，后者是“执行池” |
| **AgentRegistry** | 持有 `Arc<dyn Agent>`；`execute(hint, job)` 解析 default/hint/fallback 链、记录 attempts、并发探活 | 不是独立网络服务 |
| **AcpAgent（Rust 类型）** | `projects/acp-agent` 中 `impl Agent for AcpAgent`：Planner job → `/api/planner/decide`，Worker job → `/api/worker/execute`（HTTP） | 是 Agent 的一种实现；不包含 ACP 协议细节 |
| **ACP driver** | `acp-gateway`（:8085）+ `acp-bridge`（:8086）的合称：角色通道、prompt/产物/checks/部署、ACP 会话/权限/工具事件 | 不是后端抽象；可以替换成别的 `impl Agent` |
| **ACP 适配器进程** | 由 bridge 启动的外部 ACP 工具进程：`opencode acp`（默认）、`dsh` wrapper、Codex ACP adapter、Pi ACP adapter、ZCode ACP adapter、WorkBuddy/CodeBuddy（`codebuddy --acp`）、Claude Code adapter（`claude-agent-acp`）、`mock-acp-agent.mjs`（按 job 角色称 planner / worker 适配器进程） | 不是本系统的 `Agent` 抽象，也不是 `AcpAgent` 类型；配置文件里的 `agent` 字段是它的适配器 id |
| **SharedContext** | orchestrator 维护的上下文板：会话级 `contexts.json` + root 级 `RootWork.shared_context`；元素 `ContextEntry` | 不是 ACP 会话共享；不是 `AGENT_CONTEXT.md` 文件本身 |
| **ContextAdapter / ContextBridge** | `projects/agent-context` 的上下文 SPI 与组合入口：读取原生会话（opencode/codex/dsh/mock）、格式转换、`inject_session`、渲染 `AGENT_CONTEXT.md` | 抽象层负责“读取/转换/注入”，不拥有权威上下文板 |
| **RootWork / WorkNode** | 一次需求的执行记录与 DAG 节点（`status/attempt/result/started_at/finished_at/duration_ms` 等） | root≠工单；工单由 workitem-service 单独保存并同步 |
| **WorkItem（工单）** | workitem-service 中的 root 工单 + 每个 DAG 节点对应的 task 工单；`parent`/`blocks` 关系描述层级与 DAG 边 | 工单同步失败不阻断主流程 |
| **Artifact / Check** | 工作区新增/修改文件上传到 artifact-service 的元数据/内容；checks 为自检 + gateway 强制检查 | 产物必须来自工作区 diff；共享上下文文件不算产物 |
| **RESUME checkpoint** | worker 失败/超时/取消时 gateway 写 `RESUME_<key>.md`（错误、部分产物、上次输出、session_id、续跑要求） | 不进入产物列表；下一次 attempt 读取并续写 |

> **术语约定（严格区分）**：
> - **`AcpAgent`** 只指 `projects/acp-agent` 里的 Rust 类型（`impl Agent`）。
> - **`ACP 适配器进程`** 只指外部工具进程（opencode/dsh/codex-acp/pi-acp/zcode-acp/codebuddy/claude-agent-acp/mock）；按 job 角色可简称 planner / worker 适配器进程。
> - 代码/配置字段里的 `agent`（如 `AgentDefinition.agent`、`BRIDGE_AGENTS_CONFIG` 条目、`x-acp-agent`）表示 ACP 适配器 id；不要把它和外部进程的中文称呼混用。
> - `projects/acp-agent` 是 crate 目录名，`acp-bridge` 的适配器注册表管理 ACP 适配器命令；不存在用大小写变体表示不同概念的写法。

## 3. 静态分层、进程与组件数据流

### 3.1 逻辑分层（依赖方向）

```mermaid
flowchart TB
    subgraph L4["L4 应用/编排层 · agent-orchestrator 进程"]
        CAT["AgentCatalog<br/>planner/worker AgentDefinition"]
        CTX["SharedContext<br/>contexts.json + root 快照"]
        ENG["Orchestration Engine<br/>Planner/Worker job · DAG · 验收 · 返工 · 重试"]
        REG["AgentRegistry<br/>resolve_chain + execute(job) + attempts"]
        ENG --> CAT
        ENG <--> CTX
        ENG -->|"execute(hint, AgentJob)"| REG
    end

    subgraph L3["L3 抽象层（库）"]
        AG["projects/agent<br/>trait Agent · AgentJob · AgentOutcome<br/>AgentRegistry · AgentError"]
        AC["projects/agent-context<br/>ContextAdapter · ContextBridge<br/>read / encode / inject"]
    end

    subgraph L2["L2 实现层（库，链接进 orchestrator 进程）"]
        AA["projects/acp-agent<br/>AcpAgent: impl Agent<br/>x-acp-agent / x-acp-model"]
    end

    subgraph L1["L1 ACP driver（独立进程）"]
        GW["acp-gateway :8085<br/>planner/worker job 通道<br/>上下文注入 · 工作区 · 产物/checks · 部署"]
        BR["acp-bridge :8086<br/>ACP v1 客户端 · 适配器注册 · live/cancel"]
    end

    subgraph L0["L0 ACP 适配器进程"]
        OC["opencode acp（默认）"]
        OT["dsh / codex-acp / pi-acp / zcode-acp / codebuddy / claude-agent-acp / mock"]
    end

    REG -.->|"依赖抽象"| AG
    AA -.->|"实现 Agent"| AG
    AA -->|"HTTP JSON"| GW
    GW -.->|"依赖上下文 SPI"| AC
    GW -->|"HTTP JSON"| BR
    BR -->|"ACP v1 stdio"| OC
    BR --> OT
    AC -.->|"读取原生会话 / 导入目标格式"| OC
    AC -.-> OT
```

依赖规则（单向，反向依赖禁止）：

- `agent-orchestrator` 依赖 `agent` + `acp-agent`（经 `Agent` 抽象调用）+ `contracts`；不直接调用 `acp-bridge`，只通过 `AcpAgent`/gateway HTTP。
- `acp-agent` 依赖 `agent` + `contracts` + `reqwest`；不依赖 `acp-gateway` crate。
- `acp-gateway` 依赖 `agent-context` + `acp-bridge`（crate）+ `contracts`；它不决定 Agent 选择/回退，也不拥有共享上下文板。
- `agent` 不依赖 ACP/HTTP/文件系统；`agent-context` 不依赖 orchestrator/gateway。
- 不存在 `agent-runtime` / `worker-runtime` crate，也不存在本地 LLM/tool-loop/CLI driver。

### 3.2 进程、端口与数据流（运行时视图）

```mermaid
flowchart LR
    subgraph USER["用户"]
        BRW["浏览器 / IM 客户端"]
    end

    subgraph P_IM["im-service :8081"]
        IMAPI["REST + WebSocket + SPA"]
        IMSTORE[("state.json + .bak<br/>journal.jsonl WAL")]
        IMAPI <--> IMSTORE
    end

    subgraph P_ORCH["agent-orchestrator :8082"]
        OAPI["REST API"]
        OENG["Planner/Worker 编排 · DAG · 验收/重试"]
        OAG["AgentCatalog + AgentRegistry<br/>+ AcpAgent（库）"]
        OSTORE[("roots.json + contexts.json<br/>+ .bak + context_journal.jsonl")]
        OAPI --> OENG
        OENG <--> OSTORE
        OENG --> OAG
    end

    subgraph P_GW["acp-gateway :8085"]
        GPLAN["/api/planner/decide"]
        GWORK["/api/worker/execute"]
        GLIVE["/api/live · /api/runs · /api/agents · deployments"]
        GCTX["agent-context 注入<br/>AGENT_CONTEXT.md + prompt + RESUME"]
        GWSTORE[("gateway-runs.jsonl · deployments.json<br/>workspaces/&lt;root_id&gt;/")]
        GPLAN --> GCTX
        GWORK --> GCTX
        GWORK --> GWSTORE
        GLIVE --> GWSTORE
    end

    subgraph P_BR["acp-bridge :8086"]
        BAPI["/api/acp/runs · /api/acp/live · cancel"]
        BSTORE[("runs.jsonl")]
        BAPI --> BSTORE
    end

    subgraph P_AGENT["ACP 适配器进程"]
        ACP["opencode acp / dsh / codex-acp / mock"]
    end

    subgraph EXTRA["支撑服务"]
        WI["workitem-service :8087<br/>工单 + 关系 + ready/审计"]
        ART["artifact-service :8084<br/>产物 SHA-256 存储"]
        NATIVE[("原生会话存储<br/>opencode / codex / dsh / mock")]
    end

    BRW <-->|"① REST/WS"| IMAPI
    IMAPI -->|"② AgentTrigger + history"| OAPI
    OAPI -->|"反馈/卡片"| IMAPI
    OAG -->|"③ Planner/Worker job"| GPLAN
    OAG -->|"③ Worker job"| GWORK
    GCTX <-->|"④ 读写原生会话（可选）"| NATIVE
    GCTX -->|"⑤ 写 AGENT_CONTEXT.md + prompt"| GWORK
    GPLAN & GWORK -->|"⑥ AcpRunRequest"| BAPI
    BAPI <-->|"⑦ ACP stdio"| ACP
    ACP -->|"⑧ 工作区真实文件/命令"| GWSTORE
    GWORK -->|"⑨ ExecuteResponse"| OAG
    OENG -->|"⑩ 同步工单/状态"| WI
    OENG -->|"⑪ 上传产物"| ART
    BRW -->|"⑫ 下载产物"| ART
    OAPI -->|"⑬ /api/runtime 聚合"| BRW
```

> 端口与进程的真实边界：`acp-agent` 是链接进 orchestrator 进程的库；`agent-context` 链接进 gateway 进程（也可被其他 Rust 进程作为库调用）。`agent-orchestrator`、`acp-gateway`、`acp-bridge`、`im-service`、`workitem-service`、`artifact-service` 是 6 个独立进程。

## 4. Planner Agent（role=planner）

### 4.0 用户消息如何到达 gateway（先回答这个）

**用户消息不会直接发给 `acp-gateway`；gateway 也不访问 IM 数据库、不调用 IM API。** gateway 看到的“用户消息”，来自 orchestrator 通过 `AcpAgent` 发给它的请求体。完整传播链：

```text
1) 浏览器/IM 客户端
   POST im-service /api/conversations/{conversation_id}/messages
   body: { sender_id, content }

2) im-service::post_message
   - 落库并广播 message.created（WAL + 快照）；ChatMessage.mentions 记录被 @ 的成员 id
   - trigger_targets_for() 解析
     * 与 Agent 单聊（内置或自定义 Agent）：每条人类消息都触发该 Agent（无需 @）
     * 群聊：只触发被 @ 的 Agent（@<名字>；内置 u_agent 兼容 @agent/@super-agent）
       - 一条消息 @ 多个 Agent → 逐个生成独立 trigger，各自建 root
       - 只 @ 人类成员 → 仅记录 mention，不触发
     * Agent 自己发的消息、普通群聊：不触发
     * 触发时剥离所有成员 mention 得到 trigger_text
   - history = 该会话触发前最近 30 条消息（旧→新；卡片展开成文本）
   - 每个目标 Agent 异步 POST orchestrator /api/triggers
     body: AgentTrigger{
       trigger_id, source:"im", conversation_id, conversation_kind,
       message_id, requester_id, requester_name,
       text: trigger_text, created_at, history: HistoryTurn[],
       instructions?    // 内置系统角色规则之外的人设补充（Planner/Worker prompt）
       agent?,          // 该 IM Agent 绑定的 ACP 适配器（User.acp_agent）
       agent_user_id?,  // 该 IM Agent 用户 id，用于反馈归属
       agent_instructions? // 该 IM Agent 的人设 Persona（User.instructions）
     }

3) agent-orchestrator::on_trigger
   - 若 trigger.agent 指定且已注册：固定 planner/worker 到该 ACP 适配器
   - 合并人设：combine_instructions(AgentDefinition.instructions, trigger.agent_instructions)
     得到 PlannerRequest.instructions；同一人设保存到 RootWork.agent_instructions，
     后续每个 Worker 的 ExecuteRequest.instructions 同样追加「## IM Agent 人设」
   - 把本轮请求写入共享上下文：human [request] = "{requester_name}: {text}"
   - RootWork.agent_user_id 保存反馈归属；该 root 的所有 AgentFeedback 回传
     agent_user_id，im-service 用对应 Agent 身份发消息/卡片（缺省 u_agent）
   - 读取会话 shared_context 快照
   - 取 Planner AgentDefinition（agent/model/instructions/runtime）
   - 构造 PlannerRequest{
       conversation_id, conversation_kind, trigger_id,
       requester_id, requester_name,
       text,                    // ← 用户消息正文（已剥离 mention）
       history,                 // 最近 30 条对话
       agent?, model?, instructions?,
       shared_context           // 上下文板快照
     }
   - AgentRegistry.execute(planner.runtime, AgentJob::Planner(PlannerRequest))
   - AcpAgent POST acp-gateway /api/planner/decide
     headers: x-acp-agent / x-acp-model
     body: PlannerRequest（JSON）

4) acp-gateway::planner_decide
   - 从请求体读 req.text、req.history、req.shared_context、req.instructions
   - 写 planner/<conversation_id>/AGENT_CONTEXT.md
   - 构造 prompt：
       ## 最近对话历史      ← req.history
       ## 共享上下文        ← req.shared_context
       ## 会话              ← conversation_id / requester
       ## 当前用户消息      ← req.text.trim()   ← gateway 真正读取用户消息的位置
       ## 决策规则 / 输出契约
   - 经 acp-bridge 调用 planner 适配器进程
```

**Worker 也不是直接从 IM 拿用户消息**：orchestrator 把 root 的 `request_text`、plan 下发的节点 `instruction` 和 root `shared_context` 放进 `ExecuteRequest`；gateway 读 `req.request_text` 作为 worker prompt 的 `## 原始用户需求（背景数据）`，读 `req.instruction` 作为 `## 本节点任务`，`req.shared_context` 用于 `AGENT_CONTEXT.md` 与 prompt 的共享上下文段。用户在后续轮次的新消息只有再次触发 Planner 后，才会通过 planner 的 plan/instruction 或共享上下文进入 Worker。

### 4.1 组件数据流图

```mermaid
flowchart LR
    H["人 / IM"] -->|"消息 + 最近 history"| IM["im-service"]
    IM -->|"AgentTrigger"| O["orchestrator<br/>on_trigger"]
    O -->|"append ContextEntry{human, request}"| BOARD[("SharedContext<br/>contexts.json + journal")]
    O -->|"读 AgentCatalog.planner<br/>agent/model/instructions/runtime"| CAT["Planner AgentDefinition"]
    O -->|"PlannerRequest{history,<br/>shared_context 快照, instructions}<br/>AgentJob::Planner"| REG["AgentRegistry"]
    REG -->|"hint=planner.runtime"| AA["AcpAgent"]
    AA -->|"POST /api/planner/decide<br/>x-acp-agent/model"| GW["acp-gateway planner 通道"]
    GW -->|"读当前会话上下文快照"| BOARD
    GW -->|"read_latest_for_workspace<br/>(可选原生会话)"| CTX["agent-context"]
    CTX -.-> NATIVE[("opencode/codex/dsh<br/>原生会话")]
    GW -->|"渲染 + 写 planner workspace"| BOARDMD["AGENT_CONTEXT.md<br/>prompt = history + shared_context<br/>+ native + instructions + 输出契约"]
    BOARDMD -->|"AcpRunRequest(role=planner)"| BR["acp-bridge"]
    BR -->|"ACP v1 stdio / session/prompt"| PA["planner 适配器进程"]
    PA -->|"JSON decision + tool_calls"| BR
    BR -->|"AcpRunResponse{output, session_id}"| GW
    GW -->|"校验 JSON/DAG；非法则 retry prompt<br/>PlannerResponse{source=acp:<agent>}"| AA
    AA -->|"AgentOutcome::Planner"| REG
    REG -->|"AgentExecution{attempts}"| O
    O -->|"append planner:<agent><br/>reply / confirm / plan"| BOARD
    O -->|"reply / ConfirmCard / WorkCard<br/>（plan 时创建 RootWork + DAG + 工单）"| IM
    O -->|"plan 时物化工单 + 关系"| WI["workitem-service"]
```

**Planner 输出分支**

| `decision` | orchestrator 行为 | 是否创建 RootWork |
|---|---|---|
| `reply` | 写 `planner:<agent> [reply]`，发普通文本反馈 | 否 |
| `confirm` | 写 `[confirm]`（问题+建议），发 `ConfirmCard` | 否 |
| `act` | **快速通道**：不拆 DAG；映射为单节点 `Plan`（`key=direct`, `kind=act`, `max_parallel=1`），写 `[plan]`、记录 `execution_mode=act`，创建 1 节点 RootWork 并立即调度 1 个 worker 直接执行；交付摘要直接使用该节点 `summary`（不强制产物/报告） | 是 |
| `plan` | 校验 DAG（1–8 节点、唯一 key、无未知依赖/环）；gateway 先按阶段规则自动补齐缺失/竞态依赖边（多节点全空 deps、test→build、deploy→全部 build、部署后验证→deploy、doc→build/test、design 下游/设计文档引用）再校验依赖完整性；写 `[plan]`，创建 RootWork（`shared_context` 为会话快照 + plan），`max_parallel` 默认 4 且不低于 DAG 并行宽度（≤4），启动调度 | 是 |

### 4.2 时序图

```mermaid
sequenceDiagram
    autonumber
    actor U as 用户
    participant IM as im-service
    participant O as orchestrator
    participant B as SharedContext 板
    participant R as AgentRegistry
    participant A as AcpAgent
    participant G as acp-gateway
    participant C as agent-context
    participant BR as acp-bridge
    participant P as planner 适配器进程

    U->>IM: 发消息（Agent 单聊或群聊 @ 指定 Agent，可 @ 多个）
    IM->>O: POST /api/triggers（每个被 @ 的 Agent 一条：AgentTrigger + history + agent 绑定 + agent_user_id）
    O->>B: append human [request]
    O->>B: 读取会话上下文快照 shared_context
    O->>R: execute(hint=planner.runtime, AgentJob::Planner(PlannerRequest))
    R->>A: Agent.execute(job)
    A->>G: POST /api/planner/decide（PlannerRequest, headers x-acp-agent/x-acp-model）
    G->>C: read_latest_for_workspace(agent, planner workspace)（可选）
    C-->>G: Option<CanonicalTranscript>
    G->>G: 写 planner/<conversation>/AGENT_CONTEXT.md
    G->>G: build_planner_prompt_with（history + shared_context + native + instructions + 输出契约）
    G->>BR: POST /api/acp/runs（role=planner, auto_approve=false）
    BR->>P: ACP initialize → session/new → session/prompt
    P-->>BR: agent_message_chunk / tool_call / stopReason
    BR-->>G: AcpRunResponse{output, acp_session_id, tool_calls, stop_reason}
    G->>G: parse_planner_output（JSON+DAG 结构校验；缺失/竞态依赖边自动按阶段补齐 + 依赖完整性校验；结构非法带错误重试 ≤ GATEWAY_PLANNER_MAX_ATTEMPTS）
    G-->>A: PlannerResponse{decision, source=acp:<agent>, acp_session_id, trace}
    A-->>R: AgentOutcome::Planner
    R-->>O: AgentExecution{agent, attempts, outcome}
    alt decision=reply
        O->>B: append planner:<agent> [reply]
        O->>IM: AgentFeedback(reply)
    else decision=confirm
        O->>B: append planner:<agent> [confirm]
        O->>IM: ConfirmCard{question, hints}
    else decision=act
        O->>B: append planner:<agent> [plan]（单节点 direct/act）
        O->>O: 创建 1 节点 RootWork（execution_mode=act，不拆 DAG）
        O->>IM: WorkCard（直接执行）
        O->>O: ensure_root_running（单 worker 直接执行并回报结论）
    else decision=plan
        O->>B: append planner:<agent> [plan]
        O->>O: validate DAG + 创建 RootWork（shared_context 快照 + plan + max_parallel 提升到 DAG 并行宽度）
        O->>O: 通过 workitem-service 物化 root/task 工单 + parent/blocks
        O->>IM: WorkCard
        O->>O: ensure_root_running（进入 Worker 调度）
    end
    IM-->>U: WS message.created / updated
```

**失败语义**：Planner Agent 不可用/超时/非法响应/重试耗尽 → 记录 `plan.failed`，`POST /api/triggers` 返回 502；**没有本地或启发式 planner 回退**。配置的 `AGENT_FALLBACKS` 只对 Agent 通道错误生效（见 §7）。

## 5. Worker Agent（role=worker）

### 5.1 组件数据流图

```mermaid
flowchart LR
    DAG[("RootWork DAG<br/>ready_node_keys")] -->|"ready 节点<br/>attempt+1"| OENG["orchestrator<br/>run_root / execute_node"]
    OENG -->|"ExecuteRequest{instruction, deps<br/>revision_note, instructions<br/>shared_context=root 快照}"| REG["AgentRegistry"]
    REG -->|"AgentJob::Worker"| AA["AcpAgent"]
    AA -->|"POST /api/worker/execute<br/>x-acp-agent/model"| GW["acp-gateway worker 通道"]
    GW -->|"read_latest_for_workspace（可选）<br/>写 AGENT_CONTEXT.md（snapshot 之前）"| CTX["agent-context"]
    CTX -.-> NATIVE[("agent 原生会话")]
    GW -->|"snapshot before → AcpRunRequest(role=worker)"| BR["acp-bridge"]
    BR -->|"ACP v1 stdio"| WA["worker 适配器进程"]
    WA -->|"真实读写共享工作区<br/>workspaces/&lt;root_id&gt;/"| WS[("共享工作区 + AGENT_CONTEXT.md")]
    WA -->|"tool_call / output / stopReason"| BR
    BR -->|"AcpRunResponse"| GW
    GW -->|"snapshot after → diff 收集文本文件<br/>≤16 个 / ≤512KB / 跳过 db·log·二进制·空文件"| ART1["产物列表 artifacts"]
    GW -->|"解析 agent checks + 强制 checks<br/>（产物落盘/refusal）+ tool_call→trace"| CHK["ExecuteResponse"]
    ART1 --> CHK
    WS -->|"deploy.json 变更"| DEP["gateway 部署监管<br/>白名单启动/健康检查"]
    DEP -->|"deployment + checks"| CHK
    CHK -->|"HTTP 200 ExecuteResponse"| AA
    AA -->|"AgentOutcome::Worker"| REG
    REG -->|"AgentExecution{attempts}"| OENG
    OENG -->|"质量闸：status=done 且全部 checks passed？"| GATE{"质量闸"}
    GATE -->|"是"| POST["上传 artifacts → artifact-service<br/>写 node_result（root+会话上下文）<br/>同步工单 done"]
    GATE -->|"否（工作质量失败，不回退）"| RETRY["node_failed 写上下文<br/>attempt<max → pending 重试<br/>否则 failed"]
    OENG -->|"全部节点 done → finalize"| FIN["bundle / 验收 / Delivery 卡"]
    GW -.->|"超时/取消/失败：回收部分产物<br/>写 RESUME_<key>.md + live 状态"| RESUME["下一 attempt 的 worker prompt<br/>读取 RESUME 续跑"]
    RESUME -.-> WA
```

### 5.2 时序图（正常 + 长任务取消/续跑）

```mermaid
sequenceDiagram
    autonumber
    participant O as orchestrator
    participant B as SharedContext 板
    participant R as AgentRegistry
    participant A as AcpAgent
    participant G as acp-gateway
    participant C as agent-context
    participant BR as acp-bridge
    participant W as worker 适配器进程
    participant WS as 共享工作区/存储
    participant ART as artifact-service
    participant WI as workitem-service

    O->>O: 取 ready 节点（≤max_parallel）；mark running；attempt+1；记录 started_at
    O->>O: 构造 ExecuteRequest（instruction/deps/revision_note/instructions/root shared_context）
    O->>R: execute(req.runtime, AgentJob::Worker(req))
    R->>A: Agent.execute(job)
    A->>G: POST /api/worker/execute（x-acp-agent / x-acp-model）
    G->>G: 解析 agent/model；并发闸门；创建 work item workspace
    G->>C: read_latest_for_workspace(agent, workspace)（可选）
    C-->>G: Option<CanonicalTranscript>
    G->>WS: 写 AGENT_CONTEXT.md（在 snapshot 之前）
    G->>WS: snapshot_workspace(before)
    G->>G: build_worker_prompt_with（共享上下文/native/instructions/依赖/驳回意见）
    G->>BR: POST /api/acp/runs（role=worker, cwd=workspace, auto_approve=true）
    BR->>W: initialize → session/new → session/prompt
    loop 执行中（每 300ms gateway 轮询 bridge live）
        W-->>BR: session/update: text / thought / tool_call / permission
        BR-->>G: /api/acp/live/{id}（output_chars、tool_count、activity、updated_at）
        alt 无进展超过 idle timeout / 超软预算 80% / 达硬上限
            G->>BR: POST /api/acp/runs/{id}/cancel
            BR->>W: 取消并终止子进程
            G->>WS: snapshot(after)；回收部分产物
            G->>WS: 写 RESUME_<key>.md（错误、部分产物、上次输出、session_id、续跑要求）
            G-->>A: 错误响应（带部分产物说明）
        end
    end
    W-->>BR: 最终 output（末尾 fenced JSON summary/checks）+ stopReason
    BR-->>G: AcpRunResponse{output, acp_session_id, tool_calls, stop_reason}
    G->>WS: snapshot_workspace(after)
    G->>G: collect_changed_artifacts（≤16/≤512KB/UTF-8；排除 db/log/二进制/空文件）
    G->>G: parse_worker_report + finalize_worker_checks（产物落盘/refusal/默认检查）
    opt deploy.json 新增/修改
        G->>WS: 校验 manifest + 启动/替换进程 + 轮询 health_url
        G->>G: 追加 deployment output + 部署 checks
    end
    G-->>A: ExecuteResponse{status, summary, artifacts, checks, trace, usage, output}
    A-->>R: AgentOutcome::Worker
    R-->>O: AgentExecution{agent, attempts, outcome}
    alt 质量闸通过
        O->>ART: POST /api/artifacts（逐个产物）
        ART-->>O: ArtifactMeta{id, sha256, url}
        O->>WI: execution done + summary/artifacts/checks
        O->>B: append worker:<key> [node_result]
        O->>O: 节点 done；mark finished_at/duration_ms
    else 质量失败或错误
        O->>B: append worker:<key> [node_failed]
        O->>WI: mark_retry / mark_failed
        O->>O: attempt<ORCH_MAX_ATTEMPTS → pending 退避重试；否则 failed
    end
    opt 全部节点完成
        O->>O: finalize_root：合并 bundle → auto/rule closed 或 human verifying
        O->>IM: Delivery 卡
    end
```

**Worker 关键规则**

- **共享工作区**：`projects/acp-gateway/artifacts/workspaces/<root_id>/` 被该 root 所有节点/返工共享；`AGENT_CONTEXT.md` 在 snapshot 之前写入，prompt 要求只读，不计入产物。
- **检查合并**：agent 自报 `checks` + gateway 强制检查（文件类节点未产生文件即失败、`refusal` 失败、无 checks 时补默认项）；orchestrator 要求 `status=="done"` 且全部 checks 通过才上传产物。
- **长任务**：按“是否有进展”（输出字数/工具数/活动/updated_at）判断卡死，空闲超时后取消；软预算 80% 告警、硬上限防失控；失败/取消回收部分产物并写 `RESUME_<key>.md`，下一 attempt prompt 要求续跑而不是重写。细节与配置见 [ACP-RUNTIME.md](ACP-RUNTIME.md)。
- **失败分类**：Agent 通道失败（`Err`）→ Registry 回退；Agent 正常返回但 `status!=done`/checks 失败 → 质量失败，只重试/返工，不切换 Agent。
- **时间字段**：`RootWork`/`WorkNode` 记录 `started_at/finished_at/duration_ms`，供状态/实况/UI 展示。

## 6. 共享上下文如何贯通三个角色

```mermaid
flowchart LR
    subgraph WRITERS["写入者"]
        H["human<br/>request / rejection / acceptance / cancel / retry"]
        P["planner:<agent><br/>reply / confirm / plan"]
        W["worker:<key><br/>node_result / node_failed"]
        S["system<br/>acceptance（auto/rule）"]
    end

    BOARD[("SharedContext 权威存储<br/>contexts.json + .bak + context_journal.jsonl<br/>RootWork.shared_context（root 快照）")]

    H --> BOARD
    P --> BOARD
    W --> BOARD
    S --> BOARD

    BOARD -->|"PlannerRequest.shared_context<br/>每轮 planner 读会话板快照"| PJ["AgentJob::Planner"]
    BOARD -->|"ExecuteRequest.shared_context<br/>每个 worker 读 root 快照"| WJ["AgentJob::Worker"]
    PJ --> GW["acp-gateway<br/>写 AGENT_CONTEXT.md + 注入 prompt"]
    WJ --> GW
    GW -->|"AGENT_CONTEXT.md（工作区）+ prompt sections"| AGENTS["ACP planner/worker agent"]
    AGENTS -->|"结果回写"| BOARD
    BOARD -->|"GET /api/contexts/{conversation_id}<br/>GET /api/roots/{id}.shared_context"| VIEW["Web / 排障 / 下一轮 job"]
```

- **人类**：消息 → `request`；验收驳回/接受/取消/失败重试 → `rejection/acceptance/cancel/retry`。
- **Planner**：每轮读取会话上下文，能看到此前计划、worker 结果、人工意见；无需重复解释背景。
- **Worker**：看到 root 原始需求、计划、此前节点结果/失败、驳回意见与返工要求；多个并行节点共享同一工作区文件与 root 快照。
- **权威与物化分离**：orchestrator 是唯一权威存储（含 WAL：先 `fsync` 追加 journal 再更新快照）；gateway 只按请求物化/注入。原生会话文件（opencode/codex/dsh）是可选补充来源；数据模型、SPI、格式转换与恢复顺序见 [CONTEXT-LAYER.md](CONTEXT-LAYER.md)。

## 7. Agent 选择、回退与失败语义

```mermaid
flowchart TD
    J["AgentJob{role: Planner|Worker} + hint"] --> TARGET["resolve_chain(hint)<br/>hint（planner.runtime / ExecuteRequest.runtime）<br/>> AGENT_DEFAULT > 配置 default_agent<br/>> 派生 acp:<WORKER_AGENT>"]
    TARGET -->|"为空/未配置"| E0["NotConfigured / UnknownAgent"]
    TARGET --> CHAIN["[主 Agent] + AGENT_FALLBACKS / 配置 fallbacks<br/>过滤未注册、去重"]
    CHAIN --> EXEC["按顺序 Agent.execute(job)"]
    EXEC -->|"Err：unavailable/timeout/transport/<br/>rejected/protocol（含 role 不匹配）"| ATT["attempts.push(ok:false)<br/>+ orchestrator 写 agent.fallback 事件<br/>+ trace 头部 agent.fallback<br/>+ usage.executor 追加 +fallback"]
    ATT --> MORE{"还有下一个?"}
    MORE -->|"是"| EXEC
    MORE -->|"否"| ALLERR["聚合错误 all agents failed<br/>planner: plan.failed；worker: 节点失败重试"]
    EXEC -->|"Ok(PlannerResponse)"| PDEC["orchestrator 映射/校验决策<br/>写对应 ContextEntry"]
    EXEC -->|"Ok(ExecuteResponse)"| QGATE{"status=done 且全部 checks passed?"}
    QGATE -->|"否（工作质量失败）"| QR["不回退 Agent；节点重试 / 人工返工"]
    QGATE -->|"是"| SUCCESS["上传产物 + node_result 写上下文"]
```

| 失败类型 | 判定 | 处理 |
|---|---|---|
| **Agent 通道失败** | `AgentRegistry.execute` 返回 `Err`：不可达、超时、5xx/4xx、非法响应、outcome role 与 job 不匹配 | 尝试回退链下一个 Agent；全部失败：Planner `plan.failed`（502）/ Worker 节点失败重试 |
| **工作质量失败** | Agent 返回 `ExecuteResponse`，但 `status != done` 或任一 check `passed=false`（gateway 会强制补齐产物/refusal 检查） | 不切换 Agent；`node_failed` 写上下文，节点按 `ORCH_MAX_ATTEMPTS` 重试或最终 failed |
| **Planner 无本地回退** | 未配置 ACP gateway / planner Agent 未注册 / 输出非法且重试耗尽 | 直接报错并记录 `plan.failed`；没有启发式/直连 LLM 备用计划 |

## 8. 任务生命周期与验收状态机

```mermaid
stateDiagram-v2
    [*] --> Running: Planner plan 创建 RootWork + 工单
    Running --> Running: 节点开始/完成/重试（node_result / node_failed 入上下文）
    Running --> Failed: 重试耗尽或依赖不可满足（root.failed）
    Running --> Verifying: 全部节点 done 且 checks 通过 + acceptance=human
    Running --> Closed: 全部节点 done 且 checks 通过 + acceptance=auto/rule（写 system acceptance）
    Verifying --> Running: 人工 reject（写 rejection + revision_note；重置产物/验证节点及下游）
    Verifying --> Closed: 人工 accept（写 acceptance，acceptance_by=user:<name>）
    Verifying --> Cancelled: 人工 cancel（写 cancel；pending/running 工单取消）
    Running --> Cancelled: 人工 cancel（写 cancel；DAG 只读归档）
    Failed --> Running: 人工 action=retry（写 retry；重置 failed 节点，attempt=0） 
    Failed --> [*]
    Closed --> [*]
    Cancelled --> [*]
```

- 验收策略：`auto`（默认，自动接受）、`rule`（规则验收，全部检查通过自动接受）、`human`（完成后 `verifying/pending` 等待人工）。
- 人工 action：`accept` / `reject` / `cancel` / `retry`（`retry` 仅允许 `Failed` root，重置 failed 节点并追加 `human [retry]` 上下文与 `root.retried` 事件）。
- 状态/工单/上下文同步：节点完成/失败/重置同步到 workitem-service；上下文与事件以追加日志形式持久化（详见 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)）。

## 9. 子项目与职责边界

| 子项目（层） | 进程/形态 | 负责 | 不负责 |
|---|---|---|---|
| `agent`（L3 抽象） | 库 | `Agent` trait、`AgentJob/AgentOutcome`、`AgentRegistry`、错误分类 | ACP/HTTP/文件/上下文存储 |
| `agent-context`（L3 抽象） | 库 | 原生会话 `{locate,read,encode}`、`ContextBridge`、canonical 转换、`AGENT_CONTEXT.md` 渲染 | 权威上下文板、DAG、调度 |
| `acp-agent`（L2 实现） | 库（orchestrator 内） | `impl Agent for AcpAgent`；HTTP 调 gateway、headers、错误映射 | ACP 协议/工作区/产物 |
| `contracts` | 库 | 序列化 DTO、`AGENT_SPI` 常量 | 业务逻辑 |
| `agent-orchestrator`（L4 应用） | 服务 `:8082` | AgentCatalog/Registry、SharedContext、Planner/Worker 编排、DAG、验收/返工/重试、运行实况聚合 | ACP 协议、prompt/产物收集、Web UI |
| `acp-gateway`（L1 ACP driver） | 服务 `:8085` | planner/worker 角色端点、上下文注入、工作区/产物/checks/部署、live/cancel/resume checkpoint | Agent 选择/回退、DAG/验收、共享上下文权威 |
| `acp-bridge`（L1 ACP driver） | 服务 `:8086` | ACP v1 客户端、适配器注册、会话/权限/tool_call、live/cancel | 角色语义、业务 JSON |
| `im-service` | 服务 `:8081` | IM 会话/消息/WS/卡片、Web 静态资源、WAL 持久化、runtime 代理 | 编排/执行 |
| `workitem-service` | 服务 `:8087` | 工单/关系/DAG ready/审计 | 执行、产物存储 |
| `artifact-service` | 服务 `:8084` | SHA-256 产物存储/下载 | 执行 |
| `web-client` | 前端源码 | 交互式 DAG、运行实况、工作台/卡片 UI | 业务后端 |

各子项目边界与文件见 [projects/README.md](../../../projects/README.md) 及 `projects/*/docs/README.md`。

## 10. 继续阅读

- 上下文数据模型、SPI、原生格式与恢复：[CONTEXT-LAYER.md](CONTEXT-LAYER.md)
- ACP 端点、会话过程、长任务监督与部署：[ACP-RUNTIME.md](ACP-RUNTIME.md)
- 领域对象、完整 API、环境变量、持久化、测试与证据：[SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)
