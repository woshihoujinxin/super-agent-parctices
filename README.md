# super-agent-parctices

> 以 DeepSeek Super-Agent 为目标的可运行工程实践：**Super Agent IM + Agent 抽象 + ACP 实现 + 共享上下文**。

## 产品目标

**人的注意力是稀缺资源。**

使用 Agent 做工程的目标：用更少的注意力换更大的交付价值。

- 人只负责两件事：**表达意图**、**验收结果是否符合预期**；需求澄清由 Agent 交互完成
- 需要决策时把选择交给人类
- 规划、拆解、执行、验证交付全部由 Agent 完成
- 人机共享上下文，而不是让人反复复述背景

> 本项目的全部子项目、接口与取舍都以此为准绳。

## 当前架构（Agent 抽象，不是 Worker Runtime）

**Planner 和 Worker 没有本质区别**：它们都是 `AgentDefinition`，领到的 `AgentJob`（role）不同。中心抽象是 **Agent**（`projects/agent`），不是 Worker；**ACP 是 Agent 的一种实现**（`projects/acp-agent` → `acp-gateway` + `acp-bridge` + 本地 ACP agent 进程）。

```text
L4 应用/编排     agent-orchestrator :8082
                 AgentCatalog（planner + worker 定义）/ AgentRegistry 执行
                 SharedContext（contexts.json + root 快照）/ DAG / 工单 / 验收
                     │ 依赖抽象                     │ 依赖抽象
                     ▼                              ▼
L3 抽象层        projects/agent                 projects/agent-context
                 Agent / AgentJob / AgentOutcome ContextAdapter / ContextBridge
                 AgentRegistry（default/hint/  读取 opencode/codex/dsh 原生会话
                 fallback/attempts/health）    canonical ↔ 格式转换 ↔ 注入
                     ▲ impl Agent
L2 实现层        projects/acp-agent（AcpAgent）
                     │ POST planner/worker job（x-acp-agent / x-acp-model）
                     ▼
L1 ACP driver    acp-gateway :8085（角色 prompt/上下文注入/工作区/产物/checks/deploy.json）
                 acp-bridge :8086（ACP v1 客户端 + 适配器注册表）
                     │ ACP stdio
L0 ACP agents    opencode acp（默认）/ dsh acp / codex ACP adapter / kode-acp / mock ACP agent（测试）
```

- **Agent 只走 ACP 实现**：没有 `agent-runtime` / `worker-runtime` crate、没有本地 LLM/tool-loop 或确定性 worker 服务、没有 CLI driver。确定性测试只把 ACP agent 进程换成 `mock-acp-agent.mjs`，仍走真实 `AgentRegistry → AcpAgent → acp-gateway → acp-bridge → ACP stdio`。
- **Planner 是一等 Agent**：`planner:<agent>` 定义带 `runtime/agent/model/instructions/shared_context`，经同一个 `AgentRegistry` 执行；失败无本地 planner 回退。
- **共享上下文（含原生会话读取/转换/注入）**：orchestrator 维护 `ContextEntry` 上下文板（人类请求、planner 决策/计划、worker 结果/失败、人工驳回/验收/取消、系统自动验收），随 `PlannerRequest.shared_context` / `ExecuteRequest.shared_context` 下发；gateway 用 `agent-context` 读取可选原生会话、写工作区 `AGENT_CONTEXT.md` 并注入 prompt。`agent-context` 也支持 opencode/codex/dsh 原生会话的跨格式导入（`inject_session`）。
- **6 个 Rust 微服务 + 契约 + 内嵌 Web 客户端**：

```text
IM Web http://127.0.0.1:8081
  ├── im-service :8081          IM 消息 / WebSocket / 会话 SPA / @触发 / 卡片 / 历史
  ├── agent-orchestrator :8082  应用层：Agent 定义/执行、共享上下文、DAG、验收、返工
  ├── artifact-service :8084    产物存储：SHA-256 + 下载
  ├── acp-gateway :8085         ACP driver：planner/worker job 通道、上下文注入、产物/checks/deploy
  ├── acp-bridge :8086          ACP v1 客户端桥 + 适配器注册表
  └── workitem-service :8087    工单组件：root/task 工单 + parent/blocks 关系 → DAG/ready
```

## 子项目构成

| 子项目 | 角色 |
|---|---|
| [projects/agent](projects/agent/docs/README.md) | **Agent 抽象**：`trait Agent`、`AgentJob`/`AgentOutcome`、`AgentRegistry`、错误语义 |
| [projects/agent-context](projects/agent-context/docs/README.md) | **上下文抽象层**：opencode/codex/dsh/mock 原生会话适配器、canonical transcript、读取/转换/注入、`AGENT_CONTEXT.md` 渲染 |
| [projects/acp-agent](projects/acp-agent/docs/README.md) | **Agent 的 ACP 实现**：`impl Agent for AcpAgent`，调用 gateway planner/worker 端点 |
| [projects/contracts](projects/contracts/docs/README.md) | 共享 DTO：`AgentDefinition`、`ContextEntry`、Planner/Worker job、卡片、工单、`AGENT_SPI="agent/v1"` |
| [projects/agent-orchestrator](projects/agent-orchestrator/docs/README.md) | 应用/编排层：AgentCatalog/Registry、SharedContext、Planner/Worker job、DAG、工单同步、验收 |
| [projects/acp-gateway](projects/acp-gateway/docs/README.md) | ACP driver 服务端：角色 prompt、上下文板与注入、工作区产物/checks/trace、部署监管 |
| [projects/acp-bridge](projects/acp-bridge/docs/README.md) | ACP v1 客户端 + 适配器注册表（opencode/dsh/codex/kode/mock）+ PATH/Windows 规范化 |
| [projects/im-service](projects/im-service/docs/README.md) | IM API/WS/Web 客户端静态资源 |
| [projects/workitem-service](projects/workitem-service/docs/README.md) | 工单组件：root/task 工单与 blocks 关系、ready 集合 |
| [projects/artifact-service](projects/artifact-service/docs/README.md) | 产物存储与下载 |
| [projects/web-client](projects/web-client/docs/README.md) | IM Web 客户端源码 |
| [projects/super-agent](projects/super-agent/docs/README.md) | 愿景入口占位 |

分层、语义、依赖方向与设计取舍见 **[docs/AGENT-ARCHITECTURE.md](docs/AGENT-ARCHITECTURE.md)**；上下文层见 **[docs/CONTEXT-LAYER.md](docs/CONTEXT-LAYER.md)**；系统闭环见 **[docs/SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md)**。

## 架构图与时序

见 [docs/ARCHITECTURE-DIAGRAM.md](docs/ARCHITECTURE-DIAGRAM.md)（分层/组件/数据流/回退）与 [docs/SEQUENCE.md](docs/SEQUENCE.md)（Planner、Worker、驳回返工、上下文注入/导入、ACP 后端）。ACP 后端细节见 [docs/ACP-RUNTIME.md](docs/ACP-RUNTIME.md)。

## 快速开始

```powershell
# 1) 真实 opencode（需要本机 opencode 已登录）
pwsh scripts/start-all.ps1 -Fresh

# 查看 Agent 定义、执行池与共享上下文
Invoke-RestMethod http://127.0.0.1:8082/api/agents
Invoke-RestMethod http://127.0.0.1:8082/api/contexts/c_agent
```

```powershell
# 2) 确定性回归（mock ACP agent，仍走真实 ACP driver，无 LLM key）
pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60
pwsh scripts/e2e-smoke.ps1
node scripts/ui-check.mjs
node scripts/ws-check.mjs
pwsh scripts/verify-interactions.ps1 -NoBuild

# 3) 真实 opencode 端到端回归（自动起停栈）
pwsh scripts/verify-opencode.ps1 -NoBuild

# 4) 群聊 TodoList 全栈验收（真实 opencode，21 分钟左右，自动部署+SQLite CRUD）
pwsh scripts/verify-todolist.ps1 -NoBuild
```

### 扩展/切换 ACP agent

```powershell
# bridge 侧注册真实适配器，orchestrator 侧声明追加 Agent 绑定
$env:BRIDGE_AGENTS_CONFIG = "scripts/examples/agents.json"
$env:ACP_AGENTS_CONFIG = "scripts/examples/orchestrator-agents.json"
$env:PLANNER_AGENT = "opencode"          # planner 用 opencode
$env:WORKER_AGENT = "dsh"                # 默认 worker 可换 dsh
$env:AGENT_DEFAULT = "acp:dsh"           # 默认 Agent 绑定（省略则 acp:<WORKER_AGENT>）
$env:AGENT_FALLBACKS = "acp:opencode"    # 可选有序回退
pwsh scripts/start-all.ps1 -Fresh
```

主要环境变量：

| 变量 | 默认 | 说明 |
|---|---|---|
| `PLANNER_AGENT` / `WORKER_AGENT` | `opencode` | planner / worker Agent 使用的 ACP 适配器 id |
| `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 | 角色模型覆盖 |
| `PLANNER_INSTRUCTIONS` / `WORKER_INSTRUCTIONS` | 未设 | 追加角色 prompt 的 Agent 指令/persona |
| `AGENT_DEFAULT` | 派生 `acp:<WORKER_AGENT>` | 默认 Agent 执行绑定 |
| `AGENT_FALLBACKS` | 未设 | Agent 回退链（`off/none/-` 关闭） |
| `ACP_AGENTS_CONFIG` | 未设 | 追加 ACP Agent 绑定 JSON（[scripts/examples/orchestrator-agents.json](scripts/examples/orchestrator-agents.json)） |
| `BRIDGE_AGENTS_CONFIG` | 未设 | bridge ACP 适配器命令 JSON（[scripts/examples/agents.json](scripts/examples/agents.json)） |
| `MOCK_AGENT_DELAY_MS` / `MOCK_CONTEXT_DIR` | 未设 / 临时目录 | 确定性 mock ACP agent 与 mock 上下文适配器 |
| `OPENCODE_STORAGE_DIR` / `CODEX_SESSIONS_DIR` / `DSH_SESSIONS_DIR` | 各 agent 默认目录 | `agent-context` 原生会话根覆盖 |

## 验证结果（最近一次实际运行）

| 验证 | 内容 | 结果 |
|---|---|---|
| `cargo test --workspace` | 契约、Agent 抽象/Registry、agent-context 原生格式/转换、AcpAgent、orchestrator、gateway、bridge、IM/工单/产物 | **63 passed** |
| `cargo clippy --workspace --all-targets` | 全 workspace 静态检查 | **0 warnings** |
| `pwsh scripts/verify-opencode.ps1 -NoBuild` | **真实 opencode ACP** planner（10.9s）+ worker（root 43.4s，2 节点、7 次工具调用、7 checks、2 产物）；`/api/agents` `agent/v1`、planner+worker 定义、共享上下文与 `AGENT_CONTEXT.md`、无 Agent fallback、工单/卡片/审计 | **62 checks PASS** |
| `e2e-smoke.ps1`（确定性 mock ACP） | `/api/agents`（`acp:mock` + planner/worker 定义）、共享上下文板、`AGENT_CONTEXT.md`、reply/confirm/plan、DAG/工单、驳回返工/验收、群聊、审计 | **76 checks PASS** |
| `verify-interactions.ps1 -NoBuild` | reply/confirm/plan、普通群/无 Agent 群、auto/rule/human 验收、reject→rework→accept、cancel、上下文板（request/plan/node_result/rejection/acceptance/cancel） | **56 checks PASS** |
| `node scripts/ui-check.mjs` | 浏览器 UI 流程与 6 张截图（`docs/assets/ui-*.png`） | **28 checks PASS** |
| `node scripts/ws-check.mjs` | WebSocket 用户消息 + Agent 回复实时事件 | **PASS** |
| TodoList 全栈基线（提交 `4156be4` 的 ACP-only 基线；本轮 Agent/上下文重构前） | 群聊 `@超级助手` SQLite+REST+Web TodoList、7 节点 DAG、108 工具调用、13 产物、部署 `127.0.0.1:18420`、SQLite `data/todos.db` CRUD | **69 checks PASS**（脚本已加入新 Agent/共享上下文断言；重构后未重跑 21 分钟全链路，详见 SYSTEM-DESIGN §10.4） |

## 文档索引

- [docs/AGENT-ARCHITECTURE.md](docs/AGENT-ARCHITECTURE.md) — **Agent 抽象、分层、项目构成、配置与设计取舍**
- [docs/CONTEXT-LAYER.md](docs/CONTEXT-LAYER.md) — **共享上下文 + 原生会话读取/格式转换/注入**
- [docs/ACP-RUNTIME.md](docs/ACP-RUNTIME.md) — ACP 作为 Agent 实现的后端契约
- [docs/SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md) — 系统设计、状态机、API、持久化与验证
- [docs/ARCHITECTURE-DIAGRAM.md](docs/ARCHITECTURE-DIAGRAM.md) — Mermaid 架构/数据流/回退图
- [docs/SEQUENCE.md](docs/SEQUENCE.md) — Mermaid 时序与验证矩阵
- [docs/WORKER-DESIGN.md](docs/WORKER-DESIGN.md) — Planner/Worker job 角色契约与 DAG/验收设计
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — 愿景与总体架构
- [projects/README.md](projects/README.md) — 子项目与端口/数据目录
- 历史/参考：[docs/VISION.md](docs/VISION.md)、[docs/IM-CLIENT-OPTIONS.md](docs/IM-CLIENT-OPTIONS.md)、[docs/SUPERAGENT-COMPARE.md](docs/SUPERAGENT-COMPARE.md)、[docs/CONVENTIONS.md](docs/CONVENTIONS.md)

## 仓库结构

```text
projects/            # 子项目（agent / agent-context / acp-agent / contracts / 6 服务 / web-client / super-agent）
docs/                # 架构、上下文、ACP 后端、系统设计、Mermaid 图与截图
scripts/             # 启动/停止、E2E 与验证脚本、mock ACP agent、示例配置
templates/           # 新子项目模板
references/          # 历史参考资料（不参与运行）
```
