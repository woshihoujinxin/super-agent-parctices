# web-client

## 定位

**可内嵌到 IM 服务的单页 Web 客户端**（原生 HTML/CSS/JS，无构建步骤、无外部 CDN）。
Rust crate 用 `include_str!` 暴露三个资源，`im-service` 通过 `/`、`/styles.css`、`/app.js` 提供；
这样 `im-service` 是自包含单二进制，离线可用。

## 文件

```text
projects/web-client/code/
├── Cargo.toml
├── src/lib.rs            # INDEX_HTML / STYLES_CSS / APP_JS 常量
└── web/
    ├── index.html        # 侧栏 + 聊天区 + 工作台 + 建群/单聊弹窗
    ├── styles.css        # 深色侧栏 + 暖白工作区设计；卡片/节点/产物/验收样式
    └── app.js            # bootstrap + WebSocket + 渲染 + 动作调用（无依赖）
```

## 功能

- 三栏布局：会话列表（快捷发起群聊/单聊、未读点、最近消息预览）、聊天流（气泡 + 三类 Agent 卡片）、右侧工作台（DAG、交付摘要、交付物下载、自检结果、**工单组件面板**）。
- 卡片渲染与操作：
  - Work DAG 卡：kicker 显示验收策略 + planner 来源（`Agent planner · opencode` / `Agent planner · mock`，`source=acp:*`）、状态 pill、进度条、
    节点状态/依赖/尝试次数/摘要、**工单号徽标**（根工单/节点 `WO-xxxx`）、**工具 trace chips**（最近 6 步，失败红色高亮，多步折叠为 `+N 步`）、节点工具步数、进行中可取消；
  - Delivery 卡：摘要、交付物（大小 + SHA-256 前 12 位 + 下载链接）、自检清单、验收策略；
    待人工验收时出现「接受交付 / 驳回并返工」（驳回用 `prompt` 收集修订意见）；
  - Confirm 卡：问题 + 可点击提示（点击填入输入框）。
- 工作台：选中任务的节点列表同样显示 trace chips 与工单号，并展示 planner rationale 说明条、交付摘要/交付物/自检结果；
  「工单组件 · WorkItem + blocks DAG」面板通过 `GET /api/roots/{id}/tickets`（im-service 代理）加载：root/task 工单、`WO-xxxx`、状态、blocks 前驱、blocks 依赖边与 ready 集合。
- 快捷指令：根据当前会话是 Agent 单聊 / 含 Agent 群聊 / 普通会话切换；
  工作台空状态给出流程说明与示例指令（可一键切到 Agent 单聊发送）。
- 实时：`GET /api/bootstrap` 初始加载 + WebSocket 增量事件按消息 id 幂等 upsert，断线自动重连。
- 安全：动态内容统一 `escapeHtml`。

## 测试

```powershell
cargo test -p web-client
```

断言三个资源均存在且包含关键标记（页面标题、`.messages` 样式、`/api/bootstrap` 调用）。
真实浏览器验证脚本：`node scripts/ui-check.mjs`（见根文档，需要全局 Playwright 与本机 Chrome）。
