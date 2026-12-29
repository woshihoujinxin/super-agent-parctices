# 2.0 组织、人与数字员工管理（设计 + 实现说明）

> 对应代码：`projects/contracts/code/src/lib.rs`、`projects/im-service/code/src/lib.rs`、`projects/web-client/code/web/`（过渡 WebUI）、`projects/admin-console/`（独立 Admin Console）。

## 1. 数据模型与持久化

### 1.1 数据契约（`super-agent-contracts`）

```rust
pub enum UserKind { Human, Agent }              // API 值: "human" | "agent"
pub enum MemberStatus { Active, Disabled }      // API 值: "active" | "disabled"（默认 active）

pub struct User {
    pub id: String,
    pub name: String,
    pub kind: UserKind,
    pub title: String,          // 岗位/职责
    pub color: String,
    pub acp_agent: Option<String>,   // 仅数字员工
    pub instructions: Option<String>, // 仅数字员工
    pub org_id: Option<String>,
    pub department_id: Option<String>,
    pub manager_id: Option<String>,
    pub employee_no: Option<String>,
    pub status: MemberStatus,
}

pub struct Organization { pub id, pub name, pub description, pub created_at }
pub struct Department { pub id, pub org_id, pub name, pub parent_id: Option<String>, pub description, pub created_at }

// 协作团队（Organization 1:N Team；Mattermost Team 映射到这里，不是 Organization）
pub struct Team {
    pub id: String, pub org_id: String, pub name: String,
    pub purpose: String,
    pub kind: String,              // "project" | "squad" | "temporary"
    pub status: String,            // "active" | "archived"
    pub external_team_id: Option<String>, // 绑定的 Mattermost Team ID
    pub member_ids: Vec<String>,   // 可跨部门：人类成员 + 数字员工
    pub created_at: String,
}

// 项目 / 仓库登记（软件工厂项目上下文）
pub struct Project {
    pub id: String, pub org_id: String, pub team_id: Option<String>,
    pub name: String, pub description: String,
    pub repo_path: String,             // 本地路径或 Git URL
    pub default_branch: String,        // 默认 "main"
    pub owner_department_id: Option<String>,
    pub status: String,                // "active" | "archived"
    pub created_at: String, pub updated_at: String,
}

// IM 频道/话题 -> 项目绑定（同一外部频道/话题只能绑定一个项目）
pub struct ChannelBinding {
    pub id: String, pub project_id: String, pub team_id: Option<String>,
    pub provider: String,              // mattermost | feishu | slack | teams | wecom | dingtalk
    pub external_channel_id: String,
    pub external_thread_id: String,    // 空=整个频道；非空=具体话题/线程
    pub external_team_id: String,
    pub label: String,
    pub created_at: String,
}

// 审计事件（组织/团队/项目/成员/账号等变更留痕；当前 actor=admin）
pub struct AuditEvent {
    pub id: String, pub at: String, pub actor: String,
    pub action: String,        // 如 team.created / project.updated / identity.deleted
    pub target_type: String,   // organization | department | team | identity | project | channel_binding | member
    pub target_id: String,
    pub summary: String,
}

// 平台账号映射（一个数字员工在每个 IM 平台一个独立账号，不共享 bot）
pub struct MemberIdentity {
    pub id: String, pub member_id: String,
    pub provider: String,              // mattermost | feishu | slack | teams | wecom | dingtalk
    pub external_account_id: String,   // Bot user id / username / open_id
    pub account_type: String,          // "bot" | "user"（数字员工默认 bot）
    pub display_name: String,
    pub status: String,                // "active" | "disabled"
    pub created_at: String, pub updated_at: String,
}
```

新增字段全部带 `#[serde(default)]`，1.0 的 `state.json` / API 调用方可以无缝加载。

### 1.2 im-service 持久化

`PersistedState` 新增：

```rust
organization: Organization,     // #[serde(default)] 默认 org_default
departments: Vec<Department>,   // #[serde(default)] 空时自动补默认 4 个部门
teams: Vec<Team>,               // #[serde(default)] 协作团队
identities: Vec<MemberIdentity>,// #[serde(default)] IM 账号映射
projects: Vec<Project>,         // #[serde(default)] 项目/仓库
channel_bindings: Vec<ChannelBinding>, // #[serde(default)] 频道绑定
audit: Vec<AuditEvent>,         // #[serde(default)] 审计日志（最多保留 2000 条）
```

- 所有变更写入 `journal.jsonl`（新增 `organization` / `department` / `department_removed` / `team` / `team_removed` / `identity` / `identity_removed` / `project` / `project_removed` / `channel_binding` / `channel_binding_removed` 事件；`project_removed` 回放时同步级联移除其频道绑定），再原子写 `state.json` + `.bak`；
- 重启/回放时：旧数据没有组织字段 → `ensure_org_defaults()` 自动补齐默认组织、部门与成员归属；
- 1.0 已有成员自动迁移：
  - 所有 `kind=agent`（含 `u_agent`、自定义 Agent）→ `dept_digital`（数字员工部），`org_default`；
  - `u_lin`/title 含产品 → `dept_product`；title 含运维/ops → `dept_ops`；其余人类 → `dept_engineering`；
  - 状态默认 `active`。

## 2. REST API（im-service）

### 2.1 组织与部门

| 方法/路径 | 请求 | 返回/说明 |
|---|---|---|
| `GET /api/bootstrap` | — | 新增 `organization`、`departments`；`users` 中包含组织字段 |
| `GET /api/organization` | — | `{organization, departments, members}` |
| `PATCH /api/organization` | `{name?, description?}` | 更新组织名称/说明（名称必填、≤80 字） |
| `POST /api/departments` | `{name, parent_id?, description?}` | 创建部门；名称唯一、≤60 字；`parent_id` 必须存在 |
| `PATCH /api/departments/{id}` | `{name?, parent_id?, description?}` | 修改部门；校验重名与父子环 |
| `DELETE /api/departments/{id}` | — | 删除部门；有成员或有子部门时返回 400 |

广播事件：`organization.updated`、`department.created`、`department.updated`、`department.deleted`。

### 2.2 成员（人类 + 数字员工）

| 方法/路径 | 请求 | 说明 |
|---|---|---|
| `GET /api/users` | — | 成员列表（含组织字段） |
| `POST /api/users` | `{name, title?, department_id?, manager_id?, employee_no?}` | 创建人类成员；默认部门按岗位推导（产品→产品部、运维→运维部、其他→研发部） |
| `POST /api/agents` | `{name, title?, acp_agent?, instructions?, department_id?, manager_id?, employee_no?}` | 创建数字员工；默认部门 `dept_digital`（数字员工部） |
| `POST /api/users/import` | `{users:[{name,title?,department_id?,manager_id?,employee_no?}]}` | 批量导入人类成员；非法行跳过并返回原因 |
| `PATCH /api/users/{id}` | `{name?, title?, department_id?, manager_id?, employee_no?, status?, acp_agent?, instructions?}` | 更新任意成员（人类/数字员工）；`status` 支持 `active|disabled`；空字符串可清除 `manager_id/employee_no`；人类成员不允许设置 `acp_agent/instructions` |
| `PATCH /api/agents/{id}` | 同上（仅数字员工） | 1.0 兼容接口；非数字员工返回 400 |

广播事件：`user.created`、`user.updated`。
校验错误：未知部门（`unknown department: id`）、未知上级、自己是自己上级、重复名字、非法状态、停用成员发消息等均返回 400 + `{error}`。

### 2.3 协作团队（Team）

| 方法/路径 | 请求 | 说明 |
|---|---|---|
| `GET /api/teams` | — | `{teams:[...]}`；`GET /api/bootstrap` 也返回 `teams` |
| `POST /api/teams` | `{name, purpose?, kind?, status?, external_team_id?, member_ids?}` | 创建协作团队；`name` 必填且唯一（≤80 字）；`kind` 默认 `squad`，允许 `project|squad|temporary`；`member_ids` 必须是已存在成员 |
| `PATCH /api/teams/{id}` | 同上字段均可选 | 改名/改说明/改类型/归档(`status=archived`)/更新成员与 Mattermost Team 绑定 |
| `DELETE /api/teams/{id}` | — | 删除协作团队（不影响成员的人事归属） |

广播事件：`team.created`、`team.updated`、`team.deleted`。语义：Organization 1:N Team；成员在组织/部门只有一个归属，Team 只是 `member_ids` 协作关系。

### 2.4 IM 账号映射（MemberIdentity）

| 方法/路径 | 请求 | 说明 |
|---|---|---|
| `GET /api/identities` | — | `{identities:[...]}`；`GET /api/bootstrap` 也返回 `identities` |
| `POST /api/identities` | `{member_id, provider, external_account_id, account_type?, display_name?, status?}` | 添加账号映射；成员必须存在；`provider` 小写 key；`account_type` 数字员工默认 `bot`、人类默认 `user`；**同一成员同一 provider 只能有一个账号**，同一 provider 下 `external_account_id` 不可重复 |
| `PATCH /api/identities/{id}` | `{provider?, external_account_id?, account_type?, display_name?, status?}` | 更新/停用启用（`active|disabled`）；校验同一成员+provider、外部账号唯一性 |
| `DELETE /api/identities/{id}` | — | 解除映射（不删除历史消息/审计） |

广播事件：`identity.created`、`identity.updated`、`identity.deleted`。语义：**一个数字员工，一个账号**；Mattermost 对应独立 Bot Account，飞书目标为独立 Bot/App 身份；账号开通/自动创建在 Admin Console 后续迭代接入 Mattermost API。

### 2.5 项目与频道绑定（Project / ChannelBinding）

| 方法/路径 | 请求 | 说明 |
|---|---|---|
| `GET /api/projects` | — | `{projects:[...]}`；`GET /api/bootstrap` 也返回 `projects` |
| `POST /api/projects` | `{name, description?, repo_path?, default_branch?, owner_department_id?, team_id?, status?}` | 创建项目；`name` 必填且唯一（≤80 字）；`default_branch` 空默认 `main`；`team_id`/`owner_department_id` 必须存在；`status` 默认 `active` |
| `PATCH /api/projects/{id}` | 同上字段可选 | 编辑/归档；`team_id`/`owner_department_id` 传空字符串可清除关联；`default_branch` 空字符串重置为 `main` |
| `DELETE /api/projects/{id}` | — | 删除项目，**级联解除**其全部频道绑定；返回 `{ok, id, removed_bindings}` |
| `GET /api/channel-bindings` | — | `{channel_bindings:[...]}`；`GET /api/bootstrap` 也返回 `channel_bindings` |
| `POST /api/channel-bindings` | `{project_id, provider, external_channel_id, external_thread_id?, external_team_id?, label?, team_id?}` | 绑定频道/话题到项目；`project_id` 必须存在；`team_id` 为空时继承项目团队；同一 `(provider, external_channel_id, external_thread_id)` 只能绑定一次 |
| `PATCH /api/channel-bindings/{id}` | 同上字段可选 | 改绑项目/平台/频道/话题/标签/团队；校验唯一性 |
| `DELETE /api/channel-bindings/{id}` | — | 解除绑定 |

广播事件：`project.created`、`project.updated`、`project.deleted`、`channel_binding.created`、`channel_binding.updated`、`channel_binding.deleted`。语义：同一外部频道/话题只绑一个项目；线程（`external_thread_id`）可精确到话题；具体任务 worktree 落入项目 `repo_path` 为后续迭代。

### 2.6 审计日志（Audit）

| 方法/路径 | 请求 | 说明 |
|---|---|---|
| `GET /api/audit` | `?limit=200&action=&target_type=`（均可选） | `{events:[...], total, limit}`，按时间倒序（最新在前）；`limit` 默认 200，范围 1..1000；可按 `action`、`target_type` 精确筛选 |

- 写入点：组织更新；部门/团队/项目/频道绑定/IM 账号映射 的创建、更新、删除；成员/数字员工 创建与更新（含停用/启用）。
- 存储：`PersistedState.audit`（最多 2000 条，超出丢弃最旧）+ journal 事件 `audit`；重启后保留。广播 `audit.created`。
- 当前 `actor` 固定为 `admin`（Admin Console 尚未接入 SSO/RBAC）；接入后改为真实登录用户。
- 注意：`log_audit` 同时更新内存状态与 journal/snapshot，保证 `/api/audit` 立即返回且重启可回放。

## 3. IM 互通（人 ↔ 人、人 ↔ 数字员工、数字员工 ↔ 数字员工）

### 3.1 会话创建

- `POST /api/conversations`：
  - `group`：自动补 `u_me`，其余成员按 `member_ids` 去重加入；
  - `direct`：
    - 只传一个成员（≠ `u_me`）：自动补 `u_me`，保持 1.0 与“你”的单聊行为；
    - 显式传两个不同成员：按这两人创建，**不再强行加入 `u_me`** → 支持数字员工↔数字员工、人类↔人类的单聊；
    - 单聊仍按成员集合去重（顺序无关）。

### 3.2 消息与触发规则（`trigger_targets_for`）

一条消息由 `POST /api/conversations/{id}/messages` 创建，`sender_id` 可以是会话中任意 `active` 成员（人类或数字员工）：

| 会话类型 | 发送者 | 触发目标 |
|---|---|---|
| 单聊 | 人类 | 对方若为 active 数字员工 → 触发对方 |
| 单聊 | 数字员工 | 对方若为 active 数字员工 → 触发对方（DE↔DE 协作）；对方为人类 → 不触发 |
| 群聊 | 人类 | 当前消息 `@` 到的 active 数字员工（排除自己；`@` 人类不触发） |
| 群聊 | 数字员工 | 当前消息 `@` 到的其他 active 数字员工（排除自己；不限内置/自定义） |
| 任意 | disabled 成员 | 发送被拒绝（400 `member is disabled`）；且永远不会被选为触发目标 |
| 任何任务反馈 | 数字员工 | `deliver_feedback` 产生的 Agent 消息/卡片不会再次触发其他数字员工（防循环） |

触发后仍走 1.0 相同链路：`AgentTrigger { requester_id/requester_name = 发送成员, agent_user_id = 目标数字员工, agent = 目标.acp_agent, agent_instructions = 目标.instructions, attachments, history }` → orchestrator → gateway → ACP worker；结果以目标数字员工身份返回该会话。

### 3.3 防循环与治理

- 数字员工之间只在**明确 @**（群聊）或**单聊**时触发对方；不会因为“看到消息”自动触发。
- 数字员工的 Planner/Worker 结果作为 `AgentFeedback` 发回会话，不进入 `post_message` 触发路径。
- 单条消息对每个目标最多触发一次。
- 后续可扩展：最大委派链深度（如 3 跳）、速率限制、数字员工可委派白名单、审批确认。

## 4. WebUI（`projects/web-client`）

### 4.1 入口

侧栏新增 **「组织与数字员工」** 按钮（`#btn-org`），打开独立的管理弹窗；原「添加 Agent / 同事」「群成员」弹窗继续保留以兼容 1.0 流程。

### 4.2 功能

- **组织信息**：编辑组织名称/说明并保存。
- **部门管理**：部门列表（含人数、上级、说明）、新增/编辑/删除部门、上级部门选择。
- **成员目录**：
  - 统计：成员总数、人类成员、数字员工、停用数、部门数；
  - 按部门/类型/关键词筛选；
  - 每行展示头像、姓名、成员类型徽标（人类成员/数字员工）、部门、岗位、工号、直属上级、ACP 绑定/人设、状态；
  - 操作：**单聊**（创建/打开与该成员的 1:1 会话，支持人类↔人类、人类↔数字员工）、**编辑**、**停用/启用**。
- **添加/编辑成员**：
  - 类型：人类成员 / 数字员工；
  - 字段：姓名、岗位/职责、部门、直属上级、工号、状态、数字员工专属 ACP 执行后端与人设；
  - 编辑时类型锁定；保存后实时刷新列表与目录。

### 4.3 实时更新

WebSocket 新增事件接入：`organization.updated` / `department.created/updated/deleted` / `user.created/updated` 会刷新当前组织弹窗与会话列表。

## 5. 兼容性与迁移

- 1.0 的客户端/脚本调用 `POST /api/users`、`POST /api/agents`、`PATCH /api/agents/{id}` 仍然可用，新字段可选。
- 1.0 的 `state.json` 加载时自动补组织/部门/成员字段；`journal.jsonl` 可继续 replay。
- `PATCH /api/agents/{id}` 对非 Agent 仍返回 400（与 1.0 测试一致）；通用成员编辑请用 `PATCH /api/users/{id}`。
- 旧 `User` JSON 没有 `status` 时默认 `active`。

## 6. 验证用例（自动化测试）

> 运行栈与 WebUI 实测记录见 [ROADMAP.md §4](ROADMAP.md#4-运行验证记录2026-12-28)；界面截图 `assets/ui-24-org-management-2.0.png`。

`projects/im-service/code/src/lib.rs` 的测试覆盖：

1. **`organization_departments_and_digital_employee_lifecycle`**
   - 默认组织/4 个部门/成员归属；
   - 改组织名、建部门、改部门；
   - 创建数字员工并带部门/上级/工号/ACP/人设；
   - 有成员的部门禁止删除；
   - 更新成员岗位/部门/工号/状态（停用）；
   - 移走成员后删除部门成功；
   - 从磁盘重载后组织/部门/成员数据仍在。
2. **`digital_employees_can_trigger_each_other_via_im_mentions_and_dm`**
   - 群聊数字员工 A @ 数字员工 B → 只触发 B；
   - A @ 自己 → 不触发；
   - A @ 停用的 C → 不触发；
   - A 与 B 单聊 → 触发 B。
3. **`im_api_allows_agent_agent_dm_and_message_but_blocks_disabled_sender`**
   - API 创建数字员工 A/B；
   - 显式两成员单聊不自动加 `u_me`；
   - A 发消息成功并落库为 A 身份；
   - 停用 B 后 B 发消息返回 400。
4. 既有 `multi_agent_mentions_and_direct_agent_routing` 更新为 2.0：数字员工 @ 其他数字员工可触发，但 @ 自己不触发。
