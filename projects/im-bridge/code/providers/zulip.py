"""Zulip provider (polling streams; topic-based)."""
from __future__ import annotations

import base64
import json
import ssl
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone

from models import (
    ChatProvider,
    InboundMessage,
    OutboundMessage,
    ProviderCapabilities,
    WebhookResponse,
)


def _http(method, url, body=None, headers=None, verify_tls=False, timeout=15):
    req = urllib.request.Request(url, data=body, method=method, headers=headers or {})
    ctx = None if verify_tls else ssl._create_unverified_context()
    try:
        with urllib.request.urlopen(req, timeout=timeout, context=ctx) as resp:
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


def _form(method, url, form, headers=None, verify_tls=False):
    hdrs = {"Content-Type": "application/x-www-form-urlencoded"}
    hdrs.update(headers or {})
    data = urllib.parse.urlencode(
        {k: (json.dumps(v) if isinstance(v, (list, dict)) else v) for k, v in form.items()}
    ).encode("utf-8")
    return _http(method, url, data, hdrs, verify_tls)


class ZulipProvider(ChatProvider):
    name = "zulip"
    capabilities = ProviderCapabilities(cards=True, buttons=False, update=False, threads=True, polling=True)

    def __init__(self, config):
        super().__init__(config)
        self.base = (self.config.get("base_url") or "").rstrip("/")
        self.verify = bool(self.config.get("verify_tls", False))
        self.streams = self.config.get("streams") or {}
        self.admin_email = self.config.get("admin_email") or ""
        self.admin_key = self.config.get("admin_api_key") or ""
        self.bot_ids = {b.get("user_id") for b in self.bots.values()}

    def _admin_headers(self):
        token = base64.b64encode(f"{self.admin_email}:{self.admin_key}".encode()).decode()
        return {"Authorization": "Basic " + token}

    def poll(self):
        if not self.base or not self.admin_key:
            return []
        patterns = []
        for key, b in self.bots.items():
            for name in (b.get("display_name"), b.get("email"), key):
                if name:
                    patterns.append((key, name))
        patterns.sort(key=lambda x: -len(x[1]))
        events = []
        for stream_name, stream_id in self.streams.items():
            narrow = json.dumps([{"operator": "stream", "operand": stream_name}])
            qs = urllib.parse.urlencode(
                {"narrow": narrow, "anchor": "newest", "num_before": 50, "num_after": 0, "apply_markdown": "false"}
            )
            status, data = _http(
                "GET", f"{self.base}/api/v1/messages?{qs}", headers=self._admin_headers(), verify_tls=self.verify
            )
            if status != 200 or not isinstance(data, dict):
                continue
            messages = sorted(data.get("messages") or [], key=lambda m: m.get("id", 0))
            for msg in messages:
                if msg.get("type") != "stream" or msg.get("sender_id") in self.bot_ids:
                    continue
                content = msg.get("content") or ""
                mentioned = None
                for key, name in patterns:
                    pats = [f"@**{name}**", f"@_**{name}**", f"@{name}"]
                    if any(p in content for p in pats):
                        mentioned = key
                        for p in pats:
                            content = content.replace(p, "")
                        break
                if not mentioned:
                    continue
                topic = msg.get("subject") or msg.get("topic") or "IM 接入"
                stream_id_actual = msg.get("stream_id") or stream_id
                history = []
                for prev in messages:
                    if prev.get("id", 0) >= msg.get("id", 0):
                        break
                    if (prev.get("subject") or prev.get("topic")) != topic or prev.get("type") != "stream":
                        continue
                    history.append(
                        {
                            "role": "agent" if prev.get("sender_id") in self.bot_ids else "human",
                            "speaker": prev.get("sender_full_name") or "?",
                            "text": (prev.get("content") or "")[:500],
                        }
                    )
                ts = msg.get("timestamp")
                created = (
                    datetime.fromtimestamp(ts, timezone.utc).isoformat()
                    if ts
                    else datetime.now(timezone.utc).isoformat()
                )
                origin = {
                    "platform": "zulip",
                    "kind": "stream",
                    "stream_id": stream_id_actual,
                    "stream_name": stream_name,
                    "topic": topic,
                    "human_user_id": msg.get("sender_id"),
                    "human_name": msg.get("sender_full_name") or "Zulip 用户",
                }
                events.append(
                    InboundMessage(
                        provider=self.name,
                        event_id=str(msg.get("id")),
                        conversation_key=f"zulip:{stream_id_actual}:{topic}",
                        sender_id=str(msg.get("sender_id")),
                        sender_name=msg.get("sender_full_name") or "Zulip 用户",
                        text=content.strip(),
                        mentions=[mentioned],
                        is_dm=False,
                        history=history[-20:],
                        created_at=created,
                        origin=origin,
                        raw=msg,
                    )
                )
        return events

    def send(self, message: OutboundMessage, origin=None):
        if not origin:
            return None
        bot = self.bots.get(message.sender_key) or self.bots.get("worker")
        if not bot:
            return None
        headers = {
            "Authorization": "Basic "
            + base64.b64encode(f"{bot.get('email')}:{bot.get('api_key')}".encode()).decode()
        }
        card = message.card
        body = message.text or ""
        if card:
            body = card.summary or ""
            if card.fields:
                body += "\n\n" + "\n".join(f"**{k}**：{v}" for k, v in card.fields)
            if card.artifacts:
                body += "\n\n**产物**：\n" + "\n".join(
                    f"- [{a.get('name')}]({a.get('url') or a.get('download_url') or ''})" for a in card.artifacts
                )
            for act in card.actions[:5]:
                if act.get("url"):
                    body += f"\n- [{act.get('label')}]({act.get('url')})"
        form = {"content": body[:9000]}
        if origin.get("kind") == "stream":
            form.update({"type": "stream", "to": origin.get("stream_id"), "topic": origin.get("topic") or "IM 接入"})
        else:
            form.update({"type": "private", "to": [origin.get("human_user_id")]})
        status, data = _form(
            "POST", f"{self.base}/api/v1/messages", form, headers=headers, verify_tls=self.verify
        )
        if status not in (200, 201) or not isinstance(data, dict) or data.get("result") != "success":
            return None
        return {"message_id": data.get("id")}

    def handle_webhook(self, path, headers, body):
        return WebhookResponse(404, {"error": "zulip uses polling"})
