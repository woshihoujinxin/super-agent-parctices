# Super Agent IM 2.0 文档（产品化演进）

> 版本：**2.0**（基于 1.0 / `v0.1.0-mvp`）
> 日期：2026-12-28
> 1.0 文档归档（物理迁移，docs 根目录不再保留 1.0 副本）：[../1.0/README.md](../1.0/README.md)
> 已确认设计决策（2026-12-29）：**不自研 IM 客户端**；Mattermost 作为主 IM 宿主并通过官方插件嵌入 Super Agent，飞书/H5 作为外部/移动入口；**Organization 是事实组织，Mattermost Team 映射为 Team（协作团队/临时队伍），不是 1:1**；**一个数字员工一个账号**（每平台独立 Bot/身份，通过 MemberIdentity 映射）；**Admin Console 为独立 Web 管理后台**（Mattermost System Console 仅插件必要配置，插件 RHS 专注任务/审批/交付并跳转 Admin Console）。
> 本版本主题：**组织 + 人 + 数字员工统一管理，以及它们在 IM 中的互通**

## 为什么有 2.0

1.0 已经证明：**在一个 IM 系统里，用户可以通过对话把任务交给后端 Worker（多 ACP Agent）完成**，具备 DAG 编排、工单、共享上下文、产物、验收、多模态输入等一套可运行的 MVP。

2.0 要解决的是“**像个正式组织一样运转**”的问题：

- 人不是孤立账号，而是**组织里的成员**：有部门、岗位、工号、直属上级、在职/停用状态；
- 数字员工（Digital Employee）和人类一样是**组织成员**：同样有部门/岗位/工号/上级/状态，只是执行后端是 ACP Agent；
- 组织里的人与数字员工**可以像同事一样在 IM 中互通**：都在同一个成员目录里，可以被拉进群聊、单聊、被 @，数字员工之间也能互相 @ / 单聊触发协作；
- 所有概念、边界、接口先写清楚，再按 2.0 路线图持续做产品化演进（worktree/沙箱/审批/控制面等）。

## 2.0 文档索引

| 文档 | 回答的问题 |
|---|---|
| **[DESIGN.md](DESIGN.md)** | **2.0 总体设计**：新型组织在软件上的映射、软件工厂模型、目标架构、关键流程、阶段计划、设计决策（ADR）与待决策问题；含 ER/流水线/架构/时序/状态机图 |
| [CONCEPTS.md](CONCEPTS.md) | 2.0 的核心概念是什么？组织、部门、人、数字员工、成员、会话、任务、Agent、Workspace、Approval 怎么定义？有哪些不变量和边界？ |
| [ARCHITECTURE.md](ARCHITECTURE.md) | 2.0 技术架构：组件职责、接口/事件、数据模型与持久化、worktree/PR 设计、隔离安全部署、兼容性与可观测性 |
| [IM-INTEGRATION.md](IM-INTEGRATION.md) | **IM 集成设计**：为什么不自研 IM；Mattermost 主宿主 + 插件面；IM ↔ 组织概念映射；Provider 契约与能力矩阵；飞书/H5；后续 Slack/Teams/WeCom/钉钉 |
| [UI-UX.md](UI-UX.md) | **界面设计**：Mattermost RHS 工作台 / 卡片 / 数字员工 Bot / 频道项目绑定；Admin Console 导航与线框；飞书/H5；设计系统与分期验收 |
| **[USER-GUIDE.md](USER-GUIDE.md)** | **新手使用指南**：一键启动、首次使用 7 步（组织/团队/成员/数字员工/IM 账号/项目与频道/去 IM 干活）、页面速查、数据安全、常见问题 |
| **[EXPERIENCE.md](EXPERIENCE.md)** | **经验沉淀与复用设计 + Phase 1 落地记录**：从已持久化任务到 Case → Playbook → Skill 的经验飞轮；采集/提炼/检索注入/归因评估/权限与分阶段落地；含验证脚本与实测证据 |
| **[CONTEXT-SERVICE.md](CONTEXT-SERVICE.md)** | **Router / Worker / Context Service 设计提案**：router/worker 无状态无人设；上下文资源森林 + Pack/Read/Search/Write 最短路径接口 + Skill；Worker 自拆任务的“任务树”替代预生成 DAG 的分析与分期 |
| [ORG-AND-DIGITAL-EMPLOYEE.md](ORG-AND-DIGITAL-EMPLOYEE.md) | 2.0 Phase-0 已实现的：组织/部门/成员/数字员工的数据模型、API、过渡 WebUI、IM 互通规则（含防循环）与兼容性 |
| [ROADMAP.md](ROADMAP.md) | 1.0 → 2.0 已做与后续产品化路线（Mattermost 专业界面、worktree/沙箱/审批、Skills/MCP、控制面）和验收标准 |
| [DIAGRAMS.md](DIAGRAMS.md) | 全部设计图（Mermaid 源 + 渲染 SVG）：组织/软件工厂/架构/时序/状态机/IM 集成/UI 地图 |

## 1.0 vs 2.0 对照

| 维度 | 1.0（MVP） | 2.0（本阶段） |
|---|---|---|
| 成员模型 | `User{id,name,kind:human\|agent,title,acp_agent,instructions}` | `Member` 统一成员：新增 `org_id/department_id/manager_id/employee_no/status`；数字员工=组织一等成员 |
| 组织 | 无 | `Organization` + `Department`（支持 `parent_id` 树形）+ `Team`（协作团队，Organization 1:N，Mattermost Team 映射） |
| 数字员工身份 | 共享 IM bot/卡片署名 | **一个数字员工一个账号**：`MemberIdentity(member_id, provider, external_account_id, account_type)`，每平台唯一 |
| 组织管理 | 无 | 独立 Admin Console（`:8088`）：组织信息、部门增删改、协作团队、成员/数字员工、IM 账号映射 |
| IM 互通 | 人类 ↔ 数字员工；数字员工消息不触发其他 Agent | 人类 ↔ 人类、人类 ↔ 数字员工、**数字员工 ↔ 数字员工**（明确 @ 或单聊触发）；停用成员不触发 |
| 管理器 | 手改配置/API | WebUI「组织与数字员工」管理面板 + 对应 REST API |
| 防循环 | 数字员工不能作为触发源 | 数字员工消息只触发被 @ 的其他数字员工/单聊对方；不触发自己；Agent 任务反馈（卡片/结果）不自动再触发；后续可加链深/速率限制 |
| 产品定位 | 多 Agent IM POC | 产品化演进起点：组织/数字员工目录 + 统一 IM 交互 + 后续 ADE 能力 |

## 核心约定（先记住这 6 条）

1. **成员（Member）= 人类成员（Human）+ 数字员工（Digital Employee）**；两者使用同一条 `User` 数据契约，`kind=human|agent`（`agent` 是 1.0 的兼容值，2.0 语义即数字员工）。
2. **每个成员都属于一个组织、一个部门**（默认组织 `org_default`；默认部门：产品部/研发部/运维部/数字员工部）。
3. **数字员工和人类一样可以被 @、被私聊、被拉群、被分配任务**；区别只是数字员工还带有 `acp_agent`（执行后端）与 `instructions`（人设/职责）。
4. **人类与人类、人类与数字员工、数字员工与数字员工都可以在 IM 中互通**。
5. **停用（disabled）成员不能被触发，也不能发送消息**；历史记录保留。
6. **组织管理不改变 1.0 的编排/ACP 协议**：2.0 只扩展成员目录与 IM 路由，任务仍由原 orchestrator → gateway → ACP worker 执行。

## 实现与验证

- 代码位置：
  - 数据契约：`projects/contracts/code/src/lib.rs`
  - IM 服务/组织 API/数据持久化/IM 触发规则：`projects/im-service/code/src/lib.rs`
  - 过渡 WebUI「组织与数字员工」：`projects/web-client/code/web/{index.html,app.js,styles.css}`
  - **独立 Admin Console**（`:8088`）：`projects/admin-console/code/src/lib.rs` + `web/{index.html,app.js,styles.css}`（快速上手/概览/组织架构/协作团队/项目与频道绑定/成员与数字员工/IM 账号映射/ACP Agents/任务与运行/审计日志/经验库/系统状态）
  - **经验服务**（`:8089`）：`projects/experience-service/`（Case 自动采集/质量门/检索上下文/反馈/指标；详见 `projects/experience-service/docs/README.md`）
  - 一键启动：`scripts/open-admin.ps1`；使用指南：`docs/versions/2.0/USER-GUIDE.md`；经验库验证：`scripts/verify-experience.ps1`
- 测试：
  - `im-service` 新增 `organization_departments_and_digital_employee_lifecycle`、`teams_belong_to_organization_and_support_members_archive_delete`、`member_identities_enforce_one_account_per_platform_and_persist`、`projects_and_channel_bindings_lifecycle_and_persistence`、`digital_employees_can_trigger_each_other_via_im_mentions_and_dm`、`im_api_allows_agent_agent_dm_and_message_but_blocks_disabled_sender`
  - `admin-console`：`serves_health_and_embedded_spa`、`token_gate_protects_api_when_configured`；Playwright 覆盖团队创建/归档/删除、成员筛选、IM 账号映射添加/停用/启用/解除、项目与频道绑定、快速上手引导、审计日志筛选（mock），零 console/page error
  - 既有 `multi_agent_mentions_and_direct_agent_routing` 已更新为 2.0 语义（数字员工可 @ 其他数字员工、不能 @ 自己）
  - 详见 [ROADMAP.md](ROADMAP.md) 的验证记录。
