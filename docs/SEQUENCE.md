# 时序图与交互流程

> 配套：[AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md) · [CONTEXT-LAYER.md](CONTEXT-LAYER.md) · [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)。图中 `AgentRegistry` 在 `projects/agent`，`AcpAgent` 在 `projects/acp-agent`，`AgentCatalog` 在 `orchestrator/agents.rs`。

## 1. Planner Agent 流程

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant IM as im-service :8081
    participant O as agent-orchestrator :8082
    participant REG as AgentRegistry (agent)
    participant AA as AcpAgent (acp-agent)
    participant GW as acp-gateway :8085
    participant CTX as agent-context
    participant BR as acp-bridge :8086
    participant P as ACP planner agent

    U->>IM: 消息（直接会话 / 群聊 @agent）
    IM->>O: POST /api/triggers {AgentTrigger + history}
    O->>O: append ContextEntry(author=human, kind=request) 到会话上下文
    O->>O: 取 catalog.planner: {agent, model, instructions, runtime=acp:<agent>}
    O->>REG: execute(Some(planner.runtime), AgentJob::Planner(PlannerRequest{shared_context,...}))
    REG->>REG: resolve_chain(hint) + 记录 attempt
    REG->>AA: execute(&AgentJob::Planner)
    AA->>GW: POST /api/planner/decide (PlannerRequest; x-acp-agent/model)
    GW->>CTX: read_latest_for_workspace(agent, planner workspace)（可选）
    CTX-->>GW: Option<CanonicalTranscript>
    GW->>GW: 写 planner AGENT_CONTEXT.md；build prompt（history + shared_context + native + instructions）
    GW->>BR: POST /api/acp/runs {role:planner, agent, cwd, prompt, model, auto_approve:false}
    BR->>P: ACP initialize → session/new → session/prompt
    P-->>BR: session/update: agent_message_chunk / tool_call
    BR-->>GW: AcpRunResponse{acp_session_id, stop_reason, output, tool_calls}
    GW->>GW: parse_planner_output（JSON+DAG 校验；非法用 retry prompt 重试 ≤2）
    GW-->>AA: PlannerResponse{decision, source=acp:<agent>, trace, session_id}
    AA-->>REG: AgentOutcome::Planner(response)
    REG-->>O: AgentExecution{outcome, agent, attempts}
    O->>O: 归一化 key/kind、DAG 校验、人工验收覆盖；追加 planner:<agent> [reply|confirm|plan]
    alt reply
        O->>IM: AgentFeedback(reply) → 文本消息
    else confirm
        O->>IM: AgentFeedback(confirm, ConfirmCard{question,hints})
    else plan
        O->>O: 创建 RootWork（shared_context 快照+plan 条目）+ WorkNode DAG
        O->>WI: materialize root/task 工单 + parent/blocks 关系
        O->>IM: Work 卡（初始进度）
        O->>O: ensure_root_running → Worker 调度
    end
    IM-->>U: WS message.created / updated（卡片/文本）
```

关键点：无本地 planner 回退。Agent 未注册/不可达/输出非法（重试耗尽）时 `POST /api/triggers` 返回 502 并写 `plan.failed`；`reply/confirm/plan` 全部写入共享上下文。

## 2. Worker Agent 流程

```mermaid
sequenceDiagram
    autonumber
    participant O as agent-orchestrator
    participant REG as AgentRegistry
    participant AA as AcpAgent
    participant GW as acp-gateway
    participant CTX as agent-context
    participant BR as acp-bridge
    participant W as ACP worker agent（共享工作区）
    participant ART as artifact-service
    participant WI as workitem-service

    O->>O: ready_node_keys() 取 ≤max_parallel 节点；status=running, attempt+1
    O->>O: 构造 ExecuteRequest{instruction,deps,revision_note,instructions,shared_context=root快照,runtime?}
    O->>REG: execute(req.runtime, AgentJob::Worker(req))
    REG->>AA: execute(&AgentJob::Worker)
    AA->>GW: POST /api/worker/execute (x-acp-agent/x-acp-model)
    GW->>CTX: read_latest_for_workspace(agent, root workspace)
    GW->>GW: 写 AGENT_CONTEXT.md；snapshot_workspace(before)
    GW->>GW: build_worker_prompt_with(shared_context + native + instructions)
    GW->>BR: POST /api/acp/runs {role:worker, agent, cwd=per-root workspace, auto_approve:true}
    BR->>W: ACP session/prompt；agent 在工作区真实读写文件/运行命令
    W-->>BR: tool_call / tool_call_update / output
    BR-->>GW: AcpRunResponse{output, tool_calls, stop_reason}
    GW->>GW: snapshot_workspace(after) → collect_changed_artifacts（≤16、≤512KB，跳过 db/log/二进制）
    GW->>GW: parse summary/checks + 强制检查 + refusal 检查 + deploy.json 监管（启动/健康检查）
    GW-->>AA: ExecuteResponse{status, summary, artifacts, checks, trace, usage=acp-worker:<agent>}
    AA-->>REG: AgentOutcome::Worker
    REG-->>O: AgentExecution
    O->>O: 质量闸：status==done 且所有 checks passed？（否则工作质量失败，不回退）
    O->>ART: POST /api/artifacts（每个产物）
    ART-->>O: ArtifactMeta{id, digest, url}
    O->>O: node.result=NodeResult；append_root_context(worker:<key> [node_result])
    O->>WI: apply_execution(mark_done/mark_retry/mark_failed)
    alt 全部 DAG 节点完成
        O->>O: finalize_root：合并产物/checks/bundle；auto/rule→closed；human→verifying
        O->>CTX: system[acceptance] / 等待人工验收
        O->>IM: Delivery 卡 + 交付摘要
    end
```

### 2.1 Agent 失败/回退语义

```mermaid
sequenceDiagram
    autonumber
    participant O as orchestrator
    participant REG as AgentRegistry
    participant A1 as AcpAgent(acp:codex)（失败）
    participant A2 as AcpAgent(acp:opencode)（回退）

    O->>REG: execute(hint=acp:codex, job)
    REG->>A1: POST gateway（x-acp-agent: codex）
    A1-->>REG: Err（超时/不可达/5xx/4xx/非法 JSON）
    REG->>REG: attempts += {ok:false, kind, error}
    REG->>A2: execute(job)
    A2-->>REG: Ok(AgentOutcome)
    REG-->>O: AgentExecution{agent=acp:opencode, attempts=[failed, ok]}
    O->>O: 写 agent.fallback 事件；trace 前置 agent.fallback 步骤；usage.executor += "+fallback"
    Note over O: 若全部 Agent 失败 → 聚合错误：planner 走 plan.failed<br/>worker 节点失败/重试。Agent 正常返回但 checks 失败 → 工作质量失败，不切换 Agent。
```

### 2.2 Worker 质量失败与重试

```mermaid
sequenceDiagram
    autonumber
    participant O as orchestrator
    participant A as Worker Agent
    participant H as 人类

    O->>A: attempt=1 执行节点
    A-->>O: ExecuteResponse{status:done, checks:[{passed:false}]}
    O->>O: 判定质量校验未通过（不回退 Agent）
    O->>O: node_failed 写共享上下文；node.last_error；attempt < max_attempts → 重置 pending
    O->>A: attempt=2 执行（shared_context 含 node_failed）
    A-->>O: status:done, checks 全部 passed
    O->>O: node_result 写共享上下文；节点 done
    alt acceptance=human
        O->>H: Delivery 卡 pending；人工驳回 + 意见
        O->>O: rejection 写上下文 + revision_note；重置产物/验证节点及下游
        O->>A: 返工执行（prompt 含 revision_note + shared_context 中的 rejection）
    end
```

## 3. 人工验收：驳回 → 返工 → 接受

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant IM as im-service
    participant O as orchestrator
    participant WI as workitem-service
    participant W as Worker Agent
    participant S as 共享上下文板

    O->>IM: Delivery 卡（acceptance.state=pending，root=verifying）
    U->>IM: POST /api/agent/actions {action:reject, text:"补充说明"}
    IM->>O: AgentAction(reject)
    O->>S: append_root_context(human:<id> [rejection])
    O->>O: root.running, acceptance_state=rejected, revision_note=意见；bundle 清空
    O->>O: 重置产物/验证节点及下游为 pending（attempt=0）
    O->>WI: reset_node + sync_root；新增 node.started 后重新执行
    O->>W: 返工 Worker job（shared_context 含 rejection；prompt 含 revision_note）
    W-->>O: 新产物/checks
    O->>O: 重新 finalize：root.verifying / bundle 新摘要
    O->>IM: Delivery 卡（pending，摘要标记已按驳回意见修订）
    U->>IM: POST /api/agent/actions {action:accept}
    IM->>O: AgentAction(accept)
    O->>S: append_root_context(human:<id> [acceptance])
    O->>O: root.closed, acceptance_state=accepted, acceptance_by=user:<name>
    O->>WI: sync_root（工单 closed/accepted）
    O->>IM: Delivery 卡 updated（accepted）
```

取消：`action=cancel` → 待执行/运行中节点及工单取消、root `cancelled`，追加 `cancel` 上下文，旧 DAG 只读归档。

## 4. 上下文层：读取 → 转换 → 注入原生会话

```mermaid
sequenceDiagram
    autonumber
    participant CLI as 调用方（orchestrator/ops）
    participant CB as ContextBridge
    participant SRC as 源 ContextAdapter（如 opencode）
    participant TGT as 目标 ContextAdapter（如 codex）
    participant FS as 原生存储/目标目录
    participant GW as acp-gateway

    CLI->>CB: inject_session("opencode", hint{session_id?/workspace?}, "codex", target_root, new_session_id)
    CB->>SRC: locate(hint)
    SRC->>FS: 扫描 session JSON / message / part
    SRC-->>CB: SessionRef{path, session_id, workspace}
    CB->>SRC: read(SessionRef)
    SRC-->>CB: CanonicalTranscript{source_agent, session_id, workspace, messages[]}
    CB->>TGT: encode(transcript, EncodeTarget{session_id, workspace})
    TGT-->>CB: EncodedFile[]（Codex rollout JSONL 等目标原生格式）
    CB->>FS: install_encoded_files(target_root)（校验无 .. / 无绝对路径）
    CB-->>CLI: InjectionOutcome{same_agent:false, files, transcript, prompt_block}

    Note over CB,FS: 同类型（opencode→opencode）同样读原生文件，<br/>按目标适配器 encode 原生布局（same_agent=true）。

    GW->>CB: read_latest_for_workspace(agent, cwd)
    CB-->>GW: Option<CanonicalTranscript>（无则 None，不阻塞）
    GW->>GW: render_context_markdown(agent, shared_entries, native?)
    GW->>FS: 写 workspace/AGENT_CONTEXT.md（worker 在 snapshot before 之前）
    GW->>GW: 在 prompt 注入 shared_context / native / AgentDefinition instructions
```

## 5. 测试时序（确定性 mock ACP 与真实 opencode）

```mermaid
sequenceDiagram
    autonumber
    participant T as 测试脚本（e2e-smoke / interactions / opencode-e2e）
    participant IM as im-service
    participant O as orchestrator
    participant AA as AcpAgent
    participant GW as acp-gateway
    participant BR as acp-bridge
    participant AG as ACP agent（mock 或 opencode）

    T->>IM: POST /api/conversations/c_agent/messages
    IM->>O: AgentTrigger
    O->>AA: AgentJob::Planner（AgentRegistry）
    AA->>GW: /api/planner/decide
    GW->>BR: AcpRunRequest(role=planner)
    BR->>AG: ACP stdio（mock-acp-agent.mjs / opencode acp）
    AG-->>T: 通过 IM/Orchestrator API 观察到 Work/Delivery 卡与工单
    T->>O: GET /api/agents → Agent SPI + definitions
    O-->>T: agent/v1 · acp:<agent> · planner/worker 定义
    AG-->>O: Worker jobs 经同一链路返回产物/checks/trace
    T->>O: GET /api/contexts/c_agent + GET /api/roots/{id}
    O-->>T: 共享上下文 request/plan/node_result/rejection/acceptance(/cancel)
    T->>T: 校验工作区 AGENT_CONTEXT.md、产物下载一致性、工单关系、审计事件
```

## 6. 验证矩阵（最近一次实际运行）

| 测试 | 覆盖流程 | 结果 |
|---|---|---|
| `cargo test --workspace` | 63 单元/集成测试：Agent 抽象 4、agent-context 5（含 zstd/跨格式转换）、acp-agent 3、acp-gateway 19、orchestrator 12、acp-bridge 5、契约 2、IM 4、工单 5、产物 2、super-agent 1 等 | **63 passed** |
| `scripts/e2e-smoke.ps1`（-Deterministic） | `/api/agents`、reply/confirm/plan、DAG/工单、产物、驳回/返工/接受、群聊、共享上下文板、`AGENT_CONTEXT.md`、事件与工单审计 | **76 PASS**（exit 0） |
| `scripts/verify-interactions.ps1 -NoBuild` | reply/confirm/plan、普通群/无 Agent 群/直接会话、auto/rule/human 验收、pending→rejected→pending→accepted、cancel、上下文板全 kind（含 cancel）、root 快照、`AGENT_CONTEXT.md`、审计 | **56 checks PASS** |
| `node scripts/ui-check.mjs` | 浏览器 UI 首页/交付/待验收/返工/接受/群聊 + 6 张截图 | **28 checks PASS** |
| `node scripts/ws-check.mjs` | WebSocket hello + 用户消息 + Agent 回复事件 | **PASS** |
| `scripts/verify-opencode.ps1 -NoBuild` | 真实 opencode：`/api/agents`（agent/v1、planner+worker 定义、无 fallback）、planner 10.9s、root 43.4s、2 节点、7 真实工具调用、7 checks、2 产物、3 ACP 会话、共享上下文板 + `AGENT_CONTEXT.md`、工单/卡片/审计 | **62 checks PASS** |
| `scripts/verify-todolist.ps1 -NoBuild`（历史基线 commit `4156be4`，重构前） | 群聊 TodoList 全栈：7 节点 DAG、108 工具调用、13 产物、自动部署 127.0.0.1:18420、SQLite `data/todos.db` CRUD | **69 checks PASS**（脚本已更新，本轮未重跑 21 分钟全链路） |

> 日志均在仓库 `.run/`（已 gitignore），不随提交入库；可重跑上述命令复现。
