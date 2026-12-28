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
import mimetypes
import os
import queue
import re
import shutil
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from pathlib import Path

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
        default_uploads = Path(__file__).resolve().parents[4] / ".run" / "im-poc" / "bridge" / "uploads"
        self.uploads_dir = Path(config.get("uploads_dir") or default_uploads).resolve()
        self.max_upload_bytes = int(config.get("max_upload_bytes") or 20 * 1024 * 1024)
        self.max_attachments_per_message = int(config.get("max_attachments_per_message") or 4)
        self._inbound: queue.Queue = queue.Queue()
        self._procs = []
        self._started = False
        self._start_lock = threading.Lock()
        self.on_action = None  # set by BridgeCore: callable(ActionEvent)
        self._bot_lookup = {}
        self._history_retry_at = 0.0
        self._history_warn_at = 0.0
        self._history_prefer_user = False
        self._last_mentioned_at = 0.0
        self._mention_names = []
        for key, bot in self.bots.items():
            for field in ("open_id", "name", "display_name", "username"):
                val = bot.get(field)
                if val:
                    # One Feishu app = one bot identity. When several persona
                    # keys share it, the first configured (planner) handles @mentions.
                    self._bot_lookup.setdefault(str(val), key)
            for val in bot.get("mention_keys") or []:
                self._bot_lookup.setdefault(str(val), key)
            for field in ("name", "display_name", "username"):
                val = bot.get(field)
                if val and str(val) not in self._mention_names:
                    self._mention_names.append(str(val))
        self._mention_names.sort(key=len, reverse=True)

    # ---------------- subprocess helpers ----------------
    def _cli_env(self):
        env = dict(os.environ)
        env["LARKSUITE_CLI_NO_UPDATE_NOTIFIER"] = "1"
        env["LARKSUITE_CLI_NO_SKILLS_NOTIFIER"] = "1"
        env.setdefault("PYTHONIOENCODING", "utf-8")
        return env

    def _run_cli(self, args, timeout=45, quiet=False, cwd=None):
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
                cwd=cwd,
            )
        except Exception as exc:
            print(time.strftime("%H:%M:%S"), "[feishu-cli] run error:", exc, flush=True)
            return None
        raw = (proc.stdout or "").strip()
        if proc.returncode != 0:
            if not quiet:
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
    @staticmethod
    def _history_rows(payload):
        if not isinstance(payload, dict):
            return []
        data = payload.get("data") if isinstance(payload.get("data"), dict) else payload
        rows = data.get("messages") or []
        return [row for row in rows if isinstance(row, dict)] if isinstance(rows, list) else []

    @staticmethod
    def _clean_history_text(raw, msg_type=""):
        text = str(raw or "").strip()
        if msg_type == "interactive" or text.startswith("<card"):
            text = re.sub(r"</?card[^>]*>", " ", text)
            text = text.replace("**", "")
        text = " ".join(text.split())
        return text[:600]

    # ---------------- multimodal resources (images / files) ----------------
    @staticmethod
    def _iter_resource_tags(node):
        if isinstance(node, dict):
            tag = str(node.get("tag") or "").lower()
            if tag == "img" and node.get("image_key"):
                yield {"type": "image", "key": str(node["image_key"]), "name": str(node.get("file_name") or "")}
            elif tag in ("file", "media", "audio") and node.get("file_key"):
                yield {"type": "file", "key": str(node["file_key"]), "name": str(node.get("file_name") or "")}
            for v in node.values():
                yield from FeishuCliProvider._iter_resource_tags(v)
        elif isinstance(node, list):
            for v in node:
                yield from FeishuCliProvider._iter_resource_tags(v)

    def _resources_from_raw_content(self, content, msg_type="", fallback_text=""):
        found = []
        try:
            parsed = json.loads(content) if isinstance(content, str) else content
        except Exception:
            parsed = None
        if isinstance(parsed, dict):
            if parsed.get("image_key"):
                found.append({"type": "image", "key": str(parsed["image_key"]), "name": str(parsed.get("file_name") or "")})
            if parsed.get("file_key"):
                found.append({
                    "type": "file",
                    "key": str(parsed["file_key"]),
                    "name": str(parsed.get("file_name") or ""),
                })
            found.extend(self._iter_resource_tags(parsed))
        elif isinstance(parsed, list):
            found.extend(self._iter_resource_tags(parsed))
        # Rendered content fallback: ![Image](img_v3_...) / file_key markers
        text = str(fallback_text or content or "")
        for key in re.findall(r"\b(img_[A-Za-z0-9_-]+)", text):
            found.append({"type": "image", "key": key, "name": ""})
        for key in re.findall(r"\b(file_[A-Za-z0-9_-]+)", text):
            found.append({"type": "file", "key": key, "name": ""})
        if msg_type == "image" and not found:
            # plain image event usually rendered as ![Image](img_xxx) or just key
            for key in re.findall(r"img_[A-Za-z0-9_-]+", text):
                found.append({"type": "image", "key": key, "name": ""})
        dedup, seen = [], set()
        for r in found:
            k = (r["type"], r["key"])
            if k in seen:
                continue
            seen.add(k)
            dedup.append(r)
        return dedup

    def _resources_for_message(self, message_id, msg_type="", fallback_text=""):
        """Resolve image/file resource keys for a message via raw Feishu API."""
        if not message_id:
            return []
        if msg_type in ("text", "interactive", "system") and not re.search(r"(img_|file_)", str(fallback_text or "")):
            return []
        raw_content = ""
        data = self._run_cli(
            ["api", "GET", f"/open-apis/im/v1/messages/{message_id}", "--as", "bot", "--json"],
            timeout=20,
            quiet=True,
        )
        try:
            items = (((data or {}).get("data") or {}).get("items") or [])
            if items:
                item = items[0]
                raw_content = (((item.get("body") or {}).get("content")) or "")
                msg_type = msg_type or str(item.get("msg_type") or "")
        except Exception:
            raw_content = ""
        return self._resources_from_raw_content(raw_content, msg_type, fallback_text)

    def _download_resource(self, message_id, file_key, res_type, index=0):
        safe_mid = re.sub(r"[^A-Za-z0-9_.-]", "_", str(message_id))[:80] or "msg"
        target_dir = self.uploads_dir / safe_mid
        target_dir.mkdir(parents=True, exist_ok=True)
        before = {p.name for p in target_dir.iterdir() if p.is_file()}
        data = None
        for identity in ("bot", "user"):
            data = self._run_cli(
                [
                    "im", "+messages-resources-download",
                    "--message-id", str(message_id),
                    "--file-key", str(file_key),
                    "--type", res_type,
                    "--as", identity,
                    "--json",
                ],
                timeout=90,
                quiet=(identity == "user"),
                cwd=str(target_dir),
            )
            if isinstance(data, dict) and data.get("ok") is not False:
                # CLI may still succeed with a warning; verify a file appeared.
                pass
            files_now = sorted(
                [p for p in target_dir.iterdir() if p.is_file()],
                key=lambda p: p.stat().st_mtime,
                reverse=True,
            )
            if files_now:
                break
        files_now = sorted(
            [p for p in target_dir.iterdir() if p.is_file()],
            key=lambda p: p.stat().st_mtime,
            reverse=True,
        )
        if not files_now:
            print(time.strftime("%H:%M:%S"), "[feishu-cli] attachment download produced no file", file_key, flush=True)
            return None
        chosen = next((p for p in files_now if p.name not in before), files_now[0])
        size = chosen.stat().st_size
        if size <= 0 or size > self.max_upload_bytes:
            print(
                time.strftime("%H:%M:%S"),
                f"[feishu-cli] attachment skipped (size={size} bytes, limit={self.max_upload_bytes}):",
                chosen.name,
                flush=True,
            )
            return None
        mime = mimetypes.guess_type(chosen.name)[0] or ("image/png" if res_type == "image" else "application/octet-stream")
        return {
            "name": chosen.name,
            "media_type": mime,
            "path": str(chosen.resolve()),
            "size_bytes": size,
        }

    def _download_message_resources(self, message_id, msg_type="", fallback_text="", limit=None):
        resources = self._resources_for_message(message_id, msg_type, fallback_text)
        out = []
        limit = limit or self.max_attachments_per_message
        for i, r in enumerate(resources[:limit]):
            att = self._download_resource(message_id, r["key"], r["type"], i)
            if att:
                out.append(att)
        return out

    def _fetch_chat_history(self, chat_id, before_message_id="", limit=20):
        """Fetch recent chat messages and convert them into planner HistoryTurn list.

        Group bots only receive @-mention events by default, so a task message
        written just before an @mention is not in the event stream. Reading the
        chat history here lets `@bot` act as a wake word for the ongoing group
        conversation (requires the app to have message/chat read scopes; when
        unavailable the provider degrades to the mention text only).
        """
        if not chat_id or time.time() < self._history_retry_at:
            return [], [], []
        base_args = [
            "im", "+chat-messages-list", "--chat-id", chat_id,
            "--page-size", str(max(1, min(int(limit), 50))), "--order", "desc",
            "--no-reactions",
        ]
        # Group history API as bot needs im:message.group_msg (sensitive scope).
        # If that is unavailable, fall back to the lark-cli user identity
        # (user scopes im:message:readonly + im:message.group_msg:get_as_user).
        identities = ["user", "bot"] if self._history_prefer_user else ["bot", "user"]
        payload = None
        used_identity = ""
        for identity in identities:
            payload = self._run_cli(
                base_args[:2] + ["--as", identity] + base_args[2:],
                timeout=15,
                quiet=True,
            )
            if self._history_rows(payload):
                used_identity = identity
                break
        if used_identity == "user":
            self._history_prefer_user = True
        rows = self._history_rows(payload)
        if not rows:
            self._history_retry_at = time.time() + 120
            if time.time() >= self._history_warn_at:
                print(
                    time.strftime("%H:%M:%S"),
                    "[feishu-cli] group history unavailable (bot: enable im:message:readonly + im:message.group_msg, or run lark-cli auth login for user identity; alternatively include the task in the @ message)",
                    flush=True,
                )
                self._history_warn_at = time.time() + 600
            return [], [], []

        # `desc` newest first; build chronological turns excluding the current
        # mention message itself.
        ordered = sorted(rows, key=lambda r: str(r.get("create_time") or ""))
        history = []
        human_texts = []
        attachment_rows = []
        saw_app_after_human = False
        for row in ordered:
            if row.get("deleted"):
                continue
            mid = str(row.get("message_id") or row.get("id") or "")
            if before_message_id and mid == before_message_id:
                continue
            msg_type = str(row.get("msg_type") or row.get("message_type") or "")
            if msg_type == "system":
                continue
            sender = row.get("sender") if isinstance(row.get("sender"), dict) else {}
            sender_type = str(sender.get("sender_type") or "")
            if sender_type in ("user", "") and msg_type in ("image", "file", "post", "media", "audio"):
                raw_for_attach = str(row.get("content") or "")
                if msg_type == "post" or msg_type in ("image", "file", "media", "audio"):
                    attachment_rows.append({
                        "message_id": mid,
                        "msg_type": msg_type,
                        "content": raw_for_attach,
                    })
            name = str(sender.get("name") or sender.get("id") or "")
            raw_content = str(row.get("content") or "")
            # Strip rendered @mention placeholders from historical messages so a
            # mention-only wake message does not look like a real task.
            for mention in row.get("mentions") or []:
                if not isinstance(mention, dict):
                    continue
                for token in (mention.get("key"), ("@" + str(mention.get("name") or "")) if mention.get("name") else ""):
                    if token:
                        raw_content = raw_content.replace(str(token), " ")
            content = self._clean_history_text(raw_content, msg_type)
            if not content:
                continue
            role = "human" if sender_type == "user" else "agent"
            speaker = name or ("群成员" if role == "human" else "Super Agent")
            history.append({"role": role, "speaker": speaker, "text": content})
            if role == "human":
                if not saw_app_after_human:
                    human_texts = []
                    saw_app_after_human = True
                human_texts.append(content)
            else:
                saw_app_after_human = False
                human_texts = []
        # Keep the last 20 turns so a wake-up mentions sees the live discussion
        # without dragging in weeks of unrelated group history.
        return history[-20:], human_texts[-3:], attachment_rows[-4:]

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
        # Fallback: remove any configured bot display name even if the event's
        # mention shape differs from the rendered content string.
        for bot_name in self._mention_names:
            text = text.replace("@" + bot_name, "")
        text = re.sub(r"@_user_\d+", "", text)
        text = text.strip()
        message_id = str(evt.get("message_id") or evt.get("id") or evt.get("event_id") or "")
        msg_type = str(evt.get("message_type") or evt.get("msg_type") or "")
        is_dm = chat_type == "p2p"
        raw_content = str(evt.get("content") or "")
        # Rendered markdown image markers carry no user intent; the actual
        # image/file is downloaded into attachments below.
        text = re.sub(r"!\[[^\]]*\]\((?:img_|file_)[^)]+\)", "", text).strip()
        attachments = []
        has_resource_marker = bool(re.search(r"!\[[^\]]*\]\((?:img_|file_)[^)]+\)", raw_content)) or bool(
            re.search(r"\b(?:img_|file_)[A-Za-z0-9_-]{6,}", raw_content)
        )
        sender_id = str(evt.get("sender_id") or "")
        if (is_dm or mentions) and (msg_type in ("image", "file", "media", "audio", "post") or has_resource_marker):
            try:
                attachments.extend(self._download_message_resources(message_id, msg_type, raw_content))
            except Exception as exc:
                print(time.strftime("%H:%M:%S"), "[feishu-cli] attachment download error:", str(exc)[:200], flush=True)
        history = []
        derived_task = ""
        # In group chats, @bot is a wake word for the conversation: load recent
        # group messages so a task sent just before the @mention is not lost.
        # Also pick up the most recent image/file messages from that history.
        if mentions and (not is_dm or not text):
            history, human_texts, attach_rows = self._fetch_chat_history(chat_id, message_id)
            # Only borrow recent history images/files when the @mention message
            # itself carries none (e.g. user sent image(s) then @bot "看看这张图").
            if not attachments:
                for row in attach_rows[-2:]:
                    try:
                        for att in self._download_message_resources(row.get("message_id"), row.get("msg_type"), row.get("content")):
                            if att["path"] not in [a.get("path") for a in attachments]:
                                attachments.append(att)
                    except Exception as exc:
                        print(time.strftime("%H:%M:%S"), "[feishu-cli] history attachment error:", str(exc)[:200], flush=True)
            if not text and human_texts:
                derived_task = "\n".join(human_texts).strip()
        if not text and derived_task:
            text = derived_task
        # Dedupe by path and cap the number of attachments per message.
        dedup, seen_paths = [], set()
        for att in attachments:
            pth = att.get("path")
            if pth and pth not in seen_paths:
                seen_paths.add(pth)
                dedup.append(att)
        attachments = dedup[: self.max_attachments_per_message]
        if not text and attachments:
            names = ", ".join(str(a.get("name") or "attachment") for a in attachments)
            text = f"请看附件：{names}"
        # If this message itself @mentions the bot with a task, remember it:
        # a bare @ mention arriving right after is the same wake-up, not a
        # second task (avoids duplicate planner runs).
        if mentions and (text or attachments):
            self._last_mentioned_at = time.time()
        elif mentions and not text and not attachments and time.time() - self._last_mentioned_at < 20:
            print(
                time.strftime("%H:%M:%S"),
                "[feishu-cli] bare mention right after a handled @ mention; skipping duplicate wake",
                flush=True,
            )
            return
        if not text:
            print(
                time.strftime("%H:%M:%S"),
                "[feishu-cli] mention without task text and no readable history; forwarding empty event for bridge hint",
                flush=True,
            )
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
            history=history,
            created_at=created,
            origin=origin,
            raw=evt,
            attachments=attachments,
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
