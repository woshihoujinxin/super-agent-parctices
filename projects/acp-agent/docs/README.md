# acp-agent（Agent 的 ACP 实现）

`projects/acp-agent`（crate `acp-agent`）是 `Agent` 抽象的生产实现：`impl Agent for AcpAgent`。把 Planner/Worker job 发送到 ACP driver（`acp-gateway` → `acp-bridge` → 外部 ACP 适配器进程）。**术语约定**：`AcpAgent` 只是这里的 Rust 类型；外部进程统一称 **ACP 适配器进程**（按 job 角色称 planner / worker 适配器进程）。

## 映射

| AgentJob | HTTP 端点 | 请求头 |
|---|---|---|
| `Planner(PlannerRequest)` | `POST {gateway}/api/planner/decide` | `x-acp-agent`；`x-acp-model` 仅来自请求 model（不把 Worker 绑定模型/instructions 泄漏给 Planner） |
| `Worker(ExecuteRequest)` | `POST {gateway}/api/worker/execute` | `x-acp-agent`；descriptor 有 model 时带 `x-acp-model` |

- `AcpAgentSpec{agent, name?, description?, model?, instructions?, base_url?, timeout_ms?}` → `AgentDescriptor{id: "acp:<agent>", kind: "acp", ...}`
- 健康探针：`GET {gateway}/health`（检查 service/bridge_ok）
- 错误分类：超时→`Timeout`；连接失败/5xx→`Unavailable`；其他传输→`Transport`；4xx→`Rejected`；非法 JSON→`Protocol`；未注册/未配置→`UnknownAgent`/`NotConfigured`

## 边界

- 只依赖 `agent` 抽象、`contracts`、`reqwest`；不依赖 `acp-gateway` crate，不实现 ACP 协议/工作区/产物。
- 端点/ACP 会话/长任务监督见 [../../../docs/versions/1.0/ACP-RUNTIME.md](../../../docs/versions/1.0/ACP-RUNTIME.md)；调用上下文见 [../../../docs/versions/1.0/ARCHITECTURE.md](../../../docs/versions/1.0/ARCHITECTURE.md) §7。

## 测试

`cargo test -p acp-agent`（3）：descriptor/参数校验、模拟 gateway 下 Planner/Worker job 与请求头/上下文透传/健康、错误映射（400/502/非法 JSON/不可达）。
