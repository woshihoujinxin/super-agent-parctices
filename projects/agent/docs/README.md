# agent（Agent 抽象层）

`projects/agent`（crate `super-agent-agent`）是整个系统的**中心抽象**：Planner 和 Worker 都只是 `AgentJob` 的 role，不是两套 runtime。

## 职责

- `trait Agent`：`descriptor()` / `health()` / `execute(&AgentJob) -> AgentOutcome`；
- `AgentJob::{Planner(PlannerRequest), Worker(ExecuteRequest)}` 与 `AgentOutcome::{Planner(PlannerResponse), Worker(ExecuteResponse)}`，Registry 强制 outcome 与 job role 一致；
- `AgentDescriptor` / `AgentHealth` / `AgentStatus`：发现与探活；
- `AgentError { kind: Unavailable|Timeout|Transport|Protocol|Rejected|UnknownAgent|NotConfigured }`：通道失败分类；
- `AgentRegistry`：注册、默认、hint、有序 fallback、attempts 记录、并发探活、`execute(hint, job)`。

## 依赖约束

仅依赖 `super-agent-contracts`（job/outcome DTO）、`serde`、`futures-util`。**不依赖** ACP、HTTP、文件系统或任何具体 agent 工具。ACP 实现位于 [`projects/acp-agent`](../../acp-agent/docs/README.md)。

## 关键语义

- `execute` 只在 Agent 返回 `Err`（或返回了 role 不匹配的 outcome）时按 fallback 链切换；正常返回的 `ExecuteResponse` 即使 `status!=done`/checks 失败也不回退（由应用层质量闸重试/返工）。
- 没有默认 Agent/未注册 hint 时返回 `NotConfigured`/`UnknownAgent`；全部失败聚合每个 attempt 的错误。
- 单测 4 项：默认/hint/fallback 解析、Planner+Worker job 执行、错误与 role 不匹配回退、全部失败聚合与状态探活。

完整设计见 [docs/AGENT-ARCHITECTURE.md](../../../docs/AGENT-ARCHITECTURE.md)。
