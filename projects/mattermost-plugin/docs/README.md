# Super Agent Tasks — Mattermost 插件（嵌入式 UI）

基于 **Mattermost 官方插件机制** 实现的任务面板：在 Mattermost 内直接查看任务 DAG 执行过程、节点状态、产物下载、工具调用明细、交付 checks 与验收操作。**不再跳转旧 WebUI 地址**；任务数据仍以 Super Agent 为唯一事实源，Mattermost 只存消息与插件 UI。

![Mattermost 插件任务面板](../../../docs/versions/1.0/assets/mattermost-plugin.png)

![Mattermost 插件 DAG 视图](../../../docs/versions/1.0/assets/mattermost-plugin-dag.png)

## 架构（非侵入）

```text
Mattermost Web/Desktop 浏览器
  └─ 插件 Webapp (webapp/dist/main.js，使用宿主的 window.React)
       ├─ Channel 顶部右侧 App Bar 图标（registerChannelHeaderButtonAction）
       ├─ 频道菜单「Super Agent 任务」（registerChannelHeaderMenuAction）
       └─ 右侧栏 RHS 面板（registerRightHandSidebarComponent）
            │ 同源 fetch（Mattermost 会话 + CSRF）
            ▼
Mattermost Server 内的插件进程（Go，server/dist/plugin-linux-amd64）
  /plugins/com.superagent.mattermost/api/v1/*
    ├─ GET  /roots                          → Bridge /api/integration/roots
    ├─ GET  /roots/{id}                     → Bridge /api/integration/roots/{id}
    ├─ POST /actions                        → Bridge /api/integration/actions → orchestrator /api/actions
    ├─ GET  /artifacts/{id}/download        → Bridge /api/integration/artifacts/{id}/download → artifact-service
    └─ GET  /health
            │ HTTP（X-SuperAgent-Token）
            ▼
IM Bridge :8090（host.docker.internal:8090）
  └─ orchestrator /api/runtime、/api/roots/{id}、/api/roots/{id}/history、/api/actions
       └─ artifact-service :8084
```

- **不改 Mattermost 镜像/源码/数据库 schema**：只用官方 Plugin API（Webapp registry + server plugin `ServeHTTP`）。
- **不改 Super Agent 业务逻辑**：只给 Bridge 新增只读/动作 Integration API；插件服务端做代理，浏览器不直接访问内部端口。
- **数据不双写**：DAG、节点、工具 trace、产物仍在 orchestrator / gateway / artifact-service；Mattermost 插件通过 Bridge 实时读取。
- **消息卡片保留**：Bridge 的 Work / Delivery 附件卡片继续作为通知与移动端降级；完整细粒度交互在插件 RHS 内。

## 功能

- **任务列表**：当前频道 / 全部任务切换，显示状态、工单号、来源（频道/私聊/发起人）、完成进度、实时活动，2.5s 自动刷新。
- **任务详情（2s 自动刷新）**：
  - 状态、验收策略/状态、发起人、耗时、root id、原帖链接（Mattermost `/_redirect/pl/...`）。
  - **交付汇总**：summary、checks（通过/失败/明细）、交付物下载（同源代理，点击直接下载到浏览器）。
  - **DAG 执行图**：基于 `deps` 自动分层/布局的 SVG 图，带依赖箭头、状态颜色、attempt，点击节点切换详情；多节点并行/串行均可显示。
  - **节点详情**：指令（折叠）、结果摘要、checks、产物、错误信息、工具调用明细（trace：工具名、summary、成功/失败、耗时）与实时事件时间线、executor/session 信息。
  - **验收操作**：仅当 `acceptance_state=pending` 显示 `接受/驳回`，失败任务显示 `重试`；操作经插件服务端 → Bridge → orchestrator，并以 Mattermost 用户名记录验收人。
  - **执行时间线**：orchestrator `/history` 事件（root/node/acceptance 等）。
- **深链入口**：
  - Mattermost v12 的 Channel Header 插件按钮渲染在右侧 **App Bar**（蓝底节点图标）。
  - 频道名下拉菜单中也有「**Super Agent 任务**」入口。

## 目录

> 子项目遵循 `projects/<subproject>/{docs,references,code,artifacts}` 约定；Mattermost 插件规范要求的 `plugin.json`、`server/`、`webapp/` 放在 `code/` 下。

| 路径（相对 `code/`） | 说明 |
|---|---|
| `plugin.json` | 插件清单（id `com.superagent.mattermost`，min_server_version 12.0.0，server executable + webapp bundle + 设置项） |
| `server/main.go` | Go 插件服务端：认证校验、代理 Bridge Integration API、动作透传、产物流式下载 |
| `server/go.mod` / `go.sum` | 依赖 `github.com/mattermost/mattermost/server/public v0.6.1` |
| `webapp/src/index.js` | Webapp 插件源码（纯 JS，`window.React.createElement`，零构建依赖） |
| `webapp/dist/main.js` | 构建产物（由 `build.ps1` 从 src 复制并 `node --check` 语法检查） |
| `assets/icon.svg` | 插件图标 |
| `build.ps1` | 交叉编译 Linux amd64 插件二进制 → 组包 `dist/com.superagent.mattermost/` → 生成 tar.gz |
| `pack_bundle.py` | 打包 tar.gz 并显式写入 POSIX 权限（Windows 上 server 可执行文件必须 0755，否则 Mattermost `fork/exec: permission denied`） |
| `install_plugin.py` | 通过官方 Plugin API 上传 + 启用（Mattermost v12 要求从 filestore 安装） |
| `dist/` | 构建产物（tar.gz 与解包目录，不入库） |

子项目其它目录：`docs/`（本文档）、`references/`（调研资料）、`artifacts/`（运行产物，不入库）。

## 构建与安装

前置：Go（本机用 `GOTOOLCHAIN=go1.27.5` 下载对应工具链）、Node 24、Python 3。

```powershell
# 1) 构建 tar.gz
pwsh -File projects/mattermost-plugin/code/build.ps1

# 2) 确保 Mattermost 开启插件上传（一次性，配置位于 .run/im-poc/mattermost/volumes/app/mattermost/config/config.json）
#    PluginSettings.EnableUploads = true, RequirePluginSignature = false，然后重启容器
#    docker restart mattermost-mattermost-1

# 3) 上传并启用（删除旧版本→上传→enable）
python projects/mattermost-plugin/code/install_plugin.py `
  --config .run/im-poc/bridge/config.json `
  --bundle projects/mattermost-plugin/code/dist/com.superagent.mattermost-0.1.0.tar.gz
```

> **Mattermost v12 注意**：v12 启动时会执行 `syncPlugins()`：本地直接拷进 `plugins/` 目录的插件会在同步时被删除（"Removing local installation of managed plugin before sync"），只保留从 filestore 同步的插件。因此必须用官方 `POST /api/v4/plugins` 上传（`install_plugin.py` 已封装），不能只 `Copy-Item` 到插件目录。

### 插件设置（System Console → Plugins → Super Agent Tasks，或 config.json）

`PluginSettings.Plugins["com.superagent.mattermost"]`：

```json
{
  "BridgeURL": "http://host.docker.internal:8090",
  "IntegrationToken": "<与 Bridge 配置 integration.token 一致>"
}
```

Bridge 侧 `.run/im-poc/bridge/config.json`（本地，不入库）：

```json
{
  "artifact_service_url": "http://127.0.0.1:8084",
  "integration": {"token": "<随机 token>"}
}
```

- Bridge 的 Integration API 校验 `X-SuperAgent-Token`；token 为空时允许匿名（仅建议纯本机调试）。
- 修改插件配置后可在 Mattermost System Console 保存（触发 `OnConfigurationChange`）；修改 Bridge token 后重启 Bridge。

## 插件服务端 API

Mattermost 会把 `/plugins/com.superagent.mattermost/*` 转发到插件 `ServeHTTP`；除 `health` 外都要求已登录的 Mattermost 会话（`Mattermost-User-ID`，由 Mattermost 注入）。POST 需要浏览器带 `X-CSRF-Token`。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/health` | 返回 `{ok, bridge}` |
| GET | `/api/v1/roots` | 任务摘要列表（含 origin 映射：channel_id/thread_root_id/channel_name） |
| GET | `/api/v1/roots/{id}` | 任务详情：runtime root（含 live/trace/executing）+ history + origin |
| POST | `/api/v1/actions` | `{root_id, action: accept\|reject\|retry\|cancel, text?}`；服务端注入 `user_id=mm:<userID>`、`user_name=<username>` |
| GET | `/api/v1/artifacts/{id}/download` | 同源代理下载 artifact-service 产物 |

## 已验证

- 插件激活后 webapp 自动加载 `com.superagent.mattermost_..._bundle.js`；RHS 正常渲染（见截图）。
- 多节点 DAG（TodoList 6 节点）渲染依赖箭头，点击节点切换详情。
- 实时刷新实测：在 Mattermost 发 `@planner 创建 hello-live.txt ...` 后，RHS 自动出现新任务并依次展示 `已发送任务提示词` → `工具 write 执行完成` → `调用工具 read` → `工具 shell 执行完成` → `已完成`，最终产物 `hello-live.txt` 可下载，工具调用明细 4 步。
- 浏览器会话内同源 artifact fetch 返回 200 且内容正确；插件动作接口经 Mattermost → 插件服务端 → Bridge → orchestrator 返回 400 业务错误（`任务当前不在待验收状态`）并被 UI 正常展示。
- Mattermost 容器重启后从 filestore 自动重装/激活插件，配置与接口保持可用。
- Bridge 离线单测：`python projects/im-bridge/code/test_im_bridge.py`（10 tests OK，含 integration token/action/origin 映射）。

## 已知边界/下一步

- Mattermost 移动端不加载 webapp 插件组件；移动端仍看 Bridge 的消息卡片/链接，RHS 面板仅 Web/Desktop。
- 当前插件 UI 通过 2s/2.5s 轮询插件 API 刷新；后续可接 Mattermost WebSocket 事件（或插件服务端推送自定义 WebSocket 事件）进一步降低延迟。
- 列表默认按「当前频道」过滤（通过 Bridge 会话 origin 映射），跨频道历史任务在「全部任务」查看；更细的权限（按频道成员/角色控制可见性）尚未启用。
- 插件更新：改 `version` 后重新构建上传（`install_plugin.py` 也会先删旧版再上传同版本以便本地迭代）。
