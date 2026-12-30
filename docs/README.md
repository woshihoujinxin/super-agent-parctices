# 文档版本索引

当前产品版本：**2.0**（基于 1.0 MVP 的产品化演进）

| 版本 | 状态 | 文档入口 | 说明 |
|---|---|---|---|
| **3.0 实验** | 分支 `feat/router-worker-context-v3` | [versions/3.0/README.md](versions/3.0/README.md) | Router/Worker 无状态无人设 + 任务树（无 DAG）+ Context Service；v2/v3 对比 |
| **2.0** | 当前主干 | [versions/2.0/README.md](versions/2.0/README.md) | 组织、人、数字员工统一管理；组织成员 IM 互通；后续产品化路线（worktree/沙箱/审批/Skills/MCP 等） |
| **1.0（MVP）** | 冻结归档 | [versions/1.0/README.md](versions/1.0/README.md) | 对应 tag `v0.1.0-mvp`（commit `79f8f8d`）；多 ACP Agent + IM 入口 + H5/WebUI + 多模态 MVP |

## 2.0 文档列表

- [DESIGN.md](versions/2.0/DESIGN.md) — **2.0 总体设计**：新型组织映射、软件工厂模型、目标架构、关键流程、状态机、ADR 与待决策问题
- [CONCEPTS.md](versions/2.0/CONCEPTS.md) — 组织/部门/成员/数字员工/会话/任务等概念定义、关系与 IM 互通规则
- [ARCHITECTURE.md](versions/2.0/ARCHITECTURE.md) — 2.0 技术架构：组件/接口/事件/数据/Worktree/隔离与部署
- [IM-INTEGRATION.md](versions/2.0/IM-INTEGRATION.md) — IM 集成设计：Mattermost 主宿主 + 插件、飞书/H5、Provider 契约与多 IM 演进
- [UI-UX.md](versions/2.0/UI-UX.md) — UI/UX 设计：Mattermost RHS/卡片/Bot/项目绑定、Admin Console 线框与设计系统
- [USER-GUIDE.md](versions/2.0/USER-GUIDE.md) ：新手使用指南（一键启动、首次使用 7 步、页面速查、数据安全、常见问题）
- [EXPERIENCE.md](versions/2.0/EXPERIENCE.md) ：经验沉淀与复用设计 + **Phase 1 落地记录**（Case → Playbook → Skill 飞轮、检索注入、归因度量、验证证据）
- [CONTEXT-SERVICE.md](versions/2.0/CONTEXT-SERVICE.md) ：Router / Worker / Context Service 设计提案（无状态无人设、上下文资源森林与最短路径接口、Skill、任务树替代 DAG）
- [ORG-AND-DIGITAL-EMPLOYEE.md](versions/2.0/ORG-AND-DIGITAL-EMPLOYEE.md) — 2.0 Phase-0 已实现：组织/成员/数字员工 API、过渡 WebUI 与 IM 互通实现
- [ROADMAP.md](versions/2.0/ROADMAP.md) — 2.0 已交付内容、后续产品化路线与验收标准
- [DIAGRAMS.md](versions/2.0/DIAGRAMS.md) — 全部设计图（渲染 SVG + Mermaid 源索引）

## 截图与图档版本化规则

- 每个版本的截图/渲染图放在对应版本目录的 `assets/` 下，例如 `docs/versions/1.0/assets/`、`docs/versions/2.0/assets/`；根目录不再放未版本化的 `docs/assets/`。
- 文档内使用相对链接 `assets/<file>`，归档版本完全自包含；新版本截图放到新版本目录。

## 1.0 归档

MVP 时期的技术文档（架构、ACP 运行时、系统设计、上下文层、最佳实践、UI 设计、IM POC、产品调研等）完整保存在 [versions/1.0/](versions/1.0/README.md)，作为 2.0 的历史依据与基线。
