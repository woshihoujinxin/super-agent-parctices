# acp-agent（Agent 的 ACP 实现）

`projects/acp-agent`（crate `acp-agent`）是 Agent 抽象层之上**唯一的生产实现**：`impl Agent for AcpAgent`。它把 Planner/Worker job 通过 ACP driver（`acp-gateway` → `acp-bridge` → 本地 ACP agent 进程）执行。

## 映射

| AgentJob | HTTP 端点 | 说明 |
|---|---|---|
| `AgentJob::Planner(PlannerRequest)` | `POST {gateway}/api/planner/decide` | 请求中的 `agent`/`model`/`instructions` 来自 Planner `AgentDefinition`；`x-acp-agent` / `x-acp-model` 作为补充（不泄漏 worker 模型/persona 给 planner） |
| `AgentJob::Worker(ExecuteRequest)` | `POST {gateway}/api/worker/execute` | `x-acp-agent` / `x-acp-model` 固定本次绑定的 ACP 适配器/模型 |

- `AcpAgentSpec`：`agent`、`name?`、`description?`、`model?`、`instructions?`、`base_url?`、`timeout_ms?`（默认 900s，最小 50ms）。
- `AgentDescriptor.id = "acp:<agent>"`、`kind = "acp"`；`health()` 探测 `{gateway}/health` 并报告 bridge 可达性。
- 错误映射：超时 `Timeout`、连接失败/5xx `Unavailable`、其他传输 `Transport`、4xx `Rejected`、非法 JSON `Protocol`。
- 请求/响应 DTO 由 `super-agent-contracts` 定义；ACP agent 选择/fallback 由 [`super-agent-agent`](../../agent/docs/README.md) 的 `AgentRegistry` 负责，不在本 crate 内。

## 测试（3 项）

用 axum 模拟 gateway：
1. `AgentDescriptor`/端点/参数校验；
2. Planner + Worker job 经 HTTP 发送、role headers `x-acp-agent`/`x-acp-model`、shared_context/instructions/model 透传、健康探针；
3. 400→Rejected、502→Unavailable、非法 JSON→Protocol、不可达→Unavailable。

ACP driver 的服务端实现见 [acp-gateway](../../acp-gateway/docs/README.md) 与 [acp-bridge](../../acp-bridge/docs/README.md)；完整分层见 [docs/AGENT-ARCHITECTURE.md](../../../docs/AGENT-ARCHITECTURE.md)。
