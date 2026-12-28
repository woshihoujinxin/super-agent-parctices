# IM UI 对比 POC：Mattermost vs Zulip（2026-12-27）

> 目的：在不改动现有 `:8081` Super Agent WebUI 的前提下，同时部署两套开源 IM，验证「按主题/频道通讯 + 组织/成员目录 + Agent 作为个人（bot 成员）与人类共同对话」的体验差异，供 A/B 对比。
> **已选定 Mattermost 作为主接入方向**（个人体验更合适），Zulip 继续保留用于对比/备选；现有平台与 TodoList 保持运行。
> IM Bridge 已跑通 Mattermost（含频道 @ 提及与 1:1 DM）：详见下方「IM Bridge 接入」。Zulip 保留为参考，桥脚本也兼容 Zulip，但当前主验证在 Mattermost。

## 访问入口与账号

| | Mattermost | Zulip |
|---|---|---|
| 地址 | http://127.0.0.1:8065 （LAN：http://192.168.31.33:8065） | https://zulip.local:9991 （**自签名证书**，浏览器提示安全警告请选择「高级 → 继续前往」；本机 hosts 已加 `127.0.0.1 zulip.local`） |
| 管理员 | `admin@superagent.local` / `SuperAgent2026!`（用户名 `admin`） | `admin@zulip.local` / `SuperAgent2026!` |
| 人类员工（密码） | `wangfang`、`zhangwei`、`lina`、`liuyang`，密码 `Human2026!`（邮箱 `<username>@superagent.local`） | `wangfang@zulip.local`、`zhangwei@zulip.local`、`lina@zulip.local`、`liuyang@zulip.local`，密码 `SuperAgent2026!` |
| 员工角色 | 王芳（产品经理）/ 张伟（后端工程师）/ 李娜（前端工程师）/ 刘洋（运维工程师） | 同左 |
| Agent（bot 成员，可 @ / 私聊，N 个 Worker） | Planner：`@planner`；Workers：`@worker`（General 通用）、`@worker-backend`（后端）、`@worker-frontend`（前端）、`@worker-test`（测试）、`@ops-analyst`（运维） | Planner：`Planner 规划师`；Workers：`Worker General 通用执行`、`Backend Worker 后端工程师`、`Frontend Worker 前端工程师`、`Test Worker 测试工程师`、`Ops Analyst 运维分析`（bot 用户，可 @ / DM） |
| 频道/主题 | Team `Super Agent` → Channels：研发协作(`dev-collab`)、运维值班(`ops`)、产品讨论(`product`)；每条讨论用 Thread 组织 | Streams：研发协作、运维值班、产品讨论；每条讨论用 Topic 组织（例如 `WO-0008 · SSH 连通性探测`） |
| 组织/分组 | 用户 `position` 字段 + Team/Channel 成员关系；DM 列表可直接看到三个 Agent 个人 | 用户组：产品部 / 研发部 / 运维部 / Agents（`@Agents` 可提及）；Agent 出现在频道成员与 DM 列表 |

## 已种子的演示对话

- **研发协作**：张伟 @Planner 提出「探测 SSH ali/ten 连通性」→ Planner 判定 `act` 快速通道 → Ops Analyst 返回实测结果（ali 1.41s / ten 0.43s）→ 张伟确认。
- **运维值班**：刘洋问 TodoList 18420 健康状态 → Worker 返回 `/api/health` 200 → 刘洋记录通过。
- **产品讨论**：王芳发起「Agent 作为团队成员加入主题讨论」→ Planner 回复建议。
- **私聊**：张伟 ↔ Planner 的 DM 示例（Zulip）。

## 快速对比建议

1. 用管理员账号登录，观察首页布局：Mattermost 的 Channels + Threads + DM 列表；Zulip 的 Streams + Topics 分栏与右侧成员列表。
2. 以 `zhangwei` 登录：在「研发协作」对应主题/线程里 `@planner` 发消息，再尝试 DM Planner/Worker/Ops Analyst；观察 Agent 作为独立成员的头像/名称/状态展示。
3. 对比组织能力：Zulip 右侧成员与用户组（产品部/研发部/运维部/Agents）；Mattermost 的成员列表/职位字段/DM 列表；后续接 LDAP/SAML/SCIM 或 CSRF/登录体验差异。
4. 观察限制：Zulip 当前为 HTTP→HTTPS 自签名（本地测试）；Mattermost Team Edition 免费版不含 SAML/LDAP/SCIM（需 API/CSV 自建目录同步或付费版）。

## 数据与启停

配置/数据位于仓库 `.run/im-poc/`：

- Mattermost：`.run/im-poc/mattermost/`（compose + `.env` + `volumes/`，端口 8065；`docker-compose.without-nginx.yml` 直出 APP_PORT）
- Zulip：`.run/im-poc/zulip/`（compose + `.env` + override，端口 9991→443 自签名；Postgres/Redis/RabbitMQ/Memcached 数据在 docker named volumes）

```powershell
# 停止（保留数据）
cd .run/im-poc/mattermost; docker compose --env-file .env -f docker-compose.yml -f docker-compose.without-nginx.yml down
cd ..\zulip; docker compose --env-file .env -f compose.yaml -f compose.override.yaml down

# 重新启动
cd .run/im-poc/mattermost; docker compose --env-file .env -f docker-compose.yml -f docker-compose.without-nginx.yml up -d
cd ..\zulip; docker compose --env-file .env -f compose.yaml -f compose.override.yaml up -d
```

> 镜像经过 `woshihoujinxin/docker_image_pusher` 转存到阿里云 `registry.cn-hangzhou.aliyuncs.com/houjinxin/` 后拉取（Zulip `13.5-0` / Mattermost Team Edition latest + 依赖）；该 fork 的 workflow 已改用 `skopeo copy --format v2s2` 单架构拷贝以规避阿里云对 OCI attestation（`application/vnd.oci.empty.v1+json`）的拒绝；`images.txt` 已恢复为原内容（`[skip ci]`）。

## 截图

Mattermost（Super Agent team，研发协作，左侧 DM 可见三个 Agent）：

![Mattermost POC](../../assets/im-mattermost.png)

Zulip（#研发协作 → WO-0008 主题，右侧成员含人类与 Agent；topics 在左侧频道下展开）：

![Zulip POC](../../assets/im-zulip.png)

## 角色映射与 N Worker 设计（Mattermost 主接入）

Super Agent 架构里 **Planner / Worker 是 AgentJob 的 role，不是单一账号**：

| Super Agent 概念 | IM 身份（Mattermost bot） | 说明 |
|---|---|---|
| Planner 角色 / `planner:opencode` | `@planner` | 接收需求、决定 reply/confirm/act/plan，发规划/Work 卡 |
| Worker 角色 / 运行时 `worker:opencode` | `@worker`（General）、`@worker-backend`、`@worker-frontend`、`@worker-test`、`@ops-analyst` | **Worker 可以是 N 个个人身份**：每个是独立 bot 用户，可被 @/DM；Bridge 优先按显式 @ 选择，否则按关键词（后端/前端/测试/运维/通用）挑选；交付消息由选中的 worker bot 发出 |
| 单次 worker 执行（DAG 节点/attempt） | 不单独新建 IM bot | 执行实例在任务/线程内体现（Work 卡节点、trace、attempt），避免每次执行污染组织目录；将来后端有多个 worker AgentDefinition（不同模型/适配器/persona）时，可一个 definition 映射一个 bot，Bridge 配置一对一绑定 |

当前后端 `AgentCatalog.workers` 只有默认 `worker:opencode` 一个 definition（同一 runtime 可并行执行多个 DAG 节点）；IM 层把 N 个 worker persona bot 都路由到该 worker role/runtime。`projects/im-bridge/code/` 的配置结构支持任意数量 bot，每个 bot 标注 `role: planner|worker`。

**新增 Agent 个人身份**：用 `projects/im-bridge/code/create_mattermost_bot.py` 一条命令完成（官方 Bot API 创建 bot → 加入 team/频道 → 写入 Bridge 配置的 `bots[key]`，含 `keywords` 路由词；重启 Bridge 后生效）：

```powershell
python projects/im-bridge/code/create_mattermost_bot.py --config .run/im-poc/bridge/config.json `
  --key worker-docs --username docs-writer --display-name "Docs Worker 文档工程师" `
  --description "Worker Agent（文档）：文档撰写、README 与规范整理" --keywords "文档|docs|readme|写作|规范"
```

现有 6 个 bot 即通过 Mattermost 管理/API 以同一方式创建（`admin` 为 owner，token 存在 Bridge 本地 config，不入库）。后端要新增**不同模型/适配器/人设**的真实 Worker AgentDefinition：设置 `ACP_AGENTS_CONFIG=scripts/examples/orchestrator-agents.json`（或自建文件，`agents: [{agent, name, description, model?, instructions?, base_url?}]`）并重启 orchestrator，再在 Bridge 里一对一加 bot。

## IM Bridge 接入（provider 抽象；Mattermost 已跑通，飞书/企业微信已实现适配器）

脚本：`projects/im-bridge/code/im_bridge.py` + `bridge_core.py` + `providers/`（Python 标准库；说明见 `projects/im-bridge/code/README.md`）。
运行配置：`.run/im-poc/bridge/config.json`（从本地 credentials 生成，不入库）。

**Bridge 抽象（`models.py` / `bridge_core.py`）**

- `TaskCard`（work/delivery/confirm/reply：字段、DAG 节点、产物、checks、部署、按钮）→ 各 provider 渲染成各自平台的卡片：
  - Mattermost：`props.attachments`（标题/字段/产物链接/按钮 `actions`，回调 `/webhooks/mattermost/action`）
  - 飞书：`interactive` 卡片（header + lark_md + action buttons，回调 `/webhooks/feishu/action`；事件 `/webhooks/feishu/event`）
  - 企业微信：Markdown 卡片（应用消息/群机器人 webhook；产物链接；回调 `/webhooks/wecom/callback`）
  - Zulip：Markdown 文本/topic 回帖
- `ChatProvider` 能力：`poll`（轮询入站）、`send/update`（卡片发送/原地更新）、`handle_webhook`（事件/验证/按钮回调）、`pick_worker`（按 @ 或关键词选 worker persona）
- **任务同步**：thread/topic/DM ↔ im-service 会话 ↔ orchestrator `/api/triggers`；im-service 消息（Work/Delivery/confirm/reply）→ Bridge 轮询并渲染回 IM；Delivery 卡按钮 `accept/reject/retry` → Bridge 回调 orchestrator `/api/actions`；不再深链旧 WebUI，完整任务 UI 由 Mattermost 插件 RHS 提供。
- **交付物获取**：卡片产物列表带 artifact-service 下载链接（名字/大小/SHA 短码）；大文件不重复存 IM，链接直达；provider 能力表里预留文件上传扩展。
- **飞书**：事件订阅 webhook（`im.message.receive_v1`，URL verification challenge，`verification_token`），`mentions` → canonical agent key，interactive 卡发送（custom bot webhook 或 app_id/app_secret 应用 API），卡片 action 回调；加密 `encrypt_key` 需可选 `cryptography` 依赖（当前标准库 POC 支持未加密模式）。
- **企业微信（WeCom）**：应用回调 XML（`MsgType=text`，@名称 → canonical agent；GET echostr 验证；加密回调需可选 `cryptography`），出站用应用消息 `message/send`（markdown）或群机器人 webhook；提醒：**个人微信没有官方 bot/消息 API，合规接入使用企业微信/公众号**，个人微信需第三方 hook（有账号/合规风险）。
- 两个适配器均有离线单测：`python projects/im-bridge/code/test_im_bridge.py`（5 tests：飞书事件/卡片/action、WeCom XML/卡片、Mattermost 卡片/按钮/产物、TaskCard 路由）；真实租户联调需填凭据并把 `enabled` 改为 `true`。

流程：

```text
Mattermost 频道 @planner / @worker-* 或 1:1 DM
  → Bridge 轮询（2s）
  → 找到/创建 im-service 群会话（每个 IM thread/topic 映射一个 conversation）
  → POST orchestrator /api/triggers（AgentTrigger，带历史）
  → orchestrator 执行 Planner → Act/Plan → Worker/交付 → im-service 消息
  → Bridge 轮询 im-service 会话消息并回帖到原 IM thread/DM：
       - reply / confirm / Work 卡 → @planner 发出
       - Delivery 卡（摘要/产物/部署链接/checks）→ 选中的 @worker-* 发出
       - DM 场景：由被私聊的那个 bot 直接回复
```

真实验证（已发生）：

- 频道测试：张伟在「研发协作」@planner 发“你好，测试一下 IM 接入” → root `wi_f12db8bb84f8`（intent=act，快速通道）→ Planner 发 Work 卡（`WO-0039`）→ `@worker-test` 发出交付回复；线程完整闭环。
- DM 测试：王芳私聊 `@worker` → bridge 触发 orchestrator（intent=reply）→ `@worker` 在 DM 回复；证明 Agent 可作为个人被直接私聊。
- 旧 WebUI `:8081` 未受影响；桥创建的 im-service 会话也会出现在旧 UI 会话列表方便对照。

启动/停止 Bridge：

```powershell
# 启动（脱离终端隐藏运行；日志在 .run/im-poc/bridge/bridge.out.log / bridge.err.log）
Start-Process python -ArgumentList 'projects/im-bridge/code/im_bridge.py','--config','.run/im-poc/bridge/config.json' `
  -WorkingDirectory (Get-Location) -WindowStyle Hidden -PassThru `
  -RedirectStandardOutput .run/im-poc/bridge/bridge.out.log -RedirectStandardError .run/im-poc/bridge/bridge.err.log
# 停止
Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^python' -and $_.CommandLine -match 'im_bridge\.py' } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
```

## Mattermost 插件（Super Agent Tasks，嵌入式 UI）

为满足「基于插件机制实现一套 UI 嵌入 Mattermost」这一要求，已新增独立 Mattermost 插件 `com.superagent.mattermost`（详见 `projects/mattermost-plugin/docs/README.md`，含截图与部署步骤）。**插件内直接渲染任务面板，不再依赖旧 WebUI 地址；也不改 Mattermost 镜像/源码/数据库 schema。**

![Mattermost 插件任务面板](../../assets/mattermost-plugin.png)

![Mattermost 插件 DAG 视图](../../assets/mattermost-plugin-dag.png)

**组成**

- Webapp 插件（`webapp/src/index.js`，纯 JS 使用宿主 `window.React`，零构建依赖）：
  - `registerChannelHeaderButtonAction`：Mattermost v12 渲染在右侧 App Bar（蓝底节点图标）；
  - `registerChannelHeaderMenuAction`：频道名下拉菜单「Super Agent 任务」入口；
  - `registerRightHandSidebarComponent`：右侧栏 RHS 任务面板，2s/2.5s 自动刷新。
- 插件服务端（Go，`server/main.go`，编译为 `server/dist/plugin-linux-amd64`）：
  - 对 Mattermost 会话鉴权（`Mattermost-User-ID`），代理请求到 Bridge Integration API（`X-SuperAgent-Token`）；
  - 路由：`GET /api/v1/roots`、`GET /api/v1/roots/{id}`、`POST /api/v1/actions`、`GET /api/v1/artifacts/{id}/download`、`GET /api/v1/health`；
  - 动作以实际 Mattermost 用户名提交 orchestrator `/api/actions`；产物下载经 Bridge → artifact-service 同源代理。
- Bridge 新增 Integration API（`projects/im-bridge/code/bridge_core.py`）：
  - `GET /api/integration/roots`：代理 orchestrator `/api/runtime`，附带会话 origin 映射（channel_id/channel_name/thread_root_id，用于「当前频道」过滤）；
  - `GET /api/integration/roots/{id}`：runtime root（含 live/trace/executing）+ `/history` + origin；
  - `POST /api/integration/actions`：校验动作后代理 `/api/actions`；
  - `GET /api/integration/artifacts/{id}/download`：代理 artifact-service 下载（校验 artifact id）；
  - `integration.token` 配置 + `X-SuperAgent-Token` 校验；`artifact_service_url` 配置（默认 `http://127.0.0.1:8084`）。
- 配置：Mattermost `PluginSettings.Plugins["com.superagent.mattermost"] = {BridgeURL: "http://host.docker.internal:8090", IntegrationToken: "<同 bridge integration.token>"}`；`PluginSettings.EnableUploads=true`，`RequirePluginSignature=false`。

**UI 能力（RHS 面板）**

- 当前频道 / 全部任务两个范围；任务卡片显示状态、工单号、来源、进度、实时活动；
- 任务详情：DAG SVG（按 deps 分层、依赖箭头、状态/attempt、点击切节点）；交付汇总（summary、checks、交付物下载）；节点指令/结果摘要/checks/产物/错误；**工具调用明细**（trace：tool、summary、耗时）+ 实时事件（`tool_call` / `tool_result`）；执行时间线；原帖链接（Mattermost `/_redirect/pl/...`）；
- 验收操作与后端规则一致：仅 pending 的交付显示接受/驳回，失败任务显示重试；
- 实测：发新任务后 RHS 自动出现并实时更新（`已发送任务提示词` → `工具 write/read/shell` → `已完成`），产物 `hello-live.txt` 可下载，工具明细 4 步；多节点 TodoList DAG 正常渲染依赖图。

**构建/安装（Mattermost v12 要点）**

```powershell
pwsh -File projects/mattermost-plugin/code/build.ps1
python projects/mattermost-plugin/code/install_plugin.py --config .run/im-poc/bridge/config.json `
  --bundle projects/mattermost-plugin/code/dist/com.superagent.mattermost-0.1.0.tar.gz
```

> Mattermost v12 启动时会从 filestore 同步插件并删除本地直接拷贝的安装（日志 `Removing local installation of managed plugin before sync`），所以必须走官方 Plugin API 上传（`install_plugin.py` 已封装：删旧→multipart 上传→enable）。Windows 上打包 tar.gz 需给 `server/dist/plugin-linux-amd64` 写 0755 权限（`pack_bundle.py` 已处理，否则 `fork/exec: permission denied`）。容器重启后插件会从 filestore 自动重装并激活（已实测）。

## 飞书接入（lark-cli 长连接 + CardKit 2.0 任务卡）

本机已有 `lark-cli` 绑定应用 `cli_aa4992b2c4789cc7`（bot ready，能接收 `im.message.receive_v1` 长连接事件）。Bridge 新增 `transport: "lark_cli"`：

- **入站**：后台启动 `lark-cli event consume im.message.receive_v1 --as bot`（和 `card.action.trigger --as bot`），把规范化 NDJSON 事件转成 `InboundMessage` / `ActionEvent`；无需公网回调地址、无需把 App Secret 写入配置。
- **出站**：`lark-cli im +messages-send --as bot --msg-type interactive --content <CardKit 2.0 JSON>`；卡片原地更新通过 `lark-cli api PATCH /open-apis/im/v1/messages/{message_id}`（已实测 update 成功）。
- **卡片**：`providers/feishu.py` 默认输出 **卡片 JSON 2.0（CardKit）**：header 状态色、DAG 节点折叠面板、交付物链接、Checks、`column_set` 按钮（`behaviors: callback/open_url`）；`card_v2: false` 可回退旧版 v1。
- **限制**：一个飞书应用只有一个 bot 身份，当前 Planner/Worker 角色共享同一个机器人（要 Planner/Worker 各自独立 bot 需要建多个飞书应用）；`card.action.trigger` 回调需要在飞书开发者后台订阅后才能消费按钮点击（lark-cli 会给出订阅引导链接）。

实测：
- 已通过 lark-cli 向用户飞书私聊发送 CardKit 2.0 任务追踪卡片，并验证 `PATCH` 原地更新成功。
- Bridge 当前 providers：`mattermost, zulip, feishu`；Feishu 事件消费者已连接（`lark-cli event status` 可见 `im.message.receive_v1` active）。
- 离线单测：`python projects/im-bridge/code/test_im_bridge.py`（12 tests OK）。

**飞书 H5 任务中心（已实现）**

- 静态前端：`projects/feishu-h5/code/web/{index.html,styles.css,app.js}`（零依赖 vanilla SPA），由 Bridge `:8090` 同源提供 `/h5/`；桌面/移动端响应式，适配飞书 WebView。
- 能力：任务/交付物双 Tab；任务列表 + 状态/进度/实时活动；任务详情（DAG SVG 节点图可点击、节点指令/摘要/checks/产物/工具调用明细/实时事件/执行时间线、接受/驳回/重试）；交付物中心（类型筛选/搜索、交付摘要/checks、单文件下载、**下载全部 ZIP**、报告 Markdown 预览、代码文件树+文本预览、**动态交付物渲染器沙箱 iframe 预览**如思维导图）。
- H5 API（`/api/h5/*`）：`tasks`、`tasks/{id}`、`actions`、`deliverables`、`deliverables/{id}`、`deliverables/{id}/bundle.zip`、`artifacts/{id}/download`、`renderers/{type}/{version}/bundle.html`；通过 `X-Panel-Token` / `?token=` 校验（`feishu.panel_token`），产物/渲染器同源代理，浏览器不直连内部服务。
- 飞书卡片按钮：`build_outbound` 在 `origin.platform=="feishu"` 且配置了 `feishu.panel_h5_url` 时，给 Work/Delivery 卡追加「打开任务面板」`open_url` 按钮：`<panel_h5_url>?chat_id=<chat_id>&token=<panel_token>`，**不会指向 Mattermost/旧 WebUI**；H5 读取 `chat_id` 默认显示当前会话任务，并可切换「全部」。
- 配置（`.run/im-poc/bridge/config.json` 的 `feishu` 段，本地不入库）：`panel_h5_url: "http://<LAN-IP>:8090/h5"`、`panel_token: "<随机串>"`。
- 实测（Playwright 浏览器 1280×900）：H5 任务页 18 个任务、多节点 DAG 6 节点/工具 trace 9 步；交付物页 10 个交付物、ZIP 下载可用、动态 renderer iframe 渲染出 9 个节点的思维导图；无 token 调 API 返回 401。截图：`assets/feishu-h5-tasks.png`、`assets/feishu-h5-deliverables.png`。
- 已验证给用户飞书 DM 中的测试卡通过 PATCH 更新出正确的「打开任务面板」按钮（指向 H5）。

飞书侧扩展面调研结论：
- 飞书**没有** Mattermost 那种第三方聊天右侧栏 React 插件 API；最接近的机制是 **飞书卡片/CardKit 2.0**（聊天内原生 UI，适合 DAG 进度、任务追踪、按钮回调，支持流式/PATCH 更新，但不能嵌入任意 JS）。
- 需要完整复杂 UI（如交付物预览/大 DAG）时，用 **飞书网页应用（H5）** 从卡片/工作台打开 WebView；另有**工作台小组件（Block）**（工作台常驻面板）、**云文档小组件/多维表格插件**（文档/Base 内嵌，不适合聊天）和已不推荐的**小程序**。
- 推荐：**聊天内 CardKit 任务卡 + 网页应用/工作台小组件承载深度面板**；不 fork 飞书客户端。

## Mattermost 非侵入配置要点（按钮回调 / 实时刷新）

> 只改 Mattermost 自己的配置文件与 `.env`，不改镜像/源码/数据库 schema。

- **容器访问宿主机 Bridge**：Mattermost 会拦截发往内网/保留地址的卡片回调。`volumes/app/mattermost/config/config.json` 的 `ServiceSettings.AllowedUntrustedInternalConnections` 需加入 `host.docker.internal,192.168.65.254`；否则点按钮会报 `Action integration error.`（日志：`address forbidden ... IP 192.168.65.254 is in a reserved range`）。
- **Mattermost 附件按钮格式**：`props.attachments[].actions[]` 每项必须带 `"type": "button"` 与 `integration.url/context`，否则 mattermost 日志会警告 `invalid action type: must be 'button' or 'select'` / `action must have integration settings`。
- **WebSocket 实时刷新**：`.env` 的 `MM_SERVICESETTINGS_SITEURL` 曾为 `http://localhost:8065`，从 `http://127.0.0.1:8065` 访问时 WebSocket 被 CORS 拒绝（日志 `URL Blocked because of CORS ... origin not allowed`，界面不能实时刷新）。已改 `.env` 为 `http://127.0.0.1:8065`，并在 `config.json` 的 `ServiceSettings.AllowCorsFrom` 加入 `http://127.0.0.1:8065 http://localhost:8065 http://192.168.31.33:8065`（空格分隔；LAN 地址变化时同步改）；执行 `docker compose ... up -d` 重建容器后生效。
- **按钮语义与后端一致**：运行中的 Work 卡不再显示 `接受/驳回/重试`（后端只允许 `pending` 验收态 `accept/reject`、失败态 `retry`）；仅 `acceptance.state=pending` 的 Delivery 卡显示 `接受/驳回`，失败的 Work 卡显示 `重试`；不再附带旧 WebUI 链接（任务详情看 Mattermost 插件 RHS）。已自动刷新历史卡片并清掉旧按钮/旧链接。
- 验证：`POST /api/v4/posts/{post}/actions/{action}` 经 Mattermost → `http://host.docker.internal:8090/webhooks/mattermost/action` → Bridge → orchestrator `/api/actions` 全链路已实测；WebSocket 握手对 127.0.0.1/localhost/LAN 均返回 101。

## 现状缺口（下一步）

- Bridge 当前是 2s 轮询（Mattermost/Zulip REST），下一步可换 Mattermost WebSocket 事件 + 流式更新同一条消息；目前一次任务首条 Work 卡与最终 Delivery 回帖，中间 progress 合并。
- 多 Worker 目前是 IM 身份/persona 层（都路由到 `worker:opencode` runtime）；需要后端为不同 worker AgentDefinition/模型/适配器提供独立执行绑定时，再与 bot 一一映射（catalog 已支持 `ACP_AGENTS_CONFIG` 多适配器定义）。
- 组织目录目前为人工种子 + Bridge 配置；Mattermost Team Edition 免费版无 LDAP/SAML/SCIM，组织自动同步需自建 API/CSV 同步或升级付费版。
- 已实现：Mattermost 消息卡片按钮（Mattermost 附件 `actions` → Bridge `/webhooks/mattermost/action` → orchestrator `/api/actions`，仅 pending Delivery 显示接受/驳回、失败 Work 显示重试）；Mattermost 插件 RHS 面板内嵌 DAG/产物/工具明细/验收操作（见上方「Mattermost 插件」）。旧 WebUI 保留作为对照/专家视图。
- 插件 UI 当前用 2s/2.5s 轮询插件 API 刷新；后续可接入 Mattermost WebSocket 事件/推送降低延迟。
- Zulip 目前用自签名 HTTPS，仅本机 `zulip.local`；作为备选保留，可随时用 `docs/IM-POC.md` 中命令停止。
