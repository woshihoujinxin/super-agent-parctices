# ACP 后端（Agent 的 ACP 实现）

> **ACP 不是抽象层**：中心抽象是 [`projects/agent`](../projects/agent/docs/README.md) 的 `Agent`；ACP 是它的一个实现后端——[`projects/acp-agent`](../projects/acp-agent/docs/README.md) 的 `impl Agent for AcpAgent`，通过 ACP driver（`acp-gateway` + `acp-bridge` + 本地 ACP agent 进程）执行 Planner/Worker job。
>
> 不再有 `agent-runtime`、`worker-runtime`、`WorkerRuntime` trait、`RuntimeRegistry`、`/api/runtimes`、`x-worker-agent`、`worker-runtime/v1`；无本地 LLM loop/CLI driver。确定性测试使用 `mock` ACP agent（`acp:mock`），仍走真实 `AcpAgent -> gateway -> bridge -> ACP stdio`。

## 1. 调用链

```mermaid
sequenceDiagram
    autonumber
    participant O as agent-orchestrator
    participant R as AgentRegistry（projects/agent）
    participant A as AcpAgent（projects/acp-agent）
    participant G as acp-gateway :8085
    participant C as agent-context（ContextBridge）
    participant B as acp-bridge :8086
    participant P as ACP agent 进程（opencode acp / mock ...）

    O->>R: execute(hint, AgentJob::Planner/Worker)
    R->>A: execute(job)
    alt Planner job
        A->>G: POST /api/planner/decide（PlannerRequest, x-acp-agent/model）
    else Worker job
        A->>G: POST /api/worker/execute（ExecuteRequest, x-acp-agent/model）
    end
    G->>C: read_latest_for_workspace(agent, workspace)（可选原生会话）
    G->>G: 写 AGENT_CONTEXT.md（共享上下文 + 可选 native）并注入 prompt
    G->>B: POST /api/acp/runs（AcpRunRequest{agent, role, cwd, prompt, model, permissions}）
    B->>P: ACP v1 stdio（initialize / session/new / session/prompt）
    P-->>B: session/update（agent_message_chunk、tool_call、permission...）
    B-->>G: AcpRunResponse{session_id, stop_reason, output, tool_calls, ...}
    G-->>A: PlannerResponse{decision JSON...} / ExecuteResponse{summary, artifacts, checks, trace, usage}
    A-->>R: AgentOutcome
```

- `AgentRegistry` 决定用哪个 `AcpAgent`/回退（`hint` = planner 定义 runtime 或 `ExecuteRequest.runtime`；default = `AGENT_DEFAULT`；fallback = `AGENT_FALLBACKS`）。
- `AcpAgent` 发送 `x-acp-agent`（请求头）；worker 还发 `x-acp-model`（如果 descriptor 有模型）。
- gateway 自身只认得角色端点与 ACP 适配器注册；它不知道抽象层的 Registry 策略。

## 2. acp-gateway 端点

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/health` | `implements="agent/v1"`、`driver="acp"`、`bridge_ok`、`role_bindings{planner,worker}`、运行/部署数 |
| GET | `/api/agents` | `role_bindings` + 代理 `acp-bridge /api/agents`（适配器可用性） |
| POST | `/api/planner/decide` | Planner job：`PlannerRequest` → `PlannerResponse`；agent/model 来源：请求字段（Planner AgentDefinition）> `x-acp-agent`/`x-acp-model` > `PLANNER_AGENT`/`ACP_PLANNER_MODEL`；`instructions` 仅来自请求 |
| POST | `/api/worker/execute` | Worker job：`ExecuteRequest` → `ExecuteResponse`；agent/model 来源：`x-acp-agent`/`x-acp-model` > `WORKER_AGENT`/`ACP_WORKER_MODEL` |
| GET | `/api/runs`、`/api/runs/{id}` | 最近运行记录（kind=planner/worker、agent、model、attempts、session_id、tool_calls、duration、error） |
| GET | `/api/deployments`、`/api/deployments/{root_id}` | 部署监管记录 |
| POST | `/api/deployments/{root_id}/stop` | 停止已部署的服务 |

### 2.1 Planner prompt / 输出契约

- system prompt 要求只输出一个 JSON：`decision: reply|confirm|plan`，plan 时含 `title/rationale/assumptions/acceptance/max_parallel/nodes[]`（key/title/description/instruction/kind/deps）。
- 输入 section：最近对话历史、共享上下文（`## 共享上下文...`）、可选原生会话（`## 读取到的历史原生会话...`）、AgentDefinition 扩展指令（`## AgentDefinition 扩展指令`）、会话、当前用户消息、决策规则、输出格式。
- 解析：从输出中提取带 `decision` 的 JSON；结构/节点 key 未知依赖/环校验失败 → 用 retry prompt 重试（最多 `GATEWAY_PLANNER_MAX_ATTEMPTS`）；仍失败返回 502 `{error}`。
- 返回 `PlannerResponse` 带 `source="acp:<agent>"`、`agent`、`acp_session_id`、`trace`。

### 2.2 Worker prompt / 产物 / 检查

- Prompt 含：WorkItem（root/node/attempt）、共享上下文（与工作区 `AGENT_CONTEXT.md` 一致）、可选历史原生会话、AgentDefinition 扩展指令、原始需求、本节点 `instruction`、节点说明、前置节点结果、驳回修订意见、工作区已有文件、交付与输出契约。
- agent 必须真实写文件；最后回复末尾给 fenced JSON：`{"summary":"...","checks":[{"name":"...","passed":true,"detail":"..."}]}`。
- gateway 在运行前后各做一次工作区快照：新增/修改文件收集为 `RuntimeArtifact`（≤16 个、≤512KB、UTF-8；跳过 `.db/.sqlite/.log/.exe/.png/.zip` 等数据库/日志/二进制/空文件）；`AGENT_CONTEXT.md` 在快照前写入，理论上不变化；若被改动会被发现（不鼓励修改）。
- 检查合并：agent checks + 强制「产物文件已落盘/交付物文件已落盘」+ `stop_reason=refusal` 失败 + 无 checks 时补「agent 完成执行」。
- `deploy.json`：worker 在工作区根目录写入/更新时，gateway 在节点结束后按白名单启动（node/python/python3/cargo/rustc，禁 shell）/替换、轮询 `health_url`、写部署记录与 checks；worker 内不应等待部署端口。
- 返回 `ExecuteResponse`：`usage.executor="acp-worker:<agent>"`、`artifacts`、`checks`、`trace`（ACP tool_call 映射）、`output{acp_session_id, acp_agent_name, stop_reason, files, artifact_names, has_artifact, skipped_files, deployment, ...}`。

## 3. acp-bridge

- 端点：`GET /health`、`GET /api/agents`、`POST /api/acp/runs`（`AcpRunRequest -> AcpRunResponse`）、`GET /api/runs`、`GET /api/runs/{id}`。
- 适配器注册：内置 `opencode`；`BRIDGE_AGENTS_CONFIG` 追加/覆盖 `{id, name, command, args, env, description}`（裸数组也接受），见 [scripts/examples/agents.json](../scripts/examples/agents.json) 与 [mock-agents.json](../scripts/examples/mock-agents.json)。
- 启动解析：裸命令名按 `PATH`/`PATHEXT` 查找（Windows 支持 `.cmd/.bat` 自动包 `cmd.exe /C`）；opencode 缺省自动解析 `opencode acp`；找不到适配器/命令时 `/api/agents` 报 `available=false`。
- 每次 run 启动一个 ACP 会话（`initialize` → `session/new` → `session/prompt`），权限请求按 `auto_approve_permissions` 处理；收集 `session/update` 的文本输出与 `tool_call/tool_call_update` 为 `ToolTraceStep`；返回 `acp_session_id`、`stop_reason`、`tool_calls`、token/权限统计；运行结果写 `runs.jsonl` 与内存记录（最近 100 条）。
- 错误：bridge 不可达 → gateway 返回 502；ACP agent 不可用/退出异常带 detail。

## 4. 环境变量

### gateway
| 变量 | 默认 |
|---|---|
| `ACP_BRIDGE_URL` | `http://127.0.0.1:8086` |
| `GATEWAY_WORKSPACE_ROOT` | `projects/acp-gateway/artifacts/workspaces` |
| `GATEWAY_DATA_DIR` | `projects/acp-gateway/artifacts/data` |
| `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` |
| `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 |
| `GATEWAY_PLANNER_TIMEOUT_MS` / `GATEWAY_WORKER_TIMEOUT_MS` | `120000` / `600000` |
| `GATEWAY_PLANNER_MAX_ATTEMPTS` / `GATEWAY_MAX_WORKER_RUNS` | `2` / `4` |
| `GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS` | `20000` |

### bridge
| 变量 | 默认 |
|---|---|
| `BRIDGE_BIND` | `127.0.0.1:8086`（main） |
| `BRIDGE_DATA_DIR` | `projects/acp-bridge/artifacts/data` |
| `BRIDGE_AGENTS_CONFIG` | 未设（内置 opencode） |
| `BRIDGE_DEFAULT_AGENT` | `opencode`（main） |
| `MOCK_AGENT_DELAY_MS` | `0`（mock worker 执行前延迟） |
| `ACP_OPENCODE_COMMAND` / `ACP_OPENCODE_ARGS` | 自动解析 |

### orchestrator 侧 Agent 绑定
见 [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md) §7：`PLANNER_AGENT`、`WORKER_AGENT`、`ACP_PLANNER_MODEL`、`ACP_WORKER_MODEL`、`PLANNER_INSTRUCTIONS`、`WORKER_INSTRUCTIONS`、`AGENT_DEFAULT`、`AGENT_FALLBACKS`、`ACP_AGENTS_CONFIG`。

## 5. 多 ACP agent 注册

1. bridge 侧：在 `BRIDGE_AGENTS_CONFIG` JSON 里声明命令（opencode / dsh / codex-acp / kode-acp / 自定义 ACP 兼容工具），确认 `GET :8086/api/agents` 的 `available=true`。
2. orchestrator 侧：在 `ACP_AGENTS_CONFIG` 里声明 `acp:<agent>` 的 name/description/model/instructions/base_url（见 [scripts/examples/orchestrator-agents.json](../scripts/examples/orchestrator-agents.json)），或用 `WORKER_AGENT=dsh` / `PLANNER_AGENT=...` 切换内置绑定。
3. 选择：`AGENT_DEFAULT` 指定默认执行绑定，`AGENT_FALLBACKS` 给出有序回退；每个 `ExecuteRequest.runtime` 可按节点覆盖（`AcpAgent` 会发 `x-acp-agent`）。
4. 查看：`GET :8082/api/agents`（Agent 池 + 定义）与 `GET :8086/api/agents`（适配器可用性）。

> 已实测：opencode ACP 全链路（见 §6）；dsh / kode 曾在基线做过启动与 ACP 握手验证，但本机 provider 凭证/模型配置未就绪，未做真实端到端；`codex-acp` 需要用户安装适配器。

## 6. 验证证据（最近一次）

- `cargo test -p acp-agent`（3）：Mock gateway 验证 Planner/Worker job 投递、`x-acp-agent`/`x-acp-model`、shared context/instructions 透传、健康探针、400/502/非法 JSON/不可达错误映射。
- `cargo test -p acp-gateway`（19）：prompt 注入（shared context/native/instructions）、`AGENT_CONTEXT.md` 写入且不算产物、planner 校验重试、worker 产物/checks/trace、headers 覆盖、部署与失败清理。
- 真实 opencode：`pwsh scripts/verify-opencode.ps1 -NoBuild` → **opencode E2E PASSED: 62 checks**（root `wi_be42495c7cbe`：planner 10.9s、root 43.4s、2 节点、7 次真实工具调用、7 项 checks、2 产物 `hello.js`/`README.md`、3 次 ACP 会话、无 `agent.fallback`；共享上下文板与 `AGENT_CONTEXT.md` 检查通过；日志 `.run/final-verify-opencode.log`，不入库）。
- 确定性 mock ACP：`e2e-smoke.ps1` 76 checks PASS、`verify-interactions.ps1` 56 checks PASS、UI 28 checks PASS、WS PASS（`-Deterministic` 仍经真实 gateway/bridge/ACP）。
- 历史 TodoList 基线（重构前 ACP-only 提交 `4156be4`）：`verify-todolist.ps1` **69 checks PASS**（7 节点/108 工具调用/13 产物/自动部署 `127.0.0.1:18420` + SQLite）；脚本已按新契约更新，待重跑。

## 7. 已知边界

- 一次 run 一个 ACP 会话；planner 与后续 worker 不共享 ACP session（共享的是 orchestrator 上下文板 + 工作区 `AGENT_CONTEXT.md` + 可选 native 导入）。
- planner workspace 与 per-root worker workspace 均在本机磁盘；分布式需共享卷/对象存储。
- `acp-gateway` 不包含 Agent 选择/回退（那是 `AgentRegistry` 的职责），也不保存共享上下文权威（那是 orchestrator 的职责）。
