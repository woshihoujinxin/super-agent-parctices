# im-bridge（provider-agnostic POC）

把多种 IM 接入 Super Agent 的独立 Bridge：**不修改 IM 镜像/数据库，也不改 Super Agent 业务逻辑**，只做事件/消息双向适配。

```
IM 平台 (Mattermost / Zulip / 飞书 / 企业微信 ...)
   │  polling 或 webhook 事件（@提及 / DM / 按钮回调）
   ▼
providers/<platform>.py   → 统一成 InboundMessage / ActionEvent
   ▼
bridge_core.py  ── TaskSync ──→ im-service 会话 + orchestrator /api/triggers | /api/actions
   │                              │
   │                              ▼
   │                        im-service agent 消息 / Work 卡 / Delivery 卡
   ▼
providers render TaskCard（DAG 节点/产物/部署/checks/按钮）→ 发回原 channel/thread/DM
```

## 文件

| 文件 | 职责 |
|---|---|
| `models.py` | Provider 无关模型：`TaskCard`、`OutboundMessage`、`InboundMessage`、`ActionEvent`、`WebhookResponse`、`ChatProvider` 基类与 `ProviderCapabilities` |
| `bridge_core.py` | 核心：事件循环、IM 线程/DM ↔ im-service 会话映射、触发/orchestrator 回帖同步、卡片渲染、按钮动作（accept/reject/retry）、Webhook HTTP server |
| `providers/mattermost.py` | Mattermost：频道 + 1:1 DM 轮询、附件/卡片（`props.attachments` + 按钮回调）、post 原地 PATCH 更新 |
| `providers/zulip.py` | Zulip：streams 轮询、topic 回帖、Markdown 卡片（无按钮） |
| `providers/feishu.py` | 飞书/Lark：事件 webhook（`im.message.receive_v1` + URL challenge）、@ mention 映射、**卡片 JSON 2.0（CardKit）**（header/DAG 折叠面板/交付物/Checks/buttons，`card_v2` 默认 true，可回退 v1）、`card.action.trigger` 嵌套回调、app API 或 custom bot webhook 发送 |
| `providers/feishu_cli.py` | 飞书 `lark-cli` transport（`transport: "lark_cli"`）：长连接消费 `im.message.receive_v1` / `card.action.trigger`，通过 `lark-cli im +messages-send` 发卡片、`lark-cli api PATCH /open-apis/im/v1/messages/{id}` 原地更新；无需公网回调地址/App Secret（当前 POC 已启用） |
| `providers/wechat_work.py` | 企业微信（WeCom）：应用回调 XML webhook（text + 可选 `cryptography` AES 解密）、应用消息 `message/send` 或群机器人 webhook 的 Markdown 卡片、产物链接 |
| `test_im_bridge.py` | 离线单测（Feishu 事件/卡片/action、WeCom XML/卡片、Mattermost 卡片、TaskCard 产物/按钮/DM 路由） |
| `im_bridge.py` | CLI 入口：`python projects/im-bridge/code/im_bridge.py --config ...` |
| `deliverables.py` / `renderer_enablement.py` | 交付物分类、动态渲染器注册表（filesystem POC）、ZIP 打包、Agent 生成 renderer 包（extractor.py + 沙箱 renderer） |
| `h5/index.html` + `styles.css` + `app.js` | 飞书 H5 任务中心（任务/DAG/工具明细/交付物/ZIP/动态 renderer 预览），Bridge `:8090` 同源提供 `/h5/`，API 走 `/api/h5/*` + `X-Panel-Token` |
| `create_mattermost_bot.py` | 一键创建 Mattermost Agent bot（官方 Bot API）并注册进 Bridge 配置（加 team/channel、写入 token/keywords） |

## 能力抽象（`ProviderCapabilities`）

| 能力 | Mattermost | Zulip | 飞书 | 企业微信 |
|---|---:|---:|---:|---:|
| 消息卡片（TaskCard） | ✅ attachments | ✅ Markdown | ✅ interactive card | ✅ markdown（template_card 可扩展） |
| 交互按钮/回调 | ✅ attachment actions | ❌（降级链接） | ✅ card action callback | ❌（降级链接/指令） |
| 原地更新同一条卡片 | ✅ PATCH post | ❌ | ✅ app API（best effort） | ❌ |
| 线程/话题 | ✅ thread (`root_id`) | ✅ topic | ✅ thread/reply | ❌ 1:1/群应用消息 |
| 轮询入站 | ✅ channels + bot DMs | ✅ streams | ❌（webhook） | ❌（webhook） |
| Webhook 入站/回调 | ✅ 按钮回调 | — | ✅ 事件 + 卡片 action | ✅ 应用回调 |
| 交付物 | ✅ 卡片下载链接 | ✅ 链接 | ✅ 卡片链接（app 文件上传可扩） | ✅ 卡片链接 |
| 多人/ DM | ✅ | ✅ | ✅ p2p / group | ✅ 1:1（应用消息） |

说明：

- **微信个人号没有官方 bot/收发消息 API**，本 Bridge 的企业微信 provider 是合规的 **企业微信（WeCom）** 集成；如果必须接个人微信，需要第三方 hook（如 Wechaty）作为新的 provider 适配，但存在账号/合规风险，不在本 POC 内。
- 飞书事件/卡片回调与 WeCom 回调需要公网或局域网可达的回调地址；本机 POC 可把 webhook server 绑 `0.0.0.0:8090`，并用 `http://host.docker.internal:8090/webhooks/<provider>/<event|action>`（Mattermost 容器可达宿主机）。飞书 `encrypt_key` AES 加密事件与 WeCom 加密回调需要安装可选 `cryptography` 包并配置密钥；纯标准库模式支持未加密 webhook / URL verification / 明文 XML。
- 产物默认以 artifact-service 的下载链接放进卡片（“交付物获取”）；如需把文件本体上传到 IM（Mattermost files / 飞书文件 / 企微素材），可作为 provider 能力扩展。

## 配置结构

`.run/im-poc/bridge/config.json`（本地实际运行配置，不入库）示例：

```json
{
  "orchestrator_url": "http://127.0.0.1:8082",
  "im_service_url": "http://127.0.0.1:8081",
  "state_path": ".run/im-poc/bridge/state.json",
  "webhook": {"bind": "0.0.0.0", "port": 8090},
  "mattermost": {
    "enabled": true,
    "base_url": "http://127.0.0.1:8065",
    "admin_token": "...",
    "callback_base_url": "http://host.docker.internal:8090",
    "channels": {"dev-collab": "channel_id", "ops": "...", "product": "..."},
    "bots": {
      "planner": {"user_id": "...", "username": "planner", "token": "...", "role": "planner"},
      "worker": {"user_id": "...", "username": "worker", "token": "...", "role": "worker"},
      "worker-backend": {"...": "..."},
      "worker-ops": {"user_id": "...", "username": "ops-analyst", "token": "...", "role": "worker"}
    }
  },
  "zulip": {"enabled": true, "...": "同旧配置"},
  "feishu": {
    "enabled": false,
    "verification_token": "<飞书事件订阅 Verification Token>",
    "webhook_url": "https://open.feishu.cn/open-apis/bot/v2/hook/<custom-bot-token>",
    "app_id": "<可选，用应用 API 发卡/回帖>",
    "app_secret": "<可选>",
    "default_chat_id": "oc_xxx",
    "callback_base_url": "http://host.docker.internal:8090",
    "bots": {
      "planner": {"name": "Planner 规划师", "open_id": "ou_xxx", "role": "planner"},
      "worker-backend": {"name": "Backend Worker 后端工程师", "open_id": "ou_yyy", "role": "worker"}
    }
  },
  "wechat_work": {
    "enabled": false,
    "corp_id": "<企业微信 corpid>",
    "agent_id": "<自建应用 agentid>",
    "corp_secret": "<应用 secret>",
    "token": "<回调 Token>",
    "encoding_aes_key": "<回调 EncodingAESKey>",
    "webhook_key": "<可选，群机器人 key>",
    "callback_base_url": "http://host.docker.internal:8090",
    "bots": {
      "planner": {"name": "Planner 规划师", "role": "planner"},
      "worker-ops": {"name": "Ops Analyst 运维分析", "role": "worker"}
    }
  }
}
```

## 使用与测试

```powershell
# 启动（Mattermost/Zulip 轮询 + 可选 Feishu/WeCom webhook server）
python projects/im-bridge/code/im_bridge.py --config .run/im-poc/bridge/config.json

# 离线单测
python projects/im-bridge/code/test_im_bridge.py
```

当前运行状态：Mattermost 主接入已跑通（频道 @ 提及 + 1:1 DM + 任务/交付回帖 + Work 卡原地更新）；飞书/企业微信 provider 已实现并通过离线单测，填入 App 凭据/回调地址并置 `enabled: true` 即可启用（尚未用真实租户联调）。

## 新增一个 Agent（Mattermost 个人身份）

Mattermost 里的每个 Agent 是一个官方 **Bot account** + Bridge 配置里的一条 persona 记录：

```powershell
python projects/im-bridge/code/create_mattermost_bot.py `
  --config .run/im-poc/bridge/config.json `
  --key worker-docs `
  --username docs-writer `
  --display-name "Docs Worker 文档工程师" `
  --description "Worker Agent（文档）：文档撰写、README 与规范整理" `
  --keywords "文档|docs|readme|写作|规范"
```

脚本会：调用 Mattermost 官方 API `POST /api/v4/bots` 创建 bot（拿到 user_id/token）→ 加入 team 与频道 → 写入 `.run/im-poc/bridge/config.json` 的 `mattermost.bots["worker-docs"]`。然后**重启 Bridge 进程**即可。

- 在 Mattermost 里 `@docs-writer` 或私聊它即可路由到该 persona；
- 不 `@` 时，消息命中 `keywords` 正则也会自动分给它的交付卡（显式 @ 优先）；
- **当前后端只有 `worker:opencode` 一个 Worker AgentDefinition**，新 bot 的交付仍由该 runtime 执行，bot 只是 IM 身份/persona；如需不同模型/适配器/人设真正执行，见 `../../../docs/versions/1.0/SYSTEM-DESIGN.md` 的 `ACP_AGENTS_CONFIG`（后端 AgentDefinition 层）。
- 删除/停用：Mattermost System Console → Integrations → Bot Accounts 停用/删除，并从 config.json 的 `bots` 移除该 key 后重启 Bridge。

## Integration API（给 Mattermost 插件/其他 UI 用）

Bridge 在同一个 HTTP server（默认 `0.0.0.0:8090`）暴露只读/动作 Integration API，由 Mattermost 插件服务端调用；配置 `integration.token` 后所有请求必须带 `X-SuperAgent-Token`，`artifact_service_url` 默认 `http://127.0.0.1:8084`：

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/integration/health` | 健康检查 |
| GET | `/api/integration/roots` | 任务摘要列表（orchestrator `/api/runtime` + 会话 origin 映射，供频道过滤） |
| GET | `/api/integration/roots/{id}` | 任务详情：runtime root（live/trace/executing）+ `/history` + origin |
| POST | `/api/integration/actions` | `{root_id, action, text?, user_id?, user_name?}` → orchestrator `/api/actions`；失败时透传状态和 `{ok:false,error}` |
| GET | `/api/integration/artifacts/{id}/download` | 代理 artifact-service 下载（校验 id） |

对应插件与使用说明见 `projects/mattermost-plugin/docs/README.md`。

## Mattermost 按钮/实时刷新配置（避免 `Action integration error`）

官方 Mattermost（Docker）侧只需配置，不改镜像：

- `config.json` → `ServiceSettings.AllowedUntrustedInternalConnections`: `host.docker.internal,192.168.65.254`（允许容器回调宿主机 `:8090`；否则日志报 `address forbidden ... IP 192.168.65.254 is in a reserved range`）。
- `config.json` → `ServiceSettings.AllowCorsFrom`: `http://127.0.0.1:8065 http://localhost:8065 http://192.168.31.33:8065`（WebSocket 实时刷新的允许 origin，按实际访问地址调整）。
- `.env` → `MM_SERVICESETTINGS_SITEURL=http://127.0.0.1:8065`（环境变量优先级高于 config.json；改完 `docker compose ... up -d` 重建容器）。
- 卡片 action 必须是 `"type": "button"` 且含 `integration.url/context`；Bridge 只有在 Delivery `acceptance.state=pending` 时才显示 `接受/驳回`，失败 Work 卡才显示 `重试`；任务详情/产物/工具调用由 Mattermost 插件 RHS 面板提供，消息卡片不再附带旧 WebUI 链接。


## 多 Agent 指令与 ACP 会话复用

- `/agents`：列出 orchestrator 已注册的 ACP Agent（opencode / dsh / codex / pi / zcode / workbuddy / claudecode）。
- 自然语言（不用斜杠命令）：`用 dsh 帮我创建文件 a.txt`、`让 codex 看看项目`（仅本次任务固定该 Agent）；`接下来都用 pi`、`换成 claudecode 吧`（当前会话默认 Agent 粘性切换）；`恢复默认`（回到平台默认）。
- `/agent <id> <任务>`：旧命令兼容；本次任务固定由指定 agent 执行（planner 与全部节点都走该 agent）。
- `/agent <id>`：把当前 IM 会话的默认 agent 设为 `<id>`，后续消息自动带上。
- `/agent auto`：恢复平台默认 agent。
- ACP 会话：`acp-bridge` 支持 `session/list`（`GET /api/acp/sessions`）、`session/resume`、`session/load`；gateway 的 planner 按会话工作区自动续接自己的 ACP 会话，worker 重试时按 `.superagent/sessions.json` 续接同一节点会话。
- 适配器注册示例：`scripts/examples/agents.json`（Bridge）与 `scripts/examples/orchestrator-agents.json`（Orchestrator）。
- dsh 通过 `projects/acp-bridge/code/adapters/dsh-acp.mjs` 注入本地 CCR/CUS 配置；pi 通过 `pi-acp.mjs` 使用隔离 `PI_CODING_AGENT_DIR` 走 CCR；zcode 通过 `zcode-acp.mjs`（参考 ks-clawmate zcode-acp）适配 ZCode CLI 的 headless `zcode -p/-c` 并读取其本地 session DB 做 session/list/resume；workbuddy 用 `codebuddy --acp --model custom-local:zhipu-anthropic/glm-5.3-flash`（`~/.codebuddy/models.json` 自定义 CCR 模型）；claudecode 用 `claude-agent-acp`（`@agentclientprotocol/claude-agent-acp`，复用 `~/.claude/settings.json`）。
- 原 `trae` 已移除（TRAE CLI 需要企业版/Lite/Pro/Pro+/Ultra 会员资格且本机无登录态），由 `claudecode` 替代；`kode` 已移除。
- H5 任务节点详情新增「模型思考过程」折叠区：展示 gateway/bridge 透传的 `thought_text`，支持展开/收起，2 秒轮询保留展开状态。
- 多模态（2026-12-28）：飞书 `image`/`file`/`post` 消息通过 `lark-cli im +messages-resources-download` 下载到 `.run/im-poc/bridge/uploads/<message_id>/`（单文件上限 20MB、单条消息最多 4 个），随 `AgentTrigger.attachments` 发送；群聊 @ 唤醒且当前消息无附件时，会从最近历史带上前 1–2 个图片/文件。`feishu.panel_h5_url` 配置配合 `feishu.panel_h5_auto=true` 会自动替换为当前 LAN IP（修复 WLAN IP 变化导致卡片/H5 链接超时）。
