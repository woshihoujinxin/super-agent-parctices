# 整体架构

> 本文回答：为什么这样分层、系统由哪些部分组成、各子项目边界是什么。
> 语义/流程/配置/证据见 [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md)、[CONTEXT-LAYER.md](CONTEXT-LAYER.md)、[SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)；Mermaid 图见 [ARCHITECTURE-DIAGRAM.md](ARCHITECTURE-DIAGRAM.md) 与 [SEQUENCE.md](SEQUENCE.md)。

## 人机闭环

```text
人类提出意图
     │
     ▼
─────────────────────────────────────────────────────────
                 Agent Loop
  读对话/共享上下文 → 规划（Planner Agent）→ 执行（Worker Agents）
       → 验证（checks）→ 交付（artifacts / delivery）
                     │
                     ▼
              Decision Gate
        需要人在场时：Confirm / 人工验收
─────────────────────────────────────────────────────────
     │
     ▼
交付物（Artifacts / Deliverables）
     │
     ▼
验收是否符合预期
  ├─ 是 → 接受 → 关闭
  └─ 否 → 驳回并给意见 → 写入共享上下文 → Worker 返工 → 重新交付
```

## 核心理念

| 概念 | 说明 |
|---|---|
| 意图（Intent） | 用户用自然语言表达目标，可以带范围/约束/验收要求 |
| Agent Loop | Planner 与 Worker 都是 Agent；中心抽象是 Agent，不是 Worker |
| 决策门（Decision Gate） | 信息不足时 Confirm；需要人工验收时 Delivery pending；其余自动流转 |
| 决策请求 | Confirm 卡：一个关键问题 + 2–4 个可点击建议 |
| 交付物（Artifact） | 工作区真实文件上传到 artifact-service，SHA-256 可下载 |
| 验收（Review） | 规则验收 / 自动验收 / 人工接受或驳回返工 |

## 当前分层（ACP-only 实现）

ACP 只是 **Agent 抽象的一种实现**；不再有 `agent-runtime`、`worker-runtime`、本地 LLM/工具循环、CLI driver 或本地 planner 回退。

```text
L4 应用/编排层   projects/agent-orchestrator
   - AgentCatalog：planner + worker AgentDefinition（GET /api/agents）
   - AgentRegistry.execute(AgentJob)   ← 只依赖 L3 抽象
   - SharedContext board（contexts.json + root 快照）
   - Planner 流程 / DAG / 工单 / 验收 / 返工 / 事件
        │ 依赖抽象
        ▼
L3 抽象层
   projects/agent           trait Agent、AgentJob::{Planner,Worker}、AgentOutcome、
                            AgentError、AgentDescriptor/AgentHealth、AgentRegistry
   projects/agent-context   ContextAdapter（locate/read/encode）+ ContextBridge
                            （read_session / inject_session / render / AGENT_CONTEXT.md）
        ▲ impl Agent                         ▲ 被 gateway 调用来写上下文/读原生会话
        │
L2 实现层        projects/acp-agent
   - AcpAgent: impl Agent（Planner job → /api/planner/decide；Worker job → /api/worker/execute）
   - headers x-acp-agent / x-acp-model；错误分类
        │ ACP driver HTTP
        ▼
L1 ACP driver    projects/acp-gateway（:8085）+ projects/acp-bridge（:8086）
   - gateway：角色 prompt/输出契约、上下文注入（AGENT_CONTEXT.md + prompt）、
     工作区快照、产物/checks/trace、deploy.json 自动部署、运行审计
   - bridge：ACP v1 客户端、适配器注册、PATH/PATHEXT/Windows .cmd、权限/tool_call 事件
        │ ACP v1 stdio
        ▼
L0 ACP agents    opencode acp（默认）/ dsh acp / codex ACP adapter / kode-acp / mock（测试）
```

支撑服务：`im-service`（:8081，IM + Web 客户端）、`workitem-service`（:8087，工单/DAG）、`artifact-service`（:8084，产物）。

## 子项目

| 子项目 | 定位 | 状态 |
|---|---|---|
| [projects/agent](../projects/agent/docs/README.md) | Agent 抽象层（trait Agent / AgentJob / AgentRegistry） | 新增 |
| [projects/agent-context](../projects/agent-context/docs/README.md) | 上下文抽象层（原生会话读取/转换/注入 + 共享上下文渲染） | 新增 |
| [projects/acp-agent](../projects/acp-agent/docs/README.md) | Agent 的 ACP 实现（impl Agent for AcpAgent） | 新增 |
| [projects/contracts](../projects/contracts/docs/README.md) | 共享 DTO / `AGENT_SPI="agent/v1"` / AgentDefinition / ContextEntry | 更新 |
| [projects/agent-orchestrator](../projects/agent-orchestrator/docs/README.md) | 应用编排：Agent 定义/池、共享上下文、DAG、工单、验收 | 重构 |
| [projects/acp-gateway](../projects/acp-gateway/docs/README.md) | ACP driver：planner/worker 通道、上下文注入、工作区产物/checks/deploy | 更新 |
| [projects/acp-bridge](../projects/acp-bridge/docs/README.md) | ACP v1 客户端桥 + 适配器注册表 | 保持 |
| [projects/im-service](../projects/im-service/docs/README.md) | IM API/WebSocket/会话 SPA/@触发/卡片 | 保持 |
| [projects/workitem-service](../projects/workitem-service/docs/README.md) | 工单组件（root/task + parent/blocks + ready） | 保持 |
| [projects/artifact-service](../projects/artifact-service/docs/README.md) | 产物存储与下载 | 保持 |
| [projects/web-client](../projects/web-client/docs/README.md) | Web 前端源码（嵌入 im-service） | 保持 |
| [projects/super-agent](../projects/super-agent/docs/README.md) | 愿景入口占位 | 保持 |

## 关键取舍

1. **中心抽象是 Agent**：Worker 不是抽象层；`AgentJob` 的 role（Planner/Worker）描述“这次让它干什么”，两类 Agent 共用同一个 `AgentRegistry` 与 `AcpAgent` 后端。避免 Planner 另开一条通道、Worker 抽象无法支持 Planner 的割裂。
2. **ACP 是 Agent 的一种实现**：`projects/acp-agent` 直接 `impl Agent for AcpAgent`，让“ACP 只是实现”在 crate 依赖与代码上可见；抽象层不出现 ACP/HTTP。
3. **不手写 agent runtime**：用成熟 ACP agent（opencode 等）承载 LLM/工具循环；平台只负责角色契约、工作区、产物/校验、上下文、调度与部署。
4. **上下文是独立抽象层**：共享上下文板有权威存储（orchestrator）；原生会话读取/格式转换/注入由 `agent-context` 适配器完成，gateway 只调用 SPI。
5. **确定性测试不引入第二套运行时**：`mock` ACP agent 是真实 ACP stdio 进程，仍走 `AcpAgent → gateway → bridge` 全链路。
6. **不做旧契约兼容**：`agent/v1`、`x-acp-agent`、`AGENT_DEFAULT`、`ACP_AGENTS_CONFIG` 等按新语义命名，旧 `/api/runtimes` 等直接移除。

## 参考

- [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md) · [AGENT-ARCHITECTURE.md](AGENT-ARCHITECTURE.md) · [CONTEXT-LAYER.md](CONTEXT-LAYER.md) · [ACP-RUNTIME.md](ACP-RUNTIME.md) · [WORKER-DESIGN.md](WORKER-DESIGN.md)
- 历史资料：[SUPERAGENT-COMPARE.md](SUPERAGENT-COMPARE.md)、[IM-CLIENT-OPTIONS.md](IM-CLIENT-OPTIONS.md)；参考原文在 `references/`。
