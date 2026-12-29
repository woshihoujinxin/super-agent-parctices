# UI 参考与统一决策：Mattermost × 飞书 H5

> 2026-12-27。本文只记录**参考来源、可复用的模式、统一决策**；落地说明见 [../docs/versions/1.0/UI-DESIGN.md](../docs/versions/1.0/UI-DESIGN.md)，具体实现见 `projects/web-client/code/web/` 与 `projects/feishu-h5/code/web/`。

## 参考源码（已下载到本目录）

| 参考 | 目录 | 上游与快照 | 许可证 | 说明 |
|---|---|---|---|---|
| Mattermost Web App | `mattermost/` | <https://github.com/mattermost/mattermost> · `9af3ac39243bc34db1b46cc40e199031cba0856a`（2026-12-26） | `webapp/` 为 Apache-2.0（见 `mattermost/LICENSE.txt`；服务端源码为 AGPL/commercial，未纳入） | 稀疏检出 UI 相关源码：`webapp/STYLE_GUIDE.md`、`webapp/channels/src/sass/`、`channel_layout`、`channel_header`、`sidebar`、`sidebar_right`、`post` / `post_view`、`advanced_text_editor`、`team_sidebar`、`mobile_channel_header`、`mobile_sidebar_right`、`profile_picture`、`search`、`webapp/platform/components/src/` 等，共约 4.2 MB / 594 文件；不含 `.git`。仅作研究参考，**未复制其源码进产品**。 |
| 飞书官方 H5 示例 | `feishu-h5/upstream-lark-samples/` | <https://github.com/larksuite/lark-samples> · `de3d8b6d0cac128248df04f98a5eaa6c313e2569`（2026-02-11） | Apache-2.0（`LICENSE`） | 官方网页应用示例完整快照（不含 `.git`），重点是 `web_app_with_jssdk/`、`web_app_with_auth/`、`react_and_nodejs/web_app/`。 |
| 飞书移动端登录 H5（观察） | `feishu-h5/observed/` | <https://m.feishu.cn/>（2026-12-27 移动端 UA 跳转到 `accounts.feishu.cn` 登录页） | 公网页面，非开源 | 仅保存截图 `mobile-login.png` 与样式 token 摘要，不保存/分发页面源码。 |
| 我们自己的飞书 H5 任务中心 | `projects/feishu-h5/code/web/` | 本仓库实现 | 同本仓库 | 飞书卡片「打开任务面板」的落地面板，是 H5 布局的另一份输入，不是飞书上游代码。 |

## 两种界面各自提供了什么

### Mattermost（桌面 IM 工作台）

从 `webapp/STYLE_GUIDE.md` 与 `webapp/channels/src/` 源码归纳：

| 模式 | 源码依据 | 价值 |
|---|---|---|
| 左侧栏按类型分组（CHANNELS / DIRECT MESSAGES），每项头像 + 未读徽标 | `components/sidebar/`、`sass/layout/_sidebar-left.scss` | 群聊与私信分层，列表可扫读 |
| 频道头部：标题 + 操作图标 + RHS 开关 | `components/channel_header/`、`sass/components/_channel-header__icon.scss` | 一级操作入口固定在上下文附近 |
| 右侧栏（RHS）承载线程/详情，宽屏常驻、窄屏收起 | `components/sidebar_right/`、`sidebar_right/`、`mobile_sidebar_right/` | 任务详情不必塞进消息气泡，聊天与详情解耦 |
| 消息是紧凑的 post 行（头像 + 作者 + 时间 + 内容），不是巨型气泡 | `components/post/`、`components/post_view/`、`sass/components/_post.scss` | 高信息密度、长会话可读 |
| 主题完全走语义 CSS 变量 + 统一圆角/边框/阴影档位 | `sass/base/_css_variables.scss`、`STYLE_GUIDE.md` | 组件不散落魔法色值，换肤/统一风格成本低 |
| 响应式断点：桌面三栏 → 平板收 RHS → 手机抽屉 | `sass/responsive/`、`mobile_channel_header/`、`mobile_sidebar_right/` | 小屏仍保留全部能力 |
| 可访问性：语义标签、可见焦点、`aria-*`、键盘路径 | `STYLE_GUIDE.md` Accessibility | 键盘与读屏可用 |

### 飞书 H5（移动端 / 任务面板）

从 `upstream-lark-samples`、`m.feishu.cn` 登录页与 `projects/feishu-h5` 归纳：

| 模式 | 依据 | 价值 |
|---|---|---|
| 品牌蓝 `#3370ff` + 中性灰 `#1f2329/#646a73/#8f959e` + 边框 `#dee0e3` + 浅灰底 `#f5f6f7` | 登录页 CSS 统计、样本 `index.css` | 干净、对比明确，蓝=可操作 |
| 顶部栏 44–56px，标题 15–17px；主按钮全宽/蓝底白字，次按钮描边 | `web_app_with_jssdk/python/public/index.css`、`observed/mobile-login.png` | 触屏命中区大、层级清晰 |
| 任务 / 交付物分段 Tab，胶囊筛选 chips | `projects/feishu-h5/code/web/styles.css`（`.tabs` / `.tab` / `.chips`） | 同一平面内切换视图，不增加侧栏深度 |
| 白色卡片 + 12px 圆角 + 轻边框/轻阴影承载任务、DAG、Checks、交付物 | `projects/feishu-h5/code/web/styles.css`（`.panel` / `.card`） | 详情模块化，便于移动端单列堆叠 |
| 状态药丸带小圆点（`● 已完成`），弱化元信息 | `feishu-h5-tasks.png`、`im-h5` 运行态 | 一眼识别状态 |
| 居中空状态、大留白、底部安全区适配 | `observed/mobile-login.png`、登录页结构与 H5 `viewport-fit=cover` | 窄屏不拥挤 |
| 桌面端 >860px 双栏（列表 + 详情），手机单列 | `projects/feishu-h5/code/web/styles.css` `@media (max-width: 860px)` | 同一页面覆盖飞书 WebView 与桌面浏览器 |

## 能否统一？——能，统一在「设计系统 + 组件配方」，不是统一成同一张页面

| 维度 | 是否统一 | 做法 |
|---|---|---|
| 颜色 / 圆角 / 阴影 / 字体 | ✅ 统一 | 共享 token：主色 `#3370ff`、文字 `#1f2329/#646a73/#8f959e`、边框 `#dee0e3`、底色 `#f5f6f7`、成功 `#2ea121`、警告 `#d97706`、危险 `#d83931`；圆角 8/10/12/14；桌面 WebUI 侧栏用深海军蓝承载导航层级 |
| 组件配方 | ✅ 统一 | 状态药丸（带圆点）、白卡片 + 轻边框、蓝底主按钮/描边次按钮、分段 Tab、居中空状态、顶部栏（品牌/标题/操作） |
| 布局骨架 | ❌ 不强行统一 | 桌面 WebUI：Mattermost 式三栏（侧栏 280 + 会话 + 工作台 368）；≤1280 工作台变右抽屉；≤900 侧栏与工作台都变抽屉、单列。飞书 H5：卡片流双 Tab，桌面双栏、手机单列 |
| 信息架构 | 部分统一 | 都按「任务/会话列表 → 详情（DAG/Checks/交付物/验收）→ 运行信息」组织；WebUI 保留聊天流，H5 保留任务列表优先 |
| 技术实现 | ❌ 不复制 | WebUI 继续零依赖原生 HTML/CSS/JS，由 `web-client` embed 进 `im-service`；H5 继续独立静态 SPA；不引入 Mattermost 的 React/Redux/SCSS 构建链，也不引入飞书 JSSDK/登录 |

## 不采纳的部分

- Mattermost 的 product rail、多团队切换、管理后台、插件市场、完整主题编辑器：超出「人 + Agent 协作 IM」范围。
- Mattermost 的 React/Redux/SCSS 组件实现与 AGPL 服务端源码：只借鉴布局与 token 方法，不拷贝代码。
- 飞书登录页的账号体系、JSSDK 鉴权、品牌 Logo/插画：仅借鉴排版与色板；飞书 H5 任务中心使用独立 Logo 与自己的 token 鉴权。
- Zulip / 其他 IM 的结构：已在前一轮 POC 中保留为对照，不纳入本次统一。
