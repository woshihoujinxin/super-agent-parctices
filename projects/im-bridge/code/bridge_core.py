"""Provider-agnostic IM Bridge core for Super Agent.

Flow: provider events (poll or webhook) -> normalize InboundMessage -> map IM thread/DM to
im-service conversation -> orchestrator /api/triggers -> relay im-service agent messages
back to IM as provider-rendered TaskCard (work/delivery/confirm/reply) with artifacts and
interactive actions (accept/reject/retry/view). Providers: Mattermost, Zulip, Feishu,
WeChat Work (WeCom).
"""
from __future__ import annotations

import argparse
import hashlib
import http.server
import json
import os
import queue
import re
import socketserver
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone

from deliverables import (
    BUILTIN_TYPES,
    RendererRegistry,
    build_zip,
    classify_root,
    collect_root_artifacts,
    entry_dir,
    run_extractor,
    safe_type_id,
    type_label,
)
from models import ActionEvent, InboundMessage, OutboundMessage, TaskCard, WebhookResponse
from providers import FeishuCliProvider, FeishuProvider, MattermostProvider, WeComProvider, ZulipProvider
from renderer_enablement import run_enablement

STATE_KEYS = {"mattermost": "mm", "zulip": "zulip", "feishu": "feishu", "wecom": "wecom"}


def log(*args):
    print(time.strftime("%H:%M:%S"), *args, flush=True)


def http_json(method, url, body=None, headers=None, timeout=15):
    data = json.dumps(body).encode("utf-8") if body is not None else None
    hdrs = dict(headers or {})
    if body is not None:
        hdrs.setdefault("Content-Type", "application/json")
    req = urllib.request.Request(url, data=data, method=method, headers=hdrs)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", "ignore")
            try:
                return resp.status, json.loads(raw) if raw else {}
            except Exception:
                return resp.status, raw
    except urllib.error.HTTPError as err:
        raw = err.read().decode("utf-8", "ignore")
        try:
            return err.code, json.loads(raw) if raw else {}
        except Exception:
            return err.code, raw


class _WebhookHTTPServer(http.server.ThreadingHTTPServer):
    """ThreadingHTTPServer without reverse-DNS lookup in server_bind (slow on Windows)."""

    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        host, port = self.server_address[:2]
        self.server_name = host
        self.server_port = port


class BridgeCore:
    def __init__(self, config_path):
        self.config_path = config_path
        with open(config_path, encoding="utf-8") as fh:
            self.cfg = json.load(fh)
        self.state_path = self.cfg.get("state_path") or os.path.join(os.path.dirname(config_path), "state.json")
        self.state = self._load_state()
        self.orchestrator = self.cfg.get("orchestrator_url", "http://127.0.0.1:8082").rstrip("/")
        self.im_service = self.cfg.get("im_service_url", "http://127.0.0.1:8081").rstrip("/")
        self.web_ui_base = (self.cfg.get("web_ui_base_url") or "").rstrip("/")
        self.lock = threading.RLock()
        self.event_queue: queue.Queue = queue.Queue()
        dconf = self.cfg.get("deliverables") or {}
        self.deliverables_conf = dconf
        self.registry = RendererRegistry(
            dconf.get("registry_dir") or ".run/im-poc/deliverables/registry",
            dconf.get("jobs_dir") or ".run/im-poc/deliverables/jobs",
        )
        self.renderer_jobs_lock = threading.Lock()
        self.renderer_jobs = set()
        self.providers = []
        for name, cls in (
            ("mattermost", MattermostProvider),
            ("zulip", ZulipProvider),
            ("feishu", FeishuProvider),
            ("wechat_work", WeComProvider),
        ):
            conf = self.cfg.get(name)
            if isinstance(conf, dict) and conf.get("enabled", True):
                if name == "feishu" and conf.get("transport") == "lark_cli":
                    cls = FeishuCliProvider
                self.providers.append(cls(conf))
        self.provider_by_name = {p.name: p for p in self.providers}
        # Feishu lark_cli transport receives card callbacks asynchronously via
        # `lark-cli event consume card.action.trigger`; route them to handle_action.
        for p in self.providers:
            if hasattr(p, "on_action"):
                p.on_action = lambda action, provider=p: self.handle_action(provider, action)

    def _load_state(self):
        if os.path.exists(self.state_path):
            try:
                with open(self.state_path, encoding="utf-8") as fh:
                    return json.load(fh)
            except Exception:
                pass
        return {"baseline": {"mm": False, "zulip": False}, "seen": {}, "conversations": {}}

    def save_state(self):
        with self.lock:
            os.makedirs(os.path.dirname(self.state_path), exist_ok=True)
            tmp = self.state_path + ".tmp"
            with open(tmp, "w", encoding="utf-8") as fh:
                json.dump(self.state, fh, ensure_ascii=False, indent=2)
            os.replace(tmp, self.state_path)

    # ------------------------------------------------------------------
    # Inbound -> im-service conversation -> orchestrator trigger
    # ------------------------------------------------------------------
    def ensure_conversation(self, key, title, origin):
        convs = self.state.setdefault("conversations", {})
        if key in convs:
            return convs[key]
        status, data = http_json(
            "POST",
            f"{self.im_service}/api/conversations",
            {"kind": "group", "title": title[:120], "member_ids": ["u_agent"]},
        )
        if status not in (200, 201) or not isinstance(data, dict) or not data.get("id"):
            log("create conversation failed", status, str(data)[:200])
            return None
        conv = {
            "platform": origin.get("platform"),
            "conversation_id": data["id"],
            "origin": origin,
            "preferred_worker": origin.get("preferred_worker", "worker"),
            "seen_agent_msgs": {},
        }
        convs[key] = conv
        self.save_state()
        log("conversation created", key, "->", data["id"])
        return conv

    def trigger(self, conv, text, message_id, requester_name, history, created_at, agent=None, attachments=None):
        trigger_id = f"im-{conv['platform']}-{message_id}"
        payload = {
            "trigger_id": trigger_id,
            "source": "im",
            "conversation_id": conv["conversation_id"],
            "conversation_kind": "group",
            "message_id": str(message_id),
            "requester_id": "u_me",
            "requester_name": requester_name or "IM 用户",
            "text": (text or "").strip(),
            "created_at": created_at or datetime.now(timezone.utc).isoformat(),
            "history": history or [],
        }
        if attachments:
            payload["attachments"] = [
                {
                    "name": str(a.get("name") or "attachment"),
                    "media_type": str(a.get("media_type") or "application/octet-stream"),
                    "path": str(a.get("path") or ""),
                    "size_bytes": int(a.get("size_bytes") or 0),
                }
                for a in attachments
                if isinstance(a, dict) and a.get("path")
            ]
        agent = str(agent or "").strip().lower()
        if agent:
            payload["agent"] = agent
        status, data = http_json("POST", f"{self.orchestrator}/api/triggers", payload, timeout=60)
        if status not in (200, 200, 201):
            log("trigger failed", trigger_id, status, str(data)[:300])
            return False
        if isinstance(data, dict) and data.get("root_work_item_id"):
            conv["root_id"] = data.get("root_work_item_id")
        log(
            "trigger accepted",
            trigger_id,
            "intent=",
            (data or {}).get("intent") if isinstance(data, dict) else "?",
            "root=",
            (data or {}).get("root_work_item_id") if isinstance(data, dict) else "?",
            "platform=",
            conv.get("platform"),
        )
        return True

    def _send_command_reply(self, provider, conv, origin, text, sender_key=None):
        """Send a direct IM reply that does not go through im-service/orchestrator."""
        outbound = OutboundMessage(
            sender_key=sender_key or conv.get("preferred_worker") or "planner",
            text=text,
            origin=origin,
        )
        try:
            provider.send(outbound, origin)
        except Exception as exc:
            log("direct reply failed", provider.name, str(exc)[:200])

    def _available_agents(self):
        status, data = http_json("GET", f"{self.orchestrator}/api/agents", timeout=8)
        if status != 200 or not isinstance(data, dict):
            return None
        return data

    def _agents_help(self, data=None):
        data = data if isinstance(data, dict) else (self._available_agents() or {})
        agents = data.get("agents") or []
        lines = ["可用 Agent（ACP 适配器）："]
        if not agents:
            lines.append("- 暂时没有已注册的 Agent")
        for a in agents:
            agent_id = str(a.get("agent") or a.get("id") or "").replace("acp:", "")
            health = a.get("health") or {}
            ok = "已注册（命令可用）" if health.get("ok", True) else "网关不可达"
            default = " · 默认" if a.get("id") == data.get("default_agent") else ""
            lines.append(f"- {agent_id}：{a.get('name') or agent_id}（{ok}{default}）")
        lines.append("")
        lines.append("直接说人话就行，例如：")
        lines.append("- 用 dsh 帮我创建文件测试.txt")
        lines.append("- 让 codex 看看当前项目有什么问题")
        lines.append("- 接下来都用 pi")
        lines.append("- 恢复默认 agent")
        lines.append("（也兼容 /agent <id> <任务>、/agent <id>、/agent auto）")
        return "\n".join(lines)

    def _handle_agent_command(self, provider, conv, origin, mentioned, text):
        """Handle /agents, /agent and /help. Returns True when consumed."""
        stripped = (text or "").strip()
        if not stripped.startswith("/"):
            return False
        parts = stripped.split(None, 2)
        cmd = parts[0].lower()
        if cmd in ("/help", "/start"):
            self._send_command_reply(provider, conv, origin, self._agents_help(), sender_key=origin.get("dm_bot_key") or mentioned)
            return True
        if cmd == "/agents":
            self._send_command_reply(provider, conv, origin, self._agents_help(), sender_key=origin.get("dm_bot_key") or mentioned)
            return True
        if cmd != "/agent":
            return False
        if len(parts) == 1:
            current = conv.get("selected_agent") or "平台默认"
            self._send_command_reply(
                provider,
                conv,
                origin,
                f"当前会话 Agent：{current}\n\n" + self._agents_help(),
                sender_key=origin.get("dm_bot_key") or mentioned,
            )
            return True
        agent_id = parts[1].strip().lower()
        task_text = parts[2].strip() if len(parts) > 2 else ""
        data = self._available_agents()
        known = set()
        if isinstance(data, dict):
            for a in data.get("agents") or []:
                aid = str(a.get("agent") or a.get("id") or "").replace("acp:", "")
                if aid:
                    known.add(aid)
        if agent_id in ("auto", "default", "off", "reset"):
            conv.pop("selected_agent", None)
            self._send_command_reply(
                provider,
                conv,
                origin,
                "已恢复平台默认 Agent。",
                sender_key=origin.get("dm_bot_key") or mentioned,
            )
            return True
        if known and agent_id not in known:
            self._send_command_reply(
                provider,
                conv,
                origin,
                f"没有名为 `{agent_id}` 的 Agent。\n\n" + self._agents_help(data),
                sender_key=origin.get("dm_bot_key") or mentioned,
            )
            return True
        if not task_text:
            conv["selected_agent"] = agent_id
            self._send_command_reply(
                provider,
                conv,
                origin,
                f"已将当前会话的默认 Agent 设为 `{agent_id}`。\n直接发任务即可；发 /agent auto 可恢复默认。",
                sender_key=origin.get("dm_bot_key") or mentioned,
            )
            return True
        return ("task", task_text, agent_id)

    _AGENT_ALIAS_PAT = (
        r"(?:deepseek[\s-]*harness|opencode|open[\s-]*code|codex|zcode|z[\s-]*code|dsh|pi|workbuddy|work[\s-]*buddy|codebuddy|code[\s-]*buddy|claude[\s-]*code|claudecode|claude)"
    )

    @staticmethod
    def _normalize_agent_token(token):
        t = re.sub(r"[\s_-]+", "", str(token or "").strip().lower())
        mapping = {
            "opencode": "opencode",
            "opencodecli": "opencode",
            "dsh": "dsh",
            "deepseek": "dsh",
            "deepseekharness": "dsh",
            "codex": "codex",
            "codexacp": "codex",
            "pi": "pi",
            "piacp": "pi",
            "zcode": "zcode",
            "zcodeacp": "zcode",
            "workbuddy": "workbuddy",
            "codebuddy": "workbuddy",
            "codebuddycode": "workbuddy",
            "claude": "claudecode",
            "claudecode": "claudecode",
            "claudecodeacp": "claudecode",
            "claudecli": "claudecode",
        }
        return mapping.get(t)

    def _parse_natural_agent(self, provider, conv, origin, mentioned, text):
        """Route natural-language directives without slash commands.

        Returns True when consumed (sticky switch / reset replied), a
        ("task", task_text, agent_id) tuple for a one-shot task, or False.
        """
        raw = (text or "").strip()
        if not raw or raw.startswith("/"):
            return False
        sender_key = origin.get("dm_bot_key") or mentioned
        candidates = [raw]
        if "\n" in raw:
            lines = [ln.strip() for ln in raw.splitlines() if ln.strip()]
            if lines:
                candidates.insert(0, lines[-1])
        agent_pat = self._AGENT_ALIAS_PAT

        for candidate in candidates:
            t = candidate.strip()
            t = re.sub(r"^(?:好的|好|嗯|那|行)[，,\s]*", "", t)
            t = re.sub(r"[。.!！~～\s]+$", "", t)
            if not t:
                continue
            # reset to platform default
            if re.match(
                r"^(?:请|你)?\s*(?:还是)?\s*(?:恢复|切回|换回|用回|改回|回到|使用)?\s*(?:平台)?(?:默认|自动)(?:\s*agent)?(?:吧|就行|就好)?$",
                t,
                re.I,
            ) or re.match(r"^(?:请|你)?\s*用回默认(?:\s*agent)?(?:吧)?$", t, re.I):
                conv.pop("selected_agent", None)
                default_name = "opencode"
                data = self._available_agents()
                if isinstance(data, dict):
                    default_name = str(data.get("default_agent") or "acp:opencode").replace("acp:", "")
                self._send_command_reply(
                    provider,
                    conv,
                    origin,
                    f"好的，已经恢复默认 Agent（{default_name}）。直接说任务就行。",
                    sender_key=sender_key,
                )
                return True
            # sticky switch: "接下来都用 dsh" / "换成 codex 吧"
            m_switch = re.match(
                r"^(?:请|你)?\s*(?:接下来|之后|以后|后面|今后|默认|统一|全程)?\s*(?:都|就|一直)?\s*(?:想|要|请|麻烦)?\s*"
                r"(?:用|让|交给|由|找|叫|使用|通过|换成|切换到|改用)\s*"
                r"(?P<agent>" + agent_pat + r")\s*(?:来)?\s*(?:帮我|帮忙|给我)?\s*"
                r"(?:干活|处理|执行|做|对话|任务)?\s*(?:吧|就行|就好|吧就行)?$",
                t,
                re.I,
            )
            if m_switch:
                agent_id = self._normalize_agent_token(m_switch.group("agent"))
                if not agent_id:
                    continue
                data = self._available_agents()
                known = set()
                if isinstance(data, dict):
                    for a in data.get("agents") or []:
                        aid = str(a.get("agent") or a.get("id") or "").replace("acp:", "")
                        if aid:
                            known.add(aid)
                if known and agent_id not in known:
                    self._send_command_reply(
                        provider,
                        conv,
                        origin,
                        f"当前没有可用的 {agent_id}。\n\n" + self._agents_help(data),
                        sender_key=sender_key,
                    )
                    return True
                conv["selected_agent"] = agent_id
                self._send_command_reply(
                    provider,
                    conv,
                    origin,
                    f"好的，接下来这个会话都让 {agent_id} 来做。直接说任务就行；想换回来就说“恢复默认”。",
                    sender_key=sender_key,
                )
                return True
            # one-shot: "用 dsh 帮我创建文件 xxx" / "让 codex 看看..."
            m_one = re.match(
                r"^(?:请|麻烦|你)?\s*(?:用|让|交给|由|找|叫|使用|通过|换成|切换到|改用)\s*"
                r"(?P<agent>" + agent_pat + r")\s*(?:来|去)?\s*(?:帮我|帮忙|给我)?\s*[，,：:\s]*(?P<task>.+)$",
                t,
                re.I,
            )
            if not m_one:
                # agent at the beginning followed by an action verb
                m_one = re.match(
                    r"^(?P<agent>" + agent_pat + r")\s*[，,：:]?\s*"
                    r"(?P<task>(?:帮我|帮忙|请|去|来|创建|检查|看看|执行|处理|写|运行|查|分析|启动|测试|修复|做|生成|整理|调研|搜索|打开|修改|部署|实现|给).+)$",
                    t,
                    re.I,
                )
            if m_one:
                agent_id = self._normalize_agent_token(m_one.group("agent"))
                task_text = m_one.group("task").strip(" ，,：:")
                if agent_id and task_text:
                    # Keep the original sentence (including e.g. "用 codex ...")
                    # so the planner sees which agent the user explicitly named;
                    # the stripped task_text was the root cause of planner
                    # resolving "再执行一下" to the wrong previous agent.
                    return ("task", t, agent_id)
        return False

    @staticmethod
    def _strip_configured_mentions(provider, text):
        """Best-effort removal of configured bot mentions from inbound text."""
        import re as _re
        out = str(text or "")
        bots = getattr(provider, "bots", None)
        if not isinstance(bots, dict):
            bots = (getattr(provider, "config", None) or {}).get("bots") or {}
        names = []
        if isinstance(bots, dict):
            for b in bots.values():
                if not isinstance(b, dict):
                    continue
                for field in ("name", "display_name", "username"):
                    v = b.get(field)
                    if v:
                        names.append(str(v))
        for n in sorted(set(names), key=len, reverse=True):
            out = out.replace("@" + n, "")
        out = _re.sub(r"@_user_\d+", "", out)
        return out.strip()

    def handle_inbound(self, provider, evt: InboundMessage):
        with self.lock:
            mentions = evt.mentions or []
            if not mentions and evt.is_dm:
                default_agent = provider.config.get("default_agent") or "planner"
                mentions = [default_agent]
            if not mentions:
                return
            mentioned = mentions[0]
            if mentioned in ("ops-analyst",):
                mentioned = "worker-ops"
            preferred = provider.pick_worker(evt.text, mentioned)
            origin = dict(evt.origin or {})
            origin["platform"] = provider.name
            origin["preferred_worker"] = preferred
            if evt.is_dm:
                origin.setdefault("kind", "dm")
                origin["dm_bot_key"] = origin.get("dm_bot_key") or mentioned
            title_prefix = {"mattermost": "Mattermost", "zulip": "Zulip", "feishu": "飞书", "wecom": "企业微信"}.get(
                provider.name, provider.name
            )
            label = origin.get("channel_name") or origin.get("topic") or origin.get("chat_id") or origin.get("user_id") or ""
            title = f"[{title_prefix}] {label}"
            if not evt.is_dm:
                target = origin.get("thread_root_id") or origin.get("topic") or origin.get("thread_id") or ""
                if target:
                    title += f" / {str(target)[:32]}"
            conv = self.ensure_conversation(evt.conversation_key, title, origin)
            if not conv:
                return
            conv["origin"] = origin
            conv["preferred_worker"] = preferred
            self.save_state()
            text = self._strip_configured_mentions(provider, evt.text or "")
            history = list(evt.history or [])
            agent_override = conv.get("selected_agent") or None
            cmd_result = self._handle_agent_command(provider, conv, origin, mentioned, text)
            if cmd_result is True:
                self.save_state()
                return
            if isinstance(cmd_result, tuple) and cmd_result[0] == "task":
                text = cmd_result[1]
                agent_override = cmd_result[2]
            if cmd_result is False and text:
                natural = self._parse_natural_agent(provider, conv, origin, mentioned, text)
                if natural is True:
                    self.save_state()
                    return
                if isinstance(natural, tuple) and natural[0] == "task":
                    text = natural[1]
                    agent_override = natural[2]
            attachments = [a for a in (getattr(evt, "attachments", None) or []) if isinstance(a, dict) and a.get("path")]
            if not text and attachments:
                names = ", ".join(str(a.get("name") or "attachment") for a in attachments)
                text = f"请看附件：{names}"
            if not text:
                # @-mention wake with no text: prefer the latest human turn from
                # fetched chat history; otherwise reply with an actionable hint
                # instead of sending an empty prompt to the planner.
                human_turns = [h for h in history if str(h.get("role")) == "human" and str(h.get("text") or "").strip()]
                if human_turns:
                    text = str(human_turns[-1].get("text") or "").strip()
                    natural = self._parse_natural_agent(provider, conv, origin, mentioned, text)
                    if natural is True:
                        self.save_state()
                        return
                    if isinstance(natural, tuple) and natural[0] == "task":
                        text = natural[1]
                        agent_override = natural[2]
                else:
                    hint = (
                        "我在群里没看到明确的任务内容：请把任务和 @ 写在同一条消息里，"
                        "或先说明任务再 @ 我（若希望通过 @ 唤醒读取未 @ 的群消息，"
                        "需要为飞书应用开启 im:message:readonly 与 im:message.group_msg 权限）。"
                    )
                    self._send_command_reply(
                        provider,
                        conv,
                        origin,
                        hint,
                        sender_key=origin.get("dm_bot_key") or mentioned,
                    )
                    return
            ok = self.trigger(
                conv,
                text,
                evt.event_id,
                evt.sender_name,
                history,
                evt.created_at,
                agent=agent_override,
                attachments=attachments,
            )
            if ok:
                self.save_state()

    # ------------------------------------------------------------------
    # Outbound: im-service message -> TaskCard -> provider send/update
    # ------------------------------------------------------------------
    @staticmethod
    def _effective_panel_h5_url(fcfg):
        """Return the H5 panel URL, refreshing its host to the current LAN IP.

        WLAN DHCP addresses change (e.g. 192.168.31.33 -> 192.168.1.17), which
        otherwise leaves Feishu card buttons pointing at an unreachable host.
        Enable with feishu.panel_h5_auto=true in bridge config.
        """
        configured = (fcfg.get("panel_h5_url") or "").rstrip("/")
        if not configured or not fcfg.get("panel_h5_auto", False):
            return configured
        try:
            import socket
            import urllib.parse
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            try:
                sock.connect(("8.8.8.8", 80))
                ip = sock.getsockname()[0]
            finally:
                sock.close()
            if not ip or ip.startswith("127."):
                return configured
            parts = urllib.parse.urlsplit(configured)
            host_port = ip + (f":{parts.port}" if parts.port else "")
            return urllib.parse.urlunsplit((parts.scheme or "http", host_port, parts.path or "/h5", parts.query, parts.fragment))
        except Exception:
            return configured

    def build_outbound(self, conv, msg):
        content = (msg.get("content") or "").strip()
        card = msg.get("card") or None
        root_id = conv.get("root_id") or ""
        task_card = TaskCard(kind="reply", title="Super Agent", summary=content, status="")
        ctype = None
        if isinstance(card, dict):
            ctype = card.get("type")
            root_id = card.get("root_id") or root_id
            if ctype == "confirm":
                task_card.kind = "confirm"
                task_card.title = "需要确认"
                task_card.summary = card.get("question") or content
                task_card.fields = [("可点击选项", " / ".join(card.get("hints") or []))]
                task_card.status = "pending"
            elif ctype == "work":
                task_card.kind = "work"
                task_card.title = card.get("title") or "任务执行"
                task_card.subtitle = "Work · 执行进度"
                task_card.status = card.get("state") or "running"
                ticket = card.get("ticket_code") or ""
                task_card.footer = f"root {root_id} · {ticket}".strip()
                task_card.summary = content
                nodes = card.get("nodes") or []
                task_card.nodes = nodes
                task_card.fields = [
                    (
                        f"{(n.get('key') or '')} · {n.get('title') or ''}",
                        f"{n.get('status')} (attempt {n.get('attempt', 0)})",
                    )
                    for n in nodes[:8]
                ]
                if card.get("note"):
                    task_card.footer += f" · {card.get('note')}"
            elif ctype == "delivery":
                task_card.kind = "delivery"
                task_card.title = card.get("title") or "交付完成"
                task_card.subtitle = "Delivery · 交付汇总"
                task_card.status = "done"
                task_card.summary = card.get("summary") or content
                task_card.artifacts = card.get("artifacts") or []
                task_card.checks = card.get("checks") or []
                task_card.deployment = card.get("deployment")
                checks = task_card.checks
                passed = sum(1 for c in checks if c.get("passed"))
                fields = []
                if checks:
                    fields.append(("checks", f"{passed}/{len(checks)} 通过"))
                acceptance = card.get("acceptance") or {}
                if acceptance:
                    fields.append(("验收", f"{acceptance.get('policy')} · {acceptance.get('state')}"))
                task_card.fields = fields
                task_card.footer = f"root {root_id}"
        if root_id:
            actions = []
            # Buttons must mirror what the orchestrator accepts:
            # - accept/reject only while a human acceptance is pending;
            # - retry only for a failed root;
            # - never on a running Work card (accept would be rejected with 400).
            acceptance = (card or {}).get("acceptance") or {}
            if task_card.kind == "delivery" and acceptance.get("state") == "pending":
                actions.append({"id": "accept", "label": "接受", "style": "primary", "root_id": root_id, "value": {"root_id": root_id}})
                actions.append({"id": "reject", "label": "驳回", "style": "default", "root_id": root_id, "value": {"root_id": root_id}})
            if task_card.kind == "work" and task_card.status == "failed":
                actions.append({"id": "retry", "label": "重试", "style": "default", "root_id": root_id, "value": {"root_id": root_id}})
            # Feishu cards deep-link to the Feishu H5 task center (never to Mattermost/legacy WebUI).
            origin_preview = conv.get("origin") or {}
            if origin_preview.get("platform") == "feishu":
                fcfg = self.cfg.get("feishu") or {}
                panel_url = self._effective_panel_h5_url(fcfg)
                if panel_url:
                    q = {"chat_id": origin_preview.get("chat_id") or ""}
                    if fcfg.get("panel_token"):
                        q["token"] = fcfg["panel_token"]
                    sep = "&" if "?" in panel_url else "?"
                    actions.append(
                        {
                            "id": "panel",
                            "label": "打开任务面板",
                            "style": "default",
                            "url": panel_url + sep + urllib.parse.urlencode({k: v for k, v in q.items() if v}),
                        }
                    )
            task_card.actions = actions
        origin = conv.get("origin") or {}
        if origin.get("kind") == "dm" and origin.get("dm_bot_key"):
            sender_key = origin["dm_bot_key"]
        else:
            sender_key = "planner" if ctype in (None, "confirm", "work") else conv.get("preferred_worker", "worker")
        return OutboundMessage(sender_key=sender_key, text=content, card=task_card, origin=origin)

    def relay_agent_messages(self):
        with self.lock:
            convs = list((self.state.get("conversations") or {}).items())
        for key, conv in convs:
            provider = self.provider_by_name.get(conv.get("platform"))
            if not provider:
                continue
            cid = conv.get("conversation_id")
            status, data = http_json("GET", f"{self.im_service}/api/conversations/{cid}/messages")
            if status != 200 or not isinstance(data, dict):
                continue
            for msg in data.get("messages") or []:
                mid = msg.get("id")
                if not mid:
                    continue
                if msg.get("sender_kind") != "agent" and msg.get("sender_id") != "u_agent":
                    continue
                outbound = self.build_outbound(conv, msg)
                if not outbound.text and not outbound.card:
                    continue
                digest = hashlib.sha1(
                    json.dumps(
                        {"text": outbound.text, "card": outbound.card.to_dict() if outbound.card else None},
                        ensure_ascii=False,
                        sort_keys=True,
                    ).encode("utf-8")
                ).hexdigest()
                with self.lock:
                    seen = conv.setdefault("seen_agent_msgs", {})
                    entry = seen.get(mid)
                    if isinstance(entry, dict):
                        if entry.get("hash") == digest:
                            continue
                        if provider.capabilities.update and entry.get("ref"):
                            if provider.update(entry["ref"], outbound, conv.get("origin")):
                                entry["hash"] = digest
                                self.save_state()
                                log("updated", conv.get("platform"), "as", outbound.sender_key, "->", outbound.text[:50].replace("\n", " "))
                                continue
                        # no update support: skip repeated progress to avoid spam
                        continue
                    if entry is True:
                        continue
                ref = provider.send(outbound, conv.get("origin"))
                if ref:
                    with self.lock:
                        conv.setdefault("seen_agent_msgs", {})[mid] = {"hash": digest, "ref": ref}
                        self.save_state()
                    log("relayed", conv.get("platform"), "as", outbound.sender_key, "->", outbound.text[:50].replace("\n", " "))

    # ------------------------------------------------------------------
    # Actions (Mattermost/Feishu interactive buttons)
    # ------------------------------------------------------------------
    def handle_action(self, provider, action: ActionEvent):
        act = (action.action or "").strip().lower()
        root_id = action.root_id or (action.value or {}).get("root_id") or ""
        if act not in ("accept", "reject", "cancel", "retry") or not root_id:
            log("action unknown/ignored", act or "(empty)", "root", root_id)
            return provider.action_response(action, f"未知操作 {act or '(空)'}")
        payload = {
            "root_work_item_id": root_id,
            "action": act,
            "user_id": "u_me",
            "user_name": action.user_name or "IM 用户",
            "text": (action.value or {}).get("text") or "",
        }
        status, data = http_json("POST", f"{self.orchestrator}/api/actions", payload)
        if status == 200 and isinstance(data, dict):
            text = data.get("message") or ("已提交 " + act)
            if not data.get("ok", True):
                text = "操作失败：" + text
            log("action", act, "root", root_id, "->", text)
            return provider.action_response(action, text)
        text = f"操作失败：HTTP {status} {str(data)[:120]}"
        log("action", act, "root", root_id, "->", text)
        return provider.action_response(action, text)

    # ------------------------------------------------------------------
    # Integration API for UI plugins (Mattermost plugin server proxy)
    # ------------------------------------------------------------------
    def _artifact_service_base(self):
        return (self.cfg.get("artifact_service_url") or "http://127.0.0.1:8084").rstrip("/")

    def _artifact_meta(self, artifact_id):
        st, data = http_json("GET", f"{self._artifact_service_base()}/api/artifacts/{artifact_id}", timeout=8)
        return data if st == 200 and isinstance(data, dict) else None

    def _artifact_bytes(self, artifact_id):
        try:
            with urllib.request.urlopen(f"{self._artifact_service_base()}/api/artifacts/{artifact_id}/download", timeout=20) as resp:
                return resp.read(), resp.headers.get("Content-Type") or "application/octet-stream"
        except Exception:
            return None, None

    def _start_renderer_enablement(self, type_id, artifact_id, artifact_meta, force=False):
        type_id = safe_type_id(type_id)
        if not artifact_id:
            return self.registry.renderer_info(type_id)
        with self.renderer_jobs_lock:
            if type_id in self.renderer_jobs:
                return self.registry.renderer_info(type_id)
            job = self.registry.read_job(type_id)
            if not force and job and job.get("state") == "failed":
                return self.registry.renderer_info(type_id)
            if not force and not self.deliverables_conf.get("auto_enable", True):
                return self.registry.renderer_info(type_id)
            self.renderer_jobs.add(type_id)
        self.registry.write_job(type_id, state="queued", artifact_id=artifact_id)

        def runner():
            try:
                ok, info = run_enablement(self.cfg, self.registry, type_id, artifact_id, artifact_meta, log)
                if not ok:
                    log("renderer enablement failed", type_id, "->", str(info)[:300])
            except Exception as exc:
                log("renderer enablement crashed", type_id, exc)
                self.registry.write_job(type_id, state="failed", error=str(exc))
            finally:
                with self.renderer_jobs_lock:
                    self.renderer_jobs.discard(type_id)

        threading.Thread(target=runner, daemon=True, name=f"sa-renderer-{type_id}").start()
        return self.registry.renderer_info(type_id)

    def _renderer_for(self, type_id, primary):
        if type_id in BUILTIN_TYPES:
            return self.registry.renderer_info(type_id)
        entry = self.registry.entry(type_id)
        if entry:
            return self.registry.renderer_info(type_id)
        job = self.registry.read_job(type_id)
        if job and job.get("state") in ("queued", "running"):
            return self.registry.renderer_info(type_id)
        if not primary or not primary.get("id"):
            return self.registry.renderer_info(type_id)
        meta = {"name": primary.get("name"), "media_type": primary.get("media_type")}
        return self._start_renderer_enablement(type_id, primary.get("id"), meta, force=False)

    def _deliverable_item(self, root, origin):
        arts = collect_root_artifacts(root)
        kind, primary, arts = classify_root(root, arts)
        renderer = self._renderer_for(kind, primary)
        summary = (root.get("bundle") or {}).get("summary") or ""
        return {
            "root_id": root.get("id"),
            "title": root.get("title") or "",
            "ticket_code": root.get("ticket_code") or "",
            "state": root.get("state") or "",
            "acceptance": root.get("acceptance") or "",
            "acceptance_state": root.get("acceptance_state") or "",
            "created_at": root.get("created_at") or "",
            "finished_at": root.get("finished_at"),
            "requester_name": root.get("requester_name") or "",
            "origin": origin or {},
            "kind": kind,
            "kind_label": type_label(kind),
            "summary": summary[:400],
            "artifact_count": len(arts),
            "primary": {
                "artifact_id": primary.get("id") if primary else None,
                "name": primary.get("name") if primary else "",
                "size_bytes": primary.get("size_bytes") if primary else 0,
                "media_type": primary.get("media_type") if primary else "",
            },
            "renderer": renderer,
        }

    def deliverables_list(self, params=None):
        params = params or {}
        status, rt = http_json("GET", f"{self.orchestrator}/api/runtime", timeout=10)
        if status != 200 or not isinstance(rt, dict):
            return 502, {"error": f"orchestrator /api/runtime failed: HTTP {status}"}
        origins = self._origin_by_conversation()
        items = []
        for r in rt.get("roots") or []:
            item = self._deliverable_item(r, origins.get(r.get("conversation_id")) or {})
            if not item.get("artifact_count"):
                continue
            channel_id = params.get("channel_id")
            if channel_id and (item.get("origin") or {}).get("channel_id") != channel_id:
                continue
            kind_filter = (params.get("kind") or "").strip().lower()
            if kind_filter and kind_filter not in ("all", "全部") and item["kind"] != kind_filter:
                continue
            q = (params.get("q") or "").strip().lower()
            if q:
                hay = " ".join([
                    item.get("title") or "", item.get("ticket_code") or "",
                    item.get("primary", {}).get("name") or "", item.get("kind_label") or "",
                ]).lower()
                if q not in hay:
                    continue
            items.append(item)
        items.sort(key=lambda x: x.get("created_at") or "", reverse=True)
        return 200, {"deliverables": items, "at": rt.get("at")}

    def deliverable_detail(self, root_id):
        st, rt = http_json("GET", f"{self.orchestrator}/api/runtime", timeout=10)
        root = None
        if st == 200 and isinstance(rt, dict):
            root = next((r for r in (rt.get("roots") or []) if r.get("id") == root_id), None)
        if root is None:
            s2, plain = http_json("GET", f"{self.orchestrator}/api/roots/{root_id}", timeout=10)
            if s2 != 200 or not isinstance(plain, dict):
                return 404, {"error": "deliverable root not found"}
            root = plain
        _, hist = http_json("GET", f"{self.orchestrator}/api/roots/{root_id}/history", timeout=10)
        origin = self._origin_by_conversation().get(root.get("conversation_id")) or {}
        arts = collect_root_artifacts(root)
        kind, primary, arts = classify_root(root, arts)
        renderer = self._renderer_for(kind, primary)
        data = None
        extractor_error = None
        if kind not in BUILTIN_TYPES and renderer.get("available") and renderer.get("version"):
            entry = self.registry.entry(kind, renderer.get("version"))
            artifact_bytes, _ = self._artifact_bytes(primary.get("id")) if primary and primary.get("id") else (None, None)
            if artifact_bytes is not None and entry:
                work_entry = dict(entry)
                work_entry["_dir"] = entry_dir(self.registry.registry_dir, kind, renderer.get("version"))
                data = run_extractor(work_entry, artifact_bytes, primary.get("name") or "input")
                if data is None:
                    extractor_error = "extractor.py failed on this artifact"
            elif artifact_bytes is None:
                extractor_error = "artifact content unavailable"
        deployment = None
        if kind == "code":
            gateway_base = (self.cfg.get("gateway_url") or "http://127.0.0.1:8085").rstrip("/")
            ds, dd = http_json("GET", f"{gateway_base}/api/deployments/{root_id}", timeout=3)
            if ds == 200 and isinstance(dd, dict):
                deployment = dd
        bundle = root.get("bundle") or {}
        return 200, {
            "root": {
                "id": root.get("id"),
                "title": root.get("title") or "",
                "ticket_code": root.get("ticket_code") or "",
                "state": root.get("state") or "",
                "acceptance": root.get("acceptance") or "",
                "acceptance_state": root.get("acceptance_state") or "",
                "requester_name": root.get("requester_name") or "",
                "created_at": root.get("created_at") or "",
                "summary": bundle.get("summary") or "",
                "checks": bundle.get("checks") or [],
            },
            "origin": origin,
            "deliverable": {
                "type": kind,
                "kind_label": type_label(kind),
                "title": (primary.get("name") if primary else "") or root.get("title") or "",
                "primary_artifact_id": primary.get("id") if primary else None,
                "primary_name": primary.get("name") if primary else "",
                "renderer": renderer,
                "data": data,
                "extractor_error": extractor_error,
            },
            "artifacts": arts,
            "history": hist if isinstance(hist, dict) else {"events": [], "runs": []},
            "deployment": deployment,
            "at": rt.get("at") if isinstance(rt, dict) else None,
        }

    def deliverable_zip(self, root_id):
        detail_status, detail = self.deliverable_detail(root_id)
        if detail_status != 200:
            return detail_status, "application/json", json.dumps(detail, ensure_ascii=False).encode("utf-8")
        # Rebuild a minimal root dict expected by build_zip.
        root = dict(detail["root"])
        root["bundle"] = {"summary": root.get("summary") or "", "checks": root.get("checks") or []}
        contents = {}
        for a in detail.get("artifacts") or []:
            raw, _ = self._artifact_bytes(a.get("id"))
            if raw is not None:
                contents[a.get("id")] = raw
        raw = build_zip(root, detail.get("artifacts") or [], contents, detail.get("origin"))
        return 200, "application/zip", raw

    def enable_renderer(self, body):
        type_id = safe_type_id(body.get("type") or "")
        artifact_id = str(body.get("artifact_id") or "").strip()
        if not type_id or not artifact_id:
            return 400, {"ok": False, "error": "type and artifact_id required"}
        meta = self._artifact_meta(artifact_id) or {}
        if not meta:
            return 404, {"ok": False, "error": "artifact not found"}
        info = self._start_renderer_enablement(type_id, artifact_id, meta, force=bool(body.get("force", True)))
        return 200, {"ok": True, "renderer": info}

    def integration_renderer_file(self, type_id, version, relpath):
        path = self.registry.file_path(type_id, version, relpath)
        if not path:
            return 404, "application/json", json.dumps({"error": "renderer file not found"}).encode("utf-8")
        try:
            with open(path, "rb") as fh:
                raw = fh.read()
        except Exception as exc:
            return 500, "application/json", json.dumps({"error": str(exc)}).encode("utf-8")
        lower = path.lower()
        if lower.endswith(".html"):
            ctype = "text/html; charset=utf-8"
        elif lower.endswith(".js"):
            ctype = "application/javascript; charset=utf-8"
        elif lower.endswith(".css"):
            ctype = "text/css; charset=utf-8"
        elif lower.endswith(".json"):
            ctype = "application/json; charset=utf-8"
        elif lower.endswith(".svg"):
            ctype = "image/svg+xml"
        else:
            ctype = "application/octet-stream"
        return 200, ctype, raw

    # ------------------------------------------------------------------
    # Feishu H5 task center (served from Bridge :8090)
    # ------------------------------------------------------------------
    def h5_token_ok(self, headers, query):
        expected = str((self.cfg.get("feishu") or {}).get("panel_token") or "").strip()
        if not expected:
            return True
        got = (headers or {}).get("x-panel-token") or (query or {}).get("token") or ""
        return got == expected

    def h5_action(self, body):
        body = dict(body or {})
        if not body.get("user_id"):
            body["user_id"] = "feishu:h5"
        if not body.get("user_name"):
            body["user_name"] = "飞书 H5 用户"
        return self.integration_action(body)

    def h5_renderer_bundle(self, type_id, version):
        def read_rel(rel):
            path = self.registry.file_path(type_id, version, rel)
            if not path:
                return None
            try:
                with open(path, "r", encoding="utf-8", errors="replace") as fh:
                    return fh.read()
            except Exception:
                return None

        html = read_rel("renderer/index.html")
        js = read_rel("renderer/renderer.js")
        if html is None or js is None:
            return None
        css = read_rel("renderer/styles.css") or ""
        style_tag = "<style>" + css.replace("</style", "<\\/style") + "</style>"
        script_tag = "<script>" + js.replace("</script", "<\\/script") + "</script>"
        import re
        html = re.sub(r"(?i)<link[^>]*styles\.css[^>]*>", lambda _m: style_tag, html, count=1)
        html = re.sub(r"(?i)<script[^>]*renderer\.js[^>]*>\s*</script>", lambda _m: script_tag, html, count=1)
        if style_tag not in html:
            html = html.replace("</head>", style_tag + "</head>", 1)
        if script_tag not in html:
            html = html.replace("</body>", script_tag + "</body>", 1)
        return html

    def h5_static_file(self, rel):
        cfg_h5 = str(self.cfg.get("h5_dir") or "").strip()
        if cfg_h5:
            base = os.path.abspath(cfg_h5)
        else:
            # projects/im-bridge/code -> projects/feishu-h5/code/web
            base = os.path.abspath(
                os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "feishu-h5", "code", "web")
            )
        rel = (rel or "index.html").replace("\\", "/").lstrip("/")
        if not rel:
            rel = "index.html"
        target = os.path.abspath(os.path.join(base, rel))
        if not target.startswith(base + os.sep) and target != base:
            return None
        if not os.path.isfile(target):
            return None
        ctype = "application/octet-stream"
        lower = target.lower()
        if lower.endswith(".html"):
            ctype = "text/html; charset=utf-8"
        elif lower.endswith(".js"):
            ctype = "application/javascript; charset=utf-8"
        elif lower.endswith(".css"):
            ctype = "text/css; charset=utf-8"
        elif lower.endswith(".svg"):
            ctype = "image/svg+xml"
        try:
            with open(target, "rb") as fh:
                return ctype, fh.read()
        except Exception:
            return None

    def integration_token_ok(self, headers):
        expected = str((self.cfg.get("integration") or {}).get("token") or "").strip()
        if not expected:
            return True
        got = headers.get("x-superagent-token") or ""
        return got == expected

    def _origin_by_conversation(self):
        origins = {}
        for _, conv in (self.state.get("conversations") or {}).items():
            origin = conv.get("origin") or {}
            cid = conv.get("conversation_id")
            if cid and origin:
                origins[cid] = origin
        return origins

    def integration_roots(self):
        status, rt = http_json("GET", f"{self.orchestrator}/api/runtime", timeout=10)
        if status != 200 or not isinstance(rt, dict):
            return 502, {"error": f"orchestrator /api/runtime failed: HTTP {status}"}
        origins = self._origin_by_conversation()
        roots = []
        for r in rt.get("roots") or []:
            nodes = r.get("nodes") or []
            live_activity = None
            for n in nodes:
                live = n.get("live") or {}
                if live.get("status") == "running":
                    live_activity = live.get("activity") or live.get("phase") or "运行中"
                    break
            roots.append(
                {
                    "id": r.get("id"),
                    "title": r.get("title") or "",
                    "request_text": r.get("request_text") or "",
                    "state": r.get("state") or "",
                    "acceptance": r.get("acceptance") or "",
                    "acceptance_state": r.get("acceptance_state") or "",
                    "ticket_code": r.get("ticket_code") or "",
                    "requester_name": r.get("requester_name") or "",
                    "conversation_id": r.get("conversation_id") or "",
                    "created_at": r.get("created_at") or "",
                    "updated_at": r.get("updated_at") or "",
                    "started_at": r.get("started_at"),
                    "finished_at": r.get("finished_at"),
                    "duration_ms": r.get("duration_ms"),
                    "elapsed_ms": r.get("elapsed_ms"),
                    "total_nodes": r.get("total_nodes", len(nodes)),
                    "done_nodes": r.get("done_nodes", 0),
                    "running_nodes": r.get("running_nodes", 0),
                    "pending_nodes": r.get("pending_nodes", 0),
                    "failed_nodes": r.get("failed_nodes", 0),
                    "nodes": [
                        {
                            "key": n.get("key"),
                            "title": n.get("title") or n.get("key"),
                            "status": n.get("status") or "pending",
                            "attempt": n.get("attempt") or 0,
                            "deps": n.get("deps") or [],
                            "kind": n.get("kind") or "",
                        }
                        for n in nodes
                    ],
                    "origin": origins.get(r.get("conversation_id")) or {},
                    "live_activity": live_activity,
                }
            )
        roots.sort(key=lambda x: x.get("created_at") or "", reverse=True)
        return 200, {"roots": roots, "at": rt.get("at")}

    def integration_root(self, root_id):
        status, rt = http_json("GET", f"{self.orchestrator}/api/runtime", timeout=10)
        root = None
        if status == 200 and isinstance(rt, dict):
            root = next((r for r in (rt.get("roots") or []) if r.get("id") == root_id), None)
        if root is None:
            st, plain = http_json("GET", f"{self.orchestrator}/api/roots/{root_id}", timeout=10)
            if st != 200 or not isinstance(plain, dict):
                return 404, {"error": "root not found"}
            root = plain
        _, hist = http_json("GET", f"{self.orchestrator}/api/roots/{root_id}/history", timeout=10)
        origin = self._origin_by_conversation().get(root.get("conversation_id")) or {}
        return 200, {
            "root": root,
            "history": hist if isinstance(hist, dict) else {"events": [], "runs": []},
            "origin": origin,
            "at": rt.get("at") if isinstance(rt, dict) else None,
        }

    def integration_action(self, body):
        act = str(body.get("action") or "").strip().lower()
        root_id = str(body.get("root_id") or "").strip()
        if act not in ("accept", "reject", "cancel", "retry") or not root_id:
            return 400, {"ok": False, "error": f"未知操作 {act or '(空)'}"}
        payload = {
            "root_work_item_id": root_id,
            "action": act,
            "user_id": str(body.get("user_id") or "u_me"),
            "user_name": str(body.get("user_name") or "Mattermost 用户"),
            "text": str(body.get("text") or ""),
        }
        status, data = http_json("POST", f"{self.orchestrator}/api/actions", payload)
        if status == 200 and isinstance(data, dict):
            text = data.get("message") or ("已提交 " + act)
            log("integration action", act, "root", root_id, "by", payload["user_name"], "->", text)
            return 200, {"ok": bool(data.get("ok", True)), "message": text}
        err = data.get("error") if isinstance(data, dict) else str(data)
        log("integration action", act, "root", root_id, "by", payload["user_name"], "->", status, err)
        return (status if status >= 400 else 502), {"ok": False, "error": str(err or f"HTTP {status}")}

    def integration_artifact(self, artifact_id):
        import re
        if not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", artifact_id or ""):
            return 400, "application/json", json.dumps({"error": "invalid artifact id"}).encode("utf-8")
        base = (self.cfg.get("artifact_service_url") or "http://127.0.0.1:8084").rstrip("/")
        try:
            req = urllib.request.Request(f"{base}/api/artifacts/{artifact_id}/download")
            with urllib.request.urlopen(req, timeout=30) as resp:
                raw = resp.read()
                ctype = resp.headers.get("Content-Type") or "application/octet-stream"
                return 200, ctype, raw
        except urllib.error.HTTPError as err:
            raw = err.read() if hasattr(err, "read") else b""
            try:
                body = json.loads(raw.decode("utf-8", "ignore"))
            except Exception:
                body = {"error": f"artifact download failed: HTTP {err.code}"}
            return err.code, "application/json", json.dumps(body, ensure_ascii=False).encode("utf-8")
        except Exception as exc:
            return 502, "application/json", json.dumps({"error": f"artifact download failed: {exc}"}).encode("utf-8")

    # ------------------------------------------------------------------
    # Webhook HTTP server
    # ------------------------------------------------------------------
    def start_webhook_server(self):
        if not any(p.capabilities.webhooks for p in self.providers):
            return None
        conf = self.cfg.get("webhook") or {}
        bind = conf.get("bind", "127.0.0.1")
        port = int(conf.get("port", 8090))
        core = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, fmt, *args):
                return

            def _handle(self, method):
                path = self.path
                body = b""
                if method == "POST":
                    try:
                        length = int(self.headers.get("Content-Length", 0))
                    except Exception:
                        length = 0
                    body = self.rfile.read(length) if length > 0 else b""
                clean_path = path.split("?", 1)[0]
                parts = clean_path.strip("/").split("/")
                headers = {k.lower(): v for k, v in self.headers.items()}
                if clean_path in ("/", "/index.html"):
                    self._respond(WebhookResponse(302, b"", content_type="text/plain", headers={"Location": "/h5/"}))
                    return
                if parts and parts[0] == "h5":
                    rel = "/".join(parts[1:]) if len(parts) > 1 else "index.html"
                    if not rel:
                        rel = "index.html"
                    found = core.h5_static_file(rel)
                    if not found:
                        self._respond(WebhookResponse(404, {"error": "h5 asset not found"}))
                    else:
                        ctype, raw = found
                        self._respond(WebhookResponse(200, raw, content_type=ctype, headers={"Cache-Control": "no-cache"}))
                    return
                if len(parts) >= 2 and parts[:2] == ["api", "h5"]:
                    sp = urllib.parse.urlsplit(path)
                    q = {k: v[0] for k, v in urllib.parse.parse_qs(sp.query).items() if v}
                    if not core.h5_token_ok(headers, q):
                        self._respond(WebhookResponse(401, {"error": "unauthorized panel token"}))
                        return
                    try:
                        if parts == ["api", "h5", "tasks"] and method == "GET":
                            st, data = core.integration_roots()
                            self._respond(WebhookResponse(st, data))
                            return
                        if len(parts) == 4 and parts[:3] == ["api", "h5", "tasks"] and method == "GET":
                            st, data = core.integration_root(parts[3])
                            self._respond(WebhookResponse(st, data))
                            return
                        if parts == ["api", "h5", "actions"] and method == "POST":
                            try:
                                payload = json.loads(body.decode("utf-8")) if body else {}
                            except Exception:
                                self._respond(WebhookResponse(400, {"ok": False, "error": "invalid json"}))
                                return
                            st, data = core.h5_action(payload if isinstance(payload, dict) else {})
                            self._respond(WebhookResponse(st, data))
                            return
                        if parts == ["api", "h5", "deliverables"] and method == "GET":
                            st, data = core.deliverables_list(q)
                            self._respond(WebhookResponse(st, data))
                            return
                        if len(parts) == 5 and parts[:3] == ["api", "h5", "deliverables"] and parts[4] == "bundle.zip" and method == "GET":
                            st, ctype, raw = core.deliverable_zip(parts[3])
                            self._respond(WebhookResponse(st, raw, content_type=ctype))
                            return
                        if len(parts) == 4 and parts[:3] == ["api", "h5", "deliverables"] and method == "GET":
                            st, data = core.deliverable_detail(parts[3])
                            self._respond(WebhookResponse(st, data))
                            return
                        if len(parts) == 5 and parts[:3] == ["api", "h5", "artifacts"] and parts[4] == "download" and method == "GET":
                            st, ctype, raw = core.integration_artifact(parts[3])
                            self._respond(WebhookResponse(st, raw, content_type=ctype))
                            return
                        if len(parts) == 6 and parts[:3] == ["api", "h5", "renderers"] and parts[5] == "bundle.html" and method == "GET":
                            html = core.h5_renderer_bundle(parts[3], parts[4])
                            if html is None:
                                self._respond(WebhookResponse(404, {"error": "renderer not found"}))
                            else:
                                self._respond(WebhookResponse(
                                    200,
                                    html.encode("utf-8"),
                                    content_type="text/html; charset=utf-8",
                                    headers={
                                        "Content-Security-Policy": "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:",
                                        "X-Content-Type-Options": "nosniff",
                                        "Cache-Control": "no-cache",
                                    },
                                ))
                            return
                        self._respond(WebhookResponse(404, {"error": "unknown h5 endpoint"}))
                    except Exception as exc:
                        log("h5 api error", exc)
                        self._respond(WebhookResponse(500, {"error": str(exc)}))
                    return
                if len(parts) >= 2 and parts[0] == "api" and parts[1] == "integration":
                    if not core.integration_token_ok(headers):
                        self._respond(WebhookResponse(401, {"error": "unauthorized"}))
                        return
                    try:
                        if parts == ["api", "integration", "health"] and method == "GET":
                            self._respond(WebhookResponse(200, {"ok": True, "service": "super-agent-bridge"}))
                            return
                        if parts == ["api", "integration", "roots"] and method == "GET":
                            st, data = core.integration_roots()
                            self._respond(WebhookResponse(st, data))
                            return
                        if len(parts) == 4 and parts[:3] == ["api", "integration", "roots"] and method == "GET":
                            st, data = core.integration_root(parts[3])
                            self._respond(WebhookResponse(st, data))
                            return
                        if parts == ["api", "integration", "actions"] and method == "POST":
                            try:
                                payload = json.loads(body.decode("utf-8")) if body else {}
                            except Exception:
                                self._respond(WebhookResponse(400, {"ok": False, "error": "invalid json"}))
                                return
                            st, data = core.integration_action(payload if isinstance(payload, dict) else {})
                            self._respond(WebhookResponse(st, data))
                            return
                        if len(parts) == 5 and parts[:3] == ["api", "integration", "artifacts"] and parts[4] == "download" and method == "GET":
                            st, ctype, raw = core.integration_artifact(parts[3])
                            self._respond(WebhookResponse(st, raw, content_type=ctype))
                            return
                        if parts == ["api", "integration", "deliverables"] and method == "GET":
                            sp = urllib.parse.urlsplit(path)
                            q = {k: v[0] for k, v in urllib.parse.parse_qs(sp.query).items() if v}
                            st, data = core.deliverables_list(q)
                            self._respond(WebhookResponse(st, data))
                            return
                        if len(parts) == 5 and parts[:3] == ["api", "integration", "deliverables"] and parts[4] == "bundle.zip" and method == "GET":
                            st, ctype, raw = core.deliverable_zip(parts[3])
                            self._respond(WebhookResponse(st, raw, content_type=ctype))
                            return
                        if len(parts) == 4 and parts[:3] == ["api", "integration", "deliverables"] and method == "GET":
                            st, data = core.deliverable_detail(parts[3])
                            self._respond(WebhookResponse(st, data))
                            return
                        if parts == ["api", "integration", "renderers", "enable"] and method == "POST":
                            try:
                                payload = json.loads(body.decode("utf-8")) if body else {}
                            except Exception:
                                self._respond(WebhookResponse(400, {"ok": False, "error": "invalid json"}))
                                return
                            st, data = core.enable_renderer(payload if isinstance(payload, dict) else {})
                            self._respond(WebhookResponse(st, data))
                            return
                        if len(parts) >= 6 and parts[:3] == ["api", "integration", "renderers"] and method == "GET":
                            rel = "/".join(urllib.parse.unquote(p) for p in parts[5:])
                            st, ctype, raw = core.integration_renderer_file(parts[3], parts[4], rel)
                            self._respond(WebhookResponse(st, raw, content_type=ctype))
                            return
                        self._respond(WebhookResponse(404, {"error": "unknown integration endpoint"}))
                    except Exception as exc:
                        log("integration api error", exc)
                        self._respond(WebhookResponse(500, {"error": str(exc)}))
                    return
                provider = None
                if len(parts) >= 2 and parts[0] == "webhooks":
                    pname = parts[1]
                    provider = core.provider_by_name.get(pname) or core.provider_by_name.get(
                        {"wechat_work": "wecom"}.get(pname, pname)
                    )
                if not provider:
                    self._respond(WebhookResponse(404, {"error": "unknown webhook"}))
                    return
                headers = {k.lower(): v for k, v in self.headers.items()}
                try:
                    result = provider.handle_webhook(path, headers, body)
                    for evt in result.events or []:
                        core.event_queue.put(("event", provider, evt))
                    responses = []
                    for act in result.actions or []:
                        responses.append(core.handle_action(provider, act))
                    if responses:
                        result = responses[0]
                    self._respond(result)
                except Exception as exc:
                    log("webhook error", provider.name, exc)
                    self._respond(WebhookResponse(500, {"error": str(exc)}))

            def _respond(self, result: WebhookResponse):
                body = result.body
                if not isinstance(body, (str, bytes)):
                    body = json.dumps(body if body is not None else {}, ensure_ascii=False)
                raw = body.encode("utf-8") if isinstance(body, str) else body
                self.send_response(result.status)
                self.send_header("Content-Type", result.content_type)
                self.send_header("Content-Length", str(len(raw)))
                for hk, hv in (result.headers or {}).items():
                    self.send_header(hk, hv)
                self.end_headers()
                try:
                    self.wfile.write(raw)
                except Exception:
                    pass

            def do_POST(self):
                self._handle("POST")

            def do_GET(self):
                self._handle("GET")

        server = _WebhookHTTPServer((bind, port), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        log(f"webhook server listening on {bind}:{port}")
        return server

    # ------------------------------------------------------------------
    # Main loop
    # ------------------------------------------------------------------
    def run(self):
        log("bridge started; config=", self.config_path, "providers=", [p.name for p in self.providers])
        self.start_webhook_server()
        while True:
            try:
                while True:
                    kind, provider, item = self.event_queue.get_nowait()
                    if kind == "event":
                        self.handle_inbound(provider, item)
            except queue.Empty:
                pass
            for provider in self.providers:
                if not provider.capabilities.polling:
                    continue
                try:
                    events = provider.poll()
                except Exception as exc:
                    log(provider.name, "poll error:", exc)
                    continue
                state_key = STATE_KEYS.get(provider.name, provider.name)
                seen = self.state.setdefault("seen", {}).setdefault(state_key, {})
                baseline_flags = self.state.setdefault("baseline", {})
                baseline = not baseline_flags.get(state_key)
                for evt in events:
                    with self.lock:
                        if evt.event_id in seen:
                            continue
                        seen[evt.event_id] = True
                    if baseline:
                        continue
                    try:
                        self.handle_inbound(provider, evt)
                    except Exception as exc:
                        log(provider.name, "handle inbound error:", exc)
                if baseline:
                    baseline_flags[state_key] = True
                    self.save_state()
                    log(provider.name, "baseline done")
            try:
                self.relay_agent_messages()
            except Exception as exc:
                log("relay error:", exc)
            self.save_state()
            time.sleep(2)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", default=os.path.join(".run", "im-poc", "bridge", "config.json"))
    args = ap.parse_args()
    BridgeCore(args.config).run()


if __name__ == "__main__":
    main()
