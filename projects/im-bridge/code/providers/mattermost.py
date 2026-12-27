"""Mattermost provider (polling channels + bot DMs, interactive attachments)."""
from __future__ import annotations

import json
import re
import urllib.request
import urllib.error
from datetime import datetime, timezone

from models import (
    ActionEvent,
    ChatProvider,
    InboundMessage,
    OutboundMessage,
    ProviderCapabilities,
    TaskCard,
    WebhookResponse,
)


def _http(method, url, body=None, token=None, timeout=15):
    data = json.dumps(body).encode("utf-8") if body is not None else None
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", "ignore")
            return resp.status, (json.loads(raw) if raw else {})
    except urllib.error.HTTPError as err:
        raw = err.read().decode("utf-8", "ignore")
        try:
            return err.code, json.loads(raw) if raw else {}
        except Exception:
            return err.code, raw


class MattermostProvider(ChatProvider):
    name = "mattermost"
    capabilities = ProviderCapabilities(cards=True, buttons=True, update=True, threads=True, polling=True, webhooks=True)

    def __init__(self, config):
        super().__init__(config)
        self.base = (self.config.get("base_url") or "").rstrip("/")
        self.admin_token = self.config.get("admin_token") or ""
        self.channels = self.config.get("channels") or {}
        self._user_cache = {}

    def _bot_ids(self):
        return {b.get("user_id") for b in self.bots.values()}

    def _user(self, uid):
        if uid in self._user_cache:
            return self._user_cache[uid]
        status, data = _http("GET", f"{self.base}/api/v4/users/{uid}", token=self.admin_token)
        if status == 200 and isinstance(data, dict):
            name = data.get("nickname") or data.get("first_name") or data.get("username") or uid
            self._user_cache[uid] = (data.get("username", uid), name)
            return self._user_cache[uid]
        return (uid, uid)

    def poll(self):
        if not self.base or not self.admin_token:
            return []
        bot_by_username = {b.get("username", "").lower(): key for key, b in self.bots.items()}
        bot_ids = self._bot_ids()
        targets = [(name, cid, None) for name, cid in self.channels.items()]
        seen_dm = set()
        for bkey, bot in self.bots.items():
            uid = bot.get("user_id")
            if not uid:
                continue
            st, chs = _http("GET", f"{self.base}/api/v4/users/{uid}/channels", token=self.admin_token)
            if st != 200 or not isinstance(chs, list):
                continue
            for ch in chs:
                if ch.get("type") == "D" and ch.get("id") and ch["id"] not in seen_dm:
                    seen_dm.add(ch["id"])
                    targets.append((f"DM/{bkey}", ch["id"], bkey))
        events = []
        for name, channel_id, dm_bot_key in targets:
            status, data = _http(
                "GET", f"{self.base}/api/v4/channels/{channel_id}/posts?per_page=40", token=self.admin_token
            )
            if status != 200 or not isinstance(data, dict):
                continue
            posts = data.get("posts") or {}
            order = data.get("order") or []
            ordered = [posts[pid] for pid in order if pid in posts]
            ordered.sort(key=lambda p: p.get("create_at", 0))
            for post in ordered:
                pid = post.get("id")
                if not pid or post.get("type"):
                    continue
                if post.get("user_id") in bot_ids:
                    continue
                if str((post.get("props") or {}).get("from_bot", "")).lower() == "true":
                    continue
                message = post.get("message") or ""
                mentions = []
                if dm_bot_key:
                    mentions = [dm_bot_key]
                else:
                    for match in re.finditer(r"@([A-Za-z0-9_-]+)", message):
                        key = bot_by_username.get(match.group(1).lower())
                        if key and key not in mentions:
                            mentions.append(key)
                    if not mentions:
                        continue
                clean = re.sub(r"@([A-Za-z0-9_-]+)", "", message).strip() if not dm_bot_key else message.strip()
                username, display = self._user(post.get("user_id"))
                root_id = (post.get("root_id") or None) if dm_bot_key else (post.get("root_id") or pid)
                history = []
                for p in ordered:
                    if p.get("id") == pid:
                        break
                    related = True if dm_bot_key else (p.get("root_id") == root_id or p.get("id") == root_id)
                    if related and not p.get("type") and p.get("message"):
                        is_agent = p.get("user_id") in bot_ids
                        history.append(
                            {
                                "role": "agent" if is_agent else "human",
                                "speaker": self._user(p.get("user_id"))[1],
                                "text": (p.get("message") or "")[:500],
                            }
                        )
                created = datetime.fromtimestamp(
                    post.get("create_at", int(datetime.now(timezone.utc).timestamp() * 1000)) / 1000,
                    timezone.utc,
                ).isoformat()
                origin = {
                    "platform": "mattermost",
                    "kind": "dm" if dm_bot_key else "channel",
                    "dm_bot_key": dm_bot_key,
                    "channel_id": channel_id,
                    "channel_name": name,
                    "thread_root_id": root_id,
                    "human_user_id": post.get("user_id"),
                    "human_name": display,
                }
                ckey = f"mm:{channel_id}:{root_id or 'main'}"
                events.append(
                    InboundMessage(
                        provider=self.name,
                        event_id=str(pid),
                        conversation_key=ckey,
                        sender_id=post.get("user_id"),
                        sender_name=display,
                        text=clean or message.strip(),
                        mentions=mentions,
                        is_dm=bool(dm_bot_key),
                        history=history[-20:],
                        created_at=created,
                        origin=origin,
                        raw=post,
                    )
                )
        return events

    def _render(self, msg: OutboundMessage, origin):
        card = msg.card
        bot = self.bots.get(msg.sender_key) or self.bots.get("worker") or {}
        target = origin or {}
        payload = {
            "channel_id": target.get("channel_id"),
            "message": (msg.text or (card.summary if card else "") or "")[:16000],
        }
        if target.get("thread_root_id") and target.get("kind") != "dm":
            payload["root_id"] = target["thread_root_id"]
        if card:
            color = {"running": "#e8a33d", "done": "#36a64f", "failed": "#d24b4e"}.get(card.status, "#3b82f6")
            body = card.summary or ""
            if card.fields:
                body += "\n\n" + "\n".join(f"**{k}**：{v}" for k, v in card.fields)
            if card.artifacts:
                lines = []
                for a in card.artifacts:
                    url = a.get("url") or a.get("download_url") or ""
                    name = a.get("name") or "artifact"
                    size = a.get("size_bytes") or a.get("size")
                    extra = f" ({size} bytes)" if size else ""
                    lines.append(f"- [{name}]({url}){extra}" if url else f"- {name}{extra}")
                body += "\n\n**产物**：\n" + "\n".join(lines)
            if card.deployment and (card.deployment.get("url") or card.deployment.get("health_url")):
                body += f"\n\n**部署**：{card.deployment.get('url') or card.deployment.get('health_url')}"
            actions = []
            callback = self.callback_url("/webhooks/mattermost/action")
            for act in (card.actions or [])[:5]:
                if act.get("url"):
                    # Mattermost attachment actions do not support URL; render as markdown link in text.
                    body += f"\n\n[{act.get('label')}]({act.get('url')})"
                    continue
                if callback:
                    actions.append(
                        {
                            "id": act.get("id") or "action",
                            "name": act.get("label") or act.get("id") or "操作",
                            "type": "button",
                            "integration": {
                                "url": callback,
                                "context": {
                                    "action": act.get("id"),
                                    "root_id": act.get("root_id") or (act.get("value") or {}).get("root_id", ""),
                                    **(act.get("value") or {}),
                                },
                            },
                        }
                    )
            attachment = {"color": color, "title": card.title or card.subtitle or "Super Agent", "text": body[:15000]}
            if actions:
                attachment["actions"] = actions
            payload["props"] = {"attachments": [attachment]}
        return payload

    def send(self, message: OutboundMessage, origin=None):
        if not origin or not origin.get("channel_id"):
            return None
        bot = self.bots.get(message.sender_key) or self.bots.get("worker")
        token = (bot or {}).get("token")
        if not token:
            return None
        payload = self._render(message, origin)
        status, data = _http("POST", f"{self.base}/api/v4/posts", payload, token=token)
        if status not in (200, 201) or not isinstance(data, dict):
            return None
        return {"post_id": data.get("id"), "channel_id": origin.get("channel_id")}

    def update(self, ref, message: OutboundMessage, origin=None):
        if not ref or not ref.get("post_id"):
            return False
        bot = self.bots.get(message.sender_key) or self.bots.get("worker")
        token = (bot or {}).get("token")
        if not token:
            return False
        payload = self._render(message, origin)
        payload.pop("channel_id", None)
        payload.pop("root_id", None)
        status, data = _http("PUT", f"{self.base}/api/v4/posts/{ref['post_id']}/patch", payload, token=token)
        return status == 200

    def handle_webhook(self, path, headers, body):
        try:
            data = json.loads(body.decode("utf-8"))
        except Exception:
            return WebhookResponse(400, {"error": "invalid json"})
        ctx = data.get("context") or {}
        action = ActionEvent(
            provider=self.name,
            action=ctx.get("action") or data.get("action") or "",
            root_id=ctx.get("root_id") or data.get("root_id") or "",
            user_id=data.get("user_id") or "",
            user_name=data.get("user_name") or "",
            value=ctx,
            raw=data,
        )
        return WebhookResponse(200, None, events=[], actions=[action] if action.action else [])

    def action_response(self, action, text):
        return WebhookResponse(200, {"ephemeral_text": text})
