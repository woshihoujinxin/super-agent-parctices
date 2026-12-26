# 概念架构

> 本文是概念模型（为什么做、人的接口面）。**可运行的 MVP 实现**（服务拆分、接口、
> 混合领域模型、运行与验证）见 [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)。
>
> Worker / planner / DAG 编排层的参考设计沉淀见 [WORKER-DESIGN.md](WORKER-DESIGN.md)
> （基于 `references/` 中的 Worker 工作体系 v11 方案）。
> 官方 `dsh-superagent-prototype` 与 v11 的对比见 [SUPERAGENT-COMPARE.md](SUPERAGENT-COMPARE.md)。
> IM 客户端/后端的开源调研与选型见 [IM-CLIENT-OPTIONS.md](IM-CLIENT-OPTIONS.md)。

## 核心循环

```text
人类输入需求
     │
     ▼
┌─────────────────────────────────────────────┐
│                 Agent Loop                  │
│  理解意图 → 规划 → 执行 → 验证 → 修正/重试   │
│                     │                       │
│                     ▼                       │
│              Decision Gate                  │
│        （仅在必要时升级给人类决策）          │
└─────────────────────────────────────────────┘
     │
     ▼
产出物（Deliverables / Artifacts）
     │
     ▼
人类检查产出物是否符合预期
     │
     ├── 符合 → 完成
     └── 不符合 → 提出新需求 / 修改意见 → 进入下一轮
```

## 核心概念

| 概念 | 说明 |
|------|------|
| 需求（Intent） | 人类输入的目标或修改意见，是唯一需要人类主动提供的输入 |
| Agent Loop | Agent 自主推进工作的闭环：理解、规划、执行、验证、修正 |
| 决策门（Decision Gate） | 判断当前是否需要人类决策；默认放行给 Agent，仅必要时升级 |
| 决策请求（Decision Request） | 升级给人类时提供的最小信息：背景、选项、建议、影响 |
| 产出物（Artifact） | 任务的交付结果，人类验收的唯一对象，落盘于子项目 `artifacts/` |
| 验收（Review） | 人类检查产出物是否符合预期，并给出继续或修改的反馈 |

## 人类接口面

本项目希望人类接口面保持极小：

- **输入**：提出需求 / 修改意见
- **决策**：仅当 Decision Gate 升级时回答一个明确的问题
- **产出**：查看并验收产出物

除此之外的过程细节都由 Agent 自行处理。

## 已落地的 MVP 子项目

按「变化原因」拆分为 4 个可独立部署的服务 + 共享契约 + 内嵌 Web 客户端：

| 子项目 | 对应概念 | 说明 |
|--------|---------|------|
| [contracts](../projects/contracts/docs/README.md) | 统一语言 | 共享 DTO / 卡片 / 触发 / 反馈 / 动作 |
| [im-service](../projects/im-service/docs/README.md) | 人类接口面 | 单聊/群聊、触发规则、WebSocket、托管 SPA |
| [agent-orchestrator](../projects/agent-orchestrator/docs/README.md) | Agent Loop + Decision Gate | 意图识别、规划 DAG、调度、重试、验收/返工 |
| [agent-runtime](../projects/agent-runtime/docs/README.md) | 执行 | 无状态 worker，生成摘要与交付物 |
| [artifact-service](../projects/artifact-service/docs/README.md) | 产出物 | SHA-256 存储与下载 |
| [web-client](../projects/web-client/docs/README.md) | 人类接口面 | 会话 + 任务卡片 + 交付物工作台 |

- `super-agent`：早期理念入口骨架（保留）。
- 后续可演进：鉴权/多用户、生产存储与事件总线、真实工具调用 worker、IM 开源前端适配（见选型文档）。
