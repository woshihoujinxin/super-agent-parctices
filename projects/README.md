# projects

所有子项目统一放在本目录下，每个子项目固定包含：

```text
<subproject>/
├── docs/         # 文档
├── references/   # 参考资料
├── code/         # Rust 代码（自动纳入根 Cargo workspace）
└── artifacts/    # 构建产物与运行产出（内容不入库）
```

## 当前子项目

| 子项目 | 说明 | 状态 |
|--------|------|------|
| [contracts](contracts/) | 跨微服务共享契约（卡片/触发/动作/反馈、Planner DTO、history、trace、产物元数据、`ExecuteRequest.runtime` hint、`WORKER_RUNTIME_SPI`） | 已落地 |
| [im-service](im-service/) | IM 网关：会话/消息/触发规则、最近对话历史、WebSocket、托管 Web 客户端（`:8081`） | 已落地 |
| [agent-orchestrator](agent-orchestrator/) | DAG 调度 + 混合领域内核：ACP gateway planner（无本地回退）、**ACP Worker Runtime 注册表（`acp:<agent>`、default/hint/fallbacks、`/api/runtimes`）**、重试、验收/返工、工单同步、事件日志（`:8082`） | 已落地 |
| [workitem-service](workitem-service/) | **工单组件**：root/子工单 1:1 DAG 节点、parent/blocks 关系推导 DAG、ready 集合、执行态/root 状态同步、审计事件（`:8087`） | 已落地 |
| [acp-gateway](acp-gateway/) | planner 角色通道 + **ACP worker runtime driver**：planner（面向人，历史+动态 DAG JSON）、worker（面向任务，按 `x-worker-agent/model` 选适配器，工作区/产物/检查/deploy.json 部署监管）（`:8085`） | 已落地 |
| [acp-bridge](acp-bridge/) | 自研 ACP v1 客户端桥 + 适配器注册表：驱动 opencode / dsh / codex ACP 适配器 / kode / mock 等 ACP agent 子进程、权限策略、流式 tool trace、超时审计；PATH/PATHEXT + Windows `.cmd` 包装（`:8086`） | 已落地 |
| [artifact-service](artifact-service/) | 交付物存储：SHA-256、索引、下载（`:8084`） | 已落地 |
| [web-client](web-client/) | 内嵌 Web SPA（会话 + 卡片 + 工作台 + planner 溯源 + 工具 trace + 工单面板） | 已落地 |
| [super-agent](super-agent/) | 早期理念入口骨架（保留） | 初始化骨架 |

系统整体设计见 [docs/SYSTEM-DESIGN.md](../docs/SYSTEM-DESIGN.md)，Worker Runtime 抽象（仅 ACP driver）见 [docs/WORKER-RUNTIME.md](../docs/WORKER-RUNTIME.md)，ACP 运行时见 [docs/ACP-RUNTIME.md](../docs/ACP-RUNTIME.md)。

新增子项目：`pwsh scripts/new-subproject.ps1 -Name <subproject>`
