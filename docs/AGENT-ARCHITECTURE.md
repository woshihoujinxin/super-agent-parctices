# Agent 抽象与分层架构

> 当前版本的核心修正：**中心抽象是 Agent，不是 Worker**。Planner 和 Worker 没有本质区别，只是领到的 `AgentJob`（role）不同；ACP 也不是抽象本身，而是 `Agent` 的一种实现后端。
>
> 相关文档：[CONTEXT-LAYER.md](CONTEXT-LAYER.md)（共享上下文与原生会话适配）· [ACP-RUNTIME.md](ACP-RUNTIME.md)（ACP 实现细节）· [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)（系统闭环）· [ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md)（Mermaid 图）

## 1. 语义定义

| 概念 | 定义 | 不是什么 |
|---|---|---|
| **Agent（抽象）** | 能接受一个 `AgentJob`、执行并返回对应 `AgentOutcome` 的通用执行体。SPI 在 `projects/agent`（crate `super-agent-agent`） | 不绑定 planner/worker 角色；不依赖 ACP、HTTP、文件系统 |
| **AgentDefinition** | 某个具体 Agent 的身份与配置：`id`、`name`、`role: planner\|worker`、执行绑定 `runtime: acp:<agent>`、`agent`、`model?`、`description`、`instructions`、`shared_context`。由 `/api/agents` 暴露 | 不是执行实现；不直接跑任务 |
| **AgentJob** | 这一次让 Agent 干什么：`AgentJob::Planner(PlannerRequest)` 或 `AgentJob::Worker(ExecuteRequest)`。携带 role 合同、任务输入与 `shared_context` | 不是 Agent 本体；不是两套 runtime |
| **AgentOutcome** | 与 job 对应的结果：`Planner(PlannerResponse)` / `Worker(ExecuteResponse)`。Registry 校验返回 variant 必须与 job role 一致，否则按协议失败处理 | 不混用角色结果 |
| **AgentRegistry** | 持有注册的 `Arc<dyn Agent>`；支持 default、调用方 hint、有序 fallback、`statuses()` 探活和 `execute(job)` | 不是抽象层外的又一个 runtime 服务 |
| **AcpAgent** | **Agent 抽象的一种实现**（`projects/acp-agent`）：把 Planner/Worker job 通过 HTTP 发给 ACP driver（`acp-gateway` + `acp-bridge` + 本地 ACP agent 进程） | 不是抽象层；不定义 ACP 协议 |
| **ACP driver** | `acp-gateway`（角色 prompt/契约、工作区、产物收集、checks、`deploy.json` 监管、上下文注入）+ `acp-bridge`（ACP v1 客户端、适配器注册表、进程生命周期） | 不是 Agent 抽象 |
| **ACP agent 适配器** | 具体 ACP 进程：`opencode acp`（默认）、`dsh acp`、Codex ACP adapter、`kode-acp`、`mock`（确定性测试） | 不是另一层抽象；是 `AcpAgent` 下可替换的 agent 工具 |
| **Shared Context / Context 抽象层** | Planner、Worker、人共同读写的上下文板 + 读取/转换/注入原生会话的 SPI（`projects/agent-context`） | 不是把同一个 ACP 会话共享给所有进程 |

一句话：**Worker 是 Agent 的一种 job role；AcpAgent 是 Agent 的一种实现；ACP 是 AcpAgent 使用的协议驱动；opencode/dsh/codex/mock 是 ACP 驱动下的具体 agent。**

## 2. 分层与依赖方向

```text
L4 应用/编排层  projects/agent-orchestrator
   - AgentCatalog：Planner Agent + Worker Agent 定义（GET /api/agents）
   - SharedContext board：contexts.json（会话级）+ RootWork.shared_context（root 快照）
   - Planner 流程 → PlannerJob；DAG / WorkItem / 工单 / 验收 / 重试
   - AgentRegistry.execute(AgentJob)（只依赖 L3 抽象）
        │ 依赖
        ▼
L3 Agent 抽象层  projects/agent（crate super-agent-agent）
   - trait Agent { descriptor(); health(); execute(&AgentJob) -> AgentOutcome }
   - AgentDescriptor / AgentHealth / AgentJob / AgentOutcome
   - AgentError { kind, message }（unavailable/timeout/transport/protocol/rejected/unknown_agent/not_configured）
   - AgentRegistry（default/hint/fallback、attempts 记录、状态探活）
        ▲ 实现（impl Agent for AcpAgent）
        │
L2 Agent 实现层  projects/acp-agent
   - AcpAgent：POST acp-gateway /api/planner/decide | /api/worker/execute
     请求头 x-acp-agent / x-acp-model 固定本次使用的 ACP 适配器/模型
   - AcpAgentSpec：agent、name?、description?、model?、instructions?、base_url?、timeout_ms?
   - 只做 Agent 语义 ↔ ACP driver 的适配与错误分类
        │
        ▼
L1 ACP driver  projects/acp-gateway + projects/acp-bridge
   - acp-gateway：plan/worker 角色通道、共享上下文注入（AGENT_CONTEXT.md + prompt）、
     工作区快照/产物/checks/trace、deploy.json 自动部署与健康检查
   - acp-bridge：ACP v1 客户端、适配器注册表（BRIDGE_AGENTS_CONFIG）、
     PATH/PATHEXT/Windows .cmd 规范化、权限与 tool_call 事件
        │ ACP stdio（本地子进程；可扩展远端）
        ▼
L0 ACP agents（本地/进程）
   opencode acp（默认） / dsh acp / codex-acp / kode-acp / mock ACP agent（测试）

横切：L3.5 上下文抽象层  projects/agent-context
   - ContextAdapter（opencode / codex / dsh / mock）：locate → read → encode
   - ContextBridge：read_session / read_latest_for_workspace / inject_session / write_workspace_board
   - 被 acp-gateway 调用做 AGENT_CONTEXT.md 与 prompt 注入；也可独立用于原生会话导入
```

依赖规则：

- `projects/agent` **不依赖** `acp-agent`、`acp-gateway`、`agent-context`、`reqwest`、`axum`。它只依赖 `super-agent-contracts` 的 job/outcome DTO 与 `futures-util`。
- `projects/acp-agent` 依赖 `super-agent-agent`（实现 `Agent`）+ `super-agent-contracts` + `reqwest`；不依赖 `acp-gateway` crate（通过 HTTP 契约调用）。
- `projects/acp-gateway` 依赖 `agent-context` 与 `acp-bridge`；不依赖 `agent-orchestrator`。
- `projects/agent-orchestrator` 只通过 `AgentRegistry`/`AgentJob` 调 Agent；唯一具体后端是 `acp_agent::AcpAgent`（在 `agents.rs` 装配）。
- 不再存在 `agent-runtime`、`worker-runtime` crate，也没有本地 LLM loop/CLI driver/runtime fallback 服务。

## 3. 子项目构成

| 子项目 | crate / 角色 | 状态 |
|---|---|---|
| [projects/agent](../projects/agent/docs/README.md) | `super-agent-agent`：Agent 抽象 SPI + `AgentRegistry` | 新增 |
| [projects/agent-context](../projects/agent-context/docs/README.md) | `agent-context`：上下文读取/格式转换/注入 SPI，opencode/codex/dsh/mock 适配器 | 新增 |
| [projects/acp-agent](../projects/acp-agent/docs/README.md) | `acp-agent`：`impl Agent for AcpAgent`，ACP 是 Agent 的一种实现 | 新增 |
| [projects/contracts](../projects/contracts/docs/README.md) | 共享线协议 DTO：IM/工单/Agent/上下文 | 更新 (`agent/v1`, `AgentDefinition`, `ContextEntry`、共享上下文字段) |
| [projects/agent-orchestrator](../projects/agent-orchestrator/docs/README.md) | 应用层：AgentCatalog、PlannerJob/WorkerJob 编排、SharedContext、DAG、验收 | 重构（移除 `runtimes.rs`） |
| [projects/acp-gateway](../projects/acp-gateway/docs/README.md) | ACP driver 网关：角色 prompt、上下文注入、工作区/产物/checks/deploy | 更新 |
| [projects/acp-bridge](../projects/acp-bridge/docs/README.md) | ACP v1 客户端桥 + 适配器注册表 | 保持，契约常量更新 |
| [projects/im-service](../projects/im-service/docs/README.md) | IM 服务 + Web 客户端宿主 | 保持 |
| [projects/workitem-service](../projects/workitem-service/docs/README.md) | 工单组件（root/task 工单 + parent/blocks 关系） | 保持 |
| [projects/artifact-service](../projects/artifact-service/docs/README.md) | 产物存储（SHA-256） | 保持 |
| [projects/web-client](../projects/web-client/docs/README.md) | 嵌入的 IM Web 前端 | 保持 |
| [projects/super-agent](../projects/super-agent/docs/README.md) | 愿景/入口占位 | 保持 |

## 4. Agent SPI 与 Registry 语义

```rust
// projects/agent/src/lib.rs（节选）
pub enum AgentJob {
    Planner(PlannerRequest),
    Worker(ExecuteRequest),
}

pub enum AgentOutcome {
    Planner(PlannerResponse),
    Worker(ExecuteResponse),
}

pub trait Agent: Send + Sync {
    fn descriptor(&self) -> AgentDescriptor;
    fn health<'a>(&'a self) -> BoxFuture<'a, AgentHealth>;
    fn execute<'a>(&'a self, job: &'a AgentJob)
        -> BoxFuture<'a, Result<AgentOutcome, AgentError>>;
}
```

- **选择**：`hint`（Planner 用 `planner_def.runtime`；Worker 用 `ExecuteRequest.runtime` 或默认）> `AGENT_DEFAULT` > 配置文件 `default_agent` > 派生 `acp:<WORKER_AGENT>`；然后按 `AGENT_FALLBACKS`/配置文件 `fallbacks` 有序回退（去重、忽略未注册）。
- **回退条件**：只有 `Err`（连接失败/超时/5xx/4xx/非法响应/role 不匹配）才是 Agent 通道失败，Registry 尝试下一个 Agent，并在 `AgentExecution.attempts` 留下失败记录；orchestrator 记录 `agent.fallback` 事件、trace 头部 `agent.fallback`、`usage.executor +fallback`，所有 Agent 失败则节点失败重试。
- **工作质量失败不回退**：Agent 正常返回但 `status != done` 或任一 check `passed=false`，留在本节点的重试/返工策略处理，不切换 Agent。
- **Planner 无本地回退**：没有启发式/直连 LLM 备用 planner；Agent 失败即返回错误并记录 `plan.failed`。
- 测试中用 fake `Agent` 验证 Registry 语义；端到端确定性测试用 `mock` ACP agent 走真实 `AgentRegistry -> AcpAgent -> gateway -> bridge -> ACP stdio`。

## 5. Planner 与 Worker 都是 Agent

### 5.1 定义（`GET /api/agents`）

```json
{
  "spi": "agent/v1",
  "driver": "acp",
  "default_agent": "acp:opencode",
  "fallbacks": [],
  "agents": [
    {
      "id": "acp:opencode", "kind": "acp", "name": "OpenCode (ACP)",
      "endpoint": "http://127.0.0.1:8085", "agent": "opencode",
      "health": { "ok": true, "detail": "acp-gateway (bridge reachable)" }
    }
  ],
  "definitions": [
    {
      "id": "planner:opencode", "name": "OpenCode Planner Agent", "role": "planner",
      "runtime": "acp:opencode", "agent": "opencode", "model": null,
      "description": "Plans the conversation...", "instructions": "", "shared_context": true
    },
    {
      "id": "worker:opencode", "name": "OpenCode Worker Agent", "role": "worker",
      "runtime": "acp:opencode", "agent": "opencode", "model": null,
      "description": "... executes one WorkItem ...", "instructions": "", "shared_context": true
    }
  ]
}
```

### 5.2 Planner 流程

```text
IM 消息 -> orchestrator
  -> 追加 ContextEntry{author:"human", kind:"request"} 到会话共享上下文
  -> 取 Planner AgentDefinition（agent/model/instructions），把会话上下文快照放进 PlannerRequest.shared_context
  -> AgentJob::Planner -> AgentRegistry.execute(planner_def.runtime, job)
  -> AcpAgent -> POST acp-gateway /api/planner/decide
  -> gateway: 读入可选原生会话（agent-context）、写 planner 工作区 AGENT_CONTEXT.md、
     把 shared_context + native transcript + AgentDefinition.instructions 注入 planner prompt
  -> bridge -> ACP planner agent -> PlannerResponse(reply|confirm|plan)
  -> orchestrator: 决策解析/校验；reply/confirm/plan 写入共享上下文；plan 时创建 RootWork/DAG/工单
```

### 5.3 Worker 流程

```text
ready WorkItem -> orchestrator 组装 WorkerJob
  -> ExecuteRequest{instruction, dependency_results, revision_note, instructions, shared_context: root.shared_context}
  -> AgentJob::Worker -> AgentRegistry.execute(req.runtime, job)
  -> AcpAgent -> POST acp-gateway /api/worker/execute (x-acp-agent / x-acp-model)
  -> gateway: 解析 agent/model、读取可选原生会话、把共享上下文写成工作区 AGENT_CONTEXT.md（快照前写入，避免当产物），
     注入 worker prompt；snapshot before -> bridge -> ACP worker agent -> snapshot after
  -> 收集新增/修改文件为 artifacts、解析 summary/checks、合并强制检查/refusal 检查、
     tool trace 映射、deploy.json 自动启动+健康检查
  -> ExecuteResponse -> orchestrator 质量闸/上传产物 -> 追加 node_result/node_failed 到 root + conversation 共享上下文
```

## 6. 上下文共享（详见 CONTEXT-LAYER.md）

- 权威存储在 orchestrator：`contexts.json`（按 `conversation_id`）与 `RootWork.shared_context`（root 快照），上限各 40 条。
- 写入者：`human`（request/rejection/acceptance/cancel）、`planner:<agent>`（reply/confirm/plan）、`worker:<node_key>`（node_result/node_failed）、`system`（自动验收）。
- 读取/注入：
  - `PlannerRequest.shared_context` / `ExecuteRequest.shared_context` 随 job 下发；
  - gateway 用 `agent-context` 写 `AGENT_CONTEXT.md` 到工作区并注入 prompt；
  - 同一 root 的所有 worker 共享同一工作区（`projects/acp-gateway/artifacts/workspaces/<root_id>/`），所以本地 ACP agent 可直接读 `AGENT_CONTEXT.md`；
  - `agent-context` 还能读取 opencode/codex/dsh 原生会话文件（含 `.zst/.zstd`），按 canonical transcript 转换并 `inject_session` 到目标 agent 存储格式（详见上下文文档）。
- `GET /api/contexts/{conversation_id}` 返回会话上下文板；`GET /api/roots/{id}` 的 `shared_context` 返回 root 快照。

## 7. 配置（orchestrator）

| 环境变量 | 默认 | 说明 |
|---|---|---|
| `ACP_GATEWAY_URL` | `http://127.0.0.1:8085` | ACP driver 网关；`off/none/0/空` 禁用 Agent 池 |
| `PLANNER_AGENT` | `opencode` | Planner AgentDefinition 使用的 ACP 适配器 id |
| `WORKER_AGENT` | `opencode` | 内置 Worker Agent 绑定的 ACP 适配器 id |
| `ACP_PLANNER_MODEL` / `ACP_WORKER_MODEL` | 未设 | Planner/Worker 模型覆盖 |
| `PLANNER_INSTRUCTIONS` / `WORKER_INSTRUCTIONS` | 未设 | 追加到 Planner/Worker prompt 的 AgentDefinition 指令 |
| `AGENT_DEFAULT` | 派生 `acp:<WORKER_AGENT>` | 默认 Agent 执行绑定（如 `acp:opencode`） |
| `AGENT_FALLBACKS` | 未设 | 逗号/空白分隔的回退绑定链（`off/none/-` 关闭） |
| `ACP_AGENTS_CONFIG` | 未设 | 追加 ACP Agent 的 JSON 文件（`{"default_agent"?, "fallbacks"?, "agents":[AcpAgentSpec...]}` 或裸数组） |
| `ORCH_MAX_ATTEMPTS` / `ORCH_RETRY_DELAY_MS` / `ORCH_SWEEP_MS` | `3` / `400` / `1000` | 节点重试与调度参数 |

示例见 [scripts/examples/orchestrator-agents.json](../scripts/examples/orchestrator-agents.json)（orchestrator 侧追加 dsh/codex/kode 绑定）与 [scripts/examples/agents.json](../scripts/examples/agents.json)（bridge 侧适配器命令）。

切换示例（本机已安装/登录对应 ACP 工具）：

```powershell
$env:BRIDGE_AGENTS_CONFIG = "scripts/examples/agents.json"
$env:ACP_AGENTS_CONFIG = "scripts/examples/orchestrator-agents.json"
$env:AGENT_DEFAULT = "acp:dsh"        # 默认 Worker Agent 用 dsh；Planner 仍由 PLANNER_AGENT 决定
# $env:PLANNER_AGENT = "dsh"
pwsh scripts/start-all.ps1 -Fresh
Invoke-RestMethod http://127.0.0.1:8082/api/agents
```

## 8. 确定性测试与真实 ACP 验证

- 单测（`cargo test --workspace`）：
  - `super-agent-agent`：默认/hint/fallback、role 不匹配协议失败、全部失败聚合、探活；
  - `agent-context`：opencode/codex/dsh/mock 原生 locate/read、压缩会话解码、跨 agent 格式转换注入、`AGENT_CONTEXT.md` 渲染、路径逃逸拒绝；
  - `acp-agent`：模拟 gateway 验证 Planner/Worker job、role headers、shared_context 透传、错误映射（Rejected/Unavailable/Protocol/unreachable）、健康探针；
  - `agent-orchestrator`：AgentCatalog/定义（planner+worker 同池、instructions/model 隔离、配置追加）、Planner job 经 AgentRegistry+AcpAgent 的映射与无本地回退、上下文板 helper、domain DAG/ready/acceptance；
  - `acp-gateway`：planner/worker prompt 注入（shared context + native transcript + instructions）、`AGENT_CONTEXT.md` 写入且不算产物、动态 Agent/model 路由、checks/产物/部署监管；`acp-bridge`：ACP 适配器与启动规范化。
- 确定性端到端（`-Deterministic`）：只把 ACP agent 进程换成 `mock-acp-agent.mjs`，仍走真实 orchestrator AgentRegistry → AcpAgent → gateway → bridge → ACP stdio，不需要 LLM key；验证 `/api/agents`、`/api/contexts/{id}`、root `shared_context`、工作区 `AGENT_CONTEXT.md`。
- 真实 opencode：`scripts/verify-opencode.ps1 -NoBuild` 走真实 `opencode acp` planner + worker；结果记录在 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md) §验证。

## 9. 主要设计问题与取舍（供判断）

1. **抽象中心从 Worker 提升为 Agent**：planner/worker 只是 job role；`AgentRegistry` 管理可执行后端，`AgentCatalog` 管理角色定义。避免了"Worker 抽象"天然排斥 Planner、又另开一条 planner 通道的割裂。
2. **ACP 是 Agent 的实现，不是抽象**：`AcpAgent` 独立 crate 明确 `impl Agent for AcpAgent`；抽象层不出现 ACP/HTTP 字样。后续接入其他执行方式（远端 agent 服务、其他协议 ACP 兼容层）只需实现 `Agent`。
3. **保留单仓库多微服务边界**：Agent 抽象是 Rust trait，不新增独立网络服务；`agent-orchestrator` 装配 `acp-agent` 即可。省去一次网络跳转与部署负担，同时保持依赖方向清晰。
4. **共享上下文有权威源 + 文件物化**：orchestrator 持有 `contexts.json` 与 root 快照，gateway 负责写 `AGENT_CONTEXT.md` + prompt。ACP 会话不共享，但思考材料共享；同一 root 工作区天然共享给所有本地 ACP agent。
5. **原生会话作为可选上下文来源**：`agent-context` 能直接读 opencode storage / Codex rollout / DSH session.v4（含 zstd），并跨格式导入目标存储；但 gateway 自动注入只把它作为附加 section（找不到就是空），不强迫每次请求导入，避免把"临时会话导入"变成主链路依赖。
6. **契约重命名无旧兼容负担**：`AGENT_SPI="agent/v1"`、`x-acp-agent`/`x-acp-model`、`AGENT_DEFAULT`/`ACP_AGENTS_CONFIG` 等直接按新语义命名；旧 `/api/runtimes`、`WORKER_RUNTIMES_CONFIG` 已删除。
