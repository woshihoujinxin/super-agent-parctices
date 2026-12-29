# 2.0 概念模型（CONCEPTS）

> 目的：先把概念定义、关系、不变量讲清楚；后续代码、API、UI 都以此为准。
> 软件工厂映射、目标架构、IM 插件集成与 UI 线框图见 [DESIGN.md](DESIGN.md)、[ARCHITECTURE.md](ARCHITECTURE.md)、[IM-INTEGRATION.md](IM-INTEGRATION.md)、[UI-UX.md](UI-UX.md)。

## 1. 核心概念

### 1.1 Organization（组织）

- 一个租户/公司/团队的边界，是成员目录的根。
- 1.0 没有组织；2.0 默认创建一个组织：`org_default`，名称 `Super Agent 组织`（可改名/改描述）。
- 组织所有成员共享成员目录；组织内可以划分多个部门。

### 1.2 Department（部门）

- 组织内的组织单元，支持 `parent_id` 形成树形结构（如“研发部 → 平台组”）。
- 部门有 `id / org_id / name / parent_id? / description / created_at`。
- 默认部门：
  | id | 名称 | 说明 |
  |---|---|---|
  | `dept_product` | 产品部 | 产品规划、需求与验收 |
  | `dept_engineering` | 研发部 | 研发、架构与交付 |
  | `dept_ops` | 运维部 | 环境、部署与稳定性 |
  | `dept_digital` | 数字员工部 | 数字员工（ACP Agent）归属部门 |
- 约束：部门名在组织内唯一；不能形成父子环；有成员或有子部门时不能删除。

### 1.2.1 Team（协作团队 / Collaboration Team）

- **Team 是协作单位，不是组织本身**：为某个项目/目标临时拉起来的队伍（也可长期存在），可跨部门、可加入/退出、可归档。
- 一个 `Organization` 有 N 个 `Team`；Team 通过 `TeamMembership { team_id, member_id, role }` 关联成员；成员的人事归属（Organization/Department/manager）不随 Team 变化。
- Mattermost 的 **Team** 映射为 `Team`（`TeamBinding` 记录 `im=mattermost, external_team_id <-> team_id`），**不是** `Organization`。
- Team 可绑定 `Project`（仓库/项目上下文）；也可只是临时沟通队伍（无项目绑定）。
- 组织仍然可以有很多 Channel/DM/Thread；Channel 通常绑定 Project 或 Team。

### 1.3 Member（成员）与 Person（人）

- **Member** 是组织内一切“可被 @、可被加入会话、可承担任务”的实体。
- **人类成员（Human Member）**：真实的人，`kind = "human"`。
- **数字员工（Digital Employee）**：以 AI Agent 为执行后端的“虚拟同事”，`kind = "agent"`（1.0 的 `Agent` 在 2.0 概念上就是数字员工；API 字段保持 `agent` 以兼容 1.0）。
- 人类成员与数字员工统一使用 `User` 契约（2.0 可视作 `Member`）：

| 字段 | 说明 | 人类 | 数字员工 |
|---|---|---|---|
| `id` | 成员唯一 id（`u_...` / `u_agent_...` / 内置 `u_agent`） | ✓ | ✓ |
| `name` | 显示名，同时用于 IM `@<name>` | ✓ | ✓ |
| `kind` | `human` / `agent` | human | agent |
| `title` | 岗位 / 职责（例如“产品经理”“后端工程师”“视觉设计数字员工”） | ✓ | ✓ |
| `color` | 头像颜色 | ✓ | ✓ |
| `org_id` | 所属组织 | ✓ | ✓ |
| `department_id` | 所属部门 | ✓ | ✓ |
| `manager_id` | 直属上级（成员 id，可为空） | ✓ | ✓ |
| `employee_no` | 工号（可空） | ✓ | ✓ |
| `status` | `active` / `disabled` | ✓ | ✓ |
| `acp_agent` | ACP 执行后端绑定（空 = 默认） | — | ✓ |
| `instructions` | 人设/职责扩展指令（注入 Planner/Worker prompt） | — | ✓ |

### 1.4 成员状态（MemberStatus）

- `active`（在职/启用）：可被加入会话、可发消息、可被 @ 触发。
- `disabled`（停用）：不能被触发、不能发送消息；保留历史消息、任务、审计关系；可重新启用。

### 1.4.1 MemberIdentity（平台账号映射）

- 组织身份是 `Member.id`；成员在某个 IM 平台上的账号通过 `MemberIdentity { member_id, provider, external_account_id, account_type: bot|user, status }` 映射。
- **一个数字员工，一个账号**：每个数字员工在每个接入的 IM 平台上拥有独立账号（Mattermost：独立 Bot Account；飞书：独立 Bot/App 身份，具体开通能力由 Provider 适配验证）；不允许多个数字员工共用一个账号靠卡片文字伪装身份。
- 数字员工账号承载：头像、姓名、岗位/部门（profile 展示）、在线/忙碌、DM、@ 提及、消息/卡片/产物归属、停用/离职停用、审计。
- 人类成员对应平台的 user 账号；`MemberIdentity` 同样用于人类成员（如 Mattermost user id ↔ Member.id）。

### 1.5 组织结构三要素

- **部门归属**：`department_id` 必填（新成员默认按类型/岗位分配；老数据自动补齐）。
- **岗位**：`title` 是岗位/职责文本，人类与数字员工共用。
- **汇报关系**：`manager_id` 指向另一个成员（可为空），用于组织展示与后续权限/审批；不能指向自己。

### 1.6 Conversation（会话）

- `direct`（单聊）：两个成员之间的 1:1 会话；2.0 支持任意两名成员（人类↔人类、人类↔数字员工、数字员工↔数字员工）。
  - 兼容规则：`POST /api/conversations` 传单个目标成员时自动补 `u_me` 组成与“你”的单聊；显式传两个成员时按这两个成员创建（不再强行加入 `u_me`）。
- `group`（群聊）：两个及以上成员；自动包含 `u_me`；成员可包含人类与数字员工。
- 会话中每条消息的 `sender_kind` 为 `human` / `agent` / `system`；数字员工的回复、卡片消息也以数字员工身份出现在会话里。

### 1.7 Task / WorkItem / Workspace / Session / Artifact（1.0 已有，2.0 沿用）

| 概念 | 定义 |
|---|---|
| `RootWork / Root` | 一次用户需求的执行记录（标题、请求、状态、验收、DAG 节点） |
| `WorkNode / WorkItem` | 根任务下的一个可调度节点/工单任务；可并行，可有依赖 |
| `AgentTrigger` | IM 消息触发编排器的事件（文本、历史、附件、指定数字员工、请求者） |
| `Workspace` | Worker 的工作目录（当前 1.0 为共享工作区；2.0 后续演进为每任务 worktree，见 ROADMAP） |
| `ACP Session` | 数字员工执行后端（ACP Agent）的原生会话；支持 resume/load/list |
| `Artifact` | 任务产物（文本、图片、PDF 等），由 artifact-service 存储/下载 |
| `Approval / Acceptance` | 人工验收（accept/reject/retry/cancel）；2.0 后续扩展权限审批与“Needs you”收件箱 |

## 2. 关系图

```mermaid
flowchart LR
  O[Organization 组织] --> D1[Department 部门]
  O --> D2[Department 部门]
  D1 --> H[Human 人类成员]
  D1 --> DE[Digital Employee 数字员工]
  D2 --> H2[Human 人类成员]
  DE -->|acp_agent / instructions| ACP[ACP Agent 执行后端]
  H -.->|manager_id| M[其他成员]
  DE -.->|manager_id| M
  H <-->|@ / DM / 群聊| DE
  DE <-->|@ / DM| DE2[其他数字员工]
  DE -->|被 @/DM 触发| T[Task / DAG / Worker]
  T --> AR[Artifact]
```

## 3. IM 互通规则（数字员工 = 组织成员）

1. **加入会话即可互通**：成员（人类/数字员工）加入同一个群聊或单聊后，可在其中发消息、被 @、收到回复。
2. **人类 → 数字员工**：
   - 单聊：每条消息触发对方数字员工。
   - 群聊：只有 `@<数字员工名>` 才触发对应数字员工；`@` 人类不触发 Agent。
3. **人类 → 人类**：普通消息，不触发 Agent。
4. **数字员工 → 数字员工**：
   - 群聊：数字员工发送消息时，只有被它 `@` 的其他启用数字员工会被触发；不触发自己。
   - 单聊（两个数字员工）：对方数字员工会被触发。
   - 数字员工的消息通过 `POST /api/conversations/{id}/messages`（sender_id = 数字员工 id）发送，或由未来 MCP/工具以数字员工身份发送。
5. **数字员工 → 人类**：人类成员可在会话中看到数字员工消息；人类不因被 @ 而触发 Agent（需要人自己响应）。
6. **禁用成员**：`disabled` 的数字员工不能作为发送者，也不会被触发；`disabled` 人类成员同样不能发送。
7. **防循环**：
   - 数字员工发送的一条消息对每个被 @ 的数字员工最多触发一次；
   - 数字员工的任务反馈（Planner/Worker 结果卡片、`AgentFeedback` 消息）不会自动再次触发其他数字员工；
   - 后续阶段可增加链路深度、速率限制和显式授权（例如只允许指定数字员工之间委派）。

## 4. 不变量 / 规则清单

- [x] 每个成员都有 `org_id` 与 `department_id`；旧 1.0 数据加载时自动补齐。
- [x] `manager_id` 必须指向存在的成员且不能是自己。
- [x] `kind=agent` 的成员才允许设置 `acp_agent` / `instructions`。
- [x] 成员名全局唯一（忽略大小写，保留内置别名）。
- [x] 停用成员不能发送消息，也不会被触发。
- [x] 部门有成员或有子部门时不能删除；部门不能成为自己的父级或形成环。
- [x] 数字员工与人类一样可被加入单聊/群聊、被 @、被显示在成员目录。
- [x] 人类↔人类、人类↔数字员工、数字员工↔数字员工三种会话都支持。
- [x] 1.0 的 API/事件/消息格式保持向后兼容：新增字段全部 `#[serde(default, skip_serializing_if = ...)]`。
- [x] Organization 是事实组织；Mattermost Team 映射为 Team（协作团队），Organization 与 Mattermost Team 不是 1:1；Organization 1:N Team；成员在组织/部门只有一个归属，Team 通过 TeamMembership 加入。
- [x] 一个数字员工在每个 IM 平台一个独立账号（Mattermost 独立 Bot Account；飞书独立 Bot/App 身份），通过 MemberIdentity 与 Member.id 映射，不共享账号。
- [x] 管理后台采用独立 Web 的 Admin Console；Mattermost System Console 只放插件必要配置，Mattermost 插件 RHS 只承载任务/审批/交付，并提供 Admin Console 跳转。

## 5. 术语映射（1.0 → 2.0）

| 1.0 术语 | 2.0 术语 | 备注 |
|---|---|---|
| `User(kind=human)` | 人类成员 Human Member | 增加组织字段 |
| `User(kind=agent)` / Agent 身份 | **数字员工 Digital Employee** | API `kind` 仍是 `agent` |
| 自定义 Agent / AI 协作助手 | 数字员工 | 有部门/岗位/工号/上级/状态 |
| `acp_agent` | 数字员工的执行后端绑定 | 不变，仍是 ACP 适配器 id |
| `instructions` | 数字员工人设/职责 | 不变，注入 Planner/Worker prompt |
| `AgentTrigger.agent_user_id` | 目标数字员工 id | 不变 |
| `AgentDefinition` | Worker 角色定义（planner/worker） | 与数字员工是两个概念：数字员工是“组织成员身份”，AgentDefinition 是编排角色/绑定配置 |

> 关键区分：**数字员工 ≠ ACP 适配器 ≠ Planner/Worker 角色**
> - 数字员工：组织里的成员身份（有名字、部门、岗位、上下级、状态、IM 账号）。
> - ACP 适配器：数字员工的执行后端（如 opencode / codex / claudecode）。
> - Planner / Worker：任务执行中的角色配置（AgentDefinition），由数字员工触发后进入的任务流程决定。

## 6. 2.0 暂不包含（留待后续）

- 多组织隔离/租户切换、SSO/RBAC（当前为本地单组织 POC，信任本地用户）。
- 部门的权限控制（频道/任务按部门可见性）。
- 数字员工之间的自动委派策略/链路预算（当前只做显式 @/DM，反馈消息不自动触发）。
- 每任务 worktree/沙箱/PR、Skills/MCP、审批中心（见 [ROADMAP.md](ROADMAP.md)）。
