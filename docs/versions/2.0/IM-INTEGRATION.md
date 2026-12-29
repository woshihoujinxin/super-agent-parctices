# 2.0 IM 集成设计（IM-INTEGRATION）

> 结论：**不自研 IM，不 fork 客户端**。Mattermost 作为主 IM Host（开源、自托管、插件机制成熟）；飞书 + H5 作为现有/外部入口；其他 IM 通过统一 Adapter 契约逐步接入。
> 配套：[DESIGN.md](DESIGN.md) · [UI-UX.md](UI-UX.md) · [ARCHITECTURE.md](ARCHITECTURE.md)

---

## 1. IM 策略与选择

### 1.1 为何不自研 IM

| 自研 IM 需要的投入 | 对 Super Agent 核心价值 |
|---|---|
| 聊天/频道/线程/未读/通知/搜索/文件/语音/移动端/桌面端/权限/同步/离线 | 低（已有成熟 Mattermost/飞书可用） |
| 稳定性/安全/多端体验/客户端升级 | 低；反而稀释“组织 + 软件工厂 + Worker”主线 |

因此 2.0 把 IM 视为 **可插拔 Host**，Super Agent 专注：

- 组织/部门/人/数字员工目录与映射；
- 项目/工作区/工单/产物/审批/审计；
- ACP Worker 编排与执行；
- 通过官方插件/机器人/卡片/Webhook/API 嵌入每家 IM；
- 提供独立的 Admin Console（管理后台）和轻量 H5（任务中心）。

### 1.2 IM Host 分层目标

```mermaid
flowchart TB
    subgraph Hosts["IM Hosts（由各 IM 平台负责聊天/通知/客户端）"]
      MM["Mattermost（P0 主宿主）<br/>Channels / Threads / DMs / Search / Mobile"]
      FS["飞书 Lark（P1 外部/移动入口）<br/>群聊 + 卡片 + H5"]
      SL["Slack（P2）"]
      TM["Microsoft Teams（P2）"]
      WC["企业微信 / 钉钉（P3）"]
    end

    subgraph Plugin["Super Agent 嵌入面"]
      MMP["Mattermost Plugin<br/>com.superagent.mattermost<br/>RHS 工作台 / 卡片 / 命令 / Channel Header"]
      FSP["Feishu Provider + H5<br/>lark-cli 长连接 / CardKit / H5 任务中心"]
      FUTP["通用 IM Provider 契约"]
    end

    subgraph Core["Super Agent Core"]
      BR["IM Bridge / Adapter"]
      ORG["Organization & Identity"]
      ORCH["Orchestrator / Gateway / ACP"]
      ADMIN["Admin Console"]
    end

    MM --> MMP --> BR
    FS --> FSP --> BR
    SL --> FUTP --> BR
    TM --> FUTP --> BR
    WC --> FUTP --> BR
    BR --> ORG
    BR --> ORCH
    ORG --> ADMIN
```

### 1.3 “Mattermost 直接作为我们的一部分”

- 不要求用户切到自研 WebUI；日常沟通、@、线程、通知、搜索在 Mattermost 完成。
- Super Agent 提供：
  - **一个数字员工，一个账号**：每个数字员工一个独立的 Mattermost Bot 账号（名称/头像/在线状态/职位映射为 bot 属性），不共享 bot、不用卡片文字伪装其他身份；人类成员映射为 Mattermost 用户；映射存 `MemberIdentity`。
  - **Super Agent Tasks 插件**（已有基础）：
    - 右侧 RHS 工作台：待我处理 / 任务 / 交付物 / 组织视图入口；
    - 频道 App Bar / 菜单入口；
    - 消息卡片：Work / Delivery / Approval(Needs you) / Confirm，按钮回调；
    - 频道/线程 ↔ 项目绑定菜单。
  - **Mattermost 内置 MCP server / 外部 Agent MCP**（后续）：
    - 允许数字员工（Worker）搜索频道、读 thread、发消息/回帖；
    - 允许外部 Claude Code/Codex/Cursor 等通过 MCP 调用 Super Agent 任务/产物/worktree。
- **Admin Console**（独立专业 Web 后台）负责重的配置：组织/部门/Team/成员/数字员工/项目/仓库/Skills/策略/审批审计/IM 集成配置/Bot 账号映射；Mattermost 插件只承载与聊天强相关的任务/审批/交付交互；Mattermost System Console 只保留插件必要配置（Bridge URL/Token/开关）。
- **账号开通模型**：`MemberIdentity { member_id, provider, external_account_id, account_type: bot|user, credentials_ref?, status }`；Admin Console 创建数字员工时，通过 Mattermost System Admin API 创建独立 Bot Account 并写入映射；停用数字员工时停用/移除对应 Bot 账号（保留审计）；飞书等其他 IM 按各自 Provider 适配。

---

## 2. IM ↔ Organization 概念映射

| IM 概念（Mattermost 为例） | Super Agent 2.0 概念 | 说明 |
|---|---|---|
| Mattermost 实例/tenant | Organization（事实组织/租户） | Organization 是权威组织边界；通常一个组织对应一个 Mattermost 实例，但 **Mattermost Team 不是 Organization** |
| Mattermost Team | Team（协作团队/临时队伍） | 一个 Organization 有 N 个 Team；可临时创建、跨部门、可归档；`TeamBinding` 存 `external_team_id ↔ team_id`；Team 可绑定 Project |
| Channel | Project / Team 频道 | 通过 `ChannelBinding` 绑定 Project 或 Team；也可只是普通讨论频道 |
| Thread（root message） | Conversation / RootTask context | 一个线程可承接一次任务/讨论；Bridge 用 channel_id + thread_root_id 定位 |
| DM（bot 或 human） | Direct Conversation | 人类↔数字员工、人类↔人类、数字员工↔数字员工 DM |
| User | Human Member | Mattermost user id ↔ Member.id 映射 |
| Bot account | Digital Employee（一对一账号） | 每个数字员工一个独立 Bot 账号；bot user id ↔ `MemberIdentity(provider=mattermost, account_type=bot)`；@bot = @数字员工 |
| Mention（@bot/@user） | Mention / Trigger / 数字员工委派 | 群聊只 @ 数字员工才触发；@ 人类不触发；数字员工之间 @ 触发对方 |
| Reaction（可选） | 轻量动作回调 | 例如 ✅ 验收、🔄 重试（后续） |
| Message Attachment / File | Attachment / Artifact | 入站附件 → `uploads/`；交付产物 → Artifact 下载/预览 |
| Interactive Message Buttons | Action | accept/reject/retry/approve/answer/查看详情 |
| RHS（Right Hand Sidebar） | Task/Approval/Artifact workbench | 插件嵌入式工作台；不离开 Mattermost 查看 DAG/trace/产物 |
| Channel Header Button / Menu | Super Agent 入口 | 工作任务面板/组织目录/设置 |
| Slash command | 管理员/快捷命令 | 保留兼容；自然语言优先 |
| Pinned message / Bookmark（可选） | 置顶 Skills/规范/交付 | 后续与 Skills/知识联动 |

---

## 3. Provider / Adapter 契约（统一各 IM）

所有 IM 通过 **IM Bridge** 归一化为同一套事件/动作模型（与 1.0 `InboundMessage` / `OutboundMessage` / `ActionEvent` 兼容扩展）：

```text
InboundMessage {
  provider, event_id, conversation_key,
  sender_id, sender_name, sender_role,
  text, mentions[], attachments[],
  is_dm, history[], created_at,
  origin: { platform, channel_id, thread_id, root_id, chat_type, ... },
  raw
}

OutboundMessage {
  sender_key / digital_employee_id,
  text, card { kind: work|delivery|approval|confirm|reply|error, ... },
  reply_to, origin, update_ref?
}

ActionEvent {
  provider, action, root_id, user_id, user_name, value, raw
}
```

### 3.1 Provider 能力矩阵（目标）

| 能力 | Mattermost（P0） | 飞书 Lark（P1） | Slack（P2） | Teams（P2） | WeCom/钉钉（P3） |
|---|---|---|---|---|---|
| 频道/群聊 @ | ✓ | ✓ | ✓ | ✓ | ✓ |
| 1:1 DM | ✓ | ✓（p2p） | ✓ | ✓ | 部分 |
| 线程/话题 | ✓ Threads | 飞书话题/群话题 | ✓ Threads | ✓ | 部分 |
| 富卡片 | ✓ attachments/blocks | ✓ CardKit 2.0 | ✓ Block Kit | ✓ Adaptive Cards | ✓ markdown/template |
| 按钮回调 | ✓ attachment actions | ✓ card.action.trigger | ✓ interactions | ✓ Adaptive Card actions | 部分/需公网回调 |
| 原地更新消息 | ✓ PATCH post | ✓ PATCH message | ✓ chat.update | ✓ update activity | 部分 |
| 文件/图片入站 | ✓ file_ids（待桥接） | ✓ image/file/post（已实现） | ✓ files | ✓ | 部分 |
| 文件/图片出站 | ✓ files API（待扩展） | 需上传/卡片链接（H5 已实现） | ✓ | ✓ | 部分 |
| 嵌入式工作台 | ✓ Webapp Plugin RHS | H5 任务中心（已实现） | ✓ Home/Canvas | ✓ Tabs | 外链/H5 |
| Bot 身份 | **一个数字员工一个 bot（必须）** | **目标一数字员工一独立 Bot/App 身份（需验证多 App/Bot 开通）；当前单 App Bot 仅过渡** | 每数字员工一个 bot | 每数字员工一个 bot/账号（验证） | 受平台限制（验证） |
| 官方 MCP/工具生态 | Mattermost MCP server | 飞书开放平台/机器人 | MCP/Apps | Graph/Teams SDK | 各自开放平台 |

### 3.2 目标接入顺序

1. **Mattermost（P0，主宿主）**：Mattermost 插件 + Bot 账号 + RHS + 卡片 + 命令 + 集成 API；先做透组织映射、项目绑定、待我处理、产物预览。
2. **飞书 + H5（P1，已有）**：保留 lark-cli/卡片/H5；补审批卡片/项目绑定/数字员工目录映射/附件上传。
3. **Slack（P2）**：如果客户/团队使用 Slack，用 Bolt + Block Kit + Slack Code-like 频道呈现；参照 Slack Code 体验。
4. **Microsoft Teams（P2）**：Teams Bot Framework + Adaptive Cards + Tab。
5. **企业微信/钉钉（P3）**：按客户需求，走应用回调/群机器人/卡片。

---

## 4. Mattermost 插件设计（主宿主）

### 4.1 已有能力（1.0/2.0 Phase-0）

- 插件 `com.superagent.mattermost`：Go 服务端插件 + JS Webapp；
- Webapp：Channel Header App Bar 按钮/频道菜单 → RHS 任务面板（任务列表、详情、DAG、节点、产物下载、trace、checks、接受/驳回/重试）；
- 服务端代理 Bridge Integration API（`X-SuperAgent-Token`），不直接暴露内部端口；
- Bridge 侧：Mattermost Provider 轮询频道/DM、回帖卡片、按钮 action 回调、update/patch 卡片。

### 4.2 2.0 插件能力增量（设计）

```mermaid
flowchart LR
    subgraph MM["Mattermost 客户端（Web/Desktop/Mobile）"]
      CH["Channel / Thread / DM"]
      CARD["Task / Delivery / Approval 卡片"]
      RHS["RHS: Super Agent 工作台"]
      CMD["Channel Header 菜单 / 命令 / Bot DM"]
    end
    subgraph Plug["Super Agent Mattermost Plugin"]
      W["Webapp bundle"]
      S["Server plugin<br/>认证 / 代理 / Webhook"]
    end
    subgraph Core["Bridge / Orchestrator / Org / Artifact"]
      API["Integration API / Admin API"]
      OR["Orchestrator"]
      ART["Artifact"]
    end
    CH --> CARD
    CH --> RHS
    CMD --> RHS
    CARD --> S
    RHS --> S
    S --> API --> OR
    S --> API --> ART
```

1. **RHS 工作台升级（核心体验）**
   - Tab 1 **待我处理（Needs you）**：待验收、待回答、待权限审批、失败重试；一键处理；来源频道/任务/数字员工/等待时长。
   - Tab 2 **任务**：当前频道/项目/全部任务；状态筛选；任务详情：DAG、节点/attempt、trace、checks、diff/产物预览。
   - Tab 3 **交付物**：按任务/类型筛选；图片/PDF/Markdown/代码预览；下载；PR/部署链接。
   - （可选）Tab 4 **组织目录**：按部门查看人类与数字员工，发起单聊/查看岗位/状态；重管理仍跳 Admin Console。
2. **卡片体系**
   - `WorkCard`：任务创建/进度/节点状态（原地更新）。
   - `DeliveryCard`：摘要/产物/checks/部署/验收按钮。
   - `ApprovalCard`（2.0 新增）：审批类型、请求者（数字员工/人）、风险说明、Approve/Reject/回答/查看 RHS。
   - `ConfirmCard`：澄清问题 + 可点击建议。
3. **身份与权限**
   - 通过 Mattermost `Mattermost-User-ID` 映射 `Member`；校验会话成员/频道成员/角色；
   - 数字员工 bot 账号由 Admin Console 创建数字员工时自动/手动映射（bot user_id 存 `Member.external_ids.mattermost`，待实现）；
   - DM 保持私密（只有参与者与数字员工可见）；频道共享上下文按频道成员可见。
4. **频道/线程绑定项目**
   - Channel Header 菜单/命令：绑定项目、解绑、查看项目状态；
   - `/superagent bind <project>`（或自然语言由插件解析）；
   - 绑定关系存储 `ChannelBinding`，任务触发自动带 project 上下文/仓库。
5. **通知策略**
   - 任务开始/需要你/交付/失败 在对应 thread 回帖或 DM/频道通知；支持“仅 @我”模式；后续可配置。
6. **Bot 身份/目录映射（后续实现）**
   - 数字员工 = Mattermost Bot Account（名字/头像/职位/状态）；DM 数字员工即 DM bot；频道 @bot 触发；
   - 需要 Admin Console 的“数字员工 → Mattermost bot”绑定/自动创建能力（用 Mattermost System Admin token）。

---

## 5. 飞书 / H5 集成设计（保留并演进）

```mermaid
flowchart LR
    FS["飞书群聊 / DM"] -->|lark-cli 长连接事件| FProv["Feishu Provider (Bridge)<br/>事件解析 / 附件下载 / 卡片发送"]
    FProv --> BR["Bridge Core"]
    BR --> ORCH["Orchestrator"]
    ORCH --> BR
    BR --> FProv2["Feishu CardKit 2.0<br/>Work/Delivery/Approval 卡片"]
    FProv2 --> FS
    BR --> H5["H5 任务中心 :8090/h5<br/>任务/DAG/交付物/审批"]
```

- 当前：lark-cli 长连接（无需公网 webhook）、CardKit 2.0 卡片、H5 任务中心、图片/文件输入与附件产物预览、自然语言 Agent 路由、动态 LAN IP。
- 2.0 目标：
  - 卡片增加 **Approval/Needs you** 交互；H5 增加审批收件箱/项目绑定展示/数字员工目录只读视图；
  - 数字员工映射飞书身份：当前单 App Bot 聚合出卡片（按 `agent_user_id` 署名/身份）；若要“每个数字员工独立飞书 Bot 身份”，需多 App 或多 Bot 方案评估（飞书开放平台限制）；
  - 飞书群聊/话题 ↔ Conversation/Project 映射；@ 数字员工/人类规则同 Mattermost；
  - 附件上传/交付物文件消息（可在卡片中直接发图片/文件）逐步补齐。

---

## 6. 入站/出站消息流（跨 Provider）

### 6.1 入站

1. Provider 收到平台事件（Mattermost websocket/polling、飞书 lark-cli NDJSON、Slack/Teams webhook 等）。
2. 归一化 `InboundMessage`：去重（`event_id`/`message_id`）、去 @ 机器人自身、解析 mentions（人类/数字员工）、下载附件、获取历史（线程/频道历史按权限）。
3. Bridge 解析自然语言 Agent 指令、`/agent` 命令、sticky selected_agent；解析会话/频道绑定项目、Skills、策略。
4. 写入/附着会话消息引用；调用 orchestrator `/api/triggers`；返回进度/回复通过 Provider 卡片。

### 6.2 出站

- `TaskCard` 统一模型 → Provider renderer：Mattermost attachments/blocks、飞书 CardKit、Slack Block Kit、Teams Adaptive Card、H5 JSON；
- 卡片更新：优先原地 update/PATCH；不支持时发送新卡或最小更新；
- 消息作为数字员工身份发送：Mattermost bot token / 飞书 sender（当前 bot 聚合 + 卡片署名）/ H5；
- 附件/产物：默认 artifact-service 下载链接；逐步支持平台文件上传/图片内联预览。

### 6.3 幂等、重试与限流（设计）

- 入站 `message_id`/`event_id` 去重；触发 `trigger_id = im-<provider>-<message_id>`（已有）；
- 卡片更新失败重试 + 去抖（只更新变化卡片）；附件下载超时/大小上限；
- 平台 API 限流退避；后台轮询/长连接断线重连（已有部分）；
- 审计：触发/动作/卡片发送结果入 events/日志。

---

## 7. 安全与权限

- **身份**：Mattermost 用户由插件请求头 `Mattermost-User-ID` 传递；Bridge/Plugin 校验成员/频道权限；飞书 open_id 映射成员（待接入组织 Member.external_ids）。
- **数字员工 Bot**：Mattermost bot token 存管理端配置（不入库代码）；每个 bot 仅加入授权频道；只能通过 Bridge/Orchestrator 执行任务。
- **DM/频道边界**：DM 只允许双方与对应数字员工读取；群聊/频道上下文按成员；敏感附件/产物下载需校验来源。
- **管理员权限**：Admin Console 是独立 Web 管理后台（后续加登录/SSO/RBAC），负责重的组织/人员/项目/策略/审计/集成配置；Mattermost System Console 只保留插件必要配置（Bridge URL/Token/功能开关）；Mattermost 插件敏感动作校验 Mattermost 角色/系统管理员。
- **数字员工账号**：一个数字员工一个账号（Mattermost Bot Account；飞书等平台按 Provider 能力开通独立身份）；通过 `MemberIdentity` 映射；禁止共享 bot 账号。
- **外发/外部操作**：Worker 的写操作/网络/部署走 Policy/Approval。

---

## 8. 落地优先级（与 ROADMAP 对齐）

| 阶段 | Mattermost | 飞书/H5 | 其他 IM |
|---|---|---|---|
| Phase 1 | 插件 RHS 待我处理/任务/交付物；卡片审批；频道绑定项目；数字员工 bot 映射与目录；Admin Console 组织/数字员工 | 卡片/ H5 审批补全、动态 IP/附件完善 | — |
| Phase 2 | MCP、Skills、worktree/diff/PR 预览、审计入口 | 项目/审批/目录只读 | — |
| Phase 3 | 多团队/权限/审计/用量 | 飞书深化 | Slack/Teams/WeCom/钉钉 |

> 详细 UI 线框与设计规范见 [UI-UX.md](UI-UX.md)；总体分层与数据流见 [ARCHITECTURE.md](ARCHITECTURE.md)。
