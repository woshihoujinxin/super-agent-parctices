# Worker Runtime 抽象：仅 ACP driver

> 状态：**已落地**。Worker 是角色契约，执行实现**只保留 ACP driver**：`acp-gateway` + `acp-bridge` + ACP 兼容 agent。
> Runtime id 为 `acp:<agent>`：`acp:opencode`（默认）、`acp:mock`（确定性测试替身，仍走真实 ACP 协议）、`acp:dsh` / `acp:codex` / `acp:kode`（注册后可用）。
> 已移除：`agent-runtime`（本地确定性 / 直连 DeepSeek 的 LLM tool-loop）、独立的 `worker-runtime` crate、`local:*` 与 `cli:*` driver 概念。
> 关联：[WORKER-DESIGN.md](WORKER-DESIGN.md) · [ACP-RUNTIME.md](ACP-RUNTIME.md) · [ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md) · [SEQUENCE.md](SEQUENCE.md) · [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)

## 1. 定位

- **Worker 角色**：一个 `ExecuteRequest` 进，一个 `ExecuteResponse` 出（`worker-runtime/v1`）。worker 只执行一个 WorkItem：真实读写工作区、运行验证、返回摘要/产物/自检 checks/工具 trace；不拆 DAG、不写验收结论。
- **Runtime 实现**：只有 **ACP driver**。`acp-gateway` 负责角色 prompt/契约、per-root 工作区、产物快照、checks 合并、`deploy.json` 部署监管；`acp-bridge` 负责 ACP v1 协议与适配器子进程；具体 agent 是可替换的 ACP 适配器（opencode、dsh、codex ACP adapter、kode-acp 等）。
- **不再自研 agent 执行逻辑**：不直接调用大模型做 worker/planner，不维护本地 tool-loop，不为非 ACP 工具手写 CLI 包装 driver。现有 agent 框架/工具已成熟，直接用 ACP 适配器接入。
- **planner 同样只走 ACP**：`acp-gateway /api/planner/decide` → `acp-bridge` → ACP planner agent；不再有本地 LLM / 启发式 planner 回退。ACP planner 不可用时 trigger 失败（事件 `plan.failed`），不创建未经验证的任务。
- **确定性测试**：`-Deterministic` 不再切换本地 runtime，而是把 `scripts/mock-acp-agent.mjs` 作为 ACP agent 注册到 bridge；计划、工作区写入、tool trace、checks 仍经过真实 `orchestrator → acp-gateway → acp-bridge → ACP stdio` 链路，只是 agent 不调用模型。

## 2. 拓扑

```mermaid
flowchart TB
    U["用户 / 群聊"] -->|"消息 REST + WS"| IM["im-service :8081"]
    IM -->|"AgentTrigger + history"| ORCH["agent-orchestrator :8082<br/>DAG 调度 + 节点质量闸 + 工单同步 + ACP runtime 注册表"]
    ORCH -->|"PlannerRequest"| GW["acp-gateway :8085<br/>planner 角色通道 + ACP worker runtime driver"]
    GW -->|"AcpRunRequest(role=planner)"| BR["acp-bridge :8086<br/>ACP v1 客户端 + 适配器注册表"]
    ORCH -->|"ExecuteRequest{runtime?}<br/>worker-runtime/v1"| REG["RuntimeRegistry（orchestrator）<br/>acp:opencode 默认；可选 acp:dsh / acp:codex / acp:mock"]
    REG -->|"acp:<agent>：POST /api/worker/execute<br/>x-worker-agent / x-worker-model"| GW
    BR -->|"ACP stdio"| AG["ACP agent 进程<br/>opencode acp（默认）<br/>dsh acp / codex ACP adapter / kode-acp / mock（测试）"]
    GW -->|"deploy.json 部署监管"| APP["被部署服务 + SQLite（工作区）"]
    ORCH -->|"产物"| AS["artifact-service :8084"]
    ORCH -->|"物化 plan / 同步执行态"| WI["workitem-service :8087"]
    ORCH -->|"AgentFeedback / 卡片"| IM
```

- 所有 `acp:<agent>` runtime 共用同一个 gateway 与同一个 per-root 工作区根目录，因此同一 DAG 内可按节点切换 ACP agent（`ExecuteRequest.runtime` hint）并保持共享工作区。
- 只保留一个执行族：ACP。`acp-gateway` 是 ACP worker runtime driver；`acp-bridge` 是协议客户端/适配器注册表；agent 进程由适配器配置决定。

## 3. 抽象与契约（在 `agent-orchestrator` 内）

SPI 不再单独拆 crate（避免与"runtime 服务"命名重复），代码在 `projects/agent-orchestrator/code/src/runtimes.rs`：

```rust
pub trait WorkerRuntime: Send + Sync {
    fn descriptor(&self) -> RuntimeDescriptor;      // id = acp:<agent>, kind = "acp", agent, model?
    fn health<'a>(&'a self) -> BoxFuture<'a, RuntimeHealth>;
    fn execute<'a>(&'a self, req: &'a ExecuteRequest)
        -> BoxFuture<'a, Result<ExecuteResponse, RuntimeError>>;
}
```

- 唯一实现：`AcpWorkerRuntime` —— 调 `acp-gateway POST /api/worker/execute`，带 `x-worker-agent: <agent>` 与可选 `x-worker-model`；把连接失败/超时/5xx/4xx/非法响应映射为 `RuntimeError`（`unavailable/timeout/transport/rejected/protocol`）。
- `RuntimeRegistry`：注册 `acp:<agent>` 列表；解析链 = `ExecuteRequest.runtime` hint > `WORKER_RUNTIME` 默认 > 配置文件 `default_runtime` > 派生 `acp:<WORKER_AGENT>`；随后追加 `WORKER_FALLBACK_RUNTIMES` / 配置文件 `fallbacks`（去重、跳过未注册项、未知 hint 直接报错）。
- **`Err` = runtime 通道失败** → 按回退链尝试下一个 ACP runtime，`RuntimeExecution.attempts` 记录每个失败 attempt；orchestrator 写 `worker.runtime_fallback` 事件、trace 头部 `runtime.fallback` 失败步骤、`usage.executor` 追加 `+fallback`。
- **`Ok(ExecuteResponse)` 中 `checks` 失败 / `status != done`** = 工作质量失败 → **不切换 runtime**，由 orchestrator 节点重试/返工处理。

`GET /api/runtimes` 返回：

```json
{
  "spi": "worker-runtime/v1",
  "default_runtime": "acp:opencode",
  "fallbacks": [],
  "runtimes": [
    {
      "id": "acp:opencode", "kind": "acp", "name": "OpenCode (ACP)",
      "endpoint": "http://127.0.0.1:8085/api/worker/execute",
      "agent": "opencode", "health": { "ok": true, "detail": "acp-gateway (bridge reachable)" }
    }
  ]
}
```

## 4. 配置与当前实现

| Runtime id | 场景 | 说明 |
|---|---|---|
| `acp:opencode`（默认） | 真实运行 | `acp-gateway → acp-bridge → opencode acp`，真实模型 + 文件/命令工具 |
| `acp:mock` | `start-all.ps1 -Deterministic` / 自动化测试 | `scripts/mock-acp-agent.mjs` 注册为 bridge 适配器 `mock`；真实 ACP 协议链路，确定性输出，无模型调用 |
| `acp:dsh` / `acp:codex` / `acp:kode`（可选） | 多 ACP agent 扩展 | 先在 bridge 注册适配器，再在 `WORKER_RUNTIMES_CONFIG` 声明；同一 gateway 按 `x-worker-agent` 路由 |

**环境变量（orchestrator）**：

| 变量 | 默认 | 说明 |
|---|---|---|
| `ACP_GATEWAY_URL` | `http://127.0.0.1:8085` | ACP driver 基址；`off`/`none`/`0`/空串禁用（则无 planner、无默认 runtime） |
| `WORKER_AGENT` | `opencode` | 内置 `acp:<WORKER_AGENT>` runtime 与 gateway 默认 worker 绑定 |
| `PLANNER_AGENT` | `opencode` | gateway planner 绑定（`-Deterministic` 时为 `mock`） |
| `WORKER_RUNTIME` | 派生 `acp:<WORKER_AGENT>` | 默认 runtime id（如 `acp:codex`） |
| `WORKER_FALLBACK_RUNTIMES` | 无 | 逗号/空白分隔的有序 ACP runtime 回退；`off`/`none`/`-` 关闭 |
| `WORKER_RUNTIMES_CONFIG` | 未设置 | 额外 ACP runtime JSON 文件 |

**`WORKER_RUNTIMES_CONFIG` 格式**（示例 [scripts/examples/runtimes.json](../scripts/examples/runtimes.json)）：

```json
{
  "runtimes": [
    { "agent": "codex", "name": "Codex (ACP)", "description": "via codex-acp adapter" },
    { "agent": "dsh", "name": "DSH (ACP)", "model": "可选模型名" }
  ]
}
```

（也接受裸数组；`base_url` 默认继承 `ACP_GATEWAY_URL`；runtime id 自动为 `acp:<agent>`。）

**桥/网关**：
- `BRIDGE_AGENTS_CONFIG` 注册 ACP 适配器（示例 [scripts/examples/agents.json](../scripts/examples/agents.json)）：`opencode`（`opencode acp`）、`dsh`（`dsh acp`）、`codex`（安装的 ACP adapter，如 `codex-acp`）、`kode`（`kode-acp`）。
- bridge 加载时解析 PATH；Windows 裸命令只匹配 `PATHEXT` 候选（跳过 npm/pnpm 的 extensionless Unix shim），`.cmd`/`.bat` 自动包 `cmd.exe /C`。
- `acp-gateway /api/worker/execute` 读取 `x-worker-agent` / `x-worker-model`（缺省用 `WORKER_AGENT` / `ACP_WORKER_MODEL`），转发给 bridge 的对应适配器并写入 `gateway-runs.jsonl`。
- `acp-gateway /health`：`implements=worker-runtime/v1`、`driver=acp`、`bridge_ok`、`role_bindings`；`acp-bridge /api/agents` 列出各适配器 `available`。

## 5. 扩展：增加 dsh / codex 等 ACP agent

1. 安装 ACP 兼容 agent/adapter（`dsh acp` 内置、codex 用现成 ACP 适配器、`kode-acp`、`hermes-acp` 等）。
2. 在 `BRIDGE_AGENTS_CONFIG` 注册适配器（见 `scripts/examples/agents.json`）。
3. 在 `WORKER_RUNTIMES_CONFIG` 声明 runtime（见 `scripts/examples/runtimes.json`）。
4. 选择：`$env:WORKER_RUNTIME="acp:dsh"`；或设置 `WORKER_FALLBACK_RUNTIMES=acp:codex`；或请求级 `ExecuteRequest.runtime="acp:dsh"`；`PLANNER_AGENT=dsh` 可切 planner。
5. 验证：`GET :8082/api/runtimes`（注册表 + 健康）、`GET :8086/api/agents`（适配器可用性）；启动 `pwsh scripts/start-all.ps1 -Fresh`。

**非 ACP 工具**：不为它们手写 CLI driver 或 LLM loop。优先寻找/使用现成 ACP 适配器，或直接用已具备所需工具的成熟 ACP agent；仅当确有独立外部服务实现 `POST /api/worker/execute`（`ExecuteRequest → ExecuteResponse`）+ `GET /health` 时，才考虑扩展注册方式（当前版本未实现非 ACP driver）。

**按节点指定 runtime**：`ExecuteRequest.runtime` 已支持；planner 暂不输出 per-node runtime（避免在 agent prompt 中引入额外约束）。所有 `acp:*` 共享同一 gateway 工作区，因此混用不同 ACP agent 不丢共享文件。

## 6. 与 DAG / 工单 / 验收

- 工单组件仍是 DAG 唯一事实源：plan 物化 root + task 工单 + parent/blocks 关系；worker 执行同步 `idle/running/done/failed/cancelled` 与 root 验收状态。
- `plan` 失败（ACP planner 不可用/输出非法且重试后仍失败）：返回错误、记录 `plan.failed`，不创建 root/工单。
- 验收策略 `auto/rule/human`、人工 accept/reject/cancel、Delivery 卡、`deploy.json` 部署监管（ACP gateway 内置）不变。

## 7. 验证（最近一次实际运行）

| 范围 | 命令 / 用例 | 结果 |
|---|---|---|
| Rust 单测 | `cargo test --workspace`：acp-bridge 5、acp-gateway 18、agent-orchestrator 14（含 runtime 选择/回退/错误映射/`/api/runtimes`、planner gateway-only）、workitem 5、im 4、artifact 2、contracts 2、web-client 1、super-agent 1 | **52 passed** |
| 静态检查 | `cargo clippy --workspace --all-targets` | 0 warnings |
| 确定性 ACP 回归（mock ACP agent） | `start-all -Fresh -Deterministic` + `e2e-smoke.ps1` / `ws-check.mjs` / `ui-check.mjs` / `verify-interactions.ps1` | e2e-smoke **68** / WS PASS / UI **28** / interactions **51** PASS |
| 真实 ACP 回归 | `verify-opencode.ps1 -NoBuild`（真实 opencode planner + worker，`/api/runtimes` 仅含 `acp:opencode`） | **57 项 PASS**（planner 13.0s，root 72.9s，2 节点/10 工具调用/6 checks/2 产物） |
| 群聊 TodoList 验收 | `verify-todolist.ps1 -NoBuild`（真实 opencode，ACP-only 栈） | **69 项 PASS**（7 节点/108 工具调用/13 产物/1279s；部署 127.0.0.1:18420 + SQLite `data/todos.db`） |
| 真实多 ACP agent 注册冒烟 | `BRIDGE_AGENTS_CONFIG=scripts/examples/agents.json` 启动 bridge：`dsh` 解析为 `cmd.exe /C <dsh.cmd> acp`、`kode` 解析为 `cmd.exe /C <kode-acp.cmd>`，均成功启动并完成 ACP 握手/会话；模型调用受本机凭证所限（`dsh` provider 550；`kode-acp` `Model pointer 'main' is not configured`）；`codex-acp` 未安装（`available=false`） | 协议/注册路径通过，模型调用受环境限制 |

## 8. 已知边界

- 只支持 ACP 兼容 agent；不支持直接接非 ACP HTTP/CLI agent（不提供自研 driver）。
- 选择策略是静态 default + hint + fallback；无能力/成本/健康度动态路由；planner 仍为单 agent 角色绑定。
- 一次 run 一个 ACP 会话（无长驻会话/取消透传）；权限策略按角色固定（planner 拒绝、worker 自动批准 allow_once），无细粒度白名单/沙箱。
- 真实 dsh/codex 端到端依赖本机凭证与适配器（见 §7 与 SYSTEM-DESIGN）；`acp:mock` 仅用于确定性测试，不调用模型。
- `acp-gateway` 工作区为网关本机目录；多副本部署需要共享卷。
