# agent（Agent 抽象层）

`projects/agent`（`super-agent-agent`）定义系统的中心抽象：**Agent**。Planner 和 Worker 不是两套运行时，而是 `AgentJob` 的两种 role。

## 对外 API

- `trait Agent { descriptor(); health(); execute(&AgentJob) -> AgentOutcome }`
- `AgentJob::{Planner(PlannerRequest), Worker(ExecuteRequest)}`
- `AgentOutcome::{Planner(PlannerResponse), Worker(ExecuteResponse)}`（Registry 强制 outcome.role == job.role）
- `AgentDescriptor { id: "acp:<agent>", kind, name, description, endpoint?, agent, model? }`
- `AgentHealth`、`AgentError { kind: Unavailable|Timeout|Transport|Protocol|Rejected|UnknownAgent|NotConfigured }`
- `AgentRegistry`：注册、`set_default`、`set_fallbacks`、`resolve_chain(hint)`、`execute(hint, &job)`、`statuses()`

## 边界

- 只依赖 `contracts`、`serde`、`futures-util`；**不依赖** ACP/HTTP/文件系统/上下文存储。
- 回退语义：只有 `execute` 返回 `Err`（或 outcome role 不匹配）才切到 fallback 链；`Ok(ExecuteResponse)` 的质量失败由应用层重试/返工处理。
- 本实现（`projects/acp-agent`）见 [acp-agent docs](../../acp-agent/docs/README.md)；选择/回退规则与 `AgentRegistry` 在产品中的位置见 [../../../docs/versions/1.0/ARCHITECTURE.md](../../../docs/versions/1.0/ARCHITECTURE.md) §7。

## 测试

`cargo test -p super-agent-agent`（4）：默认/hint/fallback 解析、Planner/Worker job、错误/role 不匹配回退、全失败聚合与探活。
