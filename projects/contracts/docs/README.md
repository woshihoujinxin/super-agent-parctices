# super-agent-contracts（contracts）

## 定位

Super Agent IM 所有微服务共享的**线协议契约**（纯 DTO + 少量工具函数），不包含业务逻辑和 I/O，
是唯一的跨服务数据形状来源。服务之间只通过这些类型通信，便于以后替换 IM/前端/存储实现。

## 内容

| 分组 | 类型 |
|------|------|
| IM 域 | `User`、`UserKind`、`Conversation`、`ConversationKind`、`ChatMessage`、`SenderKind` |
| 卡片 | `Card::{Work, Delivery, Confirm}`（serde 内部标签 `type`）、`WorkCard`、`NodeCard`、`DeliveryCard`、`AcceptanceInfo`、`ConfirmCard`、`CheckResult` |
| IM → Orchestrator | `AgentTrigger`、`TriggerResponse`、`AgentAction`、`ActionResult` |
| Orchestrator → IM | `AgentFeedback`（`message_id: Some` 表示原地更新卡片）、`FeedbackAck` |
| 产物服务 | `ArtifactMeta`、`ArtifactUpload` |
| Orchestrator → Runtime | `ExecuteRequest`、`DependencyResult`、`ExecuteResponse`、`RuntimeArtifact`、`Usage` |
| 常量/工具 | `ME_USER_ID="u_me"`、`AGENT_USER_ID="u_agent"`、`AGENT_NAME="超级助手"`、`AGENT_MENTIONS`、`new_id(prefix)`、`now_iso()` |

## 约定

- 时间戳为秒级 UTC RFC 3339（`now_iso`）；ID 为 `prefix_` + 12 位十六进制（`new_id`）。
- 新增字段优先用 `#[serde(default)]` 保持向后兼容；破坏性变更需同步全部服务。
- 卡片与反馈形状说明见 [docs/SYSTEM-DESIGN.md](../../../docs/SYSTEM-DESIGN.md)。

## 测试

```powershell
cargo test -p super-agent-contracts
```

覆盖：`WorkCard` 通过 `Card` 往返序列化且 `type=="work"`、`new_id` 前缀与长度。
