# 2.0 技术架构（ARCHITECTURE）

> 配套阅读：[DESIGN.md](DESIGN.md)（产品/组织/软件工厂总体设计）、[IM-INTEGRATION.md](IM-INTEGRATION.md)（插件与 IM 适配）、[ORG-AND-DIGITAL-EMPLOYEE.md](ORG-AND-DIGITAL-EMPLOYEE.md)（已实现的成员/组织 API）。
> 原则：**IM 不自研；Mattermost/飞书作为 Host，Super Agent 提供插件/适配器 + 领域控制面 + Worker 执行层 + 管理控制台。**

---

## 1. 组件职责总览

```mermaid
flowchart LR
    subgraph Entry["接入层"]
      MM["Mattermost Host<br/>Channel/Thread/DM"]
      MMP["Mattermost Plugin<br/>com.superagent.mattermost<br/>RHS + Cards + Commands + Bot"]
      FS["Feishu Host + H5<br/>lark-cli / cards / H5"]
      ADMIN["Admin Console<br/>Web 管理控制台"]
    end

    subgraph Control["领域控制面"]
      BR["IM Bridge / Adapter<br/>:8090 Python"]
      IMS["im-service<br/>:8081<br/>Org/Dept/Member/Conversation/Context<br/>（2.0 目标可拆 Org Service）"]
      ORG["Organization & Identity<br/>(Organization, Department, Member,<br/>Digital Employee, Project, Skill, Policy)"]
      WF["Workspace/Git Service<br/>(目标新增)<br/>repo/worktree/branch/diff/PR"]
      APPR["Approval / Needs-you<br/>（目标）"]
      AUDIT["Audit / Usage<br/>（目标）"]
    end

    subgraph Exec["执行控制面"]
      ORCH["agent-orchestrator :8082<br/>AgentCatalog/Registry / DAG / Trigger /<br/>RootWork/Context / Acceptance"]
      GW["acp-gateway :8085<br/>Prompt / Workspace / Artifacts / Checks / Deploy"]
      ACB["acp-bridge :8086<br/>ACP v1 client / sessions / adapters"]
    end

    subgraph Runtime["运行时服务"]
      ART["artifact-service :8084"]
      WI["workitem-service :8087"]
      AG["ACP Adaptors / CLI Agents<br/>opencode / codex / dsh / pi / zcode /<br/>workbuddy / claudecode / mock"]
    end

    MM --> MMP --> BR
    FS --> BR
    ADMIN --> IMS
    ADMIN --> ORCH
    ADMIN --> ART
    BR --> IMS
    BR --> ORCH
    BR --> ART
    IMS --> ORG
    IMS --> APPR
    ORCH --> GW
    ORCH --> WI
    ORCH --> APPR
    ORCH --> AUDIT
    GW --> ACB
    GW --> WF
    GW --> ART
    ACB --> AG
    IMS --> AUDIT
```

> 2.0 Phase-0 已实现的组织/成员/数字员工/协作团队/IM 账号映射 API 放在 `im-service`（见 ORG 文档）；上图的 `Organization & Identity` 是逻辑模块，后续可拆出独立服务。**独立 Admin Console 已落地为 `projects/admin-console`（`:8088`）**，内嵌 SPA 并代理 im-service / orchestrator API；现有自研 WebUI（`:8081`）仅作为过渡聊天/调试页。

---

## 2. 服务职责与边界

| 组件 | 职责 | 不负责 |
|---|---|---|
| **Mattermost Host** | 频道/线程/DM、消息存储、搜索、通知、客户端 | 组织/项目/任务/产物领域模型 |
| **Super Agent Mattermost Plugin** | RHS 工作台、卡片渲染/按钮、channel header/菜单、命令；代理 Mattermost 请求到 Bridge Integration API；身份校验（Mattermost-User-ID） | 业务编排、数据库权威存储（除插件配置） |
| **Feishu + H5** | 飞书长连接/卡片；H5 任务中心（移动端工作台） | 核心领域数据 |
| **IM Bridge / Adapter** (`:8090`) | 入站事件归一化、Provider 能力和卡片渲染、附件下载/上传、动作回调、Integration API；H5 静态与 API | 业务 plan/checks、长期权威上下文 |
| **im-service** (`:8081`) | 当前：成员/组织/会话/消息/Web 静态资源/WS；2.0 目标：Organization & Identity 领域模块；保留本地 WebUI/管理控制台 API | ACP 调用、DAG 编排 |
| **agent-orchestrator** (`:8082`) | Trigger 接入、Planner job、DAG/工单、AgentRegistry/回退、SharedContext、验收/返工/重试、runtime 聚合；终态任务异步提交经验采集；Planner/Worker 派发前检索经验并记录 `experience_refs` | IM 卡片渲染、ACP 协议细节；经验提取/检索实现（在 experience-service） |
| **experience-service** (`:8089`，Phase 1 已落地) | 经验库：终态任务自动提取结构化 Case（幂等/回填）、质量门与审核发布、字段加权检索 + 注入上下文、反馈/指标；journal+snapshot 持久化 | 业务编排、不存权威任务数据（只引用 root/artifact） |
| **acp-gateway** (`:8085`) | 角色 prompt、workspace 物化、ACP 调用、产物收集/checks/trace、部署监管、live | 选择 Agent / DAG / 审批（orchestrator 负责） |
| **acp-bridge** (`:8086`) | ACP v1 initialize/session/new/resume/load/prompt/cancel，适配器注册，会话列表，图像块/思考文本 | 业务语义 |
| **artifact-service** (`:8084`) | 产物元数据/内容（文本+二进制 base64）、下载、公共 URL | 任务/权限 |
| **workitem-service** (`:8087`) | root/task 工单、parent/blocks 关系 | 编排调度 |
| **Workspace/Git Service**（目标） | 项目 repo 注册、每任务 worktree、branch/diff/patch/PR、清理 | Prompt/模型 |
| **Approval/Policy**（目标/部分 in orchestrator） | Needs you 收件箱、权限审批、澄清回答、验收动作；策略校验 | 模型调用 |
| **Audit/Usage**（目标） | 审计事件查询、用量/成本归因、成员操作日志 | 业务规则 |
| **Admin Console**（`projects/admin-console`，`:8088`，独立 Web + axum 后端，**已落地**） | 快速上手引导、概览、组织/部门/Team/项目/频道绑定/成员/数字员工 CRUD、IM 账号映射（MemberIdentity）、ACP Agents、任务与运行、审计日志、服务健康；代理 im-service/orchestrator，不另存权威数据；后续补 Skills/策略、审批/用量、SSO/RBAC、Bot 自动开通 | 日常聊天；Mattermost System Console 仅放插件必要配置；不存业务权威数据 |

---

## 3. 关键接口与事件

### 3.1 外部/IM 接口（当前 & 目标）

| 接口 | 现状 | 2.0 目标 |
|---|---|---|
| Mattermost plugin → Bridge | 已有：`/api/integration/{roots,roots/{id},actions,artifacts/{id}/download}` | 增加 `needs-you` 列表、项目绑定、数字员工目录/映射、卡片动作扩展、任务详情优化 |
| Bridge → Orchestrator | `POST /api/triggers`、`GET /api/runtime`、`GET /api/roots/{id}/history`、`POST /api/actions` | 增加 `project_id`/`channel_binding`/`approval` 字段；幂等键强化 |
| im-service | `/api/bootstrap`、`/api/organization`、`/api/departments`、`/api/teams`、`/api/projects`、`/api/channel-bindings`、`/api/users`、`/api/agents`、`/api/identities`、`/api/conversations/{id}/messages`、`/api/uploads`、WS | 拆分 Org/Project/Skill 为独立服务；补权限；Team/Identity/Project/ChannelBinding 已实现 |
| Admin Console API（已落地） | `:8088` 内嵌 SPA；`/api/overview`、`/api/tasks`、`/api/audit`、`/api/runtime/agents`；代理 `/api/organization`、`/api/departments*`、`/api/teams*`、`/api/identities*`、`/api/projects*`、`/api/channel-bindings*`、`/api/members/*`；可选 `X-Admin-Token`（`ADMIN_CONSOLE_TOKEN`） | 独立 `/api/admin/*` 与 RBAC/SSO、用量、策略 API |
| Worker 工具/MCP | 无（Agent 直接在工作区用 CLI） | Mattermost MCP + Super Agent MCP（任务/项目/worktree/产物） |

### 3.2 核心领域事件（审计/广播）

| 事件 | 触发 | 消费者 |
|---|---|---|
| `organization.updated` / `department.created/updated/deleted` | 组织管理 | WebUI/Admin、审计 |
| `team.created/updated/deleted` | 协作团队管理（Organization 1:N Team） | Admin、审计、后续项目/频道绑定 |
| `identity.created/updated/deleted` | 数字员工/成员 IM 账号映射（一成员一平台一账号） | Admin、审计、IM Bridge（Bot 开通/同步） |
| `project.created/updated/deleted` | 项目/仓库登记、归档、级联解除频道绑定 | Admin、审计、Orchestrator（任务项目归属/后续 worktree） |
| `channel_binding.created/updated/deleted` | IM 频道/话题 ↔ 项目绑定 | Admin、审计、IM Bridge/Orchestrator（任务项目上下文） |
| `audit.created` | 任一带审计的管理变更（`/api/audit` 可查询） | Admin 审计页、外部审计订阅 |
| 经验库 HTTP（非广播） | `POST /api/experience/capture`（orchestrator sweeper 终态采集）、`POST /api/experience/search`（Planner/Worker 前检索）、`PATCH items`（发布审核/归档）、`POST feedback` | Admin 经验库页、Orchestrator/Gateway 注入上下文 |
| `user.created/updated`（含数字员工） | 成员管理、停用/启用 | IM Bridge（bot 映射/同步）、Admin、审计 |
| `channel.bound` / `project.created` | 频道绑定项目 | Orchestrator（任务上下文）、Admin |
| `trigger.accepted` / `plan.decided` / `root.created` | 任务入口/规划 | IM 卡片、RHS、审计 |
| `node.started/completed/retry_scheduled/failed` | Worker 执行 | 卡片/RHS、审计、回放 |
| `approval.requested/resolved`（目标） | 验收/权限/澄清/重试 | IM 卡片、RHS Needs-you、审计 |
| `artifact.uploaded` | 产物落盘 | 交付卡片、RHS、审计 |
| `policy.denied`（目标） | Worker 越权 | Approval、审计、告警 |

### 3.3 数据流：IM 消息 → 任务 → 产物

```mermaid
sequenceDiagram
  autonumber
  participant IM as Mattermost/飞书
  participant Plugin as Plugin/Bridge
  participant Org as Org & Project
  participant Orch as Orchestrator
  participant GW as Gateway
  participant ACP as ACP Agent
  participant Art as Artifact
  IM->>Plugin: 消息/mention/附件/按钮
  Plugin->>Org: 解析成员/部门/频道绑定项目/技能/策略
  Plugin->>Orch: AgentTrigger{text,history,requester,agent_user_id,project,attachments}
  Orch->>Orch: Planner 决策 reply/confirm/act/plan
  Orch->>GW: ExecuteRequest{node,workspace,context,attachments}
  GW->>ACP: ACP prompt (+Image blocks if supported)
  ACP-->>GW: output/thought/tool_calls
  GW->>Art: upload changed artifacts (text/binary)
  GW-->>Orch: ExecuteResponse{summary,checks,trace,artifacts,deployment}
  Orch-->>Plugin: AgentFeedback / TaskCard / DeliveryCard
  Plugin-->>IM: 原地更新卡片 / RHS 刷新
```

---

## 4. 数据模型与持久化

### 4.1 当前（1.0/2.0 Phase-0）

| 服务 | 文件 | 说明 |
|---|---|---|
| im-service | `state.json` + `.bak` + `journal.jsonl` | users（含 org/department/manager/employee_no/status）、conversations、messages、organization、departments；已接组织事件 |
| orchestrator | `roots.json` + `.bak`、`contexts.json` + `.bak`、`context_journal.jsonl`、`events.jsonl` | RootWork（含 attachments/pinned_agent）、节点/工单/审计 |
| gateway | `gateway-runs.jsonl`、`deployments.json`、workspaces | runs/live 历史、部署 |
| acp-bridge | `runs.jsonl` | 运行审计 |
| workitem | `state.json`、`events.jsonl` | 工单组件 |
| artifact | `index.json` + `<id>.blob` | 文本/二进制产物 |

**2.0 目标存储演进**：每服务独立 SQLite（WAL）→ 必要时 Postgres；组织/成员/项目/审批/审计表；`VACUUM INTO` 备份；测试数据隔离 `-DataRoot`（已具备）。

### 4.2 关键实体字段（目标补充）

- `Team { id, org_id, name, purpose, kind: project|squad|temporary, status: active|archived, created_at }`（Organization 1:N Team；组织事实存在，Team 为协作团队）
- `TeamBinding { team_id, provider, external_team_id, created_at }`（Mattermost Team ↔ Team；不是 Organization）
- `TeamMembership { team_id, member_id, role, joined_at }`
- `MemberIdentity { member_id, provider, external_account_id, account_type: bot|user, credentials_ref?, status }`（**一个数字员工每个平台一个独立账号**；如 Mattermost Bot Account）
- `Project { id, org_id, team_id?, name, description, repo_path, default_branch, owner_department_id?, status: active|archived, created_at, updated_at }`（**已实现**于 contracts/im-service，`/api/projects*`）
- `ChannelBinding { id, project_id, team_id?, provider, external_channel_id, external_thread_id, external_team_id, label, created_at }`（**已实现**于 contracts/im-service，`/api/channel-bindings*`；同一频道/话题唯一绑定一个项目）
- `Workspace { id, root_id, project_id, kind, path, branch, base_commit, status }`
- `Approval { id, root_id, node_key, kind, state, assignee_id, requested_by, payload, resolved_by, resolved_at, comment }`
- `Skill { id, scope, org_id, department_id, channel_binding_id, member_id, name, instructions, enabled }`
- `Policy { id, scope, ref_id, rules_json }`
- `AuditEvent { id, at, org_id, actor_id, action, subject_type, subject_id, detail }`

---

## 5. Workspace / Worktree / PR 设计（2.0 目标）

```mermaid
flowchart LR
    Task["RootWork (wi_xxx)"] --> Resolve["Project Resolve<br/>ChannelBinding -> Project"]
    Resolve --> Repo["repo_path:<br/>git worktree add<br/>workspaces/wi_xxx"]
    Repo --> Run["Worker cwd = worktree<br/>base_commit recorded"]
    Run --> Collect["collect diff / files"]
    Collect --> Del["Artifacts +<br/>patch.diff / branch / PR link<br/>H5/RHS 预览"]
    Del --> Approve["人工验收<br/>accept/reject"]
    Approve -->|accept| PR["可选：push branch + 创建 PR"]
    Approve -->|reject| Run
```

- 任务启动前解析项目：`ChannelBinding`（新任务默认）或任务显式 `project_id`；无项目时使用临时 workspace。
- `git worktree add --detach`/新 branch `sa/wi_<root_id>`；记录 `base_commit`；Worker cwd 指向 worktree；附件复制到 `worktree/uploads/`。
- 交付产物附 `diff.patch`、变更文件列表、branch 名；可选通过 `gh`/GitHub API 创建 PR；验收后归档/保留策略。
- 清理：默认保留最近 N 个 worktree，支持手动删除/归档。

---

## 6. 隔离、安全与部署

### 6.1 隔离层级

| 层级 | 1.0 | 2.0 目标 |
|---|---|---|
| 任务工作区 | 共享 `workspaces/<root_id>` | 每任务独立 git worktree + branch |
| 进程隔离 | 本机进程直接运行 | 优先容器/gVisor/VM；最低限度受限环境与命令白名单 |
| 文件权限 | 无限制 | 仅允许 worktree + uploads；写外部/危险命令走 Approval |
| 网络/密钥 | 本机 CCR/凭据 | 策略控制；按数字员工/项目隔离 |
| 多用户/租户 | 本地单组织 | RBAC/SSO/多组织（后续） |

### 6.2 部署建议（本地/私有化）

- Mattermost：Docker Compose（已有 `.run/im-poc/mattermost/`），团队唯一 IM 宿主。
- Super Agent 服务：单机进程或 docker compose；`start-all.ps1` 默认多 Agent 配置；动态 LAN IP 已具备；数据根隔离/备份恢复已具备。
- 管理控制台：Admin Console 已是独立进程/独立 Web 应用（`projects/admin-console`，`:8088`，默认绑定 `0.0.0.0:8088`，可用 `ADMIN_CONSOLE_BIND` 覆盖；可选 `ADMIN_CONSOLE_TOKEN` 令牌门）；`scripts/start-all.ps1` 启动并做 `/health` 检查，`pids.json` 管理；`scripts/open-admin.ps1` 一键检查/启动并打开浏览器（保留数据，不传 `-Fresh`）。Mattermost System Console 只保留插件配置（Bridge URL/Token/开关）；SSO/RBAC 待加。
- 经验库：独立 `experience-service`（`:8089`，数据目录 `projects/experience-service/artifacts/data`，已纳入备份/隔离数据目录）；由 `start-all.ps1` 启动，Orchestrator/Admin Console 通过 `EXPERIENCE_URL` 访问；不可用时自动降级不阻塞任务。设计见 `EXPERIENCE.md`。

---

## 7. 兼容与迁移

- 1.0 文档移入 `docs/versions/1.0/`（根 docs 不再保留副本）；2.0 文档为当前权威。
- 2.0 Phase-0 对 1.0 数据/API 向后兼容：`User` 新字段 `serde(default)`；旧 state/journal 自动迁移补齐；`PATCH /api/agents/{id}` 保留；直接会话显式两成员不强制加 `u_me`。
- 后续拆分 Org Service 时，`im-service` 现有 `/api/organization` 等 API 可作为门面代理，避免破坏前端/脚本。

---

## 8. 可观测性与审计（目标）

- **指标**：任务数/成功率/耗时、Agent 调用/错误率/延迟、工具调用、token/成本、审批等待时长。
- **日志/追踪**：请求 ID / trigger ID / root ID / node ID / ACP session ID 贯穿；OpenTelemetry 导出（后续）。
- **审计**：组织变更（成员/部门/数字员工/停用）、任务发起/审批/执行/产物/部署，均写 `AuditEvent`，Admin Console 查询。
- **回放**：现有 `/api/roots/{id}/history` + runtime replay；2.0 补齐 IM 消息/卡片交互维度。
