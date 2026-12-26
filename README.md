# super-agent-parctices

以 DeepSeek Super-Agent 理念为指导的工程实践。

## 核心命题

**人的注意力是稀缺资源。**

使用 Agent 的目标是：用更少的注意力产生更大的价值。

- 人类只负责两件事：**输入需求**、**检查产出物是否符合预期**
- 仅在需要决策时，才把选择交给人类
- 其余的分析、规划、执行、验证、整理全部由 Agent 完成
- 人类持续提需求 → 查看产出物 → 再提需求，形成闭环

> 本项目的全部目的就是这件事。所有设计取舍都以此为准绳。

## 当前成品（MVP）

一个可运行的 **Super Agent IM**：打开网页直接对话 → 调用 Agent 干活 → 拿到可下载的产出物，
必要时人工验收/驳回返工。4 个 Rust 微服务 + 共享契约 + 内嵌 Web 客户端：

```text
浏览器 http://127.0.0.1:8081
  └─ im-service :8081      IM 网关 / WebSocket / 托管 SPA（单聊·群聊·@超级助手触发）
       └─ agent-orchestrator :8082   意图识别 reply/confirm/plan → DAG 调度 → 验收/返工
            ├─ agent-runtime :8083   无状态 worker（确定性 demo + 可选 DeepSeek）
            └─ artifact-service :8084  交付物存储（SHA-256 + 下载）
```

- 单聊里直接发需求；群聊里 `@超级助手` 触发，普通消息不打扰 Agent
- 任务 DAG、节点进度、交付物、自检结果、验收按钮在界面与工作台实时更新
- 支持自动验收（默认）与人工验收（消息含「人工验收 / 我来验收」）：接受、驳回返工（带修订意见重新生成）、取消
- 详见 [docs/SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md)，IM 客户端选型调研见 [docs/IM-CLIENT-OPTIONS.md](docs/IM-CLIENT-OPTIONS.md)

### 快速开始

环境要求：Rust 1.92+（Edition 2024）、PowerShell 7（浏览器验证脚本另需 Chrome + 全局 Playwright）。

```powershell
# 一键构建并启动 4 个服务（-Fresh 清空演示数据）
pwsh scripts/start-all.ps1 -Fresh
# 打开 http://127.0.0.1:8081

# 停止全部服务
pwsh scripts/stop-all.ps1
```

可选：配置 `DEEPSEEK_API_KEY` 后 `agent-runtime` 会尝试用 DeepSeek 起草交付文档（失败自动回退确定性报告）。

### 验证

```powershell
cargo test --workspace              # 18 个单测
cargo clippy --workspace --all-targets
pwsh scripts/e2e-smoke.ps1          # API 全链路 40 项断言（需服务已启动）
node scripts/ws-check.mjs           # WebSocket 实时事件
node scripts/ui-check.mjs           # 真实浏览器 UI 回归 + 截图到 docs/assets/
```

![Super Agent IM 交付卡](docs/assets/ui-02-delivery.png)

## 目录结构

```text
super-agent-parctices/
├── Cargo.toml                 # Rust workspace（projects/*/code 自动纳入）
├── docs/                      # 仓库级文档：理念、架构、系统设计、选型、工程约定
├── references/                # 参考资料：Worker 设计系列、官方 dsh-superagent 快照
├── scripts/                   # 启动/测试脚本（start-all / stop-all / e2e-smoke / ws-check / ui-check）
├── templates/subproject/      # 子项目模板
└── projects/                  # 所有子项目（契约、IM、编排、运行时、产物、Web 客户端）
```

每个子项目固定由四部分组成：**文档 / 参考 / 代码 / 构建产物**，清单见 [projects/README.md](projects/README.md)。

## 新增子项目

```powershell
pwsh scripts/new-subproject.ps1 -Name my-subproject
```

脚本会从 `templates/subproject` 创建 `projects/<name>/` 及其四个标准目录，
并自动纳入根 Cargo workspace。新增后即可运行 `cargo run -p <name>`。

## 文档导航

- [docs/VISION.md](docs/VISION.md) — 愿景与设计原则
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — 概念架构与核心模型
- [docs/SYSTEM-DESIGN.md](docs/SYSTEM-DESIGN.md) — **MVP 系统设计**：服务拆分、混合领域模型、接口、运行与验证
- [docs/IM-CLIENT-OPTIONS.md](docs/IM-CLIENT-OPTIONS.md) — 开源 IM 客户端/后端调研与选型结论
- [docs/WORKER-DESIGN.md](docs/WORKER-DESIGN.md) — Worker 工作体系设计沉淀（基于 v11 参考方案）
- [docs/SUPERAGENT-COMPARE.md](docs/SUPERAGENT-COMPARE.md) — 官方 dsh-superagent 原型 vs Worker 工作体系 v11 对比
- [docs/CONVENTIONS.md](docs/CONVENTIONS.md) — Monorepo 与工程约定
