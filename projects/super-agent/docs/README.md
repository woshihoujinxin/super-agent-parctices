# super-agent

Super-Agent 理念的入口实现：人类只提供需求与验收产出物，其余交给 Agent。

## 职责

- 接收人类的自然语言需求（输入）。
- 驱动 Agent 完成理解、规划、执行、验证与修正。
- 仅在需要决策时，通过 Decision Gate 向人类提出最小化的问题。
- 将产出物写入 `artifacts/`，供人类直接验收。

## 当前状态

工程初始化阶段：仅包含最小可运行的 Rust 骨架。

## 目录

| 目录 | 用途 |
|------|------|
| `docs/` | 子项目文档 |
| `references/` | 子项目参考资料 |
| `code/` | Rust crate（workspace 成员 `super-agent`） |
| `artifacts/` | 运行产出物（内容不入库） |

## 运行

```powershell
cargo run -p super-agent
```
