# super-agent-parctices

以 DeepSeek Super-Agent 理念为指导的工程实践。

## 核心命题

**人的注意力是稀缺资源。**

使用 Agent 的目标是：用更少的注意力产生更大的价值。

- 人类只负责两件事：**输入需求**、**检查产出物是否符合预期**
- 仅在需要决策时，才把选择交给人类
- 其余的分析、规划、执行、验证、整理全部由 Agent 完成
- 人类持续提需求 → 查看产出物 → 再提需求，形成闭环

> 本项目的全部目的就是这件事。所有设计取舍都以此为准绳。

## 当前成品

一个可运行的 **Super Agent IM + ACP Agent 运行时**：打开网页直接对话 → **ACP Planner Agent 拆解任务** →
**工单组件 + DAG** → **ACP Worker Agent 用真实工具干活** → 拿到可下载的产出物，必要时人工验收/驳回返工。

**Worker Runtime 抽象只保留 ACP driver**：Worker 是角色契约（`ExecuteRequest → ExecuteResponse`），执行实现是 `acp-gateway` + `acp-bridge` + ACP 兼容 agent（默认 `acp:opencode`；`dsh`、codex ACP adapter、`kode-acp` 等通过配置注册为 `acp:<agent>`）。
不再自研本地 LLM/确定性 worker 或 CLI driver：确定性测试使用 **mock ACP agent**（`acp:mock`），同样经过真实 gateway/bridge/ACP 协议链路。详见 [docs/WORKER-RUNTIME.md](docs/WORKER-RUNTIME.md)。

共 6 个 Rust 微服务 + 共享契约 + 内嵌 Web 客户端：

```text
浏览器 http://127.0.0.1:8081
  └─ im-service :8081          IM 网关 / WebSocket / 托管 SPA（单聊·群聊·@超级助手触发，附带最近对话历史）
       └─ agent-orchestrator :8082   任务编排：ACP Planner 调度 / DAG 调度 / 重试 / 验收与返工 / ACP Worker Runtime 注册表（acp:*）
            ├─ workitem-service :8087  工单组件：root + 子工单（1:1 DAG 节点）+ parent/blocks 关系 → DAG/ready/审计
            ├─ acp-gateway :8085   planner 角色通道 + ACP worker runtime driver（按 x-worker-agent/model 选适配器、工作区、产物、deploy.json 部署监管）
            │    └─ acp-bridge :8086   自研 ACP v1 客户端桥 + 适配器注册表（PATH 解析 / Windows .cmd 包装）
            │         └─ opencode acp（默认） / dsh acp / codex ACP adapter / kode-acp / mock ACP agent（测试）
            └─ artifact-service :8084  交付物存储（SHA-256 + 下载）
```

数据流总览（完整 Mermaid 架构图 + 落盘所有权 + 回退流见 [docs/ARCHITECTURE-DIAGRAM.md](docs/ARCHITECTURE-DIAGRAM.md)，任务编排时序见 [docs/SEQUENCE.md](docs/SEQUENCE.md)，Worker Runtime 抽象见 [docs/WORKER-RUNTIME.md](docs/WORKER-RUNTIME.md)）：

```mermaid
flowchart LR
    U["用户 / 群聊"] -->|"消息 REST + WS"| IM["im-service :8081"]
    IM -->|"AgentTrigger + history"| ORCH["agent-orchestrator :8082"]
    ORCH -->|"PlannerRequest"| GW["acp-gateway :8085<br/>planner 通道 + ACP worker driver"]
    GW -->|"AcpRunRequest(planner)"| BR["acp-bridge :8086<br/>ACP v1 客户端 + 适配器注册表"]
    BR -->|"ACP stdio"| AG["opencode acp（默认）<br/>dsh / codex-acp / kode-acp / mock"]
    AG -->|"决策 JSON / worker output + tool_call trace"| BR
    BR -->|"AcpRunResponse"| GW
    GW -->|"PlannerResponse"| ORCH
    ORCH -->|"物化 plan / 同步执行态 + root 状态"| WI["workitem-service :8087<br/>工单 + blocks 关系 → DAG + ready"]
    WI -->|"WorkItemGraph / 工单视图"| ORCH
    ORCH -->|"ExecuteRequest{runtime?}（Worker Runtime SPI）"| REG["ACP RuntimeRegistry<br/>acp:opencode 默认；acp:dsh / acp:codex / acp:mock"]
    REG -->|"x-worker-agent / x-worker-model"| GW
    GW -->|"ExecuteResponse{artifacts,checks,trace}"| REG
    GW -->|"deploy.json → spawn / 健康检查"| APP["被部署的 Web 服务 + SQLite（工作区）"]
    ORCH -->|"上传节点产物"| AS["artifact-service :8084"]
    ORCH -->|"AgentFeedback / Card"| IM
    IM -->|"WS message.created / updated"| U
```

- **Worker Runtime 抽象（仅 ACP）**：`projects/agent-orchestrator/code/src/runtimes.rs` 定义 `WorkerRuntime` trait 与 `RuntimeRegistry`；唯一实现 `AcpWorkerRuntime` POST 到 `acp-gateway /api/worker/execute`（带 `x-worker-agent` / `x-worker-model`）。
  默认 `acp:<WORKER_AGENT>`（`acp:opencode`）；`WORKER_RUNTIME` / `WORKER_FALLBACK_RUNTIMES` / `WORKER_RUNTIMES_CONFIG` 在已注册 ACP agent 之间选择与回退；`GET /api/runtimes` 暴露注册表与健康。
  运行时通道失败（不可达/超时/5xx/非法响应）才回退；worker 正常返回但检查失败属于工作质量失败，由节点重试/返工处理。没有本地 LLM/tool-loop/CLI driver。
- **Planner Agent（面向人，仅 ACP）**：orchestrator 把用户消息 + 最近 10 条对话历史交给 `acp-gateway /api/planner/decide` → `acp-bridge` → ACP planner agent（默认 opencode）；
  返回 `reply / confirm / plan` 决策；`plan` 时动态生成 1–8 节点的 DAG（key、依赖、每节点 `instruction`、验收策略、`rationale/assumptions`）。gateway 校验 JSON/DAG，非法时自动重试；无本地 planner 回退（失败返回错误并记录 `plan.failed`）。
- **Worker Agent（面向任务，仅 ACP）**：每个 DAG 节点按 runtime 经 `acp-gateway /api/worker/execute` → `acp-bridge` → ACP agent 执行；
  worker 在按 root 隔离的共享工作区中真实写文件、跑命令/测试；gateway 用运行前后的 SHA-256 快照收集产物、解析最终 `summary + checks`，
  并强制检查「产物文件已落盘」；ACP `tool_call` 更新映射成 UI 的 worker 工具 trace；写 `deploy.json` 时自动部署并健康检查。
- 单聊直接发需求；群聊 `@超级助手` 触发，普通消息不打扰 Agent；Work/Delivery/Confirm 卡片、工具 trace、planner 来源与 rationale、工作台实时更新，工单面板展示 `WO-xxxx` 工单与 blocks DAG。
- 支持自动验收（默认，`auto`）与规则/人工验收（`rule` / `human`，消息含「规则验收 / 人工验收」）：接受、驳回返工（带 `revision_note` 重新执行）、取消。
- **多 ACP agent 扩展**：`BRIDGE_AGENTS_CONFIG` 注册 ACP 适配器（opencode / dsh / codex ACP adapter / kode 等），`WORKER_RUNTIMES_CONFIG` 把适配器声明为 `acp:<agent>` runtime；`PLANNER_AGENT` / `WORKER_AGENT` 切换默认绑定。示例见 [scripts/examples/agents.json](scripts/examples/agents.json) 与 [scripts/examples/runtimes.json](scripts/examples/runtimes.json)。
- **尚未实现 / 生产化边界**：见 [docs/SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md) §5 与 [docs/WORKER-RUNTIME.md](docs/WORKER-RUNTIME.md) §8（无鉴权、单机 JSON 持久化、ACP 工具未做容器/沙箱、一次 run 一个 ACP 会话、无动态能力路由、非 ACP 工具不提供自研 driver、v11 的 lease/CAS/BFA/容量/升级链等）。
- 文档：[WORKER-RUNTIME.md](docs/WORKER-RUNTIME.md)（Worker Runtime 抽象与 ACP 扩展）、[ACP-RUNTIME.md](docs/ACP-RUNTIME.md)（ACP 运行时）、[SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md)（系统设计）、[IM-CLIENT-OPTIONS.md](docs/IM-CLIENT-OPTIONS.md)（IM 选型）。

### 快速开始

环境要求：Rust 1.92+（Edition 2024）、PowerShell 7；默认模式需要 `opencode` CLI 已安装并完成认证（`opencode auth list` 有可用 provider）；浏览器回归脚本另需本机 Chrome + 全局 Playwright。

```powershell
# 一键构建并启动 6 个服务（默认：真实 ACP planner/worker = opencode）
pwsh scripts/start-all.ps1 -Fresh
# 打开 http://127.0.0.1:8081
# 查看 ACP runtime 注册表：Invoke-RestMethod http://127.0.0.1:8082/api/runtimes

# 停止全部服务
pwsh scripts/stop-all.ps1
```

不依赖模型调用的确定性模式：把 **mock ACP agent** 注册进 bridge，仍走真实 gateway/bridge/ACP 协议链路（`acp:mock`）：

```powershell
pwsh scripts/start-all.ps1 -Fresh -Deterministic
```

可选配置：
- **ACP agent / runtime**：`BRIDGE_AGENTS_CONFIG`（注册适配器，示例 [scripts/examples/agents.json](scripts/examples/agents.json)）、`WORKER_RUNTIMES_CONFIG`（声明 `acp:<agent>`，示例 [scripts/examples/runtimes.json](scripts/examples/runtimes.json)）、`WORKER_RUNTIME`（默认 runtime id）、`WORKER_FALLBACK_RUNTIMES`（有序回退）、`WORKER_AGENT` / `PLANNER_AGENT`（默认绑定）、`ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL`（模型覆盖）。
- **例如切到 DSH**：`$env:BRIDGE_AGENTS_CONFIG="scripts/examples/agents.json"; $env:WORKER_RUNTIMES_CONFIG="scripts/examples/runtimes.json"; $env:WORKER_RUNTIME="acp:dsh"; pwsh scripts/start-all.ps1 -Fresh`（需要本机 dsh provider 凭证就绪）。

### 验证

```powershell
cargo test --workspace                  # 52 个单测（ACP bridge/gateway、orchestrator 14 含 runtime/planner、workitem、IM 等）
cargo clippy --workspace --all-targets  # 0 warnings
pwsh scripts/verify-opencode.ps1 -NoBuild      # 真实 opencode ACP planner + worker 全链路（约 1 分钟）
pwsh scripts/verify-interactions.ps1 -NoBuild  # 确定性 mock ACP 栈：交互矩阵（三模式/三场景/三验收/三状态/三动作），51 项
pwsh scripts/verify-todolist.ps1 -NoBuild      # 群聊 TodoList 全栈 + SQLite + Web 部署闭环（真实 opencode，数分钟）

# 确定性 ACP 栈回归（mock ACP agent，先 start-all -Fresh -Deterministic）：
pwsh scripts/e2e-smoke.ps1              # API 全链路 68 项断言
node scripts/ws-check.mjs               # WebSocket 实时事件
node scripts/ui-check.mjs               # 真实浏览器 UI 回归 28 项 + 截图
```

最近一次真实 opencode 运行证据（`verify-opencode.ps1`，opencode v2.6.7）：`/api/runtimes` 仅注册 `acp:opencode`（无本地回退）→ planner 生成动态 DAG → 所有节点由 `acp-worker:opencode` 执行（无 `runtime.fallback`）→ 工具调用与 checks 通过 → 交付物下载与工作区文件一致。详细数字见 [docs/SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md) §4。

群聊 TodoList 全栈验收（`verify-todolist.ps1`，真实 opencode）：**69 项检查 PASS** —— 7 节点动态 DAG、108 次工具调用、13 个交付物、自动部署 `http://127.0.0.1:18420`、REST CRUD + SQLite 持久化（`data/todos.db`）与工单/关系/卡片全链路通过（详见 SYSTEM-DESIGN §4.1）。

![Super Agent IM 交付卡](docs/assets/ui-02-delivery.png)

## 目录结构

```text
super-agent-parctices/
├── Cargo.toml                 # Rust workspace（projects/*/code 自动纳入）
├── docs/                      # 仓库级文档：理念、架构、系统设计、选型、工程约定
├── references/                # 参考资料：Worker 设计系列、官方 dsh-superagent 快照
├── scripts/                   # 启动/测试脚本（start-all / stop-all / verify-* / e2e-smoke / ws-check / ui-check / mock-acp-agent）+ examples/（ACP agents / runtimes / mock-agents）
├── templates/subproject/      # 子项目模板
└── projects/                  # 所有子项目（契约、IM、编排、acp-gateway/bridge、workitem、产物、Web 客户端）
```

每个子项目固定由四部分组成：**文档 / 参考 / 代码 / 构建产物**，清单见 [projects/README.md](projects/README.md)。

## 新增子项目

```powershell
pwsh scripts/new-subproject.ps1 -Name my-subproject
```

脚本会从 `templates/subproject` 创建 `projects/<name>/` 及其四个标准目录，
并自动纳入根 Cargo workspace。新增后即可运行 `cargo run -p <name>`。

## 文档导航

- [docs/VISION.md](docs/VISION.md) — 愿景与设计原则
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — 概念架构与核心模型
- [docs/ARCHITECTURE-DIAGRAM.md](docs/ARCHITECTURE-DIAGRAM.md) — **Mermaid 架构图与组件数据流**：组件拓扑、ACP 运行时层、数据落盘所有权、失败回退
- [docs/SEQUENCE.md](docs/SEQUENCE.md) — **任务编排时序**：对话 → ACP Planner 拆解 → 工单组件 + DAG → ACP Worker 执行 → 验收
- [docs/WORKER-RUNTIME.md](docs/WORKER-RUNTIME.md) — **Worker Runtime 抽象（仅 ACP driver）**：角色契约、RuntimeRegistry、多 ACP agent 扩展
- [docs/ACP-RUNTIME.md](docs/ACP-RUNTIME.md) — **ACP 运行时**：planner/worker agent、acp-gateway/bridge、opencode 接入与多 agent 适配器
- [docs/SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md) — **系统设计**：服务拆分、领域模型、接口、运行与验证、当前边界
- [docs/IM-CLIENT-OPTIONS.md](docs/IM-CLIENT-OPTIONS.md) — 开源 IM 客户端/后端调研与选型结论
- [docs/WORKER-DESIGN.md](docs/WORKER-DESIGN.md) — Worker 工作体系设计沉淀（基于 v11 参考方案）
- [docs/SUPERAGENT-COMPARE.md](docs/SUPERAGENT-COMPARE.md) — 官方 dsh-superagent 原型 vs Worker 工作体系 v11 对比
- [docs/CONVENTIONS.md](docs/CONVENTIONS.md) — Monorepo 与工程约定
