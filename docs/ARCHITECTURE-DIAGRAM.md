# 架构图（Mermaid）

> 与 [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md)、[CONTEXT-LAYER.md](CONTEXT-LAYER.md)、[SYSTEM-DESIGN.md](SYSTEM-DESIGN.md) 配套。

## 1. 分层与子项目

```mermaid
flowchart TB
    subgraph UI["用户界面"]
        IM["im-service :8081<br/>IM API / WS / Web 客户端"]
    end

    subgraph L4["L4 应用编排 · agent-orchestrator :8082"]
        CAT["AgentCatalog<br/>planner:<agent> + worker:<agent> AgentDefinition"]
        CTX["SharedContext<br/>contexts.json + RootWork.shared_context"]
        ENG["Planner / Worker job 编排<br/>DAG / 工单 / 验收 / 返工 / 事件"]
        REG["AgentRegistry.execute(AgentJob)<br/>default / hint / fallbacks / attempts"]
        CAT --> ENG
        ENG <--> CTX
        ENG --> REG
    end

    subgraph L3["L3 抽象层"]
        AG["projects/agent · super-agent-agent<br/>trait Agent · AgentJob · AgentOutcome<br/>AgentRegistry · AgentError"]
        AC["projects/agent-context<br/>ContextAdapter · ContextBridge<br/>read / convert / inject"]
    end

    subgraph L2["L2 实现层"]
        AA["projects/acp-agent<br/>impl Agent for AcpAgent<br/>x-acp-agent / x-acp-model"]
    end

    subgraph L1["L1 ACP driver"]
        GW["acp-gateway :8085<br/>/api/planner/decide<br/>/api/worker/execute<br/>上下文注入 · 工作区 · 产物/checks · deploy"]
        BR["acp-bridge :8086<br/>ACP v1 客户端 · 适配器注册表"]
    end

    subgraph L0["L0 ACP agents（本地进程）"]
        OC["opencode acp（默认）"]
        OT["dsh acp / codex-acp / kode-acp"]
        MK["mock ACP agent（测试）"]
    end

    subgraph SUPPORT["支撑组件"]
        WI["workitem-service :8087<br/>工单 + parent/blocks + ready"]
        ART["artifact-service :8084<br/>SHA-256 产物存储"]
    end

    IM -->|"AgentTrigger + history"| ENG
    ENG -->|"卡片/反馈消息"| IM
    REG -.->|"依赖抽象"| AG
    AG -.->|"impl Agent"| AA
    AA -->|"HTTP JSON"| GW
    GW -->|"AcpRunRequest"| BR
    BR -->|"ACP stdio"| OC
    BR --> OT
    BR --> MK
    GW -.->|"ContextBridge SPI"| AC
    AC -.->|"读原生会话"| OC
    AC -.->|"读原生会话"| OT
    ENG -->|"物化/同步工单与关系"| WI
    ENG -->|"上传产物"| ART
    GW -->|"deploy.json 启动/健康检查"| APP["用户应用（Web/API/DB）"]
```

依赖方向只能是 `orchestrator → agent + agent-context` 与 `acp-agent → agent`；`agent` 不依赖 ACP/HTTP/文件系统；`agent-context` 不依赖 orchestrator/gateway；`acp-agent` 不依赖 `acp-gateway` crate。

## 2. Planner 流程（含共享上下文）

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant IM as im-service
    participant O as agent-orchestrator
    participant R as AgentRegistry
    participant A as AcpAgent
    participant G as acp-gateway
    participant C as agent-context
    participant B as acp-bridge
    participant P as ACP planner agent

    U->>IM: 发消息（@agent 或直接会话）
    IM->>O: AgentTrigger + history
    O->>O: 追加 ContextEntry{author:human, kind:request}
    O->>O: 取 Planner AgentDefinition + 会话 shared_context 快照
    O->>R: execute("acp:<planner>", AgentJob::Planner(PlannerRequest))
    R->>A: execute(job)
    A->>G: POST /api/planner/decide（agent/model/instructions/shared_context）
    G->>C: read_latest_for_workspace(agent, planner_workspace)
    C-->>G: Option<CanonicalTranscript>
    G->>G: 写 AGENT_CONTEXT.md + build_planner_prompt_with(shared context/native/instructions)
    G->>B: POST /api/acp/runs (role=planner)
    B->>P: initialize/session/new/session/prompt
    P-->>B: session/update + output
    B-->>G: AcpRunResponse{session_id, stop_reason, output, tool_calls}
    G->>G: parse JSON + validate DAG（失败用 retry prompt 重试）
    G-->>A: PlannerResponse{decision: reply|confirm|plan, source: acp:<agent>, trace}
    A-->>R: AgentOutcome::Planner
    R-->>O: AgentExecution{outcome, agent, attempts}
    O->>O: 映射/校验；写 planner:<agent> [reply|confirm|plan]
    alt reply / confirm
        O->>IM: 文本回复 / Confirm 卡片
    else plan
        O->>O: 创建 RootWork（shared_context 快照 + plan）+ 工单/DAG
        O->>IM: Work 卡（root/ticket_code/nodes）
    end
```

## 3. Worker 流程（共享上下文 + 质量闸 + 部署监管）

```mermaid
flowchart TD
    START["ready WorkItem（deps 全部 done）"] --> REQ["orchestrator 构造 ExecuteRequest<br/>instruction + dependency_results + revision_note<br/>instructions + shared_context=root 快照 + runtime?"]
    REQ --> REG["AgentRegistry.execute(hint, Worker job)"]
    REG -->|"选中 AcpAgent"| G["gateway /api/worker/execute<br/>x-acp-agent / x-acp-model"]
    G --> CTX["ContextBridge.read_latest_for_workspace<br/>写 AGENT_CONTEXT.md（snapshot before 之前）"]
    CTX --> SNAP1["snapshot_workspace(before)"]
    SNAP1 --> PROMPT["构造 worker prompt（共享上下文/native/instructions）<br/>→ acp-bridge → ACP worker agent<br/>在 workspaces/&lt;root_id&gt;/ 真实读写/跑命令"]
    PROMPT --> SNAP2["snapshot_workspace(after)"]
    SNAP2 --> COLLECT["收集新增/修改文件为 artifacts（≤16、≤512KB）<br/>跳过 db/log/二进制/空文件；AGENT_CONTEXT.md 视为上下文"]
    COLLECT --> REPORT["解析 summary/checks；合并强制检查<br/>refusal/无产物/无 checks"]
    REPORT --> DEPLOY{"deploy.json 变化?"}
    DEPLOY -->|"是"| SUP["白名单启动/替换 + 健康检查<br/>写入 checks + deployments.json"]
    DEPLOY -->|"否"| RESP
    SUP --> RESP["ExecuteResponse{status, summary, artifacts, checks, trace, usage}"]
    RESP --> GATE{"Agent 通道失败?"}
    GATE -->|"Err"| FALLBACK["AgentRegistry 尝试下一 fallback<br/>记录 agent.fallback + trace + usage +fallback"]
    FALLBACK -->|"全部失败"| NODEFAIL["节点失败/重试"]
    GATE -->|"Ok"| QUAL{"status=done 且全部 checks passed?"}
    QUAL -->|"否（工作质量失败，不回退）"| RETRY["节点失败：重试/返工（记录 node_failed 上下文）"]
    QUAL -->|"是"| DONE["上传产物 → node_result 上下文（root + conversation）<br/>更新工单/Work 卡；全部完成 → finalize"]
```

## 4. Agent 选择与回退

```mermaid
flowchart LR
    H["hint：Planner runtime / ExecuteRequest.runtime"] --> C{"hint 非空?"}
    C -->|"是"| P["主 Agent = hint"]
    C -->|"否"| D{"AGENT_DEFAULT / 配置 default_agent?"}
    D -->|"有"| P2["主 Agent = default"]
    D -->|"无"| P3["主 Agent = acp:&lt;WORKER_AGENT&gt;"]
    P --> CHK{"已注册?"}
    P2 --> CHK
    P3 --> CHK
    CHK -->|"否"| ERR["Err：unknown_agent / 不可执行"]
    CHK -->|"是"| CHAIN["chain = [主 Agent] + 已注册且去重的 fallbacks"]
    CHAIN --> EXEC["依次 execute(job)"]
    EXEC -->|"Ok 且 outcome role == job role"| OK["AgentExecution{outcome, agent, attempts}"]
    EXEC -->|"Err / role 不匹配"| NEXT{"还有下一个?"}
    NEXT -->|"有"| EXEC
    NEXT -->|"无"| ALLERR["Err：all agents failed（聚合每个 attempt）"]
```

## 5. 验收状态机

```mermaid
stateDiagram-v2
    [*] --> Running: Planner plan 创建 root / 工单
    Running --> Running: 节点完成/重试/失败重试（node_result / node_failed 入上下文）
    Running --> Failed: 节点重试耗尽或依赖不可满足（root.failed）
    Running --> Verifying: 全部节点 done + checks 通过 + acceptance=human（pending 交付）
    Running --> Closed: 全部节点 done + checks 通过 + acceptance=auto/rule（system acceptance 入上下文）
    Verifying --> Running: 人工 reject（rejection 入上下文 + revision_note → 重置产物/验证节点下游返工）
    Verifying --> Closed: 人工 accept（acceptance 入上下文 + acceptance_by=user/&lt;name&gt;）
    Verifying --> Cancelled: 人工 cancel（cancel 入上下文，DAG 只读归档）
    Running --> Cancelled: 人工 cancel
    Failed --> [*]
    Closed --> [*]
    Cancelled --> [*]
```

## 6. 上下文抽象层（读取 / 转换 / 注入）

```mermaid
flowchart TB
    subgraph AUTH["权威共享上下文（orchestrator）"]
        BOARD["contexts.json（按 conversation_id，最近 40 条）"]
        SNAP["RootWork.shared_context（root 快照）"]
        API["GET /api/contexts/{conversation_id}<br/>GET /api/roots/{id}"]
    end

    subgraph JOBS["随 job 下发"]
        PR["PlannerRequest.shared_context<br/>+ agent/model/instructions"]
        ER["ExecuteRequest.shared_context<br/>+ instructions + revision_note"]
    end

    subgraph BRIDGE["projects/agent-context"]
        CB["ContextBridge"]
        OA["OpenCodeAdapter<br/>session/message/part JSON"]
        CA["CodexAdapter<br/>rollout-*.jsonl[.zst]"]
        DA["DshAdapter<br/>session.v4.jsonl[.zstd]"]
        MA["MockAdapter<br/>JSON"]
        RENDER["render_context_markdown<br/>render_shared_context / render_transcript"]
    end

    subgraph NATIVE["原生 agent 存储（只读读取/显式导入）"]
        N1["~/.local/share/opencode/storage"]
        N2["~/.codex/sessions"]
        N3["~/.dsh/sessions"]
    end

    BOARD --> API
    BOARD --> PR
    SNAP --> ER
    PR --> GW["acp-gateway"]
    ER --> GW
    GW --> CB
    CB --> OA --> N1
    CB --> CA --> N2
    CB --> DA --> N3
    CB --> MA
    OA --> CANON["CanonicalTranscript"]
    CA --> CANON
    DA --> CANON
    CANON --> RENDER
    GW --> RENDER
    RENDER --> BOARDMD["工作区 AGENT_CONTEXT.md<br/>+ prompt 注入 section"]
    CB -->|"inject_session(source→target)"| ENCODE["目标 adapter encode()<br/>安装到目标原生存储（格式转换）"]
```

## 7. 数据与持久化

```mermaid
flowchart LR
    ORCH["agent-orchestrator"] -->|"roots.json / contexts.json / events.jsonl"| OD["projects/agent-orchestrator/artifacts/data"]
    GW["acp-gateway"] -->|"runs.jsonl / gateway-runs.jsonl / deployments.json / workspaces/<root_id>/"| GD["projects/acp-gateway/artifacts/data + workspaces"]
    BR["acp-bridge"] -->|"runs.jsonl"| BD["projects/acp-bridge/artifacts/data"]
    WI["workitem-service"] -->|"tickets/relations/events"| WD["projects/workitem-service/artifacts/data"]
    ART["artifact-service"] -->|"artifacts.json + content"| AD["projects/artifact-service/artifacts/data"]
    IM["im-service"] -->|"state.json"| ID["projects/im-service/artifacts/data"]
```
