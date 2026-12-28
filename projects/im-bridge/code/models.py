"""Provider-agnostic models + interface for the Super Agent IM Bridge."""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Optional


@dataclass
class ProviderCapabilities:
    cards: bool = True
    buttons: bool = True
    update: bool = False
    threads: bool = True
    files: bool = False
    polling: bool = False
    webhooks: bool = False


@dataclass
class InboundMessage:
    """Normalized human message from an IM provider."""
    provider: str
    event_id: str
    conversation_key: str
    sender_id: str
    sender_name: str
    text: str
    mentions: list[str] = field(default_factory=list)  # canonical agent keys
    is_dm: bool = False
    history: list[dict] = field(default_factory=list)
    created_at: str = ""
    origin: dict[str, Any] = field(default_factory=dict)
    raw: Any = None
    # Downloaded attachments: [{name, media_type, path, size_bytes}]
    attachments: list[dict[str, Any]] = field(default_factory=list)


@dataclass
class TaskCard:
    """Provider-agnostic task card (work / delivery / confirm / reply)."""
    kind: str = "reply"  # work | delivery | confirm | reply | error
    title: str = ""
    subtitle: str = ""
    summary: str = ""
    fields: list[tuple[str, str]] = field(default_factory=list)
    nodes: list[dict[str, Any]] = field(default_factory=list)
    artifacts: list[dict[str, Any]] = field(default_factory=list)
    checks: list[dict[str, Any]] = field(default_factory=list)
    deployment: Optional[dict[str, Any]] = None
    actions: list[dict[str, Any]] = field(default_factory=list)  # {id,label,url?,style?,value?}
    footer: str = ""
    status: str = ""  # running | done | failed | pending

    def to_dict(self) -> dict[str, Any]:
        return {
            "kind": self.kind,
            "title": self.title,
            "subtitle": self.subtitle,
            "summary": self.summary,
            "fields": self.fields,
            "nodes": self.nodes,
            "artifacts": self.artifacts,
            "checks": self.checks,
            "deployment": self.deployment,
            "actions": self.actions,
            "footer": self.footer,
            "status": self.status,
        }


@dataclass
class OutboundMessage:
    sender_key: str  # canonical agent key (planner / worker-*)
    text: str = ""
    card: Optional[TaskCard] = None
    reply_to: Optional[str] = None
    origin: dict[str, Any] = field(default_factory=dict)


@dataclass
class ActionEvent:
    provider: str
    action: str
    root_id: str = ""
    user_id: str = ""
    user_name: str = ""
    value: dict[str, Any] = field(default_factory=dict)
    raw: Any = None


@dataclass
class WebhookResponse:
    status: int = 200
    body: Any = None
    content_type: str = "application/json"
    headers: dict[str, str] = field(default_factory=dict)
    events: list[InboundMessage] = field(default_factory=list)
    actions: list[ActionEvent] = field(default_factory=list)


class ChatProvider:
    """Base class for IM providers (Mattermost / Zulip / Feishu / WeCom ...)."""
    name = "base"
    capabilities = ProviderCapabilities()

    def __init__(self, config: dict[str, Any]):
        self.config = config or {}
        self.bots: dict[str, dict[str, Any]] = self.config.get("bots") or {}

    def poll(self) -> list[InboundMessage]:
        return []

    def send(self, message: OutboundMessage, origin: Optional[dict[str, Any]] = None) -> Optional[dict[str, Any]]:
        raise NotImplementedError

    def update(
        self,
        ref: dict[str, Any],
        message: OutboundMessage,
        origin: Optional[dict[str, Any]] = None,
    ) -> bool:
        return False

    def handle_webhook(self, path: str, headers: dict[str, str], body: bytes) -> WebhookResponse:
        return WebhookResponse(404, {"error": "webhook not implemented"})

    def action_response(self, action: ActionEvent, text: str) -> WebhookResponse:
        return WebhookResponse(200, {"text": text})

    # ---- shared helper ----
    def callback_url(self, action_path: str) -> str:
        base = (self.config.get("callback_base_url") or "").rstrip("/")
        return f"{base}{action_path}" if base else ""

    def pick_worker(self, text: str, mentioned: str = "") -> str:
        if mentioned in self.bots and self.bots[mentioned].get("role", "worker") == "worker":
            return mentioned
        import re
        # Config-driven routing: a worker bot may declare `keywords` (list or
        # regex string); explicit @mentions above always win.
        for key, bot in self.bots.items():
            if bot.get("role", "worker") != "worker":
                continue
            keywords = bot.get("keywords")
            if not keywords:
                continue
            pat = keywords if isinstance(keywords, str) else "|".join(keywords)
            if pat and re.search(pat, text or "", re.I):
                return key
        patterns = [
            ("worker-backend", r"后端|backend|api|数据库|database|server|服务端"),
            ("worker-frontend", r"前端|frontend|页面|ui|样式|css"),
            ("worker-test", r"测试|test|验收"),
            ("worker-ops", r"运维|ops|ssh|部署|deploy|连通|探测|端口|health"),
        ]
        for key, pat in patterns:
            if key in self.bots and re.search(pat, text or "", re.I):
                return key
        return "worker" if "worker" in self.bots else next((k for k in self.bots if k.startswith("worker")), "worker")
