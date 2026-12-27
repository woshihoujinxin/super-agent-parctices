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

- 三栏布局：会话列表（快捷发起群聊/单聊、未读点、最近消息预览）、聊天流（气泡 + 三类 Agent 卡片）、右侧工作台（可点击 DAG 图与节点详情、交付摘要/下载、自检结果、工单组件面板、共享上下文/耗时）。
- **运行实况**：顶部「运行实况」overlay + 工作台实时刷新（每 1.2s 轮询 `/api/runtime`）：Agent 池与 Persona、进行中的 Planner/Worker、实时活动/思考/输出片段/工具调用、任务与节点耗时/预计剩余、可点击 DAG、共享上下文与审计事件；节点详情展示 instruction/Agent/产物/checks/trace。
- 卡片与操作：Work DAG 卡（来源、进度、节点/尝试/工单号/工具 trace、进行中可取消）；Delivery 卡（产物 SHA-256 前 12 位与下载、自检、接受/驳回返工）；Confirm 卡（问题 + 可点击建议）。失败 root 支持手动重试。
- 一致性/实时：`/api/bootstrap` 初始加载（带 `instance_id` 检测后端重启并重拉）+ WebSocket 增量事件按消息 id 幂等 upsert。
- 安全：动态内容统一 `escapeHtml`。

## 测试

```powershell
cargo test -p web-client                 # 1 项：三个内嵌资源存在且含关键标记
node scripts/ui-check.mjs                # 真实浏览器 UI 流程（含运行实况/DAG/卡片），生成 docs/assets/ui-*.png（需全局 Playwright + 本机 Chrome）
```
