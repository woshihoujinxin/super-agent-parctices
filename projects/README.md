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
| [contracts](contracts/) | 跨微服务共享契约（DTO、卡片、触发/反馈/动作、产物元数据） | 已落地 |
| [im-service](im-service/) | IM 网关：会话/消息/触发规则、WebSocket、托管 Web 客户端（`:8081`） | 已落地 |
| [agent-orchestrator](agent-orchestrator/) | 混合领域内核：意图识别、DAG 调度、重试、验收、事件日志（`:8082`） | 已落地 |
| [agent-runtime](agent-runtime/) | 无状态 worker 执行器：确定性 demo worker + 可选 DeepSeek 起草（`:8083`） | 已落地 |
| [artifact-service](artifact-service/) | 交付物存储：SHA-256、索引、下载（`:8084`） | 已落地 |
| [web-client](web-client/) | 内嵌 Web SPA（会话 + 聊天卡片 + 工作台），编译进 im-service | 已落地 |
| [super-agent](super-agent/) | 早期理念入口骨架（保留） | 初始化骨架 |

系统整体设计见 [docs/SYSTEM-DESIGN.md](../docs/SYSTEM-DESIGN.md)。

新增子项目：`pwsh scripts/new-subproject.ps1 -Name <subproject>`
