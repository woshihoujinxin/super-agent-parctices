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
| [super-agent](super-agent/) | Super-Agent 入口与核心运行时 | 初始化骨架 |

新增子项目：`pwsh scripts/new-subproject.ps1 -Name <subproject>`
