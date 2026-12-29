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
    ├── index.html        # 侧栏 + 会话区 + 工作台 + 抽屉按钮/遮罩/弹窗
    ├── styles.css        # 统一 token（飞书 H5 色板 + Mattermost 式语义变量）+ 组件 + 响应式外壳
    └── app.js            # bootstrap + WebSocket + 渲染 + 抽屉状态 + 动作调用（无依赖）
```

## 界面设计（参考 Mattermost × 飞书 H5）

详见 [../../../docs/versions/1.0/UI-DESIGN.md](../../../docs/versions/1.0/UI-DESIGN.md)，参考源码/观察素材在 [references/](../../../references/UI-REFERENCE.md)。

- **统一**：主色 `#3370ff`、中性色 `#1f2329/#646a73/#8f959e`、边框 `#e4e7ec`、底色 `#f5f6f7`；白卡片 + 轻边框、带圆点状态药丸、蓝底主按钮、分段 Tab（运行实况三视图）、居中空状态；与 `projects/feishu-h5` 共用 token。
- **桌面外壳（Mattermost 式）**：侧栏 280px（会话按「群聊 / 私信」分组）、会话列（头部标题 + 运行实况 + 工作台开关）、右侧工作台 368px；`#btn-workbench` 可在 ≥1281px 折叠工作台为两栏。
- **响应式**：901–1280px 工作台变为右抽屉；≤900px 侧栏与工作台都变为抽屉（`#shell-backdrop`、`Esc` 关闭、选中会话自动收起侧栏），运行实况变为全屏 sheet；宽屏消息列/输入区最大 900px 居中。
- **附件上传（多模态）**：输入框 📎 按钮选择文件（单条最多 4 个，单文件 ≤20MB）或直接粘贴图片；前端先 `POST /api/uploads` 得到 `Attachment`，发送消息时随 `attachments` 一起提交，消息气泡下方显示附件 chip；已上传待发送的附件以 chip 展示在输入框上方，可点 ✕ 移除。
- **成员 / Agent / @ 协作**：
  - 侧栏「添加 Agent / 同事」创建人类成员或独立 Agent 身份（可选 ACP 绑定：默认 / mock / opencode / ...）；新成员可在发起群聊/单聊时选择；
  - 群头部「成员」打开群成员面板：查看/移除当前成员、添加已有成员、创建同事/Agent 并自动入群；
  - **CSV 批量导入同事**：弹窗「添加同事」卡片展开后粘贴 `姓名,职位` 行，调用 `POST /api/users/import` 并显示成功/跳过原因；命令行 `scripts/import-people.ps1 -Csv .\people.csv`；
  - **Agent 设置 / 人设**：全局弹窗「已有 Agent」目录、群成员面板的 Agent「设置」、与 Agent 单聊头部的「人设」按钮打开设置弹窗，可改名字/职责/ACP 绑定/人设 Persona（`PATCH /api/agents/{id}`）；人设注入该 Agent 的 Planner 与 Worker prompt；
  - 手机端（390px）同样支持成员弹窗、Agent 设置弹窗与 `@` 成员弹层（见 `ui-21..23`）；
  - 输入 `@` 或点击 `@` 按钮弹出会话成员列表（Agent 优先、可输入过滤、↑/↓ + Enter/Tab/Esc），选中插入 `@名字 `；消息气泡高亮 mention；
  - 群聊中 `@` 哪个/哪些 Agent 就逐个触发，`@` 人类只高亮不触发；自定义 Agent 单聊无需 @；卡片 kicker 显示归属 Agent。
- **细节**：消息日期分隔、用户蓝色气泡、卡片内联 SVG 图标、工单/交付/节点状态与 DAG 统一配色；`renderInspector()` 轮询刷新时保留滚动位置与 `<details>` 展开态。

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
node scripts/ui-collab-check.mjs         # 协作专项（需全新确定性栈）：添加同事/Agent、群成员增删、@ 选择/过滤、多 Agent 路由，生成 ui-17..19
node scripts/ui-check.mjs                # 真实浏览器 UI 流程（含运行实况/DAG/卡片），生成 docs/versions/1.0/assets/ui-01..07（需全局 Playwright + 本机 Chrome）
node scripts/ui-layout-check.mjs         # 响应式布局：桌面三栏折叠 / 平板抽屉 / 手机抽屉与全屏实况 / 回放，生成 ui-11..16
# 运行实况专项（三视图/缩放/回放）另有浏览器自动化检查，生成 docs/versions/1.0/assets/ui-08-replay.png
```

> 修改 `code/web/*` 后 `im-service` 需要重新 `cargo build -p im-service` 才会嵌入新资源。截图见 `docs/versions/1.0/assets/ui-11..16` 与 [../../../docs/versions/1.0/UI-DESIGN.md](../../../docs/versions/1.0/UI-DESIGN.md)。
