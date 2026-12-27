"""Feishu/Lark provider using the local `lark-cli` transport (long connection).

Why this exists: the already-authenticated lark-cli app has a bot identity and an
event-bus daemon (`lark-cli event consume`) that receives `im.message.receive_v1`
and `card.action.trigger` over Feishu long connection — no public webhook URL and
no App Secret needed in the Bridge config for the POC.

Outbound: `lark-cli im +messages-send` (interactive CardKit 2.0 cards / text)
and `lark-cli api PATCH /open-apis/im/v1/messages/{id}` for in-place card updates.

Set `"transport": "lark_cli"` in the `feishu` section of bridge config.
"""
from __future__ import annotations

import json
import os
import queue
import shutil
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone

from models import (
    ActionEvent,
    InboundMessage,
    OutboundMessage,
    ProviderCapabilities,
    WebhookResponse,
)

from .feishu import FeishuProvider


def _find_cli_cmd():
    """Return argv prefix to run lark-cli.

    On Windows the `lark-cli.cmd` npm shim goes through cmd.exe, which mangles
    JSON arguments containing `<`, `>`, `&` etc. Invoke the Node entrypoint
    directly instead (falling back to a direct binary when available).
    """
    explicit = os.environ.get("LARK_CLI_CMD")
    if explicit:
        return explicit.split()
    shim = shutil.which("lark-cli.cmd")
    if shim:
        basedir = os.path.dirname(os.path.abspath(shim))
        run_js = os.path.join(basedir, "node_modules", "@larksuite", "cli", "scripts", "run.js")
        node = os.path.join(basedir, "node.exe") if os.path.exists(os.path.join(basedir, "node.exe")) else shutil.which("node")
        if node and os.path.exists(run_js):
            return [node, run_js]
        return [shim]
    direct = shutil.which("lark-cli")
    if direct:
        return [direct]
    return ["lark-cli"]


class FeishuCliProvider(FeishuProvider):
    name = "feishu"
    capabilities = ProviderCapabilities(
        cards=True, buttons=True, update=True, threads=True, polling=True, webhooks=False
    )

    def __init__(self, config):
        super().__init__(config)
        self.cli_cmd = list(config.get("cli_cmd") or []) or _find_cli_cmd()
        self.default_chat_id = config.get("default_chat_id") or ""
        self._inbound: queue.Queue = queue.Queue()
        self._procs = []
        self._started = False
        self._start_lock = threading.Lock()
        self.on_action = None  # set by BridgeCore: callable(ActionEvent)
        self._bot_lookup = {}
        for key, bot in self.bots.items():
            for field in ("open_id", "name", "display_name", "username"):
                val = bot.get(field)
                if val:
                    # One Feishu app = one bot identity. When several persona
                    # keys share it, the first configured (planner) handles @mentions.
                    self._bot_lookup.setdefault(str(val), key)
            for val in bot.get("mention_keys") or []:
                self._bot_lookup.setdefault(str(val), key)

    # ---------------- subprocess helpers ----------------
    def _cli_env(self):
        env = dict(os.environ)
        env["LARKSUITE_CLI_NO_UPDATE_NOTIFIER"] = "1"
        env["LARKSUITE_CLI_NO_SKILLS_NOTIFIER"] = "1"
        env.setdefault("PYTHONIOENCODING", "utf-8")
        return env

    def _run_cli(self, args, timeout=45):
        cmd = list(self.cli_cmd) + list(args)
        try:
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                env=self._cli_env(),
                timeout=timeout,
            )
        except Exception as exc:
            print(time.strftime("%H:%M:%S"), "[feishu-cli] run error:", exc, flush=True)
            return None
        raw = (proc.stdout or "").strip()
        if proc.returncode != 0:
            print(
                time.strftime("%H:%M:%S"),
                "[feishu-cli] command failed rc=",
                proc.returncode,
                (proc.stderr or raw)[:300],
                flush=True,
            )
            return None
        if not raw:
            return {}
        try:
            return json.loads(raw)
        except Exception:
            # Some CLI versions may prepend log lines; use the last JSON object line.
            for line in reversed(raw.splitlines()):
                line = line.strip()
                if line.startswith("{"):
                    try:
                        return json.loads(line)
                    except Exception:
                        continue
            print(time.strftime("%H:%M:%S"), "[feishu-cli] non-json output:", raw[:200], flush=True)
            return None

    def _ensure_consumers(self):
        with self._start_lock:
            if self._started:
                return
            self._started = True
            for event_key in ("im.message.receive_v1", "card.action.trigger"):
                self._launch_consumer(event_key)

    def _launch_consumer(self, event_key):
        cmd = list(self.cli_cmd) + ["event", "consume", event_key, "--as", "bot"]
        try:
            kwargs = {}
            if os.name == "nt":
                kwargs["creationflags"] = getattr(subprocess, "CREATE_NO_WINDOW", 0)
            proc = subprocess.Popen(
                cmd,
                stdin=subprocess.PIPE,  # keep open: unbounded consume exits on stdin EOF
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                encoding="utf-8",
                errors="replace",
                bufsize=1,
                env=self._cli_env(),
                **kwargs,
            )
        except Exception as exc:
            print(time.strftime("%H:%M:%S"), "[feishu-cli] failed to start consumer", event_key, exc, flush=True)
            return
        self._procs.append(proc)

        def read_stdout():
            try:
                for line in proc.stdout:
                    line = line.strip()
                    if not line or not line.startswith("{"):
                        continue
                    try:
                        evt = json.loads(line)
                    except Exception:
                        continue
                    try:
                        if event_key == "im.message.receive_v1":
                            self._on_message_event(evt)
                        elif event_key == "card.action.trigger":
                            self._on_action_event(evt)
                    except Exception as exc:
                        print(time.strftime("%H:%M:%S"), "[feishu-cli] event parse error", exc, flush=True)
            finally:
                pass

        def read_stderr():
            try:
                for line in proc.stderr:
                    line = line.strip()
                    if line and ("error" in line.lower() or "missing" in line.lower() or "denied" in line.lower()):
                        print(time.strftime("%H:%M:%S"), "[feishu-cli]", event_key, line[:300], flush=True)
            except Exception:
                pass

        threading.Thread(target=read_stdout, daemon=True, name=f"feishu-cli-{event_key}").start()
        threading.Thread(target=read_stderr, daemon=True, name=f"feishu-cli-err-{event_key}").start()

    # ---------------- inbound (lark-cli normalized NDJSON) ----------------
    def _on_message_event(self, evt):
        if evt.get("sender_type") not in (None, "user"):
            return
        chat_id = str(evt.get("chat_id") or "")
        chat_type = str(evt.get("chat_type") or "group")
        text = str(evt.get("content") or "")
        mentions = []
        for m in evt.get("mentions") or []:
            if not isinstance(m, dict):
                continue
            mid = str(m.get("id") or "")
            name = str(m.get("name") or "")
            key = m.get("key") or ""
            matched = self._bot_lookup.get(mid) or self._bot_lookup.get(name)
            if not matched and name:
                low = name.lower()
                for k, b in self.bots.items():
                    names = [str(x).lower() for x in [b.get("name"), b.get("display_name"), b.get("username"), k] if x]
                    if any(n and (n in low or low in n) for n in names):
                        matched = k
                        break
            if matched and matched not in mentions:
                mentions.append(matched)
            if key:
                text = text.replace(key, "")
            if name:
                text = text.replace("@" + name, "")
        text = text.strip()
        is_dm = chat_type == "p2p"
        sender_id = str(evt.get("sender_id") or "")
        message_id = str(evt.get("message_id") or evt.get("id") or evt.get("event_id") or "")
        ts = evt.get("create_time") or evt.get("timestamp")
        created = datetime.now(timezone.utc).isoformat()
        try:
            if ts:
                created = datetime.fromtimestamp(int(ts) / 1000, timezone.utc).isoformat()
        except Exception:
            pass
        origin = {
            "platform": "feishu",
            "transport": "lark_cli",
            "kind": "dm" if is_dm else "chat",
            "chat_id": chat_id,
            "chat_type": chat_type,
            "message_id": message_id,
            "thread_id": str(evt.get("thread_id") or ""),
            "root_id": str(evt.get("root_id") or evt.get("reply_to") or ""),
            "human_open_id": sender_id,
            "human_name": sender_id or "飞书用户",
        }
        thread = origin["thread_id"] or origin["root_id"] or "main"
        event = InboundMessage(
            provider=self.name,
            event_id=message_id or str(evt.get("event_id") or ""),
            conversation_key=f"feishu:{chat_id}:{thread}",
            sender_id=sender_id,
            sender_name=sender_id or "飞书用户",
            text=text,
            mentions=mentions,
            is_dm=is_dm,
            history=[],
            created_at=created,
            origin=origin,
            raw=evt,
        )
        self._inbound.put(event)

    def _on_action_event(self, evt):
        raw_value = evt.get("action_value") or "{}"
        try:
            value = json.loads(raw_value) if isinstance(raw_value, str) else raw_value
        except Exception:
            value = {"action": str(raw_value)}
        if not isinstance(value, dict):
            value = {"action": str(value)}
        action = ActionEvent(
            provider=self.name,
            action=str(value.get("action") or evt.get("action_name") or ""),
            root_id=str(value.get("root_id") or ""),
            user_id=str(evt.get("operator_id") or ""),
            user_name=str(evt.get("operator_id") or ""),
            value=value,
            raw=evt,
        )
        callback = self.on_action
        if callback:
            threading.Thread(target=callback, args=(action,), daemon=True, name="feishu-cli-action").start()

    def poll(self):
        self._ensure_consumers()
        out = []
        while True:
            try:
                out.append(self._inbound.get_nowait())
            except queue.Empty:
                break
        return out

    # ---------------- outbound ----------------
    def send(self, message: OutboundMessage, origin=None):
        origin = origin or {}
        chat_id = origin.get("chat_id") or self.default_chat_id
        open_id = origin.get("human_open_id") or ""
        if not chat_id and not open_id:
            return None
        args = ["im", "+messages-send", "--as", "bot"]
        if chat_id:
            args += ["--chat-id", str(chat_id)]
        else:
            args += ["--user-id", str(open_id)]
        card = message.card
        if card:
            content = json.dumps(self._render(card), ensure_ascii=False)
            args += ["--msg-type", "interactive", "--content", content, "--json"]
        else:
            args += ["--text", (message.text or "")[:4000], "--json"]
        data = self._run_cli(args, timeout=45)
        if isinstance(data, dict) and data.get("ok"):
            payload = data.get("data") or {}
            return {"message_id": payload.get("message_id"), "chat_id": payload.get("chat_id") or chat_id, "mode": "lark-cli"}
        return None

    def update(self, ref, message: OutboundMessage, origin=None):
        mid = (ref or {}).get("message_id")
        if not mid or not message.card:
            return False
        content = json.dumps(self._render(message.card), ensure_ascii=False)
        body = json.dumps({"content": content}, ensure_ascii=False)
        data = self._run_cli(
            ["api", "PATCH", f"/open-apis/im/v1/messages/{mid}", "--as", "bot", "--data", body],
            timeout=45,
        )
        return bool(isinstance(data, dict) and data.get("ok"))

    def handle_webhook(self, path, headers, body):
        return WebhookResponse(404, {"error": "feishu lark_cli transport uses event consume"})

    def action_response(self, action, text):
        return WebhookResponse(200, {"toast": {"type": "info", "content": text}})
