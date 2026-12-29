# Super Agent 2.0 总体设计：新型组织在软件上的映射与软件工厂

> 版本：2.0 设计稿（Design First）
> 日期：2026-12-29
> 状态：设计基线（先想清楚、描述清楚、画清楚，再分期实现）
> 相关文档：[CONCEPTS.md](CONCEPTS.md) · [ARCHITECTURE.md](ARCHITECTURE.md) · [IM-INTEGRATION.md](IM-INTEGRATION.md) · [UI-UX.md](UI-UX.md) · [ORG-AND-DIGITAL-EMPLOYEE.md](ORG-AND-DIGITAL-EMPLOYEE.md) · [ROADMAP.md](ROADMAP.md)

---

## 1. 一句话定位

> **Super Agent 2.0 = 一个可运行在 IM 里的“软件工厂操作系统”：把组织、部门、人、数字员工、项目、会话、工单、工作区、产物和审批映射到同一套软件模型中，让人类和数字员工像同事一样自由对话、协作并把事情交付出来。**

- **形态**：不是另一个桌面 IDE，也不是自研 IM；而是 **IM 插件/适配器 + 后端 Worker 平台 + 管理控制台**。
- **入口**：优先 **Mattermost**（现有开源 IM，自托管，插件体系成熟，可直接作为“组织工作空间”）；**飞书 + H5** 作为外部 IM/移动入口；后续按需接 Slack / Teams / 企业微信 / 钉钉。
- **执行**：后端 Worker 平台（Orchestrator → ACP Gateway → ACP Bridge → 本地/隔离 ACP Agent）负责一切实际工作。
- **治理**：组织/部门/成员/数字员工/技能/项目/策略/审批/审计构成“组织控制面”。

> 现阶段结论：**不自研重型 IM 客户端，界面不着急做**。先把 2.0 的概念、组织模型、软件工厂流程、IM 插件集成边界和 UI 形态设计清楚；Mattermost 直接作为产品的一部分，Super Agent 以插件方式嵌入。

---

## 2. 背景与问题

1.0（MVP，tag `v0.1.0-mvp`）验证了：

- 多 ACP Agent（opencode / codex / dsh / pi / zcode / workbuddy / claudecode）；
- Planner + Worker DAG、工单、共享上下文、产物、验收、重试；
- 飞书 / Mattermost / H5 / WebUI 多入口；
- 图片输入与图片/PDF 产物等基础多模态能力。

但 1.0 还是“多 Agent 聊天 POC”，离“新型组织映射 / 软件工厂”差三件事：

| 缺口 | 1.0 状态 | 2.0 目标 |
|---|---|---|
| 组织 | 只有零散的 IM 用户与 Agent 账号 | 组织、部门、岗位、上级、工号、在职/停用；人与数字员工同属成员目录 |
| 协作 | 人类 ↔ 单个数字员工 | 人类 ↔ 人类、人类 ↔ 数字员工、数字员工 ↔ 数字员工；频道/线程/单聊/任务上下文统一 |
| 生产 | 任务跑完给文件 | 软件工厂流水线：需求 → 规划 → 工单/排产 → 隔离工作区 → 质检 → 审批 → 交付/归档，可审计可回溯 |
| 界面 | 自研 WebUI 偏 demo | 不造 IM：Mattermost 插件（卡片/RHS/bot 身份/命令）+ 专业管理控制台；向 Mattermost 看齐 |
| 集成 | 单一 Bridge 适配飞书/Mattermost | 统一 IM Adapter 契约，Mattermost 优先，飞书/H5 并行，其他 IM 插件化接入 |

---

## 3. 设计原则（非目标也在这里）

### 3.1 六条原则

1. **组织是一等公民**：所有会话、任务、产物、审批都归属组织；成员（人类/数字员工）都在成员目录中。
2. **人和数字员工是同级成员**：同一成员模型、同一 IM 身份体系（数字员工=bot 账号），都能被 @、私聊、拉群、分配任务、建立上下级关系。
3. **IM 是入口，不是系统边界**：聊天发生在 IM Host（Mattermost/飞书…）；Super Agent 拥有组织、上下文、任务、工作区、产物、审批与审计。
4. **后端 Worker 做所有执行**：Agent 运行时通过 ACP 适配；不把业务逻辑塞进 IM 插件或前端。
5. **插件化集成，不 fork IM**：不修改 Mattermost/飞书客户端源码；使用官方插件/机器人/卡片/Webhook/API；不把任何一家 IM 写死在核心领域模型里。
6. **设计先行、可验收**：先概念/流程/接口/图，再分期实现；每个阶段都要有可运行、可演示、可测试的最小闭环。

### 3.2 2.0 非目标（明确不做或暂不做）

- ❌ 不自研完整 IM 客户端（不复制 Mattermost 聊天/频道/通知/语音/视频/移动端）；
- ❌ 不做桌面 IDE / 内置终端 / 浏览器（参考 Orca 的 worktree/评审体验，但宿主仍用 IM + 轻量工作台）；
- ❌ 不做多租户计费/云端 VM 市场（本地优先 + BYO Agent/模型）；
- ❌ 不在本阶段追求多 IM 全覆盖：Mattermost 优先，飞书/H5 保持，Slack/Teams/WeCom/DingTalk 按需；
- ❌ 不推翻 1.0 的 ACP/Orchestrator/Gateway 链路：2.0 在其上做组织化与产品化。

### 3.3 “自由对话”的边界

- 人在 IM 里可以 **直接说自然语言**，不需要记命令；需要时保留 `/agent`、`/task` 等快捷命令。
- 数字员工之间可以自由 **@ / 单聊 / 在任务里委派**，但受组织策略约束：
  - 停用（disabled）成员不可发消息/不可被触发；
  - 默认只触发被明确 @ 或被单聊的对象，不自动“听所有群消息”；
  - 任务反馈/卡片消息不自动触发新的数字员工（防循环）；
  - 后续可控：最大委派链深、可委派白名单、速率限制、需审批。
- 群聊中的“自由对话”不等于“所有消息都触发 Agent”：群聊仅显式 @ 数字员工触发；DM 每人独立触发。

---

## 4. 概念全景：组织在软件上的映射

### 4.1 核心实体关系（ER / Domain Model）

```mermaid
classDiagram
    direction LR
    class Organization {
      id
      name
      description
      created_at
    }
    class Department {
      id
      org_id
      name
      parent_id
      description
    }
    class Member {
      id
      name
      kind: human|agent
      title
      org_id
      department_id
      manager_id
      employee_no
      status: active|disabled
    }
    class DigitalEmployee {
      acp_agent
      instructions
      skills[]
      workspace_policy
    }
    class Team {
      id
      org_id
      name
      purpose
      kind: project|squad|temporary
      status: active|archived
      im_team_id
    }
    class TeamMembership {
      team_id
      member_id
      role
    }
    class MemberIdentity {
      member_id
      provider
      external_account_id
      account_type: bot|user
      status
    }
    class Project {
      id
      org_id
      team_id
      name
      repo_path
      default_branch
      owner_department_id
    }
    class ChannelBinding {
      im: mattermost|feishu|slack|teams|wecom|dingtalk
      external_channel_id
      external_thread_id
      project_id
      kind: group|dm|thread
    }
    class Conversation {
      id
      binding_id
      title
      member_ids[]
      origin
    }
    class RootTask {
      id
      title
      request_text
      conversation_id
      state
      acceptance
      requester_id
    }
    class WorkNode {
      id
      root_id
      key
      title
      kind
      deps[]
      agent
      status
      attempt
    }
    class Workspace {
      id
      root_id
      kind: shared|worktree
      path
      branch
      base_commit
    }
    class Artifact {
      id
      root_id
      name
      media_type
      digest
    }
    class Approval {
      id
      root_id
      node_key
      kind: acceptance|question|permission|retry
      state: pending|approved|rejected
      assignee_id
    }
    class AuditEvent {
      id
      at
      actor_id
      action
      subject
      detail
    }
    class Skill {
      id
      scope: org|department|channel|member
      title
      instructions
    }

    Organization "1" --> "*" Department : contains
    Department --> Department : parent
    Organization "1" --> "*" Member : employs
    Department "1" --> "*" Member : belongs
    Member --> Member : manager
    Member <|-- DigitalEmployee : kind=agent
    Organization "1" --> "*" Team : has
    Team "1" --> "*" TeamMembership : includes
    Member "1" --> "*" TeamMembership : joins
    Member "1" --> "*" MemberIdentity : maps
    Team "1" --> "*" Project : owns
    Department "1" --> "*" Project : owns
    Project "1" --> "*" ChannelBinding : bound
    ChannelBinding "1" --> "*" Conversation : maps
    Conversation "1" --> "*" RootTask : triggers
    RootTask "1" --> "*" WorkNode : contains
    RootTask "1" --> "*" Artifact : produces
    RootTask "1" --> "*" Approval : needs
    WorkNode "1" --> "*" Workspace : runs_in
    Workspace "1" --> "*" Artifact : writes
    Skill "1" --> "*" DigitalEmployee : applies_to
    Member "1" --> "*" AuditEvent : actor
```

> 说明：上图中的 `Project / ChannelBinding / Workspace / Approval / Skill` 是 2.0 目标模型；`Organization / Department / Member / DigitalEmployee / RootTask / WorkNode / Artifact` 已在 1.0/2.0 早期实现或映射到现有 RootWork/WorkNode/Artifact。

### 4.2 软件工厂映射（最核心的一张表）

| 现实组织 / 工厂 | Super Agent 2.0 | 说明 |
|---|---|---|
| 公司/组织 | `Organization` | 事实存在的组织/租户，是成员目录、部门、权限、审计的边界；**不是**一个 Mattermost Team |
| 协作团队/临时队伍 | `Team` + `TeamMembership` | 为项目/任务临时拉起或常设的协作队伍，可跨部门、可归档；Mattermost Team 映射到这里 |
| 部门/职能中心 | `Department`（树形） | 产品、研发、运维、数字员工部…；在 Mattermost 可映射为频道分组/目录属性 |
| 岗位 / 职责 | `Member.title` + `DigitalEmployee.instructions` + `Skill` | 人类与数字员工都有岗位；数字员工还有执行后端（ACP）与人设 |
| 员工 | `Member`（Human Member） | Mattermost 人类账号 ↔ 成员 |
| 数字员工 | `Member(kind=agent)`（Digital Employee） | Mattermost Bot Account ↔ 数字员工 |
| 直属上级/汇报线 | `Member.manager_id` | 组织树；用于目录展示与后续审批/权限 |
| 项目/产品线 | `Project`（2.0 新增） | 绑定 Git 仓库路径/分支/负责人部门 |
| 工作群/频道 | Mattermost Channel ↔ `ChannelBinding.project_id` | 一个频道或线程绑定一个项目/团队上下文 |
| 工单/需求 | `RootTask` / `WorkNode` | IM 对话触发需求，拆成 DAG 工单派发 |
| 生产工位/工位环境 | `Workspace`（共享目录、后续 worktree/沙箱） | 每任务独立 worktree/branch 是 2.0 目标 |
| 工艺流程 | `DAG`（deps / kind / agent / planner） | Planner 生成，orchestrator 调度 |
| 质检/QA | `CheckResult` + Reviewer/Verifier 角色 | Agent 自检 + 平台强制 checks + 人工验收 |
| 审批/签核 | `Approval`（Needs you） | 交付验收、澄清回答、权限确认、失败重试 |
| 成品/交付物 | `Artifact`（文本/图片/PDF/代码/PR） | artifact-service 存储、IM 卡片/H5 预览 |
| 生产记录/审计 | `AuditEvent`（events.jsonl → 查询/控制台） | 谁发起、谁执行、用什么数字员工/模型、改了哪些文件、谁批准 |
| 技能培训 / 作业指导书 | `Skill`（组织/部门/频道/个人） | 可保存、置顶、共享、自动注入 Planner/Worker prompt |
| 工人（执行者） | ACP Worker（由数字员工的 `acp_agent` 绑定） | Claude Code/Codex/OpenCode/... 通过 ACP 执行 |

### 4.3 软件工厂流水线

```mermaid
flowchart LR
    A["IM 需求<br/>人类/数字员工<br/>在频道/单聊中提出"] --> B["组织上下文<br/>Org / Dept / Project / Skills<br/>ChannelBinding"]
    B --> C["Planner<br/>决策 reply / confirm / act / plan"]
    C -->|reply/confirm| A
    C -->|plan/act| D["工单排产<br/>RootWork + WorkNode DAG<br/>WorkItem 同步"]
    D --> E["Worker 执行<br/>数字员工(ACP) + Workspace/Worktree<br/>隔离环境 + 工具"]
    E --> F["质检<br/>checks / trace / 产物收集"]
    F -->|未通过| E
    F -->|通过| G["交付/部署<br/>Artifact + Delivery Card<br/>PR/预览"]
    G --> H["人工验收/审批<br/>Approval / Needs you"]
    H -->|驳回返工| E
    H -->|接受| I["归档与审计<br/>AuditEvent / 知识沉淀<br/>历史可回放"]
    I --> A
```

**流水线角色说明**

- **需求入口**：人在 Mattermost 频道/线程/DM 里说话，或数字员工之间 @/DM 传递需求；都归一化成 `AgentTrigger`。
- **规划**：Planner 看组织/项目上下文、Skills、历史、数字员工目录，决定回复/确认/act/plan；明确指定 `pinned_agent` 时不得串台（1.0 已修）。
- **排产**：root 任务 + DAG 节点 + 工单（横向同步 workitem-service）；任务所属项目决定工作区来源。
- **生产**：每个节点按数字员工绑定的 ACP 后端执行；目标是一个任务一个 worktree/沙箱，产物含 diff/patch/预览。
- **质检**：节点自检 + 平台强制检查；失败自动重试/返工（同一 worktree 续跑）。
- **交付**：产物落在 artifact-service；交付卡片/工作台展示摘要/下载/预览/PR 链接。
- **验收**：人工接受/驳回；2.0 统一为 Approval / Needs you；驳回意见回注 Worker。
- **归档**：审计事件、共享上下文、知识/技能沉淀；任务可回放。

---

## 5. 组织与成员模型

### 5.1 已确认决策：Organization ≠ Mattermost Team（2026-12-29）

**组织是事实存在的，Mattermost Team 可以是临时拉起来的队伍，不是 1:1。**

- **Organization（组织）**：公司/团队的事实组织边界，持有成员目录、部门、岗位、汇报线、在职状态、权限、审计；一个组织可以长期存在，不随 IM Team 增减。
- **Department（部门）**：组织内的常设职能结构（产品部/研发部/运维部/数字员工部等），是“事实组织”的一部分。
- **Team（协作团队 / Collaboration Team）**：为某个项目、任务或目标临时拉起来的队伍（也可以长期存在）；成员可来自不同部门；可以绑定 Mattermost Team / 频道；任务结束可归档；**不是组织本身**。
- **映射关系**：一个 Organization 可以拥有 **N 个 Team**；一个 Team 只属于一个 Organization（跨组织协作后续作为 guest/外部成员场景单独设计）。Mattermost 的 Team 概念映射为 `Team`（协作团队），不是 `Organization`。
- **成员归属**：人类/数字员工在 Organization + Department 中只有一个“人事归属”；加入多个 Team 只是 `TeamMembership`，不改变部门/汇报线。

```mermaid
flowchart TB
    subgraph ORG["Organization（事实组织，1 个）"]
      direction TB
      D1["Department 产品部"]
      D2["Department 研发部"]
      D3["Department 运维部"]
      D4["Department 数字员工部"]
      H["人类成员"]
      A["数字员工"]
      D1 --- H
      D2 --- H
      D4 --- A
    end
    subgraph TEAMS["协作团队（N 个，可临时/跨部门）"]
      T1["Team: 双十一大促临时项目组<br/>Mattermost Team A"]
      T2["Team: 核心平台长期团队<br/>Mattermost Team B"]
      T3["Team: 客户交付临时群组<br/>Mattermost Team C（结束后归档）"]
    end
    ORG -->|"1 : N（成员可加入多个 Team）"| TEAMS
    H -.->|TeamMembership| T1
    A -.->|TeamMembership| T1
    H -.->|TeamMembership| T2
    A -.->|TeamMembership| T2
    T3 -. 归档 .-> T3
```

**规则**

1. Mattermost Team/Channel 可以重建、改名、归档；**Organization/Department/成员人事关系不随 IM Team 变化**。
2. Team 可绑定 Project（仓库/频道）作为协作上下文；也可只是临时沟通队伍（无项目绑定）。
3. 数字员工属于 Organization/Department（一个归属），可被加入多个 Team/Channel/DM。
4. Admin Console 管 Organization/Department/Team/Project；Mattermost 管 Team 的聊天与频道；通过 `TeamBinding` + `ChannelBinding` 关联。

### 5.2 2.0 Phase-0 已实现的组织与成员

2.0 已先在 `im-service` + `web-client` 落地了“组织/部门/成员/数字员工管理”最小闭环，详见 [ORG-AND-DIGITAL-EMPLOYEE.md](ORG-AND-DIGITAL-EMPLOYEE.md)。设计上保留如下扩展点（`Team/TeamMembership` 为 2.0 目标模型，当前实现尚未落地）：

```mermaid
flowchart TB
    subgraph Org["Organization: Super Agent 组织"]
      direction LR
      subgraph D1["产品部"]
        H1["林晓 · 产品经理"]
      end
      subgraph D2["研发部"]
        H2["你 · 需求人/验收"]
        H3["陈默 · 后端工程师"]
      end
      subgraph D3["运维部"]
        H4["（待添加）运维工程师"]
      end
      subgraph D4["数字员工部"]
        A1["超级助手<br/>acp: 默认后端"]
        A2["文档助手<br/>acp: dsh · persona"]
        A3["视觉设计员<br/>acp: claudecode · vision"]
      end
    end
    H2 -->|manager_id| H3
    H2 -->|manager_id| A1
    H2 -->|"单聊"| A2
    A1 ---|"单聊"| A2
    A2 ---|"群聊"| A3
    H1 -->|"群聊"| A1
```

**2.0 目标补充**（后续迭代，不改变现有契约）：

- `Project`：组织/部门下的一等实体，绑定 repo_path/default_branch/owner；频道/线程通过 `ChannelBinding` 绑定 Project。
- `Skill`：组织/部门/频道/成员范围的提示词/作业指导书；数字员工执行时自动加载。
- `Policy`：成员/部门/项目的工具与权限策略（允许的 ACP、沙箱、命令审批、外网、工作区范围）。
- `Presence / Employment period` 等（可选）：数字员工“在职状态”、负载/当前任务数、可用性。

---

## 6. 目标架构（2.0 产品化）

### 6.1 分层架构（逻辑视图）

```mermaid
flowchart TB
    subgraph L0["L0 组织成员（人类 + 数字员工）"]
      Human["人类成员<br/>Mattermost 用户 / 飞书用户 / H5"]
      DE["数字员工<br/>Mattermost Bot / 飞书卡片身份 / H5"]
    end

    subgraph L1["L1 IM Host & 插件层（不自研 IM）"]
      MM["Mattermost<br/>Channel / Thread / DM / Card"]
      MMP["Super Agent Mattermost Plugin<br/>RHS 工作台 + 卡片 + 命令 + 通知"]
      FS["飞书 + H5 任务中心<br/>lark-cli / 卡片 / H5"]
      FUT["未来 IM Adapter<br/>Slack / Teams / WeCom / DingTalk"]
    end

    subgraph L2["L2 接入与领域控制面"]
      BR["IM Bridge / Adapter<br/>事件归一化 / 卡片渲染 / 附件 / 动作回调"]
      ORG["Organization & Identity<br/>组织/部门/成员/数字员工/项目/Skills/Policy"]
      CONV["Conversation & Context<br/>会话引用/历史/共享上下文"]
      APPROVE["Approval & Needs-you<br/>验收/权限/回答/重试"]
      AUDIT["Audit & Usage<br/>审计/成本/指标"]
    end

    subgraph L3["L3 编排与执行控制面"]
      ORCH["agent-orchestrator<br/>Planner/Worker DAG / AgentRegistry / 调度 / 重试"]
      GW["acp-gateway<br/>角色 prompt / 工作区 / 产物 / checks / deploy"]
      ACB["acp-bridge<br/>ACP v1 客户端 / 会话 resume / 适配器"]
    end

    subgraph L4["L4 Worker 运行时层"]
      WS["Workspace / Worktree Service<br/>repo 绑定 / git worktree / diff / PR"]
      ART["artifact-service<br/>产物存储/预览"]
      WI["workitem-service<br/>工单组件"]
      ACP["本地/沙箱 ACP Agents<br/>Claude Code / Codex / OpenCode / dsh / pi / zcode / WorkBuddy"]
    end

    subgraph L5["L5 管理控制台（Web，非聊天）"]
      ADMIN["Super Agent Admin Console<br/>组织/数字员工/项目/Skills/策略/审批/审计/集配"]
    end

    Human --> MM
    Human --> FS
    DE --> MM
    DE --> FS
    MM --> MMP
    FS --> BR
    MMP --> BR
    FUT --> BR
    BR --> ORG
    BR --> CONV
    BR --> ORCH
    BR --> APPROVE
    ORG --> ORCH
    ORG --> APPROVE
    CONV --> ORCH
    ORCH --> GW
    GW --> ACB
    ACB --> ACP
    GW --> WS
    GW --> ART
    ORCH --> WI
    ORCH --> APPROVE
    ORCH --> AUDIT
    APPROVE --> MM
    APPROVE --> FS
    ORG --> ADMIN
    WS --> ADMIN
    AUDIT --> ADMIN
```

> 注：`Org/Identity` 目前落在 `im-service` 中（2.0 Phase-0 已实现），架构上作为一个可独立拆分的领域模块；Mattermost 成为主 IM 后，Mattermost 自身负责频道/消息存储，Super Agent 通过 `ConversationRef`/Bridge 保存任务关联与归一化上下文；飞书/H5/旧 WebUI 继续由 im-service/Bridge 提供会话消息。

### 6.2 进程/部署视图（本地/私有化优先）

```mermaid
flowchart LR
    subgraph Host["单机 / 私有化部署（Docker Compose 可选）"]
      MMCont["Mattermost 容器 / 服务<br/>:8065"]
      Plug["Super Agent Mattermost Plugin<br/>server plugin + webapp bundle"]
      Bridge["IM Bridge (Python)<br/>:8090 / H5"]
      OrgSvc["im-service / Org & Conversation<br/>:8081"]
      Orch["agent-orchestrator :8082"]
      GW["acp-gateway :8085"]
      ACB["acp-bridge :8086"]
      Art["artifact-service :8084"]
      WI["workitem-service :8087"]
      Admin["Admin Console<br/>（独立 Web 静态/服务）"]
    end
    MMCont --> Plug
    Plug --> Bridge
    Bridge --> Orch
    Bridge --> OrgSvc
    Bridge --> Art
    OrgSvc --> Orch
    Orch --> GW
    GW --> ACB
    Orch --> WI
    GW --> Art
    Admin --> OrgSvc
    Admin --> Orch
    Admin --> Art
```

- **2.0 优先本地/单机私有化**：Mattermost 继续用 Docker；Super Agent 各服务本机运行或容器化；动态 LAN IP 已处理；后续再做高可用、Postgres、对象存储。
- **所有外部入口只通过 Bridge/Plugin/Admin Console API**，不直接暴露内部端口。

---

## 7. 关键交互流程

### 7.1 人类与数字员工在 IM 中对话并交付

```mermaid
sequenceDiagram
    autonumber
    actor H as 人类成员
    participant MM as Mattermost
    participant P as Super Agent Plugin
    participant B as Bridge/Adapter
    participant O as Organization/Project
    participant OR as Orchestrator
    participant W as Worker(ACP)
    participant A as Artifact/Approval
    H->>MM: 在 #project-xxx 发消息并 @视觉设计员
    MM->>P: message event / bot mention
    P->>B: normalized InboundMessage (channel/thread/user/mentions/attachments)
    B->>O: resolve member / channel->project / skills / policy
    B->>OR: POST /api/triggers (agent=视觉设计员, context, attachments)
    OR->>OR: Planner 决策 act/plan，校验 pinned_agent，生成 DAG/WorkOrder
    OR->>W: Execute node(s) via gateway/bridge
    W-->>OR: output + checks + artifacts
    OR->>A: upload artifacts, create Approval(if needed)
    OR-->>B: progress/delivery feedback
    B-->>P: render TaskCard/DeliveryCard/ApprovalCard
    P-->>MM: 原地更新卡片 + RHS 实时刷新
    H->>P: 点击接受/驳回或 RHS 审阅
    P->>B: action accept/reject/retry
    B->>OR: POST /api/actions
    OR->>W: 驳回 => 同一 workspace 返工（带意见）
    OR-->>MM: 交付完成/验收结果 + 审计
```

### 7.2 数字员工 ↔ 数字员工协作（IM 互通）

```mermaid
sequenceDiagram
    autonumber
    actor H as 人类（可选）
    participant MM as Mattermost
    participant BR as Bridge/Plugin
    participant ORG as Organization/Identity
    participant A as 数字员工A（Bot）
    participant B as 数字员工B（Bot）
    participant OR as Orchestrator
    H->>MM: 在 #设计组 @产品经理数字员工A "出方案并找视觉审核"
    MM->>BR: trigger A
    BR->>OR: AgentTrigger(agent=A, requester=H)
    OR-->>MM: A 的回复/进度（以 A 身份）
    Note over A,MM: A 可通过内部消息 API / MCP 以 A 身份发言
    A->>MM: @视觉设计员B 说明需要审核的产物
    MM->>BR: agent message sender=A, mentions=[B]
    BR->>ORG: 校验 A/B 均为 active 组织成员
    BR->>OR: AgentTrigger(agent=B, requester=A, text=...)
    OR->>B: Planner/Worker 执行审核任务
    B-->>MM: 以 B 身份回复审核意见/交付卡（不自动触发 A，防循环）
    H->>MM: 查看 A/B 协作结果并验收
```

**规则**：数字员工消息只触发明确 @ 的 active 数字员工或单聊对方；自身不触发；任务反馈/卡片不触发；后续加链深/速率限制/委派策略。

### 7.3 组织 / 数字员工管理流程

```mermaid
flowchart LR
    Admin["管理员"] --> Console["Admin Console / 组织与数字员工"]
    Console -->|创建/编辑| Org["Organization / Department"]
    Console -->|创建/编辑/停用| Member["Member（人类/数字员工）"]
    Member -->|kind=agent| Provision["Mattermost Bot 账号 / 飞书身份<br/>（后续自动开通与映射）"]
    Member -->|channel/项目| Bind["ChannelBinding -> Project"]
    Bind --> MM["Mattermost 频道/线程"]
    MM -->|"提到数字员工"| Trigger["消息触发"]
```

---

## 8. 任务与审批状态机（设计基线）

```mermaid
stateDiagram-v2
    [*] --> Pending
    Pending --> Running: 调度到 Worker
    Running --> Verifying: Agent 完成 / 收集产物
    Verifying --> Done: checks 全通过
    Verifying --> Retrying: checks 失败 / 超时 / 可重试错误
    Retrying --> Running: attempt+1（同一 worktree/session 续跑）
    Retrying --> Failed: 超最大 attempt
    Running --> WaitingApproval: 需要权限/澄清（2.0 目标）
    WaitingApproval --> Running: 人批准/回答
    WaitingApproval --> Cancelled: 人拒绝/取消
    Done --> Accepted: 人工验收通过（human）
    Done --> AutoAccepted: auto/rule 验收
    Accepted --> [*]
    AutoAccepted --> [*]
    Done --> Rejected: 人驳回 + 意见
    Rejected --> Running: 返工（上下文携带意见）
    Failed --> [*]
    Cancelled --> [*]
```

> 当前 1.0 已实现：Pending/Running/Verifying/Done/Failed/Cancelled/Accepted/AutoAccepted/Rejected→Running；2.0 目标新增 `WaitingApproval`（Needs you：权限/澄清）与更完整的审计视图。

---

## 9. 权限、治理与安全（2.0 设计）

### 9.1 角色与权限矩阵（目标）

| 能力 | 组织管理员 | 部门负责人 | 项目负责人 | 普通成员 | 数字员工 |
|---|---|---|---|---|---|
| 管理组织/部门 | ✓ | 本部门 | — | — | — |
| 创建/编辑/停用成员与数字员工 | ✓ | 本部门 | — | — | — |
| 创建项目/绑定仓库/频道 | ✓ | 本部门 | 本项目 | — | — |
| 发起任务/对话 | ✓ | ✓ | ✓ | ✓ | ✓（按策略） |
| 触发其他数字员工 | ✓ | ✓ | ✓ | ✓（会话内） | ✓（明确 @/DM） |
| 审批交付/权限 | ✓ | 本部门 | 本项目 | 被指派/发起人 | —（发起请求） |
| 查看产物/审计 | ✓ | 本部门 | 本项目 | 参与会话/任务 | 任务上下文内 |
| 管理 Skills/策略 | ✓ | 本部门 | 本项目 | 个人技能 | — |

**2.0 当前实现阶段**：本地单组织、无登录/鉴权（信任本地用户）；上述 RBAC/SSO 属于 2.x 产品化范围。已有的成员 `status=disabled`、归属部门、manager 字段是后续权限模型的输入。

### 9.2 Worker 隔离与安全（2.0 路线）

- 每任务独立 **git worktree + branch**（默认禁止写主工作区/其他项目）；
- Docker/WSL/VM 沙箱（至少文件系统与命令白名单/审批）；
- 高风险操作（写工作区外、网络、安装、删除、部署、审批）走 **Approval / Needs you**；
- 产物与审计可追溯：谁（人类/数字员工）在哪个项目/频道/任务中做了什么。

---

## 10. IM 与 UI 决策摘要

详见 [IM-INTEGRATION.md](IM-INTEGRATION.md) 与 [UI-UX.md](UI-UX.md)。

### 10.1 不只做对比：决定

| 方案 | 评价 | 结论 |
|---|---|---|
| A. 自研完整 IM 客户端（向 Mattermost 看齐） | 需要重做聊天/频道/通知/权限/移动端/桌面端/运维，投入巨大，非核心差异化 | **2.0 不做**；若未来做，只做 Super Agent 专属工作台/管理控制台 |
| B. 把 Mattermost 作为 IM 宿主 + 官方插件集成（bot/webapp/RHS/cards/commands） | 自托管、可私有化、插件 API 成熟；已有 POC；界面专业度由 Mattermost 承担 | **2.0 推荐主路径** |
| C. 混合：Mattermost 主入口 + 飞书/H5 外部入口 + 独立 Admin Console | 覆盖内部团队与外部 IM；重管理放控制台，IM 保持轻量 | **推荐落地形态** |

### 10.2 界面边界

- **Mattermost 负责**：频道/DM/Thread、消息、通知、未读、@、搜索、文件消息、移动/桌面客户端；Super Agent 以 **bot 账号（数字员工）+ 插件（RHS 工作台/卡片/按钮/命令）** 嵌入。
- **Super Agent Admin Console 负责**：组织/部门/成员/数字员工、项目/仓库、Agent/模型能力、Skills、策略/审批、审计/用量、IM 集成配置——专业后台，不承担日常聊天。
- **飞书 + H5**：飞书卡片负责通知与快捷操作；H5 负责任务中心/预览（移动端工作台）。
- **现有自研 WebUI**：定位调整为 **管理控制台/调试工作台** 的过渡实现（2.0 Phase-0 已有组织/数字员工管理最小页），不再作为“要取代 Mattermost 的 IM 客户端”继续堆功能。

---

## 11. 2.0 分层范围与阶段计划

详见 [ROADMAP.md](ROADMAP.md)。

### Phase 0：设计冻结与组织底座（当前）

- 1.0 文档归档（已移入 `docs/versions/1.0/`，根目录不再保留副本）；
- 2.0 概念/总体设计/架构/IM/UI 文档（本文件体系）；
- 已完成最小组织/成员/数字员工 API 与过渡 WebUI 管理页、数字员工互触发规则（作为 Phase 1 的底座）。

### Phase 1：Mattermost 专业工作界面（产品化第一步）

- Mattermost 插件升级：
  - RHS「Super Agent 工作台」：**待我处理 / 任务 / 交付物** 三视图；
  - 数字员工 Bot 身份、状态、头像；卡片/按钮/命令；频道绑定项目；
  - 产物预览/下载、DAG/trace/checks、审批/返工；
- Admin Console 专业化（组织/数字员工/项目/集成/审计）。

### Phase 2：软件工厂核心能力（ADE 差异化）

- Project / repo 注册与频道/线程绑定；
- 每任务独立 git worktree + branch，产物含 diff / patch / PR 链接；
- Worker 隔离/权限策略 + Needs you 审批流；
- Skills / Persona 复用（组织/部门/频道/成员）；
- Mattermost MCP / 外部 Agent MCP 工具。

### Phase 3：平台化与多 IM

- Slack / Teams / 企业微信 / 钉钉适配器；飞书深化；
- SQLite/Postgres、审计/用量、RBAC/SSO、配额；
- 自动化（定时/事件触发）、并行 worktree/多数字员工尝试、市场/模板。

---

## 12. 设计决策记录（ADR 摘要）

| # | 决策 | 理由 | 后果 |
|---|---|---|---|
| D1 | IM 不自研，Mattermost 作为主宿主 + 官方插件 | 专注组织/软件工厂/Worker 核心；Mattermost 已是成熟专业 IM | 插件/API 能力约束需评估；Admin Console 独立 |
| D2 | 数字员工 = 组织成员 `Member(kind=agent)`，并映射为 IM Bot | 与人类同级；可被 @/DM/入群/分配任务 | 需要 bot 账号开具与身份映射管理 |
| D3 | 飞书通过 Bridge + lark-cli + 卡片/H5 接入 | 已有可用链路与用户入口 | 能力差异由 ProviderCapabilities 表达 |
| D4 | 后端 Worker 统一走 ACP（多适配器） | 复用现有 CLI Agent 生态，不重造 Agent | 不同适配器能力不一（vision/list/resume）需能力矩阵 |
| D5 | 先设计、后实现 UI；先 Mattermost 插件 + Admin Console | 避免把精力投入到不成熟的 demo UI | 现有自研 WebUI 仅作过渡/管理页 |
| D6 | 2.0 先做组织/成员底座，再向 worktree/PR/审批/控制面演进 | 组织映射是软件工厂的前提；风险可控 | 需要清晰的阶段验收与兼容策略 |
| D7 | Organization 是事实组织；Mattermost Team 映射为 Team（协作团队），1:N，可临时/跨部门/归档 | 组织边界稳定，Team 是协作方式；避免把临时队伍当组织 | 新增 Team/TeamBinding/TeamMembership 模型；Mattermost 插件按 Team/Channel 绑定项目 |
| D8 | 一个数字员工 = 一个 IM 账号（每平台）；独立 Bot/身份，不共享账号 | 身份真实、可审计、可停用/移交；@/DM/消息/产物归属清晰 | Admin Console 自动/手动开通映射 MemberIdentity；飞书多 Bot 能力需适配验证 |
| D9 | Admin Console 为独立 Web 管理后台；Mattermost System Console 仅插件设置 | 管理界面复杂且跨 IM；不绑定单一 IM 门户 | 先以现有 WebUI/静态资源过渡，后续独立部署；插件提供跳转 |

---

## 13. 已确认决策与待决策问题

### 13.1 已确认（2026-12-29）

1. **Organization ≠ Mattermost Team，不是 1:1**：Organization 是事实存在的组织（成员目录/部门/岗位/汇报线/权限/审计边界）；Mattermost Team 是项目/临时协作队伍，映射为 `Team`（Collaboration Team），一个 Organization 可以有 N 个 Team，可临时创建、跨部门、归档；成员在组织/部门中只有一个归属，Team 通过 `TeamMembership` 加入。详见 §5.1。
2. **一个数字员工，一个账号**：每个数字员工在每个接入的 IM 平台拥有**独立账号**（Mattermost 为一个独立 Bot Account；飞书为一个独立 Bot/App 身份，平台能力需适配验证）；禁止多个数字员工共用同一个 bot 账号再靠卡片文字伪装身份。组织身份是 `Member.id`，平台账号通过 `MemberIdentity(member_id, provider, external_account_id, account_type)` 映射；头像/姓名/岗位/部门/状态/在线/停用均以该账号呈现。详见 [IM-INTEGRATION.md](IM-INTEGRATION.md)。
3. **Admin Console 形态：独立专业 Web 管理后台（推荐/已定）**：Admin Console 是独立 Web 应用（可作为 `im-service` 的独立管理前端起步，后续独立服务/域名），面向管理员，负责组织/部门/Team/成员/数字员工/项目/Skills/策略/审批/审计/用量/IM 集成配置；Mattermost System Console **只保留插件必要配置**（Bridge URL/Token/开关）；Mattermost 插件 RHS 专注任务/审批/交付，并提供“打开 Admin Console”跳转。原因：组织管理与审计表格重、跨 IM 通用、不能依赖某一个 IM 的门户与登录；Mattermost System Console 的插件设置页不适合承载复杂管理界面。详见 [UI-UX.md](UI-UX.md) §5。

### 13.2 仍需确认

1. **部门与 Mattermost Channel 的关系**：部门是否自动创建/绑定一个部门频道（建议：部门≠频道，频道按项目/Team 建，部门频道可选）？
2. **项目 repo 来源**：本地路径绑定、Git URL clone、还是两者都支持？PR provider 先做 GitHub 还是本地 branch/diff？
3. **审批/权限的强制范围**：所有 worker 写操作都需要 pre-approval，还是仅高风险（写工作区外/网络/部署/删除）需要？
4. **Team 是否允许跨组织外部成员（guest）**：第一阶段先不允许，还是预留外部协作者模型？
5. **多 IM 优先级**：Mattermost → 飞书 → Slack/Teams/WeCom/DingTalk 的顺序是否符合目标客户？

---

## 14. 图索引

| 图 | 位置 | 说明 |
|---|---|---|
| 核心实体关系 | 本文 §4.1 | Organization/Department/Member/DigitalEmployee/Project/Task/Workspace/Artifact/Approval/Skill |
| 软件工厂流水线 | 本文 §4.3 | 需求→规划→排产→生产→质检→交付→验收→归档 |
| 组织映射示例 | 本文 §5 | 组织/部门/人/数字员工示例 |
| 2.0 分层架构 | 本文 §6.1 | IM 插件层 / 控制面 / 执行层 / 管理控制台 |
| 部署视图 | 本文 §6.2 | 本地/私有化服务与端口 |
| 人↔数字员工交互时序 | 本文 §7.1 | Mattermost @ → 任务 → 交付 → 审批 |
| 数字员工↔数字员工时序 | 本文 §7.2 | A @ B → 触发 B → 防循环 |
| 任务/审批状态机 | 本文 §8 | Pending/Running/WaitingApproval/…/Accepted |
| 技术组件与数据流 | [ARCHITECTURE.md](ARCHITECTURE.md) | 服务职责、API/事件、存储、隔离、迁移 |
| IM 集成架构与插件面 | [IM-INTEGRATION.md](IM-INTEGRATION.md) | Mattermost 插件面、IM↔组织映射、Provider 契约 |
| UI 信息架构与线框图 | [UI-UX.md](UI-UX.md) | RHS/卡片/管理员控制台线框与设计规范 |
