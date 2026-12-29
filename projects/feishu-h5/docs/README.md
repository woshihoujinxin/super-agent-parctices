# feishu-h5

飞书 H5 任务中心（Super Agent Feishu H5 Task Center）：零依赖 vanilla JS SPA，由 IM Bridge 在 `:8090` 同源提供 `/h5/`，适合飞书 WebView / 移动端 / 桌面浏览器访问。

- 代码：`projects/feishu-h5/code/web/`（`index.html`、`styles.css`、`app.js`）
- 部署/运行：由 `projects/im-bridge/code/im_bridge.py` 直接在 `:8090` 提供；H5 API 为 `/api/h5/*`，通过 `X-Panel-Token` / `?token=` 校验（`feishu.panel_token`）
- 配置：Bridge 配置 `feishu.panel_h5_url` 指向 `<LAN-IP>:8090/h5`，飞书 Work/Delivery 卡片自动生成「打开任务面板」按钮

## 功能

- 任务 / 交付物双 Tab，每 2 秒自动刷新；
- 任务列表 + 状态/进度/实时活动；任务详情：DAG SVG、节点指令/摘要/checks/产物/工具调用明细/实时事件/执行时间线、接受/驳回/重试；
- 交付物中心：类型筛选与搜索、Checks、单文件下载、**下载全部 ZIP**、Markdown 报告预览、代码文件树/文本预览、动态 renderer 沙箱 iframe 预览；
- 节点详情新增「模型思考过程」折叠区（`details.thought-det`，展示 `live.acp.thought_text` / `output.thought_text`；仅有思考流且非空时显示）；
- `<details>` 折叠区展开状态跨轮询保留（含思考过程）；API 鉴权失败时提示从飞书任务卡重新打开；
- 卡片链接只指向飞书 H5 面板，不指向 Mattermost / 旧 WebUI。
- 视觉 token 与 WebUI 统一（主色 `#3370ff`、正文 `#1f2329`、次级 `#646a73`、边框 `#e4e7ec`、底色 `#f5f6f7`、圆角/语义色），见 [../../../docs/versions/1.0/UI-DESIGN.md](../../../docs/versions/1.0/UI-DESIGN.md)；参考素材在 [references/](../../../references/feishu-h5/README.md)。

## 截图

![H5 任务中心](../../../docs/versions/1.0/assets/feishu-h5-tasks.png)

![H5 交付物](../../../docs/versions/1.0/assets/feishu-h5-deliverables.png)

## 本地验证

```powershell
node --check projects/feishu-h5/code/web/app.js
python projects/im-bridge/code/test_im_bridge.py
```

启动 Bridge 后访问：

```text
http://<LAN-IP>:8090/h5?chat_id=<feishu_chat_id>&token=<panel_token>
```
