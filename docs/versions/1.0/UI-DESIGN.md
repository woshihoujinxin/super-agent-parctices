# UI 设计：Mattermost × 飞书 H5 统一方案

> 参考来源、源码快照与许可证见 [references/UI-REFERENCE.md](../../../references/UI-REFERENCE.md) 和 [references/feishu-h5/README.md](../../../references/feishu-h5/README.md)。
> 本文只写结论与落地规则；实现以 `projects/web-client/code/web/` 与 `projects/feishu-h5/code/web/` 为准。

## 1. 结论：统一设计系统与组件配方，不强行统一布局骨架

两套参考解决的是不同尺度的问题：

- **Mattermost**：桌面 IM 的「工作台外壳」——左侧栏分组导航、频道头部操作、右侧栏 RHS 承载详情、紧凑 post 行、语义 token、响应式抽屉。
- **飞书 H5**：移动端/任务面板的「视图配方」——蓝白高对比、白卡片 + 轻边框、状态药丸、分段 Tab、胶囊筛选、大留白与底部全宽按钮。

因此：

```text
                 ┌──────────────────── 统一层 ────────────────────┐
                 │ tokens：主色/中性色/语义色/圆角/阴影/字体       │
                 │ 组件：药丸 · 白卡片 · 主/次按钮 · 分段控件      │
                 │       · 顶部栏 · 居中空状态 · 状态小圆点        │
                 └───────────────┬─────────────────┬──────────────┘
                                 │                 │
              Mattermost 式外壳 │                 │ 飞书 H5 卡片流
                                 ▼                 ▼
        WebUI（:8081，桌面三栏 → 抽屉）    飞书 H5 任务中心（:8090/h5，双栏 → 单列）
```

- **统一**：颜色、圆角、阴影、字体、状态表达、按钮层级、分段切换、卡片语言。
- **不统一**：页面信息架构（聊天流 vs 任务/交付物列表）、技术栈（原生 WebUI embedded in Rust vs 独立 H5 SPA）、认证方式（无登录 POC vs `X-Panel-Token`）。

## 2. 统一设计 token

颜色来自飞书官方 H5 示例与 `m.feishu.cn` 登录页观察（见 `references/feishu-h5/README.md`）；阴影档位与语义 CSS 变量的做法参考 Mattermost `sass/base/_css_variables.scss`；WebUI 侧栏为深海军蓝以承载导航层级。

| 语义 | 值 | WebUI 变量 | H5 变量 |
|---|---|---|---|
| 主色 / 悬停 | `#3370ff` / `#245bdb` | `--accent` / `--accent-deep` | `--brand` |
| 主色浅底 / 描边 | `#eaf1ff` / `#bcd0ff` | `--accent-soft` / `--accent-line` | `--brand-soft` |
| 正文 / 次级 / 弱文字 | `#1f2329` / `#646a73` / `#8f959e` | `--ink` / `--ink-soft` / `--ink-faint` | `--text` / `--muted` |
| 页面底 / 卡片 / 浅底 | `#f5f6f7` / `#fff` / `#f8f9fb` | `--paper` / `--panel` / `--panel-soft` | `--bg` / `--panel` / `--panel-2` |
| 分割线 / 强边框 | `#e4e7ec` / `#d0d5dd` | `--line` / `--line-strong` | `--line` |
| 成功 | 前景 `#1d7a16` · 填充 `#2ea121` | `--green-ink` / `--green` | `--green` |
| 警告 | `#b45309` / `#fff6e5` | `--amber-ink` / `--amber-soft` | `--amber` |
| 危险 | `#b42318` / `#d83931` / `#feecec` | `--red-ink` / `--red` / `--red-soft` | `--red` |
| Agent / Planner 紫 | `#5b4bd6` / `#efedff` | `--violet` / `--violet-soft` | `--violet` |
| 侧栏（仅 WebUI） | 底 `#101a2e` · 悬停 `#182740` · 选中 `rgba(91,140,255,.17)` | `--sidebar*` | — |

- 圆角档位：`8px`（按钮/输入/小卡片）、`10px`（图标底/分段控件）、`12px`（面板/工作台分区）、`14px`（消息卡/输入框）。
- 字体：`Inter / Segoe UI / PingFang SC / Microsoft YaHei / system-ui`；等宽 `ui-monospace / Cascadia Code / Consolas`。
- 阴影：`--shadow-sm` 仅用于卡片微浮起；弹层/抽屉用 `--shadow-lg`；不再为每个卡片叠加厚重投影。
- H5 在 `prefers-color-scheme: dark` 下沿用原有深色覆盖；WebUI 当前仅提供浅色主题（通过变量可扩展）。

## 3. 统一组件配方

| 组件 | 规则 | 采用来源 |
|---|---|---|
| 状态药丸 `.pill` | 圆角 999、`6px` 状态圆点 + 文案、浅底 + 同色描边；绿=完成/在线，蓝=进行中/待验收，琥珀=警告/运行中，红=失败/已驳回，灰=关闭/取消 | 飞书 H5 状态药丸 + Mattermost badge |
| 卡片 `.card-msg` / `.insp-section` / `.panel` | 白底、`1px` 冷灰边框、`12–14px` 圆角、`--shadow-sm`；选中态仅加蓝色描边与 `3px` 柔光，不用粗黑边 | 飞书 H5 卡片流 + Mattermost RHS 卡片 |
| 主/次按钮 | 主操作蓝底白字（`#3370ff`，悬停 `#245bdb`）；次操作白底描边；危险操作红字浅红底；统一 `8–10px` 圆角 | 飞书 H5 登录页按钮层级 + Mattermost Compass Button 语义 |
| 分段 Tab `.rt-tabs` | `4px` 内边距的浅灰轨道 + 选中项蓝底白字；H5 的任务/交付物 Tab 同规则 | 飞书 H5 |
| 顶栏 | WebUI 会话头与 H5 Topbar 都保持 `56–60px`、白色底、`1px` 下边框；标题 `14.5–17px` 粗体，副标题弱化；操作图标 `32–34px` 命中区 | Mattermost channel header + 飞书 H5 |
| 输入区 | 白底描边输入框，聚焦时蓝色边框 + `3px` 浅蓝 focus ring；主发送按钮蓝底 | 飞书 H5 + Mattermost |
| 空状态 | 居中、图标/步骤说明 + 可点击建议 chips；不使用大面积插画 | 飞书 H5 留白 + Mattermost RHS empty state |
| 键盘与读屏 | 所有按钮 `type="button"`；图标按钮有 `aria-label`；开关带 `aria-expanded` / `aria-controls`；`:focus-visible` 可见焦点；Esc 依次关闭弹层/抽屉 | Mattermost `STYLE_GUIDE.md` Accessibility |

## 4. WebUI 响应式外壳

```text
≥1281px   ┌──────────┬───────────────────────────────┬──────────────┐
          │ 侧栏 280 │ 会话头 / 消息流 / 输入区        │ 工作台 368   │  ← 三栏；工作台可折叠为两栏
          └──────────┴───────────────────────────────┴──────────────┘
901–1280  ┌──────────┬───────────────────────────────┐   ┌──────────┐
          │ 侧栏 272 │ 会话（同左）                    │ + │ 工作台抽屉 │  ← 工作台默认收起，头部按钮打开
          └──────────┴───────────────────────────────┘   └──────────┘
≤900px    ┌────────────────────────────────────────┐  ┌──────────┐
          │ 会话：菜单按钮 + 标题 + 运行实况 + 工作台  │  │ 会话抽屉  │ / 工作台抽屉 / 全屏运行实况
          └────────────────────────────────────────┘  └──────────┘
```

- 侧栏分组：`.conv-section` 按会话类型拆为「群聊 / 私信」，各带计数；条目保留头像、未读点、时间与预览；选中态用左侧蓝色指示条 + 蓝色浅底（Mattermost LHS 分组 + 飞书 H5 选中态）。
- 会话列：顶部 `#btn-sidebar-toggle`（≤900 显示）、头像/标题/类型 badge、右侧 `#btn-runtime` 与 `#btn-workbench`；消息流包含日期分隔、紧凑的卡片消息与左右气泡；输入框/快捷提示在底部安全区之上。
- 工作台（RHS）：`#btn-workbench` 在桌面折叠/恢复右侧栏，在 ≤1280 打开右抽屉；`#btn-inspector-close` 或遮罩/`Esc` 关闭；`renderInspector()` 保留滚动位置与 `<details>` 展开态，避免 1.2s 轮询把阅读位置重置。
- 运行实况 overlay：内部三视图使用分段 Tab（任务视图 / Agent 视角 / 运行回放）；≤900px 变成全屏 sheet（`390×844` 占满），`Esc`/关闭按钮退出。
- 抽屉状态：`body.inspector-collapsed`（桌面折叠）、`body.inspector-open`（工作台抽屉）、`body.sidebar-open`（会话抽屉）；由 `app.js` 的 `setSidebarOpen` / `setInspectorOpen` / `syncShellUi` 统一维护，并在断点变化时清理无效状态。

## 5. 采纳与不采纳

| 参考模式 | 处理 | 落地位置 |
|---|---|---|
| Mattermost LHS 按 CHANNELS / DMs 分组 + 未读 | 采纳 | `renderConvList()` 输出 `.conv-section`；侧栏样式 |
| Mattermost RHS 承载详情 + 窄屏抽屉 | 采纳 | 桌面三栏/可折叠、≤1280 右抽屉；`#btn-workbench`、`#shell-backdrop` |
| Mattermost 语义 token、可访问性 | 采纳 | `styles.css` `:root` 变量、`:focus-visible`、aria 属性 |
| Mattermost React/Redux/SCSS、product rail、多团队/管理后台 | 不采纳 | 保持零依赖原生 SPA 与 `include_str!` 单二进制 |
| 飞书 H5 主色/中性色/圆角 | 采纳 | WebUI 与 `projects/feishu-h5/code/web/styles.css` 同步 token |
| 飞书 H5 分段 Tab、状态药丸、白卡片 | 采纳 | 卡片、工作台分区、运行实况三视图分段控件；H5 原有双 Tab 保留 |
| 飞书 H5 卡片流任务中心 / 窄屏单列 | 保留为 H5 专属布局 | `projects/feishu-h5/code/web/`（`@media (max-width: 860px)` 单列） |
| 飞书 H5 登录页/JSSDK/品牌素材 | 不采纳 | 仅参考排版与色板 |

## 6. 实现与验证

| 文件 | 作用 |
|---|---|
| `projects/web-client/code/web/index.html` | 语义化三栏外壳、抽屉按钮/遮罩、图标 SVG、全屏 sheet 的 dialog 语义、成员/添加 Agent 弹窗、@ 成员弹层 |
| `projects/web-client/code/web/styles.css` | 统一 token + 基础组件 + 响应式抽屉 + 运行实况/DAG/回放样式 + 成员/提及样式 |
| `projects/web-client/code/web/app.js` | 分组会话、卡片 SVG 图标、日期分隔、外壳状态机、保留工作台滚动位置、@ 自动补全、成员/Agent 注册、多 Agent 展示 |
| `projects/im-service/code/src/lib.rs` | 用户/Agent 注册、批量导入、`PATCH /api/agents/{id}`（人设/绑定）、群成员增删、`@` 解析与多 Agent 触发、`AgentFeedback.agent_user_id` 归属 |
| `projects/agent-orchestrator/code/src/engine.rs` | `RootWork.agent_user_id` 反馈归属、`RootWork.agent_instructions` 人设注入 Planner/Worker prompt |
| `projects/feishu-h5/code/web/styles.css` | 对齐统一 token（`#3370ff` / 中性色 / 圆角 / 语义色） |
| `scripts/ui-check.mjs` | 原有端到端 UI 流程（卡片/验收/群聊/运行实况） |
| `scripts/ui-layout-check.mjs` | 桌面三栏折叠、平板抽屉、移动端抽屉与全屏运行实况、运行实况三视图切换、无横向溢出、无 console error |
| `scripts/ui-collab-check.mjs` | 添加同事/Agent、CSV 批量导入、Agent 人设设置、群成员增删、@ 弹层筛选与选择、@ 人类不触发、@ 多 Agent 各自触发、自定义 Agent 单聊、390px 手机端弹窗/人设/@ 回归 |
| `scripts/import-people.ps1` + `scripts/examples/people.csv` | 从 CSV（`name,title`）批量导入人类成员，调用 `POST /api/users/import` |

```powershell
# 确定性栈（全新数据）
pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60 -DataRoot .run/test-data/ui
node scripts/ui-collab-check.mjs    # 7 张截图：ui-17..ui-23（需在全新栈上先跑）
node scripts/ui-check.mjs           # 7 张截图：ui-01..ui-07
node scripts/ui-layout-check.mjs    # 6 张截图：ui-11..ui-16

# 批量导入同事（人类成员）
pwsh scripts/import-people.ps1 -Csv scripts/examples/people.csv
```

| 截图 | 说明 |
|---|---|
| `docs/assets/ui-01-home.png` | 桌面首页（默认单聊 + 空工作台引导） |
| `docs/assets/ui-02-delivery.png` | 桌面：Work/Delivery 卡片 + 工作台 DAG/节点详情 |
| `docs/assets/ui-11-desktop-workbench.png` | 桌面三栏 + 交付物/自检 + 交互式 DAG |
| `docs/assets/ui-12-tablet-workbench.png` | 1100px 平板：右侧工作台抽屉 + 遮罩 |
| `docs/assets/ui-13-mobile-chat.png` | 390px 手机：单列会话 + 顶部菜单/成员/运行实况/工作台入口 |
| `docs/assets/ui-14-mobile-workbench.png` | 手机工作台抽屉（DAG、交付摘要、交付物卡片） |
| `docs/assets/ui-15-mobile-runtime.png` | 手机全屏运行实况 sheet |
| `docs/assets/ui-16-runtime-replay.png` | 桌面运行实况：分段 Tab（运行回放） |
| `docs/assets/ui-17-members-modal.png` | 群成员弹窗：当前成员 / 添加已有成员 / 创建同事与 Agent |
| `docs/assets/ui-18-mention-popup.png` | 输入 `@` 弹出成员列表（Agent 优先，含人类与自定义 Agent） |
| `docs/assets/ui-19-multi-agent.png` | 一条消息 `@` 两个 Agent 后各自生成任务，卡片按 Agent 身份归属 |
| `docs/assets/ui-20-agent-settings.png` | Agent 设置弹窗：名字 / 职责 / ACP 执行后端 / 人设 Persona |
| `docs/assets/ui-21-mobile-members.png` | 390px 手机：群成员弹窗（成员、设置人设、移除/添加） |
| `docs/assets/ui-22-mobile-mention.png` | 390px 手机：`@` 成员弹层与输入区 |
| `docs/assets/ui-23-mobile-agent-settings.png` | 390px 手机：Agent 设置 / 人设弹窗 |

## 7. 协作能力：成员、Agent 与 @

### 7.1 添加人与 Agent

- 侧栏「添加 Agent / 同事」打开全局创建弹窗：
  - **添加同事**：`POST /api/users {name, title?}` 创建人类成员（名字唯一、不含空格/@、≤24 字）。
  - **批量导入同事（CSV）**：在「添加同事」卡片里展开，粘贴每行 `姓名,职位`（自动跳过表头/空行），前端调用 `POST /api/users/import {users:[{name,title?}]}`；返回 `{created, skipped[{name,error}]}` 并显示成功/跳过原因。命令行可用 `pwsh scripts/import-people.ps1 -Csv .\people.csv`。
  - **添加 Agent**：`POST /api/agents {name, title?, acp_agent?, instructions?}` 创建独立 Agent 身份；`acp_agent` 从 `/api/runtime` 的已注册 ACP 适配器里选（`mock` / `opencode` / `codex` / `dsh` ...），留空则跟随默认执行后端。
- 创建后立刻广播 `user.created` / `user.updated`，后续在「发起群聊 / 发起单聊」弹窗里即可选到；`JournalEvent::User` 会写入 WAL journal 并在重启后恢复。
- 全局「添加 Agent / 同事」弹窗还会列出**已有 Agent 目录**，每个 Agent 都有「设置人设」入口。
- 群头部「成员」按钮打开群成员面板：
  - 查看当前成员（人类/Agent 及其角色、绑定、是否已设人设）；
  - 从已有成员一键「添加到群聊」（`POST /api/conversations/{id}/members`）；
  - 移除成员（`DELETE /api/conversations/{id}/members/{user_id}`；不能移除自己，至少保留 2 人）；
  - 对 Agent 成员点「设置」直接打开 Agent 设置弹窗；
  - 在面板内直接创建同事/Agent 或批量导入同事时自动加入当前群（批量导入后也可在上方「添加已有成员」逐个加入）。
- 成员变化广播 `conversation.updated`，侧栏会话、头部标题/成员数/Agent 数、消息与工作台同步刷新。仅群聊支持成员增删；单聊保持恰好 2 人且按成员去重。

### 7.2 @ 提及

- 输入框输入 `@` 或点击 `@` 按钮弹出**当前会话成员列表**（Agent 排在前面，随后是人类同事；含角色/绑定说明）：
  - 继续输入按姓名/职位过滤；`↑/↓` 移动，`Enter`/`Tab` 选中，`Esc` 或点击外部关闭；
  - 选中后插入 `@<名字> `；也支持直接手输完整 `@<名字>`。
- 后端在发消息时解析所有会话成员的 mention（内置 Agent 仍兼容 `@agent` / `@super-agent` 别名）：
  - `ChatMessage.mentions` 记录被 @ 的成员 id；前端把 bubble 中的 `@名字` 高亮为蓝色 mention；
  - **Agent 单聊（含自定义 Agent）**：无需 @，每条人类消息触发该 Agent；
  - **群聊**：只触发被 `@` 的 Agent；一条消息 `@` 多个 Agent 时逐个派发独立 `AgentTrigger`（各自生成任务 root 与卡片）；
  - **只 @ 人类**：仅记录 mention 与高亮，不触发任何 Agent。

### 7.3 多 Agent 路由与反馈归属

- `User.acp_agent` 保存自定义 Agent 的 ACP 绑定；`AgentTrigger.agent` 携带该绑定，orchestrator 据此固定 planner/worker 的 ACP 适配器（未注册则回退默认）。
- `AgentTrigger.agent_user_id` 标识发起来源的 IM Agent 身份；orchestrator 把它保存到 `RootWork.agent_user_id`，并在所有 `AgentFeedback`（reply/confirm/progress/delivery/error/validate 更新）上回传；im-service 用该 Agent 的 id/name 发消息与卡片，因此 Work/Delivery 卡右上角、消息头像、侧栏预览都能看出是哪个 Agent 的产出。
- 旧数据（无 `acp_agent`）、旧触发/反馈（无 `agent_user_id`）和内置 `u_agent` 全部回退到默认后端与「超级助手」身份。

### 7.4 Agent 人设配置（Persona）

人设是「各类 Agent」的核心配置：每个 IM Agent 身份（包括内置「超级助手」和自定义 Agent）都可以有自己的 `instructions`。

- **入口**：
  - 侧栏「添加 Agent / 同事」→「已有 Agent」列表 → 每个 Agent 的「设置人设」；
  - 群「成员」面板 → Agent 行「设置」；
  - 与 Agent 的单聊头部 →「人设」按钮。
- **字段**：名字、职责、ACP 执行后端、人设 / Persona（多行 textarea，最多 8000 字；留空 = 使用内置默认人设）。
- **接口**：`PATCH /api/agents/{id}`（body 可选 `name/title/acp_agent/instructions`，空 `acp_agent`/`instructions` 表示清空；不在 `u_agent`/人类上返回 400/404）；更新后写入 `JournalEvent::User` 并广播 `user.updated`。
- **注入链路**：
  1. `User.instructions` → `AgentTrigger.agent_instructions`（该 Agent 触发的每个任务）；
  2. orchestrator 把它保存到 `RootWork.agent_instructions`；
  3. Planner：`combine_instructions(planner_def.instructions, persona)` → `PlannerRequest.instructions` → gateway prompt 的 `## AgentDefinition 扩展指令` 段；
  4. Worker：`combine_instructions(worker_def.instructions, persona)` → `ExecuteRequest.instructions` → worker prompt 的 `## AgentDefinition 扩展指令` 段；
  5. 多段规则用 `## IM Agent 人设` 小标题拼接，**不会替换**内置的 Planner/Worker 系统规则，只是追加该 Agent 的人设补充。
- **可见反馈**：成员列表会标注「已设人设 / 使用默认人设」；`/api/runtime` 的 root 上可直接看到 `agent_instructions` 用于核对。
- **隔离**：`RootWork.agent_instructions` 按任务保存，不同 Agent 并发触发时互不串人设；旧任务缺省为空，行为不变。

## 8. 已知边界

- WebUI 仍是原型级单用户（写死 `u_me`），没有登录、多租户、主题切换；token 已变量化，后续可加暗色/自定义主题。
- `@` 人类成员目前只做 mention 记录与高亮；跨用户通知/未读提醒需要登录与多用户会话，尚未实现（当前只有「你」一个登录身份）。
- Agent 目前可配置名字/职责/ACP 绑定/人设，但还没有：模型/温度覆盖、头像上传、工具权限、启用/停用/删除 Agent、人类成员的编辑/删除/禁用。
- 批量导入目前只支持人类成员（CSV `name,title`），不支持导入 Agent 或同步 LDAP/飞书通讯录；`-Fresh` 启动会清空数据，需要重新导入或 `-RestoreBackup latest`。
- WebUI 消息区是混合模式（用户气泡 + Agent 卡片），没有照搬 Mattermost 的完全平铺 post；卡片内容服务于 DAG/验收语义。
- H5 与 WebUI 是两套独立静态资源（`im-service` embed vs Bridge 同源静态目录），没有共享构建管线；统一依靠本文 token/组件规则，改动时需两边同步。
- 飞书客户端真实内置 UI（聊天列表、卡片渲染）不可定制；H5 仅作为卡片外跳的独立网页应用。
