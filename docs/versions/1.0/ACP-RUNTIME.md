# ACP 后端（acp-gateway + acp-bridge）

ACP 是 `Agent` 抽象的一种实现后端；本文件只描述 ACP 后端自身：HTTP 端点、ACP 会话过程、Planner/Worker 通道规则、长任务监督、产物/checks/部署与适配器启动。整体分层、角色数据流和时序见 [ARCHITECTURE.md](ARCHITECTURE.md)；环境变量总表见 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md) §5。

## 1. 职责边界

| 组件 | 负责 | 不负责 |
|---|---|---|
| `projects/acp-agent`（库，orchestrator 内） | 把 `AgentJob` 转成 HTTP 调用 `/api/planner/decide` 或 `/api/worker/execute`；`x-acp-agent`/`x-acp-model`；错误分类 | ACP 协议、prompt、工作区、产物 |
| `acp-gateway :8085` | 角色端点、prompt/输出契约、上下文物化与注入、工作区/产物/checks/trace、长任务监督、`deploy.json` 部署、运行/live 记录 | Agent 选择/回退（`AgentRegistry`）、DAG/验收、SharedContext 权威存储 |
| `acp-bridge :8086` | ACP v1 客户端、适配器注册与启动、会话/权限/`session/update`、live 快照、取消进程 | 业务 JSON/角色语义、校验 plan/checks |
| 外部 ACP 适配器进程 | LLM/工具循环（opencode/dsh/codex-acp/pi-acp/zcode-acp/codebuddy/claude-agent-acp/mock） | 平台编排逻辑 |

## 2. 端点

### 2.1 acp-gateway（`:8085`）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/health` | `status`、`implements="agent/v1"`、`driver="acp"`、`bridge_ok`、`role_bindings{planner,worker}`、运行/部署计数 |
| GET | `/api/agents` | `role_bindings` + 代理 bridge `/api/agents`（适配器可用性） |
| POST | `/api/planner/decide` | `PlannerRequest -> PlannerResponse`。agent：请求 `agent` > `x-acp-agent` > `PLANNER_AGENT`；model：请求 `model` > `ACP_PLANNER_MODEL`（planner 端点不读取 `x-acp-model`；worker 才用 header）；`instructions` 仅来自请求（Planner AgentDefinition），不会被 Worker 绑定覆盖 |
| POST | `/api/worker/execute` | `ExecuteRequest -> ExecuteResponse`。agent/model：`x-acp-agent`/`x-acp-model` > `WORKER_AGENT`/`ACP_WORKER_MODEL` |
| GET | `/api/runs`、`/api/runs/{id}` | 最近运行审计（kind/agent/model/attempts/tool_calls/status/error/duration/session） |
| GET | `/api/live` | 当前/最近 live 运行快照：kind、status、phase、root/node、agent/model、elapsed_ms、activity、output_chars、tool_count、acp_session_id、error 等；gateway 启动时从 `gateway-runs.jsonl` 恢复最近 60 条历史记录（phase=done，保留 agent/model/session/耗时/工具数；流式细节与 tool_steps 不保留） |
| GET | `/api/deployments`、`get /api/deployments/{root_id}` | 部署记录（`deployments.json`） |
| POST | `/api/deployments/{root_id}/stop` | 停止已部署服务 |

### 2.2 acp-bridge（`:8086`）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/health` | 服务状态、适配器数量、最近运行数 |
| GET | `/api/agents` | 适配器：`id/name/description/command/args/available/is_default`（不泄露 env） |
| POST | `/api/acp/runs` | 执行一次 ACP 会话：`AcpRunRequest{agent?, role, cwd, prompt, model?, timeout_ms?, auto_approve_permissions?, run_id?, acp_session_id?, auto_resume?, attachments?}` → `AcpRunResponse{run_id, agent, role, acp_session_id, resumed, resume_mode, agent_name, agent_version, stop_reason, output, thought_text, thought_chars, tool_calls[], permission_grants, permission_denials, context_tokens, context_window, model_requested, duration_ms}`；`run_id` 可选由调用方指定，便于 gateway 轮询 `/api/acp/live/{id}` |
| GET | `/api/acp/runs`、`/api/acp/runs/{id}` | 最近 100 次运行记录（内存）+ `runs.jsonl` |
| GET | `/api/acp/live`、`/api/acp/live/{id}` | 正在运行的 ACP 会话实时快照（streamed 文本、`thought_text`/`thought_chars`、当前工具、活动、updated_at、tool_calls 状态） |
| GET | `/api/acp/sessions?agent=&cwd=` | 调所用适配器的 `session/list` 列出原生会话（不发送 prompt；仅声明该能力的适配器支持） |
| POST | `/api/acp/runs/{id}/cancel` | 取消进行中的 ACP run 并终止对应子进程 |

> Web 的运行实况页不直接连 gateway/bridge，而是请求 `im-service /api/runtime` → `orchestrator /api/runtime` → 聚合 `/api/live` 与任务记录（见 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)）。

## 3. ACP 会话过程（bridge 内部）

```mermaid
sequenceDiagram
    autonumber
    participant GW as acp-gateway
    participant BR as acp-bridge
    participant P as ACP 适配器子进程

    GW->>BR: POST /api/acp/runs
    BR->>BR: resolve adapter command（PATH/PATHEXT/.cmd 规范化）<br/>登记 LiveRun
    BR->>P: spawn（stdio 换行 JSON-RPC 2.0）
    BR->>P: initialize {protocolVersion: 1}
    P-->>BR: agentInfo
    BR->>P: session/new {cwd: 绝对路径, mcpServers: []}
    P-->>BR: sessionId (ses_...)
    opt 请求指定 model
        BR->>P: session/set_config_option {configId: "model", value: model}
    end
    BR->>P: session/prompt {prompt: [{type:"text", text}]}
    loop 直到 prompt 返回或超时/取消
        P-->>BR: session/update：
        Note over P,BR: agent_message_chunk → output<br/>agent_thought_chunk → thought_chars + thought_text<br/>tool_call/tool_call_update → ToolTraceStep + activity<br/>usage_update → context_tokens
        P-->>BR: session/request_permission
        alt auto_approve_permissions=true
            BR-->>P: allow_once / allow_always（无允许项则 Cancelled）
        else false
            BR-->>P: Cancelled（deny）
        end
        Note over BR: gate 每 300ms 读 /api/acp/live 镜像到 gateway live
    end
    BR-->>GW: AcpRunResponse（output/stop_reason/tool_calls/session）
    BR->>P: 关闭 stdio / 终止进程（超时或 cancel 时）
```

- 一次 HTTP run = 一个 ACP 适配器子进程；默认新建 session，也可传 `acp_session_id`（或 `auto_resume=true`）复用已有会话：优先 `session/resume`，失败回退 `session/load`，响应用 `resumed`/`resume_mode` 标明。`session/list` 可查询原生会话；跨 job 上下文仍由 gateway prompt 与共享上下文提供。
- **思考文本**：`agent_thought_chunk` 除了累计 `thought_chars`，还会保留尾部最多 32K 字符到 `thought_text`（live 快照与 `AcpRunResponse` 都返回），供 H5 折叠展示。
- **附件/图片**：`AcpRunRequest.attachments` 携带本地附件路径与 MIME。`acp-bridge` 在 `initialize` 读取 `promptCapabilities.image`；支持时把 `image/*`（单张 ≤8MB）转为 `ContentBlock::Image`（base64 + mimeType）随 `PromptRequest` 发送，文本 prompt 仍保留并列出工作区 `uploads/` 路径；不支持图片的 agent 只收到文本路径提示，由文件/代码工具读取。
- `timeout_ms` 解析：请求值限制在 `[1000, BRIDGE_MAX_TIMEOUT_MS]`，否则 `BRIDGE_DEFAULT_TIMEOUT_MS`（默认 1h；最大 24h）。超时会终止进程并返回错误。
- 权限策略：worker/planner 请求各自设置 `auto_approve_permissions`（worker=true，planner=false）；权限事件与工具调用进入 `tool_calls`。

## 4. Planner 通道规则

- **用户消息来源**：gateway 不直连 IM；用户消息由 `AgentTrigger.text` 经 orchestrator 转为 `PlannerRequest.text` 后随 `/api/planner/decide` 请求体传入（并附 `history`、`shared_context`、`instructions`）。完整传播链见 [ARCHITECTURE.md](ARCHITECTURE.md) §4.0。
- Prompt：系统角色（planner，不执行文件/命令）+ 最近对话历史 + `SharedContext` + 可选原生会话 + AgentDefinition instructions + 会话信息 + `req.text`（`## 当前用户消息`）+ 决策/拆分规则 + 严格 JSON 输出契约。
- 输出 `{decision: reply|confirm|act|plan, ...}`；`act` 直接执行（`instruction` 为给 worker 的直接执行指令，不经 DAG 拆分与依赖校验）；`plan` 节点 1–8 个，`key/title/description/instruction/kind/deps`；`acceptance` 为 `auto|rule|human`。gateway 校验 JSON、key 唯一、未知依赖、环；先把节点 `kind` 归一为规范值（`build/test/doc/verify/act/...`，模型常输出 `backend/frontend/testing/deploy/docs` 等同义词或省略 kind，与 orchestrator 归一规则一致）；对 `plan` 的**依赖完整性**（多节点不允许全空 `deps`；`test`→`build`；写 `deploy.json` 的部署节点→全部 `build`；部署后验证→部署节点；`doc`/README→build/test；独立 `design` 节点必须有下游依赖，引用其设计文档如 `docs/design.md` 的节点必须依赖它）先按阶段规则**自动补齐缺失/竞态依赖边**（写入 stderr 并在 `rationale` 末尾注明「平台已按阶段规则自动补齐依赖边」，避免真实模型忽略 prompt 时整单失败），再做依赖完整性校验；结构性非法（JSON 非法、未知依赖、环等）带具体错误生成 retry prompt 让 planner 重写（`GATEWAY_PLANNER_MAX_ATTEMPTS`，默认 2，最大 3）。
- 拆分规则（prompt + 默认 persona）：`reply` 闲聊/问答；`confirm` 缺关键信息（1 个问题 + 2–4 个建议）；**`act` 快速通道**：探测/检查/验证/诊断/单目标小任务（SSH/端口连通性、配置/日志检查、单会话 ≤3 分钟、外部调用 ≤3–5 次）默认 `act`，直接执行并回答，不拆 DAG、不强制报告/文件；禁止把探测类任务拆成 inspect→probe×N→report、禁止在用户没要求报告时自动加 `doc`/`produce` 汇总节点；`plan` 复杂工作，单节点只做一个可独立验收的交付物/文件/阶段，避免把“调研+对比+写报告”或“后端+前端+测试+部署”塞进一个节点；调研/对比按对象/维度并行拆 2–4 个资料节点 → 汇总/对比 → 报告；文档/报告按“收集 → 分析/对比 → 撰写 → 校验”；软件按（可选）设计契约 → 后端 → 前端 → 测试 → 自动部署 → 部署后验证 → 文档分阶段，设计契约推荐内联进实现节点 instruction（保留独立 design 节点时所有实现节点必须依赖它）；依赖边（`deps`）按真实前后置补齐（见上）；单节点默认 1–3 个外部来源，预计超过 5–6 分钟或来源 >3 时继续拆分；每个调研对象一个 collect 节点（可并行）；`max_parallel` 取 DAG 最宽一层可并行节点数（2–4，不固定写 1），orchestrator 默认 4 并会把 planner 给的值提升到不低于 DAG 并行宽度（`plan_parallel_width`，上限 4）。完整路由矩阵/过度拆分红线见 [BEST-PRACTICES.md](BEST-PRACTICES.md)。
- 返回 `PlannerResponse{decision, reply/question/hints, instruction?, rationale, assumptions, title, acceptance, max_parallel, nodes[], source="acp:<agent>", agent, acp_session_id, trace[]}`。
- 失败：bridge 不可达/超时/非法输出重试耗尽 → HTTP 502 `{error:"planner agent failed: ..."}`；orchestrator 记录 `plan.failed`。

## 5. Worker 通道规则

### 5.1 Prompt 组成

- WorkItem：`root`、`node key · title (kind)`、`attempt`；共享上下文（与工作区 `AGENT_CONTEXT.md` 一致）；可选原生会话；AgentDefinition instructions；原始用户需求；本节点 `instruction`；节点说明；前置节点结果；驳回修订意见；工作区已有文件；交付/输出契约。
- 若上次失败留下 `RESUME_<key>.md`：prompt 注入“断点续跑”段，要求先检查 `partial_files` 中已写文件，只续写缺失/修复部分，不重写已有完整文件，结束时输出 fenced JSON `summary/checks`。
- 约束：只在共享工作区（`workspaces/<root_id>/`）写交付文件；不修改 `AGENT_CONTEXT.md`、`RESUME_*.md`；调研类任务限制请求超时/重试/并发、缓存 `data/raw/`、每来源立即落盘（由 persona/instruction 约束）；数据库/持久化数据置于工作区 `data/`。
- **`kind=act` 快速通道**：prompt 注入「快速通道 act（直接执行，不拆 DAG）」段，要求直接用工具完成用户需求，把面向用户的结论、关键证据、未覆盖/风险写进最终 `summary`；不强制写文件/报告（确有需要才写出的文件仍会被收集为产物）。

### 5.2 产物收集规则

- 运行前后 `snapshot_workspace`；收集**新增/修改**的文件为 `RuntimeArtifact`。
- 上限：单节点 ≤16 个文件、单文件 ≤512KB；仅 UTF-8 文本；**排除** `AGENT_CONTEXT.md`、`RESUME_*.md`（即使被改）、数据库/日志/二进制文件（`.db/.sqlite/.log/.exe/.png/.zip/...`）及空文件；排除项记录在 `output.skipped_files`。
- 产物由 orchestrator 上传到 artifact-service（SHA-256）。

### 5.3 Checks 合并

- 解析 agent 末尾 fenced JSON 的 `summary` 与 `checks`；无 JSON 时从输出尾部回退摘要。
- gateway 强制补齐：
  - 有产物 → 加「产物文件已落盘」/「交付物文件已落盘」通过检查（若缺失）；
  - 文件产出类节点（draft/produce/doc/build/code/research/collect/analyze）无产物 → 强制失败检查「交付物文件已落盘」；`kind=act` 不属于文件产出类，无产物不判失败（仅保留 agent 自报/兜底检查）；
  - `stop_reason=refusal` → 加「agent 正常结束」失败检查；
  - 无 checks 且无需强制项 → 加「agent 完成执行」通过检查。
- orchestrator 质量闸：`status=="done"` 且所有 checks `passed=true` 才上传产物；否则节点失败重试/返工（不回退 Agent）。
- `trace`：ACP `tool_call`/`tool_call_update` 映射为 `{tool, summary, ok, duration_ms}`；无 tool_call 时补一条 `acp_agent` 步骤。回退 Agent 时 trace 头部加 `agent.fallback`。

### 5.4 长任务监督：空闲超时、软预算、硬上限、取消、续跑

gateway 在 worker 执行期间每 300ms 轮询 bridge `/api/acp/live/{id}`，以“是否有进展”驱动监督：

- **进展定义**：以下任一变化即视为有进展：streamed `output_chars`、`tool_count`、ACP `updated_at`、当前 `activity` 文本、最后文本片段。
- **空闲超时**：`GATEWAY_WORKER_IDLE_TIMEOUT_MS`（默认 180s）内完全无进展 → `POST bridge /api/acp/runs/{id}/cancel` 终止并报错。
- **软预算**：`GATEWAY_WORKER_BUDGET_MS`（默认 30min）；到 80% 时写 warn 事件/activity 提示收尾，**不硬杀**。
- **硬上限**：`GATEWAY_WORKER_HARD_CAP_MS`（默认 4h；0=不限）纯防失控，到点取消。
- **绝对超时兜底**：`GATEWAY_WORKER_TIMEOUT_MS`（默认 30min，最大 24h）与 bridge 超时（默认 1h，最大 24h）只作最终安全网；健康长任务可超软预算继续运行到硬上限。
- **失败/超时/取消后的恢复**：gateway 仍做 `snapshot(after)` → 回收已写部分产物（按同规则收集）→ 写 `RESUME_<key>.md`（节点、attempt、failed_at、error、session_id、partial_files、上次输出片段、续跑要求）→ 返回错误响应；下一次 attempt 由 orchestrator 重新派发，prompt 自动读取该文件继续。
- **已实现** ACP `session/resume`/`session/load` 会话级续跑（`acp-bridge` 支持 `session/list`，gateway planner 自动续接会话、worker 重试按节点续接）；**当前未实现**：bridge `POST /api/acp/runs` 异步 202、失败自动拆子节点。

## 6. 部署监管（`deploy.json`）

Node 运行后若工作区根 `deploy.json` 新增/修改，gateway 自动执行：

1. 解析 manifest：`{name, start: [program, ...args], port?, health_url?, env?, version?}`；`start` 首项仅允许白名单 `node / python / python3 / cargo / rustc`（直接 spawn，无 shell）；`port` 与 `health_url` 至少一个。
2. 若已有部署先停止旧进程；启动新进程（输出写 gateway 数据目录日志）；子进程继承 `manifest.env` 与 `PORT`，并设置 `HOST`（manifest 显式 `HOST` 优先，否则 `GATEWAY_DEPLOY_HOST`，默认 `0.0.0.0`，使部署链接本机与 LAN 均可直接访问）。
3. 轮询健康（`GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS`，默认 20s）；记录 `DeploymentRecord{root_id, name, pid, status, detail, port, url, health_url, log_tail, ...}` 到 `deployments.json` 和内存。
4. 将部署成功/失败作为 `deployment` 输出（`{name, status, url, health_url, port, pid, command, log_path, detail, started_at}`）与 checks 合并进 `ExecuteResponse`；启动失败/端口被占用/程序不在白名单给出明确错误并记录 log tail。
5. orchestrator 在 `DeliveryCard.deployment`（`DeploymentInfo{name, status, url, health_url, port, detail}`）中带出最近一次节点输出里的部署信息；Web 交付卡片与工作台直接渲染「已部署 · 运行中」和可点击访问链接（页面经 LAN 打开时自动把 `127.0.0.1` 换成当前主机名），用户无需翻 workspace 或手工查 `/api/deployments`。

## 7. 适配器与启动解析

- **bridge 适配器注册**：内置 `opencode`；`BRIDGE_AGENTS_CONFIG` 指向 JSON `{agents:[{id,name,command,args?,env?,description?}]}`（或裸数组）。示例：`scripts/examples/agents.json`、`scripts/examples/mock-agents.json`。
- **启动解析**：裸命令名在 `PATH` 中按 `PATHEXT`（Windows）查找；Windows 下 `.cmd`/`.bat` 自动包成 `cmd.exe /C <shim> ...`；opencode 优先 `ACP_OPENCODE_COMMAND`/`ACP_OPENCODE_ARGS`，否则解析 `opencode acp`（Windows 优先 `node_modules/@opencode/cli/bin/opencode.exe`）。
- **orchestrator 侧 Agent 绑定**：`PLANNER_AGENT`/`WORKER_AGENT`、`ACP_PLANNER_MODEL`/`ACP_WORKER_MODEL`、`PLANNER_INSTRUCTIONS`/`WORKER_INSTRUCTIONS`，可用 `ACP_AGENTS_CONFIG` 追加/特化 ACP 适配器绑定定义（示例 `scripts/examples/orchestrator-agents.json`）。
- `/api/agents`（bridge）显示每个适配器的 `available`；未就绪的适配器不影响其他 Agent，调用时返回错误并交 `AgentRegistry` 处理。
- **内置多 Agent 接入**（配置见 `scripts/examples/agents.json` 与 `scripts/examples/orchestrator-agents.json`，`start-all.ps1` 默认加载）：

| id | 启动命令 / 适配器 | 说明 |
|---|---|---|
| `opencode` | `opencode acp` | 默认；本机已登录 opencode |
| `dsh` | `node projects/acp-bridge/code/adapters/dsh-acp.mjs` | 包装 `dsh --profile acp --patch dsh-acp.patch.yml`，从 `~/.dsh/.credentials.yaml` 读 refs，经本地 CCR 的 CUS provider；ACP 会话写入 `~/.dsh/sessions/...`，原生 `dsh --session-id` 可恢复 |
| `codex` | `codex-acp` | `@agentclientprotocol/codex-acp`，经本地 CCR；CCR 的 OpenCode Go provider 由 `providerPlugins` 注入正确 `User-Agent`/session 头 |
| `pi` | `node projects/acp-bridge/code/adapters/pi-acp.mjs` | 隔离 `PI_CODING_AGENT_DIR`（默认 `.run/im-poc/pi-agent`）并写入 CCR provider；会话不落默认 `~/.pi/agent` |
| `zcode` | `node projects/acp-bridge/code/adapters/zcode-acp.mjs` | headless 调用 `zcode -p/-c`；`session/list` 只读 `~/.zcode/cli/db/db.sqlite`，支持原生会话恢复；无思考流 |
| `workbuddy` | `codebuddy --acp --model custom-local:zhipu-anthropic/glm-5.3-flash` | 在 `~/.codebuddy/models.json` 增加走 CCR 的 `custom-local` 模型，不依赖腾讯登录 |
| `claudecode` | `claude-agent-acp` | `@agentclientprotocol/claude-agent-acp@0.120.1`，复用 `~/.claude/settings.json` 的 Claude Code / CCR（`apiKeyHelper` + `ANTHROPIC_BASE_URL`）；实测支持 `session/resume` 与思考流 |

> `trae`（`traecli acp serve`）已移除：TRAE CLI 需要企业版或个人 Lite/Pro/Pro+/Ultra 会员资格，本机无登录态；由 `claudecode` 替代。

## 8. 错误映射与验证

- **`AcpAgent` 错误分类**：HTTP 4xx → `Rejected`；5xx/连接失败 → `Unavailable`；请求超时 → `Timeout`；其他传输错误 → `Transport`；非法响应 JSON/ROLE 不匹配 → `Protocol`；未注册 hint/未配置 → `UnknownAgent`/`NotConfigured`。只有 `Err` 触发 AgentRegistry 回退。
- **单测**（当前工作树共 78 passed / clippy 0 warnings）：`acp-gateway`（24 tests：prompt 注入、产物/checks/trace、headers、部署、live/runtime 聚合、启动从历史 `gateway-runs.jsonl` 恢复 live/runs（含 node_key/attempt）、planner 四档决策与 `act` 解析、依赖完整性校验/自动修复、`act` worker prompt/免产物检查、持久化/恢复等）、`acp-bridge`（6 tests：真实 stdio mock 握手/权限/tool_call、超时终止、HTTP API 记录、PATH/.cmd 规范化、live/cancel）、`acp-agent`（3 tests）、`agent-orchestrator`（19 tests：含 `/api/runtime` 与 `/api/roots/{id}/history` 回放数据、`plan_parallel_width`/`max_parallel` 提升、`act`→单节点 direct/act 映射）。
- **真实 opencode 基线（2026-12-26）**：`verify-opencode.ps1 -NoBuild` → **62 checks PASS**（root `wi_be42495c7cbe`：planner 10.9s、root 43.4s、2 节点、7 次真实工具调用、7 项 checks、2 产物、3 次 ACP 会话、无 `agent.fallback`、共享上下文与 `AGENT_CONTEXT.md` 通过）。
- **多 ACP 适配器进程（2026-12-27）**：opencode / dsh / codex / pi / zcode 已完成 planner+worker 真实端到端验证（均产出工作区文件）；workbuddy ACP 对话（`WORKBUDDY_OK`）与同 session resume 通过；claudecode（`claude-agent-acp@0.120.1`）单轮 ACP（`CLAUDE_ACP_OK`，301 字思考文本）与同 session resume（`CLAUDE_RESUME_OK`，`resume_mode=resume`）通过；trae 已移除。
