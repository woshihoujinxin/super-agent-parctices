"""Feishu/Lark provider: event webhook + interactive message cards (+ optional app API).

Supports:
- inbound message events (im.message.receive_v1) via configured webhook (verification_token check;
  URL verification challenge handled; encryption/encrypt_key not implemented in stdlib POC)
- mention mapping to canonical agent keys via bot names/open_ids/mention keys
- outbound interactive cards via custom-bot webhook_url and/or Open Platform app API
  (app_id/app_secret: tenant_access_token, send/reply messages, optional card update)
- interactive card action callbacks -> normalized ActionEvent
- artifacts rendered as links/download buttons in cards (app API file upload can be added later)
"""
from __future__ import annotations

import json
import re
import time
import urllib.error
import urllib.request

from models import (
    ActionEvent,
    ChatProvider,
    InboundMessage,
    OutboundMessage,
    ProviderCapabilities,
    TaskCard,
    WebhookResponse,
)

DEFAULT_API = "https://open.feishu.cn/open-apis"


def _http(method, url, payload=None, headers=None, timeout=15):
    data = None
    hdrs = dict(headers or {})
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        hdrs.setdefault("Content-Type", "application/json; charset=utf-8")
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


class FeishuProvider(ChatProvider):
    name = "feishu"
    capabilities = ProviderCapabilities(cards=True, buttons=True, update=True, threads=True, webhooks=True)

    def __init__(self, config):
        super().__init__(config)
        self.api_base = (self.config.get("api_base") or DEFAULT_API).rstrip("/")
        self.webhook_url = self.config.get("webhook_url") or ""
        self.app_id = self.config.get("app_id") or ""
        self.app_secret = self.config.get("app_secret") or ""
        self.verification_token = self.config.get("verification_token") or ""
        # Card JSON 2.0 (CardKit) is the default for new integrations; set
        # "card_v2": false to fall back to the legacy v1 card format.
        self.card_v2 = bool(self.config.get("card_v2", True))
        self._token_cache = {"token": "", "expires_at": 0.0}

    # ---------------- outbound ----------------
    def _card_color(self, status):
        return {"running": "orange", "done": "green", "failed": "red"}.get(status, "blue")

    def _render_card(self, card: TaskCard):
        elements = []
        summary = card.summary or ""
        fields_text = "\n".join(f"**{k}**：{v}" for k, v in card.fields)
        md = "\n\n".join(x for x in (summary, fields_text) if x)
        if md:
            elements.append({"tag": "div", "text": {"tag": "lark_md", "content": md[:4000]}})
        if card.artifacts:
            lines = []
            for a in card.artifacts[:12]:
                url = a.get("url") or a.get("download_url") or ""
                name = a.get("name") or "artifact"
                if url:
                    lines.append(f"- [{name}]({url})")
                else:
                    lines.append(f"- {name}")
            elements.append({"tag": "div", "text": {"tag": "lark_md", "content": "**产物**\n" + "\n".join(lines)}})
        if card.deployment and (card.deployment.get("url") or card.deployment.get("health_url")):
            url = card.deployment.get("url") or card.deployment.get("health_url")
            elements.append({"tag": "div", "text": {"tag": "lark_md", "content": f"**部署**：[{url}]({url})"}})
        actions = []
        for act in card.actions[:5]:
            if act.get("url"):
                actions.append(
                    {
                        "tag": "button",
                        "text": {"tag": "plain_text", "content": act.get("label") or "打开"},
                        "type": "default",
                        "url": act.get("url"),
                    }
                )
            else:
                actions.append(
                    {
                        "tag": "button",
                        "text": {"tag": "plain_text", "content": act.get("label") or act.get("id") or "操作"},
                        "type": "primary" if act.get("style") == "primary" else "default",
                        "value": {
                            "action": act.get("id"),
                            "root_id": act.get("root_id") or (act.get("value") or {}).get("root_id", ""),
                            **(act.get("value") or {}),
                        },
                    }
                )
        if actions:
            elements.append({"tag": "action", "actions": actions})
        if card.footer:
            elements.append({"tag": "note", "elements": [{"tag": "plain_text", "content": card.footer}]})
        return {
            "config": {"wide_screen_mode": True, "update_multi": True},
            "header": {
                "title": {"tag": "plain_text", "content": card.title or card.subtitle or "Super Agent"},
                "template": self._card_color(card.status),
            },
            "elements": elements,
        }

    def _tenant_token(self):
        if not (self.app_id and self.app_secret):
            return ""
        now = time.time()
        if self._token_cache["token"] and now < self._token_cache["expires_at"] - 60:
            return self._token_cache["token"]
        status, data = _http(
            "POST",
            f"{self.api_base}/auth/v3/tenant_access_token/internal",
            {"app_id": self.app_id, "app_secret": self.app_secret},
        )
        if status == 200 and isinstance(data, dict) and data.get("tenant_access_token"):
            self._token_cache = {
                "token": data["tenant_access_token"],
                "expires_at": now + int(data.get("expire", 7200)),
            }
            return self._token_cache["token"]
        return ""

    def _render_card_v2(self, card: TaskCard):
        """Card JSON 2.0 task tracker card (in-chat DAG/status/artifacts/actions)."""
        template = {
            "running": "orange",
            "done": "green",
            "failed": "red",
            "pending": "yellow",
        }.get(card.status, "blue")
        elements = []
        head_parts = []
        if card.subtitle:
            head_parts.append(card.subtitle)
        if card.summary:
            head_parts.append(card.summary[:3000])
        if card.fields:
            head_parts.append("\n".join(f"**{k}**：{v}" for k, v in card.fields[:8]))
        if head_parts:
            elements.append({"tag": "markdown", "content": "\n\n".join(head_parts)[:4000]})

        if card.nodes:
            icons = {
                "done": "✅",
                "running": "🔄",
                "failed": "❌",
                "pending": "⏳",
                "blocked": "⏸",
                "ready": "▶️",
                "cancelled": "⏹",
            }
            lines = []
            for n in card.nodes[:10]:
                status = str(n.get("status") or "pending")
                icon = icons.get(status, "•")
                title = n.get("title") or n.get("key") or "node"
                key = n.get("key") or ""
                attempt = n.get("attempt") or 0
                deps = n.get("deps") or []
                line = f"{icon} **{key} · {title}** — {status}"
                if attempt:
                    line += f" · attempt {attempt}"
                if deps:
                    line += f" · 依赖 {', '.join(str(d) for d in deps[:4])}"
                lines.append(line)
            elements.append({
                "tag": "collapsible_panel",
                "expanded": True,
                "header": {"title": {"tag": "markdown", "content": f"**DAG 执行过程（{len(card.nodes)} 节点）**"}},
                "elements": [{"tag": "markdown", "content": "\n".join(lines)}],
            })

        if card.artifacts:
            lines = []
            for a in card.artifacts[:12]:
                url = a.get("url") or a.get("download_url") or ""
                name = a.get("name") or "artifact"
                size = a.get("size_bytes")
                extra = f" ({size} B)" if size else ""
                lines.append(f"- [{name}]({url}){extra}" if url else f"- {name}{extra}")
            elements.append({"tag": "markdown", "content": "**交付物**\n" + "\n".join(lines)})
        if card.checks:
            passed = sum(1 for c in card.checks if c.get("passed"))
            lines = [f"- {'✅' if c.get('passed') else '❌'} {c.get('name') or 'check'}" for c in card.checks[:12]]
            elements.append({"tag": "markdown", "content": f"**Checks（{passed}/{len(card.checks)}）**\n" + "\n".join(lines)})
        if card.deployment and (card.deployment.get("url") or card.deployment.get("health_url")):
            url = card.deployment.get("url") or card.deployment.get("health_url")
            elements.append({"tag": "markdown", "content": f"**部署**：[{url}]({url})"})

        columns = []
        for act in card.actions[:5]:
            label = act.get("label") or act.get("id") or "操作"
            if act.get("url"):
                btn = {
                    "tag": "button",
                    "text": {"tag": "plain_text", "content": label},
                    "type": "default",
                    "behaviors": [{"type": "open_url", "default_url": act.get("url")}],
                }
            else:
                value = {
                    "action": act.get("id"),
                    "root_id": act.get("root_id") or (act.get("value") or {}).get("root_id", ""),
                    **(act.get("value") or {}),
                }
                btn = {
                    "tag": "button",
                    "text": {"tag": "plain_text", "content": label},
                    "type": "primary" if act.get("style") == "primary" else "default",
                    "behaviors": [{"type": "callback", "value": value}],
                }
            columns.append({"tag": "column", "width": "auto", "elements": [btn]})
        if columns:
            elements.append({"tag": "column_set", "flex_mode": "none", "horizontal_spacing": "8px", "columns": columns})
        if card.footer:
            elements.append({"tag": "markdown", "content": f"<font color='grey'>{card.footer}</font>"})
        return {
            "schema": "2.0",
            "config": {"update_multi": True, "width_mode": "fill"},
            "header": {
                "title": {"tag": "plain_text", "content": card.title or card.subtitle or "Super Agent"},
                "template": template,
            },
            "body": {"elements": elements},
        }

    def _render(self, card):
        return self._render_card_v2(card) if self.card_v2 else self._render_card(card)

    def send(self, message: OutboundMessage, origin=None):
        origin = origin or {}
        card = message.card
        if card:
            card_obj = self._render(card)
            msg_type = "interactive"
            content = card_obj  # for webhook; app API needs JSON string
        else:
            msg_type = "text"
            content = {"text": message.text or ""}
        token = self._tenant_token()
        if token:
            headers = {"Authorization": "Bearer " + token}
            chat_id = origin.get("chat_id") or self.config.get("default_chat_id")
            reply_to = origin.get("message_id")
            if reply_to and origin.get("kind") != "dm":
                # reply under original message (thread-like)
                payload = {
                    "msg_type": msg_type,
                    "content": json.dumps(content if msg_type == "interactive" else content, ensure_ascii=False),
                }
                url = f"{self.api_base}/im/v1/messages/{reply_to}/reply"
                status, data = _http("POST", url, payload, headers=headers)
                if status == 200 and isinstance(data, dict) and data.get("code") == 0:
                    return {"message_id": (data.get("data") or {}).get("message_id"), "mode": "app-reply"}
            if chat_id:
                payload = {
                    "receive_id": chat_id,
                    "msg_type": msg_type,
                    "content": json.dumps(content, ensure_ascii=False),
                }
                status, data = _http(
                    "POST", f"{self.api_base}/im/v1/messages?receive_id_type=chat_id", payload, headers=headers
                )
                if status == 200 and isinstance(data, dict) and data.get("code") == 0:
                    return {"message_id": (data.get("data") or {}).get("message_id"), "mode": "app-chat"}
        if self.webhook_url:
            if msg_type == "interactive":
                payload = {"msg_type": "interactive", "card": content}
            else:
                payload = {"msg_type": "text", "content": content}
            status, data = _http("POST", self.webhook_url, payload)
            if status == 200 and isinstance(data, dict) and data.get("code", data.get("StatusCode", 0)) == 0:
                return {"mode": "webhook", "raw": data}
            return None
        return None

    def update(self, ref, message: OutboundMessage, origin=None):
        mid = (ref or {}).get("message_id")
        token = self._tenant_token()
        if not mid or not token or not message.card:
            return False
        content = json.dumps(self._render(message.card), ensure_ascii=False)
        status, data = _http(
            "PATCH",
            f"{self.api_base}/im/v1/messages/{mid}",
            {"content": content},
            headers={"Authorization": "Bearer " + token},
        )
        return status == 200 and isinstance(data, dict) and data.get("code") == 0

    # ---------------- inbound ----------------
    def _resolve_mentions(self, mentions, text):
        keys = []
        for m in mentions or []:
            name = (m.get("name") or "").strip()
            mid = (m.get("id") or {}).get("open_id") or ""
            key_id = m.get("key") or ""
            matched = None
            for key, bot in self.bots.items():
                if mid and bot.get("open_id") == mid:
                    matched = key
                    break
                names = [bot.get("name"), bot.get("display_name"), bot.get("username")] + list(
                    bot.get("mention_keys") or []
                )
                if name and name in [n for n in names if n]:
                    matched = key
                    break
            if matched:
                keys.append(matched)
                if key_id:
                    text = text.replace(key_id, "")
                if name:
                    text = text.replace("@" + name, "")
        for key in keys:
            if key in text:
                text = text.replace("@" + key, "")
        return keys, text.strip()

    def _parse_message_event(self, data):
        header = data.get("header") or {}
        event_type = header.get("event_type")
        event = data.get("event") or {}
        if event_type not in (None, "im.message.receive_v1"):
            return None
        sender = event.get("sender") or {}
        if sender.get("sender_type") not in (None, "user"):
            return None
        message = event.get("message") or {}
        msg_type = message.get("message_type") or "text"
        raw_content = message.get("content") or "{}"
        try:
            content = json.loads(raw_content) if isinstance(raw_content, str) else raw_content
        except Exception:
            content = {"text": str(raw_content)}
        if msg_type == "text":
            text = content.get("text") or ""
        elif msg_type == "post":
            # rich text: concatenate text tags
            parts = []
            post = content.get("zh_cn") or content.get("en_us") or content
            for para in (post.get("content") or []):
                for node in para:
                    if isinstance(node, dict) and node.get("tag") == "text":
                        parts.append(node.get("text") or "")
            text = "".join(parts)
        else:
            text = content.get("text") or ""
        if not text.strip():
            return None
        mentions, clean = self._resolve_mentions(message.get("mentions"), text)
        chat_id = message.get("chat_id") or ""
        chat_type = message.get("chat_type") or "group"
        thread_id = message.get("thread_id") or message.get("root_id") or ""
        mid = message.get("message_id") or header.get("event_id") or ""
        sender_open = ((sender.get("sender_id") or {}).get("open_id")) or ""
        created_ms = message.get("create_time")
        created = (
            time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(int(created_ms) / 1000))
            if created_ms
            else time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        )
        is_dm = chat_type == "p2p"
        origin = {
            "platform": "feishu",
            "kind": "dm" if is_dm else "chat",
            "chat_id": chat_id,
            "thread_id": thread_id,
            "message_id": mid,
            "human_open_id": sender_open,
        }
        return InboundMessage(
            provider=self.name,
            event_id=str(header.get("event_id") or mid),
            conversation_key=f"feishu:{chat_id}:{thread_id or 'main'}",
            sender_id=sender_open,
            sender_name=sender_open,
            text=clean,
            mentions=mentions,
            is_dm=is_dm,
            history=[],
            created_at=created,
            origin=origin,
            raw=data,
        )

    def _parse_action(self, data):
        # Supports both the legacy card callback shape ({action, open_id}) and
        # the event-v2 callback shape ({schema:"2.0", header:{event_type:"card.action.trigger"}, event:{operator, action, context}}).
        event = data.get("event") if isinstance(data.get("event"), dict) else {}
        src = event if (isinstance(event.get("action"), dict) or isinstance(event.get("operator"), dict)) else data
        action = src.get("action") or {}
        value = action.get("value") if isinstance(action, dict) else {}
        if isinstance(value, str):
            try:
                value = json.loads(value)
            except Exception:
                value = {"action": value}
        value = value or {}
        act_id = value.get("action") or action.get("tag") or ""
        root_id = value.get("root_id") or ""
        operator = src.get("operator") or {}
        open_id = src.get("open_id") or operator.get("open_id") or data.get("open_id") or ""
        user_name = operator.get("name") or open_id
        return ActionEvent(
            provider=self.name,
            action=act_id,
            root_id=root_id,
            user_id=open_id,
            user_name=user_name,
            value=value,
            raw=data,
        )

    def handle_webhook(self, path, headers, body):
        try:
            data = json.loads(body.decode("utf-8"))
        except Exception:
            return WebhookResponse(400, {"error": "invalid json"})
        # URL verification
        if data.get("type") == "url_verification" or "challenge" in data:
            token = data.get("token")
            if self.verification_token and token and token != self.verification_token:
                return WebhookResponse(403, {"error": "invalid verification token"})
            return WebhookResponse(200, {"challenge": data.get("challenge")})
        header = data.get("header") or {}
        if self.verification_token and header.get("token") and header.get("token") != self.verification_token:
            return WebhookResponse(403, {"error": "invalid verification token"})
        # card action callback (legacy shape has top-level action + open_message_id;
        # event-v2 shape has header.event_type == "card.action.trigger" and event.action)
        event_type = str((data.get("header") or {}).get("event_type") or "")
        event = data.get("event") if isinstance(data.get("event"), dict) else {}
        if (
            "/action" in path
            or (isinstance(data.get("action"), dict) and "open_message_id" in data)
            or event_type == "card.action.trigger"
            or (isinstance(event.get("action"), dict) and event_type.startswith("card."))
        ):
            action = self._parse_action(data)
            return WebhookResponse(200, {"toast": {"type": "info", "content": "已收到"}}, actions=[action])
        event = self._parse_message_event(data)
        return WebhookResponse(200, {"code": 0}, events=[event] if event else [])

    def action_response(self, action, text):
        return WebhookResponse(200, {"toast": {"type": "info", "content": text}})
