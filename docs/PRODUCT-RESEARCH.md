# 产品参考调研：IM 原生 Super Agent（Orca / Slack Code / OpenHands / Mattermost Agents）

> 调研日期：2026-12-28
> 当前 MVP tag：`v0.1.0-mvp`（commit `79f8f8d`）
> 目的：回答“业界有没有参考、我们要选哪些优秀点”，并校准产品定位：**一个 IM 系统完成工作，后端 Worker 负责执行**。

## 0. 结论先行

用户的理解是对的，而且与业界方向一致：

```text
IM（Mattermost / 飞书）= 人的入口：对话、协作、审批、通知、结果验收
后端 Worker 平台          = 执行引擎：项目/工作区、沙箱、ACP Agent、模型、工具、产物、审计
轻量工作台（Mattermost RHS / H5）= 深度查看：DAG、diff、trace、日志、checks、产物预览
```

不需要照搬 Orca 的桌面 IDE、Slack Code 的专属频道实现、Devin 的云端 VM 计费模式，也不需要把 Mattermost 换掉。
**Mattermost 作为主 IM 是合理的**：自托管、开源、官方插件机制成熟，可以嵌 RHS 任务面板；飞书继续作为外部 IM 入口和 H5 移动端入口。

从参考项目里择优选取的高价值点（按优先级）：

| 优先级 | 借鉴点 | 来源 | 我们现状 | 下一步 |
|---|---|---|---|---|
| P0 | 每个任务独立 git worktree / branch | Orca | 共用 `workspaces/<root_id>` | root 创建时分配 worktree，产出 diff/PR |
| P0 | “Needs you” 决策门 / 审批收件箱 | Orca Bots、Slack Code、Copilot | 只有交付 accept/reject | RHS 增加待处理审批、权限确认、待回答 |
| P0 | 频道绑定项目/仓库 | Slack Code、Orca | 频道只映射 conversation | Mattermost 频道/thread 绑定 repo/project |
| P0 | Worker 隔离沙箱与权限策略 | Copilot Cloud Agent、OpenHands、Devin | 本机进程直接跑、自动批准 | 至少 worktree + 受限 shell/文件策略，后续容器 |
| P0 | Mattermost 深集成：bot 身份 + RHS 面板 + 卡片 | Mattermost Agents + 我们的插件 | 已有 RHS/卡片/验收 | 补审批 inbox、artifact 预览、Agent 能力展示 |
| P1 | ACP Agent 注册与能力矩阵 | OpenHands、ACP Registry | 手工 `agents.json` | UI/API 显示可用性、登录状态、vision、session/resume |
| P1 | Skills / Persona 可保存、置顶、共享 | Mattermost Agents Skills、Orca | 只有 Agent instructions | 支持频道级 Skills 注入 Planner/Worker |
| P1 | 可追溯审计、用量/成本归因 | OpenHands 控制面、Copilot | events.jsonl / trace 已有 | 控制台展示操作人/Agent/模型/文件 diff |
| P1 | 外部 Agent 通过 MCP 操作 IM | Mattermost Agents 内置 MCP server | 没有 | 让 worker 能读取/回帖 Mattermost 频道 |
| P2 | 并行 worktree 对比 / 多 Agent fan-out | Orca | 单 Agent 为主，DAG 已支持并行节点 | 同任务尝试多个 Agent 后择优 |
| P2 | Automation / 定时与事件触发 | Orca、OpenHands | 只有 IM 触发 | 定时任务、PR/告警触发 |
| P2 | 企业控制面：RBAC / SSO / 配额 | OpenHands Enterprise、Copilot | 本地单用户 | 产品化阶段再做 |

---

## 1. 业界参考总览

| 参考项目 | 它是什么 | 最值得我们学的 | 不适合直接照搬 |
|---|---|---|---|
| **Orca**（含 Orca Bots） | 开源 Agent Development Environment（ADE）：每个任务独立 git worktree + agent 终端 + 浏览器；Bots 从 Slack/Linear/GitHub/手机接收任务，本机跑你的 Claude Code/Codex，回到 Orca 审 diff/接管 | worktree 隔离、Needs you 决策门、diff 行级评论、CLI 驱动环境、本地 BYO Agent | 桌面 IDE/渲染终端/内置浏览器不必在 MVP 重做 |
| **Slack Code** | Slack 2026-08 推出的“团队与 coding agent 一起写代码”的频道形态（code channel）：@agent 自动建频道、共享 plan/diff/live preview、人工 sign-off、audit log | IM 里就是协作空间、产物进频道（diff/预览/计划）、多人反馈、审计与归档 | 绑定 Slack 平台；不必做专属“code channel”体系才能开始 |
| **OpenHands**（Agent Canvas / Control Plane） | 开源 Agent 平台：Agent Canvas 通过 ACP 接 Claude Code/Codex/Gemini CLI，本地→云/VM→企业控制面（RBAC/SSO/审计/预算） | ACP 多 Agent 接入方式、控制面分层（本地/自托管/企业）、automations、成本和审计 | 整套 Python 平台和重型 UI；我们的 Rust orchestrator 可继续演进 |
| **GitHub Copilot Cloud Agent + Slack** | 在 Slack/Linear/Teams @GitHub 下发任务，Copilot 在安全云沙箱异步执行，最终给分支/PR；可从 IM 继续 steering | 异步任务生命周期、DM vs 频道共享身份与权限、安全沙箱、PR 交付、人审 | 必须依赖 GitHub Actions/云 VM |
| **Devin / Cursor Cloud Agents / Factory / Linear Agent** | 从 IM/Issue 派单，隔离 VM/沙箱里跑 coding agent，产出 PR，移动端可跟进；多支持 Slack/Linear/Jira/API 触发 | 多入口触发、隔离执行、分支/PR 交付、移动端、BYOK/自带订阅 | 云端托管锁定、按 credit 计费；我们做本地/私有化优先 |
| **Mattermost Agents（官方插件 `mattermost-ai`）** | Mattermost 官方 AI Agent 插件：bot 身份、频道 @mention/auto-reply、Skills（保存/置顶/共享/自动加载）、MCP 工具、内置 Mattermost MCP server 给外部客户端用，支持自托管/空气隔离模型 | Agent 作为 bot 成员、频道级 Skills、MCP 工具集成、管理员配置模型/工具、权限与审批 | 它偏通用 LLM 助手/知识问答，不负责 ACP coding worker/worktree/PR；不替换我们的 orchestrator 与插件 |
| **飞书 aily / 豆包工作等** | 飞书内智能伙伴/企业 Agent 平台：感知群聊/文档/日程，任务规划、调用工具、产出可交付结果，强调企业权限与可追溯 | 在 IM 内完成任务而非只给建议；企业权限/追溯；多 Agent 协作 | 平台绑定、云端黑盒；我们保留飞书作为可选外部入口 + H5 |
| **ACP（Agent Client Protocol）** | Zed 发起、JetBrains 等共同维护的 Agent↔Editor 协议；Claude Code/Codex 通过官方 adapter，Gemini CLI/OpenHands/Goose/OpenCode/Factory Droid 等原生或适配接入 | 统一 driver 协议、适配器生态、session/list/resume/load、能力声明（图像等） | 无；这是我们已选对的技术底座 |

### 参考链接

- Orca：<https://orca.dev/> ｜ Orca Bots：<https://orca.dev/bots> ｜ 文档：<https://orca.dev/docs/bots> ｜ GitHub：<https://github.com/stablyai/orca>
- Slack Code：<https://slack.com/blog/news/slack-code-channels-for-agents>
- OpenHands：<https://www.openhands.dev/> ｜ ACP 接入说明：<https://docs.openhands.dev/sdk/guides/agent-acp>
- GitHub Copilot Cloud Agent + Slack：<https://docs.github.com/en/copilot/how-tos/copilot-integrations/integrate-cloud-agent-with-slack>
- Mattermost Agents：<https://docs.mattermost.com/end-user-guide/agents> ｜ 管理指南：<https://docs.mattermost.com/administration-guide/configure/agents-admin-guide> ｜ 插件仓库：<https://github.com/mattermost/mattermost-plugin-agents>
- ACP：<https://zed.dev/acp> ｜ <https://agentclientprotocol.com> ｜ Claude adapter：<https://github.com/agentclientprotocol/claude-agent-acp> ｜ Codex adapter：<https://github.com/agentclientprotocol/codex-acp>
- 飞书 aily：<https://aily.feishu.cn/>
- Devin：<https://devin.ai/> ｜ Cursor：<https://cursor.com/> ｜ Factory：<https://factory.com/> ｜ Linear coding sessions：<https://linear.app/changelog/2026-06-11-coding-sessions>

---

## 2. 逐个拆解：能给我们带来什么

### 2.1 Orca：最像“本地优先 ADE”，也最像我们的长期形态

Orca 的核心模型：

- 每个任务有独立 **git worktree**，并行跑 Claude Code / Codex / 其他 CLI Agent，不 stash、不抢分支；
- 每个 worktree 有独立 **agent session**（Chat 或 Terminal 可切换）、可选 **browser tab** 预览；
- **Orca CLI** 可脚本化 worktree/terminal/browser/automation；
- **Orca Bots**：从 Slack/Linear/GitHub/手机发任务，本机用你自己的 Claude Code/Codex 执行，完成后给 tested PR；需要人决策时进入 **Needs you**；可回 Orca 看 diff、在具体变更行留评论再发回给 Agent；
- 安全上默认只有自己可以指派 bot，可控制 bot 权限。

**我们择优采用**：

1. **一个任务 = 一个 worktree + 一个 branch**，任务状态/产物/diff 都围绕这个 worktree；
2. **Needs you 决策模型**：不仅在交付后 accept/reject，凡是“要权限、要选方案、要补充信息”的统一进一个待处理队列；
3. **diff 行级反馈**：把 review 意见写进上下文，worker 返工时直接针对行修改；
4. **CLI/API 驱动**：把“创建 worktree、开任务、读 session、看 diff、发消息给 worker”做成内部 API，方便 Mattermost 插件/H5/未来自动化复用；
5. **BYO Agent**：继续让本地 Agent 用用户自己的订阅/模型配置，不锁定云模型。

**我们暂不做**：桌面 IDE、内置 GPU 终端、独立浏览器；Mattermost RHS / H5 先承担评审与可视化。

### 2.2 Slack Code：验证了“IM 原生 ADE”的产品形态

Slack Code（2026-08）把 coding agent 做成“code channel”：

- 在频道里 @agent，自动围绕任务建 space；
- Agent 的计划、**代码 diff、实时 HTML 预览**、结论文档直接出现在频道；
- 队友在同一频道里继续反馈；
- 高风险操作需要人工 sign-off；
- 完成后归档并保留 **audit log**；
- 首发伙伴包括 Claude Code、Devin、GitHub Copilot、Vercel，ChatGPT 后续加入。

**我们择优采用**：

1. **IM 里直接见到产物**：不只是“任务完成了”+ 下载链接，而是在 Mattermost RHS/卡片里直接给出 diff 摘要、预览链接、关键产物；
2. **人工审批节点**：除了交付验收，增加权限/高风险操作审批；
3. **审计日志**：记录谁在哪个频道/线程发起的任务、哪个 Agent/模型执行、改了哪些文件、谁批准的；
4. **频道/线程 = 项目上下文**：同一线程继续追问/返工，不丢上下文。

**不照搬**：不需要自己做 Slack；我们把同样的体验放进 Mattermost 插件 + 飞书卡片/H5。

### 2.3 OpenHands：最适合参考的“开源平台 + 控制面”

OpenHands 已经不只是单个 coding agent：

- **Agent Canvas** 通过 ACP 接入 Claude Code、Codex、Gemini CLI，保留各家自己的登录、模型和工具；
- 本地会话 → VM/个人云 → **企业控制面**（RBAC、SSO、audit log、budgets、cost attribution、自托管 VPC）；
- Automations（定时/事件触发）、Agent 运行历史、BYOK 多模型。

**我们择优采用**：

1. **ACP 作为统一适配层**（我们已做），继续把 Claude Code、Codex、OpenCode、dsh、pi、zcode、WorkBuddy 等作为可插拔 worker；
2. **分层路线**：本地单机 → 团队自托管 → 企业控制面，不一开始就做云平台；
3. **控制面能力清单**：Agent/模型/密钥管理、审计、成本统计、预算、权限——作为后续产品化模块；
4. **Automation**：把“定时/事件触发任务”作为与 IM 触发并列的入口。

### 2.4 GitHub Copilot Cloud Agent + Slack：可靠性与权限参考

关键点：

- Slack 触发后进入安全云沙箱异步执行，完成后把分支/PR 交回；
- 明确区分 **DM 身份** 和 **频道共享身份** 能看到的历史与可做的事；
- 人在 IM 里可以继续给反馈、steering；
- 高风险操作与最终合并都留在人审。

**我们择优采用**：

1. **Worker 沙箱化**：至少每个任务独立 worktree，禁止跨项目写；后续加容器/受限 shell；
2. **权限模型**：IM 私聊 = 个人任务；群聊/频道 = 共享任务，要明确谁能看、谁能审批、谁能调用哪些 Agent/工具；
3. **异步任务 + 通知**：长任务不阻塞 IM，在 RHS/卡片里持续更新，完成后 @相关人；
4. **PR/分支交接**：从“在工作区生成文件”升级为“可审阅的 branch/diff/PR”。

### 2.5 Devin / Cursor Cloud Agents / Factory / Linear Agent：多入口与交付闭环

共同点：

- 从 Slack/Teams/Linear/Jira/GitHub/API/移动端都能派单；
- Agent 在隔离环境执行，返回分支/PR；
- 支持自带模型/订阅（部分产品），最终由人评审合并；
- 成功后把“任务完成率”而非聊天轮次作为核心指标。

**我们择优采用**：

1. **多入口**：先把 Mattermost 主入口做好，飞书、H5、WebUI 复用同一个 orchestrator；后续接 GitHub/Linear/邮件/定时；
2. **交付状态可观测**：任务卡明确显示 执行中 / 需你处理 / 待验收 / 已完成 / 失败原因；
3. **自带 Agent/模型**：保持本地 CCR/本地 CLI 的 BYO 路线，作为与云端产品差异化的优势。

### 2.6 Mattermost Agents 官方插件：最直接的同生态参考

Mattermost 官方 `mattermost-ai` 插件包含：

- Agent 作为 bot，支持 DM、频道 @mention、频道 auto-reply；
- 连接自托管/Ollama/vLLM/OpenAI/Anthropic 等 LLM 供应商；
- **Skills**：保存、置顶、共享、自动加载可复用提示词/能力；
- MCP servers/tools：Agent 通过工具做事；
- 内置 **Mattermost MCP server** 给外部 AI 客户端（Claude Code、Cursor、VS Code 等）调用；
- 管理控制台配置 Agent、工具权限、审批、许可证；
- 免费/专业/企业版按功能分层。

**我们择优采用**：

1. **Agent 作为 Mattermost bot 成员**：每个 Super Agent / 每个后端 ACP Agent 有清晰身份，可在频道 @、DM、回帖；
2. **Skills 机制**：把常用的工作流/人设/模板做成可共享、可置顶、自动注入的 Skills（例如“发布检查”“周报生成”“PR 审查”）；
3. **MCP 双向打通**：
   - 让 Super Agent worker 可以调用 Mattermost MCP 工具：搜索频道、读 thread、回帖、创建任务；
   - 反过来把 Super Agent 的 worktree/任务/产物能力暴露成 MCP 工具给 Claude Code/Codex/Cursor 使用；
4. **审批与工具隔离**：参考它的 private/shared tool results 和权限设计，区分群里共享可见 vs 仅发起人可见；
5. **管理后台**：Agent/模型/工具/权限集中配置，不再靠手改 JSON。

**边界**：官方 Agents 插件更偏通用助手与知识/工具调用；它不提供我们的 **多 Agent ACP worker + planner/worker DAG + worktree/产物验收**。所以保留我们的 `com.superagent.mattermost` 插件与 Bridge/Orchestrator，只吸收其交互和平台能力。

### 2.7 飞书 aily / 豆包工作等

参考价值：

- 在 IM/办公套件里直接完成工作，而不是只给“素材/建议”；
- 感知群聊、文档、日程等企业上下文；
- 企业权限与可追溯；
- 多 Agent 协作、技能扩展。

对 Super Agent 的启示：

- **飞书是重要入口但不是唯一**：保留 Feishu provider + H5，不重做飞书官方 AI 的全部平台功能；
- **上下文来源要可扩展**：除了聊天消息，后续可接文档、工单、日历（通过 MCP/Connector）。

---

## 3. “我们的理解”校准：IM 前端 + 后端 Worker 就是正确产品结构

用户理解：**“我们可以在一个 IM 系统中完成我们的工作，无论什么问题都可以，这是靠我们后端的 worker 来实现的。”**

进一步细化为 4 层，避免后面走偏：

```text
1. IM 前端（Mattermost 主 / 飞书 / H5）
   - @Agent、DM、thread、卡片、按钮、审批、通知、附件、搜索
   - 人只在这里工作，不要求切到独立 IDE
2. 控制面（orchestrator / gateway / bridge / workitem / artifact）
   - 任务根/DAG、Agent 选择、会话、上下文、权限审批、审计、产物
3. Worker 执行层（ACP Bridge + 本地/隔离运行时）
   - Claude Code / Codex / OpenCode / dsh / pi / zcode / WorkBuddy ...
   - 项目 worktree、沙箱、工具、模型（BYO/CCR）、session resume
4. 深度工作台（Mattermost RHS + H5）
   - 只在需要时查看 DAG、trace、diff、日志、checks、产物预览
   - 不是另一个必须日常使用的独立 Web IDE
```

要把“无论什么问题都可以”做成现实，后端 Worker 平台还需要补两种能力：

- **执行能力**：worktree/sandbox、shell/文件/浏览器/网络/部署/文档工具、图片/Office/PDF 处理、MCP/Skills；
- **治理能力**：Agent/模型可用性注册表、权限审批、预算/成本、审计、失败可恢复。

---

## 4. 不做什么（避免过度工程）

1. **不做桌面 IDE**：不复制 Orca 的终端/浏览器/编辑器；用 Mattermost RHS + H5 做轻量工作台；
2. **不换掉 Mattermost**：Mattermost 已跑通且可自托管，优先做深集成（插件/RHS/卡片/MCP/Skills）；
3. **不做云端 VM 计费系统**：本地优先、BYO Agent/模型；云沙箱作为可选后端；
4. **不重写 Agent 运行时**：坚持 ACP 适配现有 CLI Agent，不自研 coding agent；
5. **不追求一开始覆盖所有 IM**：Mattermost 主入口 + 飞书/H5 已有能力继续保留，其他 IM 后续按需接。

---

## 5. 建议的下一步（按 ROI 排序）

### 阶段 A：MVP+（1–2 周）

- [ ] **Mattermost 作为主入口打磨**：频道/线程 ↔ 任务关联，RHS 增加「待我处理」视图（待审批/待回答/待验收/失败重试）；
- [ ] **Agent 能力面板**：在 RHS / 设置页展示已注册 ACP Agent 的可用性、绑定、是否支持 vision/session/resume，替代手改 `agents.json`；
- [ ] **产物直出**：卡片/RHS 内展示图片、Markdown、PDF、diff 摘要和预览链接，不只给下载按钮；
- [ ] **会话/项目绑定**：频道可以绑定默认 repo/项目目录，任务自动以该项目为工作区源。

### 阶段 B：从“文件工作区”升级到 ADE 工作流（2–4 周）

- [ ] **每任务 git worktree + branch**：root 创建时自动建 worktree，worker 修改隔离；完成后产出 diff / patch / PR 链接；
- [ ] **Worker 隔离与权限审批**：写文件范围、命令执行、外网访问等策略；高风险操作在 IM 内确认；
- [ ] **Review 返工**：行级评论/驳回意见进入上下文，worker 在同一个 worktree 继续修；
- [ ] **Skills / Persona 复用**：频道级 Skills 保存/置顶/共享，自动注入 planner/worker。

### 阶段 C：平台化（1–3 个月）

- [ ] OpenHands 式控制面：Agent/模型配置 UI、RBAC/成员权限、配额/成本、审计查询；
- [ ] Mattermost MCP：worker 可读写频道，外部 AI 客户端也能调用 Super Agent 任务/worktree；
- [ ] Automation：定时/事件触发（例如 PR 打开、告警、每日简报）；
- [ ] 并行 fan-out：同一任务多 worktree / 多 Agent 尝试后择优；
- [ ] 多入口：GitHub / Linear / 邮件 / 移动端（H5 先承接）。

---

## 6. 当前版本（MVP）已具备什么

- `v0.1.0-mvp`（commit `79f8f8d`）已打通：
  - Mattermost 主接入（频道 @、DM、卡片、插件 RHS 任务面板、验收/返工）；飞书长连接 + 卡片/H5；WebUI；
  - Planner + Worker DAG 编排、工单、共享上下文、验收/驳回/重试；
  - 多 ACP Agent（opencode / dsh / codex / pi / zcode / workbuddy / claudecode）；
  - ACP session list/resume/load、原生会话可见性（dsh）；
  - 图片/文件输入（飞书 + WebUI），claudecode 视觉验证；图片/PDF 二进制产物上传与 H5 预览；
  - 思考过程展示、自然语言路由、pinned agent 修复、动态 LAN IP、防误删持久化与备份恢复；
  - 83+ Rust 测试、17 Python Bridge 测试、多轮真实 Agent E2E。

**已有基础 = 阶段 A 之前**；阶段 A/B 是把它从“能跑的多 Agent POC”变成“好用的 IM 原生 Super Agent”的关键。

---

## 7. 一句话总结

业界已经有清晰验证：**Slack Code 验证了 IM 原生协作形态，Orca 验证了 worktree + Needs you + diff review 的 ADE 体验，OpenHands 验证了 ACP + 控制面，Mattermost Agents 验证了自托管 IM 里 Agent/Skills/MCP 的插件化路径。**

我们选的路不是做一个新 IDE，而是：

> **以 Mattermost（+ 飞书/H5）为唯一工作入口，以后端 ACP Worker 为执行引擎，把 Orca 的 worktree/审批、Slack Code 的协作/审计、OpenHands 的控制面、Mattermost Agents 的 Skills/MCP 择优拼进来。**
