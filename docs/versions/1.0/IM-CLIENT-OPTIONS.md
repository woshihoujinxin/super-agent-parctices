# IM 客户端选型与开源方案调研

> 调研日期：2026-12-26。星标、许可证、主语言来自 GitHub API 实时数据；
> 方案结论服务于本项目：「直接对话 → 调用 Agent 干活 → 交付产出物」的
> human × agent 协作 IM，Rust 实现，可按需拆成分布式微服务。

## 1. 我们要的客户端是什么

| 需求 | 说明 |
|------|------|
| 单聊 + 群聊 | 和 Agent 单聊直接触发；群里 `@超级助手` 触发；普通群聊消息不打扰 Agent |
| 对话即入口 | 意图识别：`reply`（闲聊直接回）/ `confirm`（信息不足先确认）/ `plan`（建 DAG 干活） |
| 过程可见 | 任务 DAG 进度卡（节点状态、依赖、重试）、交付卡实时更新 |
| 产出物可验收 | 交付物可下载（SHA-256 校验）；自动 / 规则 / 人工验收；人工可接受、驳回返工、取消 |
| 实时 | WebSocket 推送消息新增/更新，不靠轮询 |
| 技术栈 | Rust（Axum）后端；Web 客户端优先能内嵌、好改、可长期维护 |
| 许可 | 必须允许我们修改和分发，避免 GPL/附加条款风险 |
| 演进 | 以后要换更强的 IM 前端/后端时，Agent 侧契约不动 |

结论先行：**MVP 用自研 Rust IM 网关 + 内嵌单页 Web 客户端（已实现并通过 E2E/浏览器测试）**；
同时把 Agent 侧做成与 IM 解耦的契约（`AgentTrigger` / `AgentFeedback` / `Card`），
等需要语音、频道、权限、多端同步等完整 IM 能力时，再适配 Tailchat / Mattermost / OpenIM 或 Centrifugo。

## 2. 开源候选（GitHub 实测数据）

| 项目 | 星标 | 主语言 | 许可证（GitHub 标注） | 定位 / 可借鉴点 | 对本项目的问题 |
|------|-----:|--------|----------------------|----------------|----------------|
| [mattermost/mattermost](https://github.com/mattermost/mattermost) | 39,953 | TypeScript + Go | NOASSERTION（开源核心 + 企业/附加条款混合，需逐项核对） | 成熟团队 IM，插件/机器人生态全 | 体量大（要带 Postgres、多层配置）；深度定制 Agent 卡片需写插件且升级耦合；许可需法务确认 |
| [RocketChat/Rocket.Chat](https://github.com/RocketChat/Rocket.Chat) | 46,845 | TypeScript + Node | NOASSERTION（混合） | 老牌开源 IM，Apps 引擎、集成丰富 | 同上，JVM/Node/Mongo 全家桶重；改造成本高于从零写一个薄客户端 |
| [zulip/zulip](https://github.com/zulip/zulip) | 26,557 | Python + TS | Apache-2.0 | 话题（topic）式群聊，信息组织极佳 | 话题模型与本项目「会话 → 任务 → 交付」模型不同；Python 栈与 Rust 微服务并行维护成本高 |
| [msgbyte/tailchat](https://github.com/msgbyte/tailchat) | 3,651 | TypeScript | Apache-2.0 | 现代 noIM 平台，插件化、扩展面板、UI 完成度高 | 前后端 Node/TS 栈；要把 Rust orchestrator 的卡片/动作做成 Tailchat 插件，二次开发要学其插件运行时；作为**第二期可选前端**很好 |
| [openimsdk/open-im-server](https://github.com/openimsdk/open-im-server) | 16,824 | Go | Apache-2.0 | 微服务化 IM 后端（网关/用户/消息/推送分离），适合参考分布式拆分 | 后端完整但前端需自己配套/用官方 SDK；要接 Agent 卡片与交付物仍要自己写 UI；Go 栈需跨语言维护 |
| [tinode/chat](https://github.com/tinode/chat) | 13,614 | Go | GPL-3.0 | 协议清晰、轻量可自托管 | GPL-3.0 传染性对闭源/分发不友好；UI 老旧 |
| [stoatchat/stoatchat](https://github.com/stoatchat/stoatchat) | 3,528 | Rust | NOASSERTION（原 Revolt，遗留部分 AGPL） | Rust 后端、现代聊天 UI（原 Revolt） | 许可证混合有风险；产品形态偏 Discord 社区而非 work/agent 协作 |
| [privoce/vocechat-server-rust](https://github.com/privoce/vocechat-server-rust) + [vocechat-web](https://github.com/privoce/vocechat-web) | 606 / 2,279 | Rust / TS | NOASSERTION（服务端附加条款）/ GPL-3.0（Web） | Rust 服务端很轻，可借鉴简化模型 | 许可不适合作为可改造底座（网页端 GPL、服务端附加条款） |
| [imbo-dev/imbo](https://github.com/imbo-dev/imbo) | 146 | Rust | Apache-2.0 | 面向 coding agent 的聊天（让不同 agent 互相通信），理念接近 | 面向已有 coding CLI 的多 agent 协作，不是团队 IM + 交付物验收工作台；体量太小 |
| [centrifugal/centrifugo](https://github.com/centrifugal/centrifugo) | 11,147 | Go | Apache-2.0 | 语言无关实时推送（WebSocket/SSE），可横向扩展 | 只是实时层，不是 IM；可作为我们 WS 广播以后放大时的替换件 |

> 说明：星标数与许可证会变化；NOASSERTION 表示 GitHub 无法用单一 SPDX 许可证概括，
> 通常意味着仓库内含多许可证/附加条款，**真正改造前必须逐文件确认**。

## 3. 方案对比

| 方案 | 交付速度 | 与 Agent 流程贴合度 | 定制/维护成本 | 许可安全 | 结论 |
|------|---------|--------------------|--------------|---------|------|
| A. 直接部署 Mattermost / Rocket.Chat，用 webhook/插件接 Agent | 中 | 低：任务卡/交付卡/验收按钮要绕机器人消息格式 | 高：升级、插件、主题、权限都要跟着上游走 | 中/低（混合许可） | 不做 MVP 主路线 |
| B. Tailchat + 自写插件（Apache-2.0） | 中 | 中：靠插件实现卡片/按钮需要学其插件体系 | 中：Node 插件 + Rust 服务双栈 | 高 | 作为「需要完整 IM 能力」时的前端选项 |
| C. 自研 Rust IM 网关 + 内嵌 SPA（Axum + WS） | **快（已完成）** | **高**：卡片、DAG、验收、artifact 链接原生就是 UI 一等公民 | 低：全 Rust、单二进制内嵌资源、无外部前端构建 | **高（全自研）** | **MVP 采用** |
| D. 自研 Agent 层 + 以后替换 IM 层/实时层 | 渐进 | 高 | 需保留契约边界 | 高 | 与 C 叠加：现在 C，边界留好 |

### 为什么 MVP 选择 C

1. **差异化在 Agent 协作闭环，不在通用 IM 功能**。DAG 卡、交付物验收、驳回返工这些
   UI 用现成 IM 的机器人消息很难表达得自然。
2. **一站式 Rust**：网关、编排、运行时、产物服务都是同一个 workspace，测试/部署/契约统一；
   `web-client` crate 用 `include_str!` 把 `index.html/app.js/styles.css` 编进二进制，部署只发可执行文件。
3. **许可干净**：没有 GPL / 附加条款 / 企业版组件混用。
4. **分布式边界已经拆好**：IM 是最容易被替换的一层；`AgentTrigger`、`AgentFeedback`、
   `AgentAction`、`Card` 全在 `super-agent-contracts`，换成 Tailchat 插件或 Mattermost bot 只需写适配器。

### 什么时候换用/引入开源方案

- 需要**语音/视频、频道/话题、多端已读同步、组织架构、精细权限**时：前端优先评估 **Tailchat**（Apache-2.0、插件化），
  后端保留我们的 orchestrator，把 `im-service` 的触发与回调改成 Tailchat 插件适配器。
- 需要**大规模多节点实时推送**时：把 `broadcast` 换成 **Centrifugo**（Apache-2.0）或消息总线，WS 协议不变。
- 需要**原生移动端/桌面端**时：参考 **OpenIM**（Apache-2.0）的微服务拆分与 SDK，而不是自写协议。

## 4. 我们保留的集成缝（已落在代码里）

```text
任意 IM 前端/后端                     我们的 Agent 服务
┌──────────────────────┐   AgentTrigger   ┌────────────────────────┐
│ Tailchat 插件        │ ───────────────▶ │ agent-orchestrator     │
│ / Mattermost bot     │                  │  POST /api/triggers    │
│ / im-service         │ ◀─────────────── │  AgentFeedback 回调     │
└──────────────────────┘  /internal/agent │  POST /api/actions ◀── │
                          │  /events      └────────────────────────┘
```

- 触发：`AgentTrigger { trigger_id, conversation_id, conversation_kind, message_id, requester_id, text, ... }`
- 回写：`AgentFeedback { conversation_id, message_id?, kind, text, card? }`；`message_id` 存在即原地更新卡片，否则新建消息。
- 动作：`AgentAction { root_work_item_id, action: accept|reject|cancel, user_id, user_name, text? }`
- 卡片：`Card::{Work, Delivery, Confirm}` 带 `type` 标签，JSON 自描述，适配器可映射为各自平台的消息块/组件。

现有 `im-service` 即「IM 适配器参考实现」：WebSocket 事件只有 `message.created` / `message.updated` / `conversation.created`，
替换它不影响 orchestrator、runtime、artifact-service。
