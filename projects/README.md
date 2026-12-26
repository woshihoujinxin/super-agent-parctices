# super-agent-parctices 子项目构成

> 当前架构：**Agent 抽象（Planner/Worker 只是 job role）+ ACP 实现 + 上下文抽象层**。不再有 `agent-runtime`、`worker-runtime`、本地 LLM loop、确定性 worker 服务或 CLI driver。
>
> 详细设计与取舍：[docs/AGENT-ARCHITECTURE.md](../docs/AGENT-ARCHITECTURE.md) · [docs/CONTEXT-LAYER.md](../docs/CONTEXT-LAYER.md) · [docs/SYSTEM-DESIGN.md](../docs/SYSTEM-DESIGN.md)

## 分层与项目

| 层级 | 子项目 | 职责 | 状态 |
|---|---|---|---|
| 抽象 | [agent](agent/docs/README.md) | **Agent 抽象层**：`trait Agent`、`AgentJob::{Planner,Worker}`、`AgentOutcome`、`AgentRegistry`（default/hint/fallback/attempts/health），不依赖 ACP/HTTP | 新增 |
| 抽象 | [agent-context](agent-context/docs/README.md) | **上下文抽象层**：`ContextAdapter`/`ContextBridge`，读取 opencode/codex/dsh/mock 原生会话 → canonical → 格式转换注入；渲染 `AGENT_CONTEXT.md` | 新增 |
| 实现 | [acp-agent](acp-agent/docs/README.md) | **`impl Agent for AcpAgent`**：把 Planner/Worker job 通过 ACP driver 执行，`x-acp-agent`/`x-acp-model` 选定适配器/模型 | 新增 |
| 契约 | [contracts](contracts/docs/README.md) | 跨服务 DTO：IM、卡片、Planner/Worker job 输入输出、`AgentRole`/`AgentDefinition`/`ContextEntry`、`AGENT_SPI="agent/v1"` | 更新 |
| 应用/编排 | [agent-orchestrator](agent-orchestrator/docs/README.md) | 应用层：`AgentCatalog` 定义（planner+workers）、`AgentRegistry` 执行、共享上下文板（`contexts.json` + root 快照）、DAG/工单/验收/事件（`:8082`） | 重构 |
| 实现/驱动 | [acp-gateway](acp-gateway/docs/README.md) | ACP driver 服务：planner/worker 角色通道、上下文注入（`AGENT_CONTEXT.md` + prompt）、工作区快照/产物/checks/trace、`deploy.json` 自动部署（`:8085`） | 更新 |
| 实现/驱动 | [acp-bridge](acp-bridge/docs/README.md) | ACP v1 客户端桥 + 适配器注册表（opencode/dsh/codex/kode/mock）、PATH/PATHEXT/Windows `.cmd` 启动规范化、进程与权限/tool_call 事件（`:8086`） | 保持 |
| 产品界面 | [im-service](im-service/docs/README.md) | IM 消息/会话/群聊/@触发/Agent 卡片/WebSocket + 内嵌 Web 客户端静态资源（`:8081`） | 保持 |
| 领域组件 | [workitem-service](workitem-service/docs/README.md) | 工单组件：root/task 工单（`WO-xxxx`）、parent/blocks 关系、DAG/ready 集合、执行状态同步（`:8087`） | 保持 |
| 基础服务 | [artifact-service](artifact-service/docs/README.md) | 产物存储：SHA-256、下载 URL（`:8084`） | 保持 |
| 前端源码 | [web-client](web-client/docs/README.md) | IM Web 客户端源码（构建产物嵌入 im-service） | 保持 |
| 入口 | [super-agent](super-agent/docs/README.md) | 愿景/入口占位 | 保持 |

## 端口与进程（`scripts/start-all.ps1`）

| 服务 | 端口 | 说明 |
|---|---|---|
| im-service | 8081 | Web 客户端 + IM API/WS |
| agent-orchestrator | 8082 | Agent 定义/池、共享上下文、DAG 调度、验收 |
| artifact-service | 8084 | 产物存储 |
| acp-gateway | 8085 | ACP driver：planner/worker job 通道 + 上下文注入 + 部署监管 |
| acp-bridge | 8086 | ACP v1 客户端与适配器注册 |
| workitem-service | 8087 | 工单组件 |

## 数据目录（均在各自 `artifacts/data`，不入库）

- orchestrator：`roots.json`、`contexts.json`、`events.jsonl`
- acp-gateway：`gateway-runs.jsonl`、`deployments.json`、`workspaces/<root_id>/`（共享工作区 + `AGENT_CONTEXT.md`）
- acp-bridge：`runs.jsonl`
- workitem-service：`events.jsonl`、工单状态数据

## 主文档

- [../docs/AGENT-ARCHITECTURE.md](../docs/AGENT-ARCHITECTURE.md)：Agent 抽象、分层、项目构成、配置与设计取舍
- [../docs/CONTEXT-LAYER.md](../docs/CONTEXT-LAYER.md)：共享上下文板 + 原生会话读取/转换/注入
- [../docs/ACP-RUNTIME.md](../docs/ACP-RUNTIME.md)：ACP 作为 Agent 实现的后端契约
- [../docs/SYSTEM-DESIGN.md](../docs/SYSTEM-DESIGN.md)：完整系统闭环、API、验收与验证证据
- [../docs/ARCHITECTURE-DIAGRAM.md](../docs/ARCHITECTURE-DIAGRAM.md) / [../docs/SEQUENCE.md](../docs/SEQUENCE.md)：Mermaid 图与时序
