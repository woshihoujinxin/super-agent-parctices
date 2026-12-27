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
- **运行实况**：顶部「运行实况」overlay + 工作台实时刷新（每 1.2s 轮询 `/api/runtime`），含三个视图 Tab：
  - **任务视图**：Agent 池与 Persona、进行中的 Planner/Worker、实时活动/思考/输出片段/工具调用、任务与节点耗时/预计剩余、可点击 DAG、共享上下文与审计事件；节点详情展示 instruction/Agent/产物/checks/trace。
  - **Agent 视角**：按 `acp:<agent>` 聚合（筛选 chips）：在线状态、执行中/完成/失败/累计运行/平均耗时统计、负责节点列表（状态/attempt/耗时/活动）、该 Agent 的实时+历史运行记录与 Persona。
  - **运行回放**：默认跟随当前选中的任务（新建任务/切换会话/点开卡片后自动切到该任务，重新打开实况也回到当前任务；下拉框手动选其他任务后仅在本次打开期间固定，避免刷新被拉回）；历史每 1.5s 自动刷新，处于最新帧时随新事件自动前进；按 `GET /api/roots/{id}/history` 的审计事件逐帧回放 DAG（播放/暂停/上一步/下一步/跳到最新/滑块），节点状态随 `node.started/retry_scheduled/completed/failed/root.closed` 等变化；同时展示事件流与 gateway 运行历史（agent/node/attempt/耗时/工具数/session/error）。
- **DAG 缩放/拖拽**：所有 DAG 图（工作台 / 任务视图 / 运行回放）带工具栏（缩小/放大/适应/100%）、`Ctrl+滚轮` 缩放、指针拖拽平移；点击节点查看详情，拖拽后不会误触点击。
- 卡片与操作：Work 卡（普通任务为 DAG 节点/工单号/trace；`act` 快速通道为单个「直接执行」节点、不拆 DAG，进行中可取消）；Delivery 卡（交付摘要直接展示 `act` 结论，普通任务展示产物 SHA-256 前 12 位与下载、自检、**已部署服务链接**（`deployment.url`/`health_url`，LAN 打开时自动替换主机名，可一键直达运行中的应用）、接受/驳回返工）；Confirm 卡（问题 + 可点击建议）。失败 root 支持手动重试。
- 一致性/实时：`/api/bootstrap` 初始加载（带 `instance_id` 检测后端重启并重拉）+ WebSocket 增量事件按消息 id 幂等 upsert。
- 安全：动态内容统一 `escapeHtml`。

## 测试

```powershell
cargo test -p web-client                 # 1 项：三个内嵌资源存在且含关键标记
node scripts/ui-check.mjs                # 真实浏览器 UI 流程（含运行实况/DAG/卡片），生成 docs/assets/ui-07-runtime.png 等（需全局 Playwright + 本机 Chrome）
# 运行实况专项（三视图/缩放/回放）另有浏览器自动化检查，生成 docs/assets/ui-08-replay.png
```
