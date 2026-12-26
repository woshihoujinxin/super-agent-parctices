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

## 目录结构

```text
super-agent-parctices/
├── Cargo.toml                 # Rust workspace（所有子项目 code/ 自动纳入）
├── docs/                      # 仓库级文档：理念、架构、工程约定
├── references/                # 仓库级参考资料：调研、外部文档、沉淀知识
├── scripts/                   # 工程脚本
├── templates/subproject/      # 子项目模板
└── projects/                  # 所有子项目统一放在这里
    └── super-agent/
        ├── docs/              # 子项目文档
        ├── references/        # 子项目参考资料
        ├── code/              # Rust 代码（Cargo crate）
        └── artifacts/         # 构建产物与运行产出（内容不入库）
```

每个子项目固定由四部分组成：**文档 / 参考 / 代码 / 构建产物**。

## 快速开始

环境要求：Rust 1.92+（Edition 2024）。

```powershell
cargo build
cargo test --workspace
cargo run -p super-agent
```

## 新增子项目

使用脚手架脚本（PowerShell）：

```powershell
pwsh scripts/new-subproject.ps1 -Name my-subproject
```

脚本会从 `templates/subproject` 创建 `projects/<name>/` 及其四个标准目录，
并自动纳入根 Cargo workspace。新增后即可运行 `cargo run -p <name>`。

## 文档导航

- [docs/VISION.md](docs/VISION.md) — 愿景与设计原则
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — 概念架构与核心模型
- [docs/WORKER-DESIGN.md](docs/WORKER-DESIGN.md) — Worker 工作体系设计沉淀（基于 v11 参考方案）
- [docs/SUPERAGENT-COMPARE.md](docs/SUPERAGENT-COMPARE.md) — 官方 dsh-superagent 原型 vs Worker 工作体系 v11 对比
- [docs/CONVENTIONS.md](docs/CONVENTIONS.md) — Monorepo 与工程约定
