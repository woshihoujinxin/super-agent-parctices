# contracts（共享契约）

`projects/contracts`（`super-agent-contracts`）只包含跨服务 JSON DTO 与常量，无业务逻辑。

## 分组

| 分组 | 类型 / 常量 |
|---|---|
| 常量 | `AGENT_SPI = "agent/v1"`、`ME_USER_ID`、`AGENT_USER_ID`、`new_id(prefix)`、`now_iso()` |
| IM/卡片 | `User`、`Conversation`、`ChatMessage`、`HistoryTurn`、`AgentTrigger`、`TriggerResponse`、`AgentAction`、`ActionResult`、`AgentFeedback`、`Card::{Work, Delivery, Confirm}`、`WorkCard`、`NodeCard`、`DeliveryCard`、`ConfirmCard`、`AcceptanceInfo`、`ToolTraceStep` |
| Agent/job | `AgentRole::{Planner, Worker}`、`AgentDefinition`、`PlannerRequest/Response`、`PlannedNodeSpec`、`ExecuteRequest/Response`、`DependencyResult`、`RuntimeArtifact`、`CheckResult`、`Usage` |
| 上下文 | `ContextEntry`；`PlannerRequest.shared_context`、`ExecuteRequest.shared_context` |
| 工单/产物 | `WorkItem`、`WorkItemRelation`、`WorkItemGraph`、`ArtifactMeta`、`ArtifactUpload` |

## 关键契约点

- `AgentDefinition`：`id/name/role/runtime/agent/model?/description/instructions/shared_context`，由 `/api/agents` 返回。
- `PlannerRequest`：`agent?/model?/instructions?/shared_context` 由 Planner 定义与会话上下文提供。
- `ExecuteRequest`：`runtime?` 是 Agent 选择 hint；`instructions?` 来自 Worker 定义；`shared_context` 是 root 快照；`runtime` 缺省走 Registry 默认/回退。
- `ContextEntry.kind` 当前包含 `request/reply/confirm/plan/node_result/node_failed/rejection/acceptance/cancel`，orchestrator 的失败重试还写入 `retry`。

## 边界

DTO 字段的完整 API 语义见 [../../../docs/versions/1.0/SYSTEM-DESIGN.md](../../../docs/versions/1.0/SYSTEM-DESIGN.md) §2–§3；上下文模型见 [../../../docs/versions/1.0/CONTEXT-LAYER.md](../../../docs/versions/1.0/CONTEXT-LAYER.md)。旧 `WORKER_RUNTIME_SPI`/`worker-runtime/v1` 已移除。

## 测试

`cargo test -p super-agent-contracts`（2）：卡片序列化往返、id 前缀格式。
