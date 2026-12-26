# super-agent-contracts（contracts）

## 定位

Super Agent IM 所有微服务共享的**线协议契约**（纯 DTO + 少量工具函数），不包含业务逻辑和 I/O，
是唯一的跨服务数据形状来源。服务之间只通过这些类型通信，便于以后替换 IM/前端/存储/模型实现。

## 内容

| 分组 | 类型 |
|------|------|
| IM 域 | `User`、`UserKind`、`Conversation`、`ConversationKind`、`ChatMessage`、`SenderKind`、`HistoryTurn { role, speaker, text }` |
| 卡片 | `Card::{Work, Delivery, Confirm}`（serde 内部标签 `type`）、`WorkCard`（含 `ticket_code/plan_source/plan_rationale`）、`NodeCard`（含 `ticket_id/ticket_code/tool_steps/trace`）、`DeliveryCard`、`AcceptanceInfo`、`ConfirmCard`、`CheckResult` |
| 工单组件 | `WorkItem`（root / task 工单：code、node_key、blocks、status、attempt、result_summary、artifacts、checks、root_state、acceptance_*、revision_note）、`WorkItemRelation`（parent / blocks）、`WorkItemGraph`（root + items + relations + ready_ids） |
| Worker 轨迹 | `ToolTraceStep { tool, summary, ok, duration_ms }` |
| IM → Orchestrator | `AgentTrigger`（含 `history: Vec<HistoryTurn>`）、`TriggerResponse`、`AgentAction`、`ActionResult` |
| Orchestrator → IM | `AgentFeedback`（`message_id: Some` 原地更新卡片）、`FeedbackAck` |
| Orchestrator ↔ ACP gateway | `PlannerRequest`、`PlannerResponse`、`PlannedNodeSpec`（agent 提议节点）、`ExecuteRequest`/`ExecuteResponse` 复用 |
| 产物服务 | `ArtifactMeta`、`ArtifactUpload` |
| Orchestrator → Worker Runtime（SPI `worker-runtime/v1`） | `ExecuteRequest`（含 planner 生成的 `instruction`、可选 `runtime: Option<String>` hint）、`DependencyResult`、`ExecuteResponse`（含 `trace`）、`RuntimeArtifact`、`Usage`、`WORKER_RUNTIME_SPI = "worker-runtime/v1"` |
| 常量/工具 | `ME_USER_ID="u_me"`、`AGENT_USER_ID="u_agent"`、`AGENT_NAME="超级助手"`、`AGENT_MENTIONS`、`WORKER_RUNTIME_SPI`、`new_id(prefix)`、`now_iso()` |

## 约定

- 时间戳为秒级 UTC RFC 3339（`now_iso`）；ID 为 `prefix_` + 12 位十六进制（`new_id`）。
- 新增字段均带 `#[serde(default)]`（`instruction/trace/tool_steps/plan_source/plan_rationale/history/ticket_code/ticket_id/runtime`），旧 JSON 可反序列化。
- `ExecuteRequest.runtime` 是可选 runtime id hint（`acp:opencode` / `acp:codex` / `acp:mock`）；`None` 使用 orchestrator 的默认 ACP runtime（`acp:<WORKER_AGENT>`）。运行时抽象（`WorkerRuntime` trait、`RuntimeRegistry`、`AcpWorkerRuntime`）在 orchestrator `src/runtimes.rs`，不放进 contracts。
- `PlannerResponse.source` / `Plan.source` 取值为 `acp:<agent>`（如 `acp:opencode`、`acp:mock`）；不存在本地 `llm` / `heuristic` planner 来源。
- 新增字段保持可省略；破坏性变更需同步全部服务。
- 卡片与反馈形状说明见 [docs/SYSTEM-DESIGN.md](../../../docs/SYSTEM-DESIGN.md)。

## 测试

```powershell
cargo test -p super-agent-contracts
```

覆盖：`WorkCard` 通过 `Card` 往返序列化且 `type=="work"`、`new_id` 前缀与长度。
