# 子项目索引

核心架构与流程见 [../docs/versions/1.0/ARCHITECTURE.md](../docs/versions/1.0/ARCHITECTURE.md)；上下文见 [../docs/versions/1.0/CONTEXT-LAYER.md](../docs/versions/1.0/CONTEXT-LAYER.md)；ACP 后端见 [../docs/versions/1.0/ACP-RUNTIME.md](../docs/versions/1.0/ACP-RUNTIME.md)；API/配置/持久化/验证见 [../docs/versions/1.0/SYSTEM-DESIGN.md](../docs/versions/1.0/SYSTEM-DESIGN.md)。

| 层 | 子项目 | 形态/端口 | 职责（只列边界） |
|---|---|---|---|
| 抽象 | [agent](agent/docs/README.md) | 库 `super-agent-agent` | `trait Agent`、`AgentJob`/`AgentOutcome`、`AgentRegistry`、错误分类 |
| 抽象 | [agent-context](agent-context/docs/README.md) | 库 `agent-context` | `ContextAdapter`/`ContextBridge`、原生会话读取/格式转换/注入、`AGENT_CONTEXT.md` 渲染 |
| 实现 | [acp-agent](acp-agent/docs/README.md) | 库 `acp-agent`（orchestrator 内） | `impl Agent for AcpAgent`：HTTP 调用 ACP driver |
| 契约 | [contracts](contracts/docs/README.md) | 库 `super-agent-contracts` | 跨服务 DTO、`AgentDefinition`、`ContextEntry`、`AGENT_SPI="agent/v1"` |
| 应用 | [agent-orchestrator](agent-orchestrator/docs/README.md) | 服务 `:8082` | AgentCatalog/Registry、SharedContext、DAG、工单同步、验收/返工/重试、运行实况聚合 |
| ACP | [acp-gateway](acp-gateway/docs/README.md) | 服务 `:8085` | Planner/Worker 角色端点、上下文注入、工作区/产物/checks/deploy、live/cancel、RESUME 检查点 |
| ACP | [acp-bridge](acp-bridge/docs/README.md) | 服务 `:8086` | ACP v1 客户端桥、适配器注册、会话/权限/tool_call、live/cancel |
| 产品 | [im-service](im-service/docs/README.md) | 服务 `:8081` | IM API/WS/卡片/会话、Web 静态资源、WAL 持久化、`/api/runtime` 代理；2.0 组织/部门/协作团队/成员/IM 账号映射 API |
| 管理 | [admin-console](admin-console/docs/README.md) | 服务 `:8088` | 独立 Admin Console：内嵌 SPA + 代理 im-service/orchestrator/experience；快速上手、概览、组织架构、协作团队、项目与频道绑定、成员与数字员工、IM 账号映射、ACP Agents、任务与运行、审计日志、经验库、系统状态 |
| 知识 | [experience-service](experience-service/docs/README.md) | 服务 `:8089` | 经验库 Phase 1：终态任务自动采集 Case（幂等/回填）、质量门与审核发布、检索上下文、反馈/指标；journal+snapshot 持久化 |
| v3 上下文 | [context-service](context-service/docs/README.md) | 服务 `:8091`（分支 feat/router-worker-context-v3） | 上下文服务：资源森林 `ctx://` + `context_pack/read/search/write`；任务工作记忆（journal+snapshot）；只读投影 im/agent-v3/experience/orchestrator |
| v3 执行 | [agent-v3](agent-v3/docs/README.md) | 服务 `:8092`（分支 feat/router-worker-context-v3） | 无状态 Router + 无状态 Worker + Worker 自拆任务树（无 Planner/无 DAG）；mock/acp executor；任务 API |
| 领域 | [workitem-service](workitem-service/docs/README.md) | 服务 `:8087` | 工单（root/task）、parent/blocks 关系、DAG/ready、审计 |
| 基础 | [artifact-service](artifact-service/docs/README.md) | 服务 `:8084` | 产物 SHA-256 存储/下载、公开 URL |
| 前端 | [web-client](web-client/docs/README.md) | 库（嵌入 im-service） | 对话 UI、工作台、交互式 DAG、运行实况 |
| 入口 | [super-agent](super-agent/docs/README.md) | 库 | 愿景常量/入口占位 |
| 集成 | [im-bridge](im-bridge/docs/README.md) | Python Bridge `:8090` | Provider 抽象 IM Bridge（Mattermost / Zulip / 飞书 / 企业微信）、任务同步卡片、交付物与 Integration API |
| 集成 | [mattermost-plugin](mattermost-plugin/docs/README.md) | Mattermost 官方插件 | 聊天内嵌 RHS 任务面板、DAG/工具明细/交付物中心、沙箱动态渲染器 |
| 前端 | [feishu-h5](feishu-h5/docs/README.md) | H5（Bridge 提供 `/h5/`） | 飞书任务中心：任务/DAG/工具明细/交付物/ZIP/动态 renderer 预览 |

## 启动的 8 个进程

`im-service :8081` → `agent-orchestrator :8082` → `acp-gateway :8085` → `acp-bridge :8086`，加 `artifact-service :8084`、`workitem-service :8087`、`admin-console :8088`、`experience-service :8089`。`agent`、`agent-context`、`acp-agent`、`contracts`、`web-client` 是库，不单独起进程。

各服务数据目录、端口环境变量、启动与恢复命令见 [../docs/versions/1.0/SYSTEM-DESIGN.md](../docs/versions/1.0/SYSTEM-DESIGN.md) §4–§6。
