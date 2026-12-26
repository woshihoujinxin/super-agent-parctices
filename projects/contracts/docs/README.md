# contracts

跨服务共享的序列化 DTO（`projects/contracts/code/src/lib.rs`），仅描述线协议，不含业务逻辑。

## 契约分组

| 分组 | 类型 / 常量 |
|---|---|
| IM 领域 | `User`、`Conversation`、`ChatMessage`、`Card::{Work, Delivery, Confirm}`、`WorkCard`、`DeliveryCard`、`ConfirmCard`、`NodeCard`、`AcceptanceInfo`、`HistoryTurn`、`AgentTrigger`、`TriggerResponse`、`AgentAction`、`ActionResult`、`AgentFeedback`、`FeedbackAck` |
| Planner / Worker job | `PlannerRequest`、`PlannerResponse`、`PlannedNodeSpec`、`ExecuteRequest`、`ExecuteResponse`、`DependencyResult`、`RuntimeArtifact`、`Usage`、`CheckResult`、`ToolTraceStep` |
| Agent 定义 | `AgentRole::{Planner, Worker}`、`AgentDefinition { id, name, role, runtime, agent, model?, description, instructions, shared_context }` |
| 上下文 | `ContextEntry { at, author, kind, node_key?, text }`；`PlannerRequest.shared_context`、`ExecuteRequest.shared_context` |
| 工单 | `WorkItem`、`WorkItemRelation`、`WorkItemGraph`（工单由 workitem-service 维护） |
| 产物 | `ArtifactMeta`、`ArtifactUpload` |
| 常量 / 工具 | `AGENT_SPI = "agent/v1"`、`ME_USER_ID`、`AGENT_USER_ID`、`new_id(prefix)`、`now_iso()` |

## 关键字段

- `PlannerRequest`：`agent` / `model` / `instructions`（来自 planner `AgentDefinition` 的覆盖）与 `shared_context`（会话上下文板快照）。
- `ExecuteRequest`：`runtime` 是 Agent 选择 hint（`acp:<agent>`，`None` 用默认/回退链）、`instructions` 来自 worker `AgentDefinition`、`shared_context` 是 root 快照。
- `AgentDefinition` 是 `/api/agents` 暴露的一等 Agent 定义；`AgentRole` 只说明 job 类型，不代表两套 runtime。
- `ExecuteResponse`：`status`、`summary`、`output`、`artifacts`、`checks`、`usage.executor`（`acp-worker:<agent>`）、`trace`；`PlannerResponse` 带 `source`（`acp:<agent>`）、`acp_session_id`、`trace`。

## 已移除（不做兼容）

- `WORKER_RUNTIME_SPI` / `"worker-runtime/v1"` → 改为 `AGENT_SPI = "agent/v1"`。
- 旧的 runtime hint/headers/config 名称不再出现在契约中。

## 测试

`cargo test -p super-agent-contracts`：卡片序列化往返、id 前缀等基础验证（2 tests）。
