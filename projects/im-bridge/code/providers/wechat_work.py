"""WeChat Work / 企业微信 provider (official WeCom app callback + group-robot webhook).

Note: personal WeChat has no official bot API. This provider targets 企业微信 (WeCom):
- inbound: app callback webhook (GET echostr verification; POST XML message; optional AES
  decryption via `cryptography` when dependencies are installed / configured)
- outbound: app message API (`message/send`, markdown) using corp_id/corp_secret/agent_id,
  or group robot webhook (`webhook_key`) for markdown cards; artifact download links in card.
- cards: WeCom markdown (limited markdown: bold/links/colors); `actions` with URLs rendered as links.
"""
from __future__ import annotations

import base64
import hashlib
import os
import re
import struct
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET

from models import (
    ActionEvent,
    ChatProvider,
    InboundMessage,
    OutboundMessage,
    ProviderCapabilities,
    WebhookResponse,
)

DEFAULT_API = "https://qyapi.weixin.qq.com/cgi-bin"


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


class WeComProvider(ChatProvider):
    name = "wecom"
    capabilities = ProviderCapabilities(cards=True, buttons=False, update=False, threads=False, webhooks=True)

    def __init__(self, config):
        super().__init__(config)
        self.api_base = (self.config.get("api_base") or DEFAULT_API).rstrip("/")
        self.corp_id = self.config.get("corp_id") or ""
        self.agent_id = self.config.get("agent_id") or ""
        self.corp_secret = self.config.get("corp_secret") or ""
        self.token = self.config.get("token") or ""
        self.encoding_aes_key = self.config.get("encoding_aes_key") or ""
        self.webhook_key = self.config.get("webhook_key") or ""
        self._token_cache = {"token": "", "expires_at": 0.0}

    # ---------------- outbound ----------------
    def _render_markdown(self, message: OutboundMessage, card=None):
        card = card if card is not None else message.card
        if not card:
            return message.text or ""
        lines = []
        title = card.title or card.subtitle or "Super Agent"
        color = {"running": "info", "done": "info", "failed": "warning"}.get(card.status, "info")
        lines.append(f'<font color="{color}">**{title}**</font>')
        if card.summary:
            lines.extend(["", card.summary])
        for k, v in card.fields:
            lines.append(f"\n**{k}**：{v}")
        if card.artifacts:
            lines.append("\n**产物**：")
            for a in card.artifacts[:12]:
                url = a.get("url") or a.get("download_url") or ""
                name = a.get("name") or "artifact"
                lines.append(f"- [{name}]({url})" if url else f"- {name}")
        if card.deployment and (card.deployment.get("url") or card.deployment.get("health_url")):
            url = card.deployment.get("url") or card.deployment.get("health_url")
            lines.append(f"\n**部署**：[{url}]({url})")
        for act in card.actions[:5]:
            if act.get("url"):
                lines.append(f"- [{act.get('label')}]({act.get('url')})")
        if card.footer:
            lines.append(f"\n<font color=\"comment\">{card.footer}</font>")
        return "\n".join(lines)[:3900]

    def _access_token(self):
        if not (self.corp_id and self.corp_secret):
            return ""
        now = time.time()
        if self._token_cache["token"] and now < self._token_cache["expires_at"] - 60:
            return self._token_cache["token"]
        qs = urllib.parse.urlencode({"corpid": self.corp_id, "corpsecret": self.corp_secret})
        status, data = _http("GET", f"{self.api_base}/gettoken?{qs}")
        if status == 200 and isinstance(data, dict) and data.get("access_token"):
            self._token_cache = {
                "token": data["access_token"],
                "expires_at": now + int(data.get("expires_in", 7200)),
            }
            return self._token_cache["token"]
        return ""

    def send(self, message: OutboundMessage, origin=None):
        origin = origin or {}
        md = self._render_markdown(message)
        token = self._access_token()
        if token and origin.get("user_id"):
            payload = {
                "touser": origin.get("user_id"),
                "msgtype": "markdown",
                "agentid": int(self.agent_id) if str(self.agent_id).isdigit() else self.agent_id,
                "markdown": {"content": md},
            }
            status, data = _http(
                "POST", f"{self.api_base}/message/send?access_token={token}", payload
            )
            if status == 200 and isinstance(data, dict) and data.get("errcode") == 0:
                return {"mode": "app", "msgid": data.get("msgid")}
        if self.webhook_key:
            payload = {"msgtype": "markdown", "markdown": {"content": md}}
            status, data = _http(
                "POST", f"https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key={self.webhook_key}", payload
            )
            if status == 200 and isinstance(data, dict) and data.get("errcode") == 0:
                return {"mode": "robot", "raw": data}
        return None

    # ---------------- inbound ----------------
    def _decrypt(self, encrypted_b64):
        """Decrypt WeCom AES callback payload if `cryptography` is installed."""
        if not self.encoding_aes_key:
            return None
        try:
            from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
        except Exception:
            return None
        try:
            aes_key = base64.b64decode(self.encoding_aes_key + "=")
            iv = aes_key[:16]
            cipher = Cipher(algorithms.AES(aes_key), modes.CBC(iv))
            decryptor = cipher.decryptor()
            raw = decryptor.update(base64.b64decode(encrypted_b64)) + decryptor.finalize()
            pad = raw[-1]
            content = raw[:-pad]
            content_len = struct.unpack("!I", content[16:20])[0]
            msg = content[20 : 20 + content_len]
            return msg.decode("utf-8")
        except Exception:
            return None

    def _verify_signature(self, timestamp, nonce, encrypted):
        if not self.token:
            return True
        parts = sorted([self.token, str(timestamp or ""), str(nonce or ""), encrypted or ""])
        return hashlib.sha1("".join(parts).encode()).hexdigest() == self.config.get("_sig", "")

    def _parse_xml(self, xml_text):
        try:
            root = ET.fromstring(xml_text)
        except Exception:
            return None
        return {child.tag: (child.text or "") for child in root}

    def _event_from_xml(self, fields):
        msg_type = fields.get("MsgType") or ""
        if msg_type != "text":
            return None
        content = fields.get("Content") or ""
        from_user = fields.get("FromUserName") or ""
        msg_id = fields.get("MsgId") or fields.get("CreateTime") or ""
        if not content.strip() or not from_user:
            return None
        mentions = []
        clean = content
        for key, bot in self.bots.items():
            names = [bot.get("name"), bot.get("display_name"), bot.get("userid"), key]
            for name in names:
                if not name:
                    continue
                for pat in (f"@{name}", f"＠{name}"):
                    if pat in clean:
                        mentions.append(key)
                        clean = clean.replace(pat, "")
                        break
                if key in mentions:
                    break
        origin = {
            "platform": "wecom",
            "kind": "app",
            "user_id": from_user,
            "msg_id": msg_id,
        }
        return InboundMessage(
            provider=self.name,
            event_id=str(msg_id),
            conversation_key=f"wecom:{from_user}",
            sender_id=from_user,
            sender_name=from_user,
            text=clean.strip(),
            mentions=list(dict.fromkeys(mentions)),
            is_dm=True,
            history=[],
            created_at=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            origin=origin,
            raw=fields,
        )

    def handle_webhook(self, path, headers, body):
        parsed = urllib.parse.urlsplit(path)
        qs = urllib.parse.parse_qs(parsed.query)
        if qs.get("echostr"):
            echostr = qs["echostr"][0]
            # Encrypted echostr: decrypt if possible; otherwise echo for plaintext verification.
            decrypted = self._decrypt(echostr) if self.encoding_aes_key else None
            return WebhookResponse(200, decrypted or echostr, content_type="text/plain")
        try:
            text = body.decode("utf-8")
        except Exception:
            return WebhookResponse(400, "invalid body", content_type="text/plain")
        fields = self._parse_xml(text) or {}
        if fields.get("Encrypt"):
            decrypted = self._decrypt(fields["Encrypt"])
            if not decrypted:
                return WebhookResponse(
                    400,
                    "wecom encrypted callback requires optional `cryptography` package and encoding_aes_key",
                    content_type="text/plain",
                )
            fields = self._parse_xml(decrypted) or {}
        event = self._event_from_xml(fields)
        # Empty 200 body is the expected WeCom callback ack.
        return WebhookResponse(200, "success", content_type="text/plain", events=[event] if event else [])

    def action_response(self, action, text):
        return WebhookResponse(200, text, content_type="text/plain")
