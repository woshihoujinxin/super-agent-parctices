# Feishu H5 参考资料

本目录保存飞书（Lark）H5 相关的**官方公开源码**与**公网移动端页面观察记录**，只用于研究 H5 容器、视觉 token 与移动端排版；不包含飞书客户端本身的源码（飞书客户端与 `m.feishu.cn` 业务页面均非开源）。

## 目录

| 路径 | 内容 | 来源 / 许可证 |
|---|---|---|
| `upstream-lark-samples/` | 飞书官方 `larksuite/lark-samples` 完整快照（不含 `.git`）：`web_app_with_jssdk`、`web_app_with_auth`、`react_and_nodejs/web_app` 等 H5 网页应用示例 | <https://github.com/larksuite/lark-samples>，commit `de3d8b6d0cac128248df04f98a5eaa6c313e2569`（2026-02-11），Apache-2.0 |
| `observed/mobile-login.png` | `https://m.feishu.cn/` 在移动端 UA 下跳转到的飞书账号登录 H5 页截图 | 公网页面观察，2026-12-27；仅保留截图与下方 token 摘要，未保存/分发页面源码 |

> `upstream-lark-samples` 是飞书官方**网页应用示例**（JSSDK 鉴权、免登、在飞书客户端内打开 H5），不是飞书聊天界面源码；它给出的是官方 H5 的最小页面骨架与基础样式。我们自己的飞书 H5 任务中心在 `projects/feishu-h5/code/web/`，不是上游代码。

## 从官方 H5 源码提取的模式

`upstream-lark-samples/web_app_with_jssdk/python/templates/index.html` + `public/index.css`：

- 页面底色 `#ebf1fd`（浅蓝灰），内容卡片/容器用纯白；
- 顶部栏高 `44px`，标题 `17px / 500`，居中布局；
- 主色 `#3370ff`（品牌蓝），弱化文字 / 辅助色用蓝灰；
- 88px 圆形头像 + 3px 白色描边，内容在窄屏垂直居中；
- 移动端优先的单列结构，无桌面侧栏。

`upstream-lark-samples/react_and_nodejs/web_app/`：

- `h5sdk.config` + `requestAuthCode` / 免登换取用户身份的 H5 容器接入方式；
- `tt.*` JSAPI 在飞书 WebView 内的调用方式（与 UI 无关，用于判断哪些能力不应复制到普通 WebUI）。

## 从 `m.feishu.cn` 登录 H5 提取的视觉 token（2026-12-27 观察）

从登录页外链样式（`.../passport/static/login/css/page.1217bbe9.css`）统计的高频值：

| 语义 | 值 | 用法 |
|---|---|---|
| 主色 | `#3370ff`（hover `#245bdb`） | 主按钮、链接、选中态 |
| 正文 | `#1f2329` | 标题、正文 |
| 次级文字 | `#646a73` | 说明文字 |
| 弱文字 | `#8f959e` | 占位、辅助信息 |
| 分割线 / 边框 | `#dee0e3`、`#d0d3d6` | 输入框、卡片、按钮描边 |
| 浅灰底 | `#f5f6f7`、`#f2f3f5`、`#eff0f1` | 页面底、分段控件底、悬停底 |
| 成功 / 警示 / 危险 | `#2ea121` / `#d97706` / `#f54a45`（深 `#d83931`） | 状态、提示 |
| 圆角 | `4px / 6px / 8px / 10px` | 控件与卡片 |

版式观察：大量留白、居中 Logo + 粗体标题、贴近底部的全宽主按钮（高约 48px、圆角 8–10px、蓝底白字）、下方全宽描边次按钮、底部弱化文字链接；窄屏单列，无侧栏。

## 我们的采用方式

`../../docs/versions/1.0/UI-DESIGN.md` 记录了与 Mattermost 参考的合并结论：**统一 token 与组件配方，不强行统一布局**。

- 主色统一为 `#3370ff`，中性色、语义色、圆角对齐上表；
- WebUI 采用 Mattermost 式桌面三栏（侧栏 / 会话 / 工作台）+ 窄屏抽屉；
- 飞书 H5 任务中心继续保留卡片流、双 Tab、状态药丸与移动端单列；
- 蓝底主按钮、状态药丸前的小圆点、居中空状态、分段控件等 Feishu H5 配方在两处共用。
