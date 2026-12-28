# 工程约定

## Mono Repo 布局

- 所有子项目统一放在 `projects/` 目录下。
- 仓库级通用内容放在根目录的 `docs/`、`references/`、`scripts/`、`templates/`。
- 根 `Cargo.toml` 是 Rust workspace，`projects/*/code` 会自动成为 workspace 成员。

## 子项目标准结构

每个子项目固定包含四个目录：

```text
projects/<subproject>/
├── docs/         # 文档：定位、设计、决策记录、使用说明
├── references/   # 参考资料：调研、外部链接摘要、素材
├── code/         # 代码：一个 Rust crate（Cargo.toml + src/）
└── artifacts/    # 构建产物与运行产出：报告、导出文件、生成结果等
```

约定：

- `artifacts/` 的内容默认不入库（见根 `.gitignore`），仅保留 `README.md`。
  人类验收时直接查看该目录，Agent 负责把结果写到此处。
- `references/` 用于沉淀参考材料与来源，避免把大段原始资料塞进文档正文。
- `docs/` 只写结论与可执行的设计说明，保持简短、可维护。
- Cargo 编译产生的 `target/` 位于仓库根目录，已被忽略，不放进子项目。

## Rust 约定

- Edition：2024（继承自 workspace）。
- 版本号：继承自 workspace 的 `version`。
- 依赖尽量少而明确，新增依赖需说明理由。
- 统一使用 `cargo fmt` 与 `cargo clippy --workspace --all-targets` 检查。
- 每个 crate 至少包含基础测试，保证 `cargo test --workspace` 可通过。

## 新增子项目

1. 使用脚本创建（推荐）：

   ```powershell
   pwsh scripts/new-subproject.ps1 -Name <subproject>
   ```

2. 或手动复制 `templates/subproject/` 到 `projects/<subproject>/`，
   并将文件中的 `{{name}}` 替换为子项目名。

3. 运行 `cargo test --workspace` 验证接入成功。

## 提交约定

- 提交信息使用英文祈使句，简洁说明变更目的，例如：`Add monorepo scaffold`。
- 不提交构建产物（`target/`、`projects/*/artifacts/*`）与本地 IDE 私有文件。
- 每次提交保持可构建、可测试。
