# 006 部署

使用本指南安装、配置并运维 dsh-superagent。它涵盖账号、启动检查、升级和故障排查，并建立在[001 领域模型](001-domain.md)至[005 面板](005-panel.md)的基础之上。

## 运行内容

- **一个专用的 DeepSeek Harness profile**，在本指南中称为 `superagent`。请从 Web profile 模板创建它。它加载 bundle 并在 `127.0.0.1` 上提供其面板（Panel）。请将其与你日常工作的 profile 保持分离：插件会更改进程级的 `PATH` 和 git 设置，且其进程需要独立的重启和升级。
- **一个 agent GitHub 账号。** agent 通过仅以该账号登录的 GitHub CLI，以该账号身份发表评论、推送分支并创建拉取请求。
- **可选：** 用于聊天请求的飞书（Feishu）机器人。

插件配置保存状态目录和机器限制。其他一切都通过面板管理：来源（Source）用于仓库和账号，策略（Policy）用于允许列表，执行（Execution）用于工作器目录和命令。

### 权限与隔离

该 bundle 为执行器（Executor）定义了 `dsh-superagent-worker`，为主会话（Session）定义了 `dsh-superagent-router`。它们出现在 DeepSeek Harness 预设列表中，但仅用于 dsh-superagent。请勿为个人会话选择它们，也不要禁用它们的配置行。应用需要它们来创建和恢复其会话。

在 Web UI 中打开一个空白的受管会话可能会选中该 profile 的默认预设。dsh-superagent 会在第一个回合之前恢复其角色专用的预设。

两个预设都以 `danger-full-access` 权限、以操作员的操作系统用户身份运行，并从已订阅的线程（Thread）读取消息。账号包装器默认选择 agent 的凭据；它们并不隔离进程。工作器可以按路径执行程序，并读取操作员的主目录。如需隔离，请使用仅包含 agent 凭据的专用 OS 账号。

## 前置条件

- Node.js 22.19+ 或 24+、pnpm、git 2.32+、Python 3.8+ 以及 tmux
- GitHub CLI（`gh`）2.48 或更高版本。来源的 CLI 字段必须指向 `gh` 或 `lark-cli` 包装器；宿主依赖它们的子命令和输出格式。
- github.com 上的一个仓库；不支持 GitHub Enterprise Server。要为每个工单（Ticket）创建检出，请保留一个本地克隆，prepare 命令可从中添加工作树。如果该仓库使用 Git LFS，请安装 `git-lfs`。
- 为 DeepSeek Harness 配置的模型提供方。除非评估（Eval）或执行设置指定了其他模型，否则 dsh-superagent 使用该 profile 的默认模型。
- 对于飞书：`lark-cli`（已用 1.0.90 测试）以及一个带机器人的飞书或 Lark 应用

## 账号

### Agent GitHub 账号

1. 为 agent 创建一个 GitHub 用户账号，并授予其对仓库的写权限。GitHub App 不能充当 agent，因为 dsh-superagent 会读取该账号的通知。
2. 为其提供仅使用自身凭据的 GitHub CLI：

   ```sh
   mkdir -p ~/.local/bin
   cat > ~/.local/bin/gh-agent <<'EOF'
   #!/bin/sh
   GH_CONFIG_DIR="$HOME/.config/gh-agent" exec gh "$@"
   EOF
   chmod +x ~/.local/bin/gh-agent
   gh-agent auth login
   gh-agent api user --jq .login
   ```

   以 agent 账号登录；最后一条命令会打印其登录名。dsh-superagent 以同样的方式读取该登录名。

### 飞书机器人（可选）

1. 创建一个具备机器人能力的自建应用。授予其接收消息事件、读取和发送聊天消息以及读取聊天成员的权限，然后发布应用版本。
2. 为机器人提供独立的 `lark-cli` 配置，限制为机器人身份，并创建一个包装器：

   ```sh
   LARKSUITE_CLI_CONFIG_DIR="$HOME/.lark-cli-dsh-superagent" lark-cli config init --app-id <cli_…> --app-secret-stdin
   LARKSUITE_CLI_CONFIG_DIR="$HOME/.lark-cli-dsh-superagent" lark-cli config strict-mode bot --global
   cat > ~/.local/bin/lark-bot <<'EOF'
   #!/bin/sh
   export LARKSUITE_CLI_CONFIG_DIR="$HOME/.lark-cli-dsh-superagent"
   exec lark-cli "$@"
   EOF
   chmod +x ~/.local/bin/lark-bot
   ```

   第一条命令从标准输入读取应用密钥。请使用单独的配置目录：`lark-cli` 每个应用 id 只允许一个 profile，而你的个人配置可能已经包含该应用的用户登录。

   宿主会拒绝能以用户身份操作的 CLI。它从机器人配置中读取应用 id、飞书/Lark 品牌以及机器人的 `open_id`。

   两个配置共享应用密钥的密钥链条目。若要仅删除机器人配置，请删除其目录；不要运行 `lark-cli config remove`，那会影响共享密钥。

## 安装

在尚未有 `superagent` profile 的机器上运行以下代码块一次：

```sh
npm install -g @deepseek-ai/dsh@0.2.1-rc.3
git clone <this repository> dsh-superagent && cd dsh-superagent
pnpm install && pnpm build
dsh superagent --from-default-profile web --dump-config > /dev/null
dsh plugin --profile superagent add "link:$PWD"
```

上方固定的版本是公开版本；其他版本必须满足 `package.json` 中的 `engines.dsh`。

第四条命令从 DeepSeek Harness Web 模板创建 `~/.dsh/profiles/superagent`。第五条安装本 bundle。设置 `DSH_HOME` 可将默认的 `~/.dsh` 目录迁移到其他位置。

仅在全新安装时运行创建 profile 的命令。如果该 profile 已存在，该命令会替换它并删除其 `cordis.patch.yml`，包括机器配置。请勿用它升级。

## 机器配置

将 [examples/profile.cordis.patch.yml](../examples/profile.cordis.patch.yml) 复制到 `~/.dsh/profiles/superagent/cordis.patch.yml`，替换该文件，并替换每一个 `<placeholder>`。对于飞书，还要在该文件中启用 `dsh-superagent-feishu` 条目。`webserver` 条目设置面板的端口。

| 键 | 必需 | 含义 |
| --- | --- | --- |
| `stateDir` | 是 | 绝对路径：数据库、锁、`worker-bin` 中的命令 shim、agent 的 git 配置，以及默认情况下 `work` 中的工单目录。升级前请备份 |
| `promptMaxChars`、`admissionContextMaxPages`、`admissionContextTimeoutMs` | 否 | 已保存的提示词配置的最大值，以及一次评估在多少时间内读取多少页线程 |

首次启动后，请在 **设置 → 部署** 或 DeepSeek Harness 插件管理器中编辑机器限制。更改无需重启即可生效。`stateDir` 无法在那里更改。无效值或未知配置键会阻止启动；日志会指出出问题的键。

## 启动与停止

```sh
scripts/dsh-superagent start
scripts/dsh-superagent status
```

`start` 在 tmux 会话 `dsh-superagent` 中运行 `dsh --profile superagent`；对于其他 profile，则在 `dsh-<profile>` 中运行。它最多等待一分钟，直到运行时（runtime）就绪或报告设置需求。首次运行时，它会打印缺失的设置信息。它会拒绝重复实例，包括在此脚本之外启动的实例。

`stop` 和 `restart` 请求优雅关闭，并最多等待五分钟让执行器结束。它们绝不会强制终止进程，也不会触碰其他 tmux 会话。

`status` 打印进程 id、健康状态和设置问题。对于不同的 profile 或端口，请使用 `--profile` 和 `--url`，或设置 `DSH_SUPERAGENT_PROFILE` 和 `DSH_SUPERAGENT_URL`。

`status`、`start` 和 `restart` 以以下四种退出码之一退出：

| 退出码 | 含义 |
| --- | --- |
| 0 | 服务正常运行 |
| 1 | 服务未运行、运行了两个实例、不响应，或其运行时报告错误；重启可能修复 |
| 2 | 服务正在运行，但运行时以外的某个部分（例如某个来源或策略同步 `sync:<source id>`）报告错误；重启无法修复 |
| 3 | 服务正在运行并等待设置；重启无法修复 |

仍在启动中的来源算作正常操作。设置无法检查的飞书机器人也是如此。

`status` 在 `errors` 下返回失败的部分及其详细信息，并在 `setup` 下返回设置需求。`start` 和 `restart` 将这些问题的每一行打印出来；如果服务始终无法启动，它们以 1 退出。只有故意的 `stop` 会暂停自动恢复。

每个 profile 在 `.artifacts/` 下保存日志和控制文件：

- 启动日志：`dsh-superagent-<profile>-<date>-<time>-<pid>.log`，其中 pid 属于该脚本。保留最新的 20 个。
- 控制文件：`control/profiles/<profile>/`，包含停止标记、锁和进程 id。

打开日志中打印的 URL，然后在侧边栏中选择 **Superagent**。

### 每小时检查

在通常使用的 DeepSeek Harness profile 中创建每小时检查，而不是在 `superagent` 中创建。它必须在 agent 服务停止时仍能继续运行。在该 profile 中让一个 agent 使用以下提示词创建每小时计划，并填入检出路径：

```text
Check dsh-superagent: run `scripts/dsh-superagent --profile superagent status` in <checkout>. Exit 0: do nothing and say nothing. Exit 2: do not restart; tell me each part under `errors` with its detail, unless you already told me about the same ones. Exit 3: do not restart; tell me what `setup` says setup needs, unless you already told me. If it reports manually_stopped: true, leave it stopped. Otherwise (exit 1) run `scripts/dsh-superagent --profile superagent --respect-stop restart`, which exits the same way: 0 means it recovered, so say nothing; 2 and 3 are reported as above; if it exits 1 or fails otherwise, read the newest .artifacts/dsh-superagent-superagent-*.log and the Troubleshooting section of docs/006-deployment.md, fix what you can, and tell me what was wrong and what you did.
```

`--respect-stop` 会保留故意的停止。只有 `stop` 写入标记；`start` 清除它。`restart` 不写标记，因此该检查可以恢复一次关闭超时的重启。

## 设置

设置必须成功后，轮询或工作才会开始。概览会列出缺失的需求，并链接到对应设置。更改设置后会重新运行设置。如果你在应用之外修复了某些内容，例如 CLI 认证，请选择 **再次检查**。

1. **来源。** 设置 GitHub 仓库（`owner/name`）和 agent CLI，例如 `/home/me/.local/bin/gh-agent`。请求通常通过 agent 账号的通知到达。新的 Issue 或提及该账号的评论会在下一次轮询时到达；通过编辑现有 Issue 正文添加的提及不会。请改为发布一条新评论。对于飞书，设置机器人 CLI、聊天、每个聊天的接收全部消息或仅接收提及模式，以及是否接收私信。
2. **策略。** 两条示例规则可以编辑或删除。在 **每个来源** 下，添加可以请求工作的 GitHub 账号和飞书用户；在列表中有人员之前，任何请求都无法成为工单。使用飞书时，可以选择一个聊天，在启动时以及点击 **立即同步** 时从其同步列表。
3. **执行。** 目录根和一条 prepare 命令。要为每个工单提供仓库检出：

   ```sh
   git -C /home/me/src/widgets fetch --no-tags "https://github.com/$DSH_SUPERAGENT_GITHUB_REPOSITORY.git" "${DSH_SUPERAGENT_GITHUB_PR_HEAD:-HEAD}:refs/dsh-superagent/$DSH_SUPERAGENT_TICKET" &&
   git -C /home/me/src/widgets worktree add -b "agent/$DSH_SUPERAGENT_NAME" "$DSH_SUPERAGENT_DIR" "refs/dsh-superagent/$DSH_SUPERAGENT_TICKET"
   ```

   将个人 CLI（例如以你自己的账号登录的 CLI）列为被阻止的命令。
4. **提示词。** 设置团队部分：GitHub 披露行、审查机器人、提交作者以及自动合并条件。

### 管理 API

面板使用本地 HTTP API，agent 也可以调用它。`SETUP.md` 用它保存设置，服务脚本用它读取 `GET state`。

将请求发送到 `http://127.0.0.1:<port>/orchestrator/api/`，并带上 `x-orchestrator-request: 1`。主机必须是 `127.0.0.1:<port>` 或 `localhost:<port>`。缺少请求头或带有来自其他站点的 `Origin` 会收到 403。

API 保存具有面板的权限。与通过主会话的工具进行的保存不同，它们可以更改执行环境和设置中的账号字段。

Agent 可以依赖这些路由和字段。`src/app/api.ts` 中的其他路由服务于面板，并随面板变化。

| 请求 | 应答 |
| --- | --- |
| `GET state` | 每个页面读取的内容：`setup`，包含 `problem` 和 `feishuProblem`，各自为 `null` 或带有 `place`、`code`、`values` 和 `detail` 的设置问题，以及设置解决后的 `accounts`；`health`，如下所述每个部分一个条目，带 `state`（`starting`、`ready`、`paused` 或 `error`）、`detail` 和 `at`；`load`，执行器会话 `running`、工单 `queued` 和 `maxWorkers`；`paused`；以及 `masterId` |
| `GET settings` | `blocks`：`policy`、`eval` 和 `executor`，各自带有 `value` 和 `revision`；`sources`：来源实例，各自带有 `id`、`kind`、`installed`、其块的 `value`（`{"enabled": …, "config": {…}}`）和 `revision`、其类型的表单，以及在有设置问题时的 `problem`；`policyVersion`；以及 `environment`，执行环境的 `root` 和 `variables` |
| `GET sources` | 每个来源的状态：`state`（`missing`、`off`、`error`、`setup`、`starting`、`paused` 或 `ready`）、其各部分的 `health`、其设置 `problem`、最近一天的 `stats`、该天它 `filtered` 掉的触发器、该天它 `dropped` 的消息（最新的丢弃在前，每条带有其 `channel`、`preview`、针对某个工单时的 `ticket`（`id` 和 `title`）、存储中有时记录的 `thread`，以及 `dropped.at` 和 `dropped.reason`，为 `channelGone` 或 `channelIgnored`） |
| `PUT settings/<block>`，带 `{"value": …, "revision": n}` | 保存一个块：`saved`、该块的新 `revision`、`policy_changed` 和 `restarting`。`value` 是整个块，与 `GET settings` 持有的内容一致；缺失的键取其默认值 |
| `POST executor/pause`，带 `{"paused": true}` 或 `false` | 暂停或恢复处理：`paused` |
| `POST setup/check` | 通过重启 dsh-superagent 重新运行设置：`restarting: true`。设置没有可修复内容时拒绝 |
| `POST policy-sync/<source id>` | 立即同步该来源的允许列表：`policy`，即保存的来源部分 |
| `GET prompts`、`PUT prompts`，带 `{"config", "baseRevision"}` | 读取提示词配置：`current`（含其 `revision` 和 `config`）、`defaults`、`sections`（团队部分，按会话读取它们的顺序）、`skillName`（团队技能名称的模式）、`builtin`（团队技能不能取用的名称），以及 `skillPrefix`（会话加载技能名称时使用的前缀）。或保存它：返回新的 `revision` |
| `POST tickets/<id>/retry`、`POST tickets/<id>/stop` | 与面板一样重试或停止一个工单 |

健康条目按职责分组：

| 条目 | 报告内容 |
| --- | --- |
| `runtime` | 应用本身 |
| `models` | 等待模型预算重试的会话 |
| `evals` | 最近一小时内不可用且之后没有判定或驳回的评估 |
| `assessment`、`launch`、`delivery`、`relay`、`notice`、`reply` | [003 执行](003-execution.md)中描述的存储工作；delivery 统计等待中的工作，而 reply 涵盖通道（Channel）消息 |
| `worker` | 执行器会话事件处理；在首次失败后出现 |
| `github`、`feishu`、`history` | 来源轮询、事件和历史恢复 |
| `sync:<source id>` | 允许列表同步 |

拒绝响应带有状态码和 `error`（其英文文本）：

- 400：无效值（`issues`，每个带有其 `path`）、账号检查失败（`setup`）、固定拒绝（`code` 和 `values`），或正文不是 JSON 或过大。
- 404：某个对象不存在。
- 409：revision 过期。
- 500：其他一切情况。

各块如下：

- `source:github`、`source:feishu`：`{"enabled": true, "config": {…}}`。GitHub 的 config 有 `repository` 和 `cli`，以及默认关闭的开关 `observeIssues`、`observePulls`、`observeComments` 和 `observeCi`，它们接收仓库中的每个新 Issue、新拉取请求和评论，以及默认分支的 CI；飞书的 config 有 `cli`、`chats`（形如 `[{"chatId": "oc_…", "name": "…", "listen": "mentions"}]`，或 `"all"`）、`directMessages`，以及 `otherChats`（`"none"` 或 `"mentions"`）。
- `policy`：`{"rules": […], "sources": {"github": {"allowed": [{"id": "<login>"}], "bots": [{"id": "dependabot[bot]"}]}, "feishu": {"allowed": [{"id": "ou_…", "name": "…"}], "syncChat": "oc_…", "admission": {"oc_…": {"unlistedAddressed": "explicit"}}}}}`。`bots` 列出其消息可以成为推断候选的机器人。`admission` 行以聊天 id 为键；对飞书使用 `other` 或 `direct`，对 GitHub 使用 `issues`、`pulls`、`comments` 或 `ci`；未设置的单元格取其默认值（见[002 授权](002-authorization.md)）。
- `eval`：`mode`、`timeoutSeconds` 和 `model`。
- `executor`：`model`、`maxWorkers`、`directory`、`prepare` 和 `blockedCommands`。处理暂停是一个独立设置 `paused`，由 `POST executor/pause` 设置。

更改仓库或 CLI 会先运行相应的设置检查。检查失败会返回 400，详细信息在 `setup` 中。成功的账号更改，或在设置待处理期间的任何保存，都会返回 `restarting: true`。应用重启期间 API 暂时不可用。

```sh
api=http://127.0.0.1:3082/orchestrator/api
rev=$(curl -s -H 'x-orchestrator-request: 1' $api/settings | jq '.sources[] | select(.id == "github") | .revision')
curl -s -X PUT -H 'x-orchestrator-request: 1' -H 'content-type: application/json' $api/settings/source:github \
  -d "{\"value\": {\"enabled\": true, \"config\": {\"repository\": \"acme/widgets\", \"cli\": \"$HOME/.local/bin/gh-agent\"}}, \"revision\": $rev}"
```

## 设置检查

设置使用 DeepSeek Harness 子进程服务，与 worker shell 一样。它会移除名称包含 KEY、PASSWORD、SECRET 或 TOKEN 的环境变量。

设置会验证 GitHub 仓库和 agent 的推送权限，写入 worker 环境，并检查 git 对 github.com 仅使用 agent 凭据。飞书设置失败只会禁用飞书来源。

设置写入的进程环境：

- `<stateDir>/worker-bin` 中的**命令 shim**，位于 `PATH` 最前：`gh` 运行 agent 的 CLI；`lark-cli` 运行机器人的 CLI；被阻止的命令会失败。shim 在运行其目标之前会从 `PATH` 中移除自身目录。
- `<stateDir>/worker-gitconfig` 中的 **git 配置**：替换操作员的全局和系统 git 配置。它选择 agent CLI 作为 github.com 的凭据辅助程序，将 GitHub SSH 地址重写为 HTTPS，并定义 Git LFS 过滤器。HTTP 代理等个人 git 设置不会生效。这里不设置提交身份，git 永不提示输入凭据，且 `GH_TOKEN` 和 `GITHUB_TOKEN` 会被移除。

`worker-bin` 或 `worker-gitconfig` 中不是由 dsh-superagent 写入的文件会阻止设置。工单目录位于某个 git 仓库内，而该仓库自身的配置会添加凭据时，该工单会失败。

## 试用

从一个已获允许的 GitHub 账号打开一个 Issue，或发布包含 `@<agent login> <request>` 的评论。在一个轮询间隔内（默认一分钟），概览应显示一个工单。agent 会确认请求，在其自己的会话和目录中工作，并在原对话中交付。对于飞书，请在已配置的聊天中提及机器人。

## 升级

1. 等待没有执行器正处于回合中间。
2. 备份 `<stateDir>/orchestrator.sqlite`。
3. 运行 `git pull && pnpm install && pnpm build`。
4. 运行 `scripts/dsh-superagent restart` 并检查其状态。

重启会结束正在运行的分派（Assignment），并以恢复说明启动替代项。团队文本和被覆盖的提示词部分会保留；未被覆盖的部分遵循新的默认值。升级后请检查标记为 **默认值已更新** 的部分。

由较新版本迁移的数据库无法被较旧版本打开。因此回滚需要升级前的备份。升级 DeepSeek Harness 本身后，请重启正在运行的实例，以便面板加载匹配的产物。

### Agent 预设

worker 和 router 预设会在 5 秒后将 shell 命令移到后台。会话没有其预设便无法加载。当这些会话仍在使用时，请保留 `cordis.patch.yml` 中的 `dsh-superagent-worker` 和 `dsh-superagent-router` 行；否则恢复会失败并报 `agent-preset/not-found`。

## 故障排查

设置问题会以面板的语言显示在概览上并附带修复链接；日志和 API 显示下方的英文文本。

| 症状 | 原因与修复 |
| --- | --- |
| `The agent GitHub CLI is not set.` | 在 GitHub 卡片上设置 agent 的 CLI |
| `The agent GitHub CLI was not found.` | 设置包装器的绝对路径，或 `PATH` 上的命令名 |
| `The agent GitHub CLI cannot read its account` | 用 `auth login` 登录该包装器 |
| `@… cannot read …` 或 `@… cannot push to …` | 授予 agent 账号对仓库的写权限 |
| `The GitHub Source names no repository.` | 在 GitHub 卡片上设置仓库，格式为 `owner/name` |
| 工单失败并报 `The prepare command failed: …` | 输出指出了原因，例如克隆路径错误；修复命令后重试该工单 |
| `git does not read the github.com credential configuration dsh-superagent writes` | 安装 git 2.32 或更高版本 |
| 工单失败并报 `The git configuration of the repository in … sets …` | 从克隆的 `.git/config` 中移除所指的凭据或 `http.*.extraheader` 设置 |
| `… was not written by dsh-superagent` | 将所指文件移出 `<stateDir>/worker-bin` 或 `<stateDir>/worker-gitconfig`，或选择另一个 `stateDir` |
| `The bot lark-cli allows user identities` | 将飞书来源指向仅限机器人的配置，如上方飞书机器人所述 |
| `The bot lark-cli does not work.` 或 `The bot identity of app … is …` | 检查配置的应用 id 和密钥 |
| `The Feishu bot is not a member of the chat.` | 在聊天的设置中将机器人加入聊天；下一次尝试会成功 |
| `status` 以 2 退出 | 某个部分报告错误，重启无法修复：`errors` 列出每个部分（与《管理 API》中所列一致）及其详细信息；每个部分恢复正常后会清除自己的条目 |
| `status` 以 3 退出 | 设置正在等待：`setup` 说明缺失内容，概览链接到可修复它的设置 |
| `status` 以 1 退出 | 服务未运行、运行了两个实例、不响应，或其运行时报告错误；输出和最新日志会指出是哪一种 |
| `… timed out after 90 s`、`… was stopped by …`、`… exited with code …` 或 `… could not run: …` | CLI 失败且未打印原因；以操作员用户身份手动运行所指程序以查看其自身消息 |
| 面板显示 dsh-superagent 无响应 | 它正在重启，或因配置而未能启动；DeepSeek Harness 日志会指出原因 |
| `dsh-superagent configuration has keys it does not use`（日志） | 移除所指的键；消息会说明每个值现在所在的位置 |
| 日志说插件与正在运行的 dsh 不兼容 | 安装 `engines.dsh` 范围内的 DeepSeek Harness 版本 |
| 升级 DeepSeek Harness 后面板显示 "Failed to load plugins" | 重启正在运行的实例 |
| 提及后没有任何反应 | 检查作者是否在来源的允许列表中、来源是否已开启、处理是否未暂停。在 GitHub 上，通过编辑 Issue 正文添加的提及不会被接收；请在评论中提及 agent |
