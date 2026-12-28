"""Offline tests for the provider-agnostic IM Bridge (no real IM/network required)."""
import base64
import json
import sys
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from bridge_core import BridgeCore  # noqa: E402
from models import OutboundMessage, TaskCard  # noqa: E402
from providers import FeishuCliProvider, FeishuProvider, MattermostProvider, WeComProvider  # noqa: E402


class BridgeProviderTests(unittest.TestCase):
    def dummy_core(self):
        core = object.__new__(BridgeCore)
        core.cfg = {"web_ui_base_url": "http://127.0.0.1:8081"}
        core.web_ui_base = "http://127.0.0.1:8081"
        core.planner = "planner"
        return core

    def test_build_outbound_delivery_card_actions_artifacts(self):
        core = self.dummy_core()
        msg = {
            "id": "m_delivery",
            "sender_kind": "agent",
            "content": "已完成 TodoList 部署",
            "card": {
                "type": "delivery",
                "root_id": "wi_demo",
                "title": "TodoList",
                "summary": "已部署并可访问",
                "acceptance": {"policy": "human", "state": "pending"},
                "artifacts": [
                    {"name": "deploy.json", "url": "http://127.0.0.1:8084/api/artifacts/art_1/download"}
                ],
                "checks": [{"name": "health", "passed": True}],
                "deployment": {"name": "todolist", "status": "healthy", "url": "http://127.0.0.1:18420/"},
            },
        }
        conv = {
            "platform": "mattermost",
            "preferred_worker": "worker-backend",
            "root_id": "wi_demo",
            "origin": {"kind": "channel", "channel_id": "c1", "thread_root_id": "root1"},
        }
        out = core.build_outbound(conv, msg)
        self.assertEqual(out.sender_key, "worker-backend")
        card = out.card
        self.assertEqual(card.kind, "delivery")
        self.assertEqual(card.summary, "已部署并可访问")
        self.assertEqual(card.artifacts[0]["name"], "deploy.json")
        self.assertEqual(card.deployment["url"], "http://127.0.0.1:18420/")
        action_ids = {a["id"] for a in card.actions}
        self.assertTrue({"accept", "reject"}.issubset(action_ids))
        self.assertNotIn("view", action_ids)  # no legacy WebUI deep link; embedded plugin panel is the UI

    def test_build_outbound_dm_uses_dm_bot(self):
        core = self.dummy_core()
        msg = {"id": "m1", "sender_kind": "agent", "content": "hello", "card": None}
        conv = {
            "platform": "mattermost",
            "origin": {"kind": "dm", "dm_bot_key": "worker-frontend", "channel_id": "dm1"},
        }
        out = core.build_outbound(conv, msg)
        self.assertEqual(out.sender_key, "worker-frontend")
        self.assertEqual(out.card.kind, "reply")

    def test_mattermost_card_render_has_attachments_actions_and_artifacts(self):
        provider = MattermostProvider(
            {
                "base_url": "http://127.0.0.1:8065",
                "admin_token": "x",
                "callback_base_url": "http://host.docker.internal:8090",
                "bots": {
                    "planner": {"user_id": "u1", "username": "planner", "token": "t1", "role": "planner"},
                    "worker-backend": {"user_id": "u2", "username": "worker-backend", "token": "t2", "role": "worker"},
                },
            }
        )
        card = TaskCard(
            kind="delivery",
            title="TodoList 交付",
            summary="部署完成",
            status="done",
            artifacts=[{"name": "README.md", "url": "http://127.0.0.1:8084/api/artifacts/a/download"}],
            actions=[
                {"id": "accept", "label": "接受", "root_id": "wi_1", "value": {"root_id": "wi_1"}},
                {"id": "view", "label": "查看", "url": "http://127.0.0.1:8081/?root=wi_1"},
            ],
        )
        payload = provider._render(
            OutboundMessage(sender_key="worker-backend", card=card), {"channel_id": "ch1", "kind": "channel", "thread_root_id": "r1"}
        )
        self.assertEqual(payload["root_id"], "r1")
        att = payload["props"]["attachments"][0]
        self.assertIn("README.md", att["text"])
        self.assertTrue(att["actions"])
        self.assertEqual(att["actions"][0]["integration"]["context"]["action"], "accept")
        self.assertEqual(att["actions"][0]["type"], "button")
        self.assertEqual(att["actions"][0]["integration"]["url"], "http://host.docker.internal:8090/webhooks/mattermost/action")
        self.assertIn("查看", att["text"])  # URL actions are rendered as markdown links in the card body

    def test_work_card_has_no_accept_reject_retry_actions(self):
        core = self.dummy_core()
        msg = {
            "id": "m_work",
            "sender_kind": "agent",
            "content": "执行中",
            "card": {
                "type": "work",
                "root_id": "wi_demo",
                "title": "hello.js",
                "state": "running",
                "nodes": [{"key": "direct", "title": "直接执行", "status": "running", "attempt": 1}],
            },
        }
        conv = {
            "platform": "mattermost",
            "preferred_worker": "worker-frontend",
            "root_id": "wi_demo",
            "origin": {"kind": "channel", "channel_id": "c1", "thread_root_id": "root1"},
        }
        out = core.build_outbound(conv, msg)
        self.assertEqual(out.card.kind, "work")
        ids = {a["id"] for a in out.card.actions}
        self.assertFalse({"accept", "reject", "retry", "view"} & ids)

    def test_feishu_card_gets_h5_panel_link_not_mattermost(self):
        core = self.dummy_core()
        core.cfg = {
            "web_ui_base_url": "",
            "feishu": {
                "panel_h5_url": "http://192.168.1.10:8090/h5",
                "panel_token": "ptoken",
            },
        }
        msg = {
            "id": "m_delivery_feishu",
            "sender_kind": "agent",
            "content": "已完成",
            "card": {
                "type": "delivery",
                "root_id": "wi_feishu",
                "title": "飞书任务",
                "summary": "完成",
                "acceptance": {"policy": "human", "state": "pending"},
            },
        }
        conv = {
            "platform": "feishu",
            "preferred_worker": "worker",
            "root_id": "wi_feishu",
            "origin": {"platform": "feishu", "kind": "chat", "chat_id": "oc_123", "message_id": "om_1"},
        }
        out = core.build_outbound(conv, msg)
        panel = next(a for a in out.card.actions if a["id"] == "panel")
        self.assertIn("http://192.168.1.10:8090/h5?", panel["url"])
        self.assertIn("chat_id=oc_123", panel["url"])
        self.assertIn("token=ptoken", panel["url"])
        self.assertNotIn("8065", panel["url"])
        self.assertNotIn("8081", panel["url"])

    def test_auto_accepted_delivery_has_no_accept_reject_buttons(self):
        core = self.dummy_core()
        msg = {
            "id": "m_delivery_auto",
            "sender_kind": "agent",
            "content": "done",
            "card": {
                "type": "delivery",
                "root_id": "wi_demo",
                "title": "自动验收任务",
                "summary": "完成",
                "acceptance": {"policy": "auto", "state": "accepted"},
            },
        }
        conv = {
            "platform": "mattermost",
            "preferred_worker": "worker-frontend",
            "root_id": "wi_demo",
            "origin": {"kind": "channel", "channel_id": "c1", "thread_root_id": "root1"},
        }
        out = core.build_outbound(conv, msg)
        ids = {a["id"] for a in out.card.actions}
        self.assertFalse({"accept", "reject", "retry", "view"} & ids)

    def test_integration_api_token_and_validation(self):
        core = object.__new__(BridgeCore)
        core.cfg = {"integration": {"token": "secret-token"}}
        self.assertTrue(core.integration_token_ok({"x-superagent-token": "secret-token"}))
        self.assertFalse(core.integration_token_ok({"x-superagent-token": "wrong"}))
        self.assertFalse(core.integration_token_ok({}))
        core.cfg = {}
        self.assertTrue(core.integration_token_ok({}))
        st, body = core.integration_action({"action": "nope", "root_id": "wi_1"})
        self.assertEqual(st, 400)
        self.assertFalse(body["ok"])

    def test_integration_origin_map_from_conversations(self):
        core = object.__new__(BridgeCore)
        core.state = {
            "conversations": {
                "mm:ch1:root1": {
                    "conversation_id": "c_1",
                    "origin": {"platform": "mattermost", "channel_id": "ch1", "thread_root_id": "root1"},
                }
            }
        }
        origins = core._origin_by_conversation()
        self.assertEqual(origins["c_1"]["channel_id"], "ch1")

    def test_pick_worker_prefers_explicit_mention_then_config_keywords(self):
        provider = MattermostProvider(
            {
                "bots": {
                    "planner": {"role": "planner"},
                    "worker": {"role": "worker"},
                    "worker-docs": {"role": "worker", "keywords": "文档|docs|readme"},
                }
            }
        )
        self.assertEqual(provider.pick_worker("随便写点", "worker-docs"), "worker-docs")
        self.assertEqual(provider.pick_worker("帮我写 README 文档", "planner"), "worker-docs")
        self.assertEqual(provider.pick_worker("写个后端 API", "planner"), "worker-backend"
                         if "worker-backend" in provider.bots else "worker")

    def test_feishu_event_mention_card_and_action(self):
        provider = FeishuProvider(
            {
                "verification_token": "vtoken",
                "callback_base_url": "http://host.docker.internal:8090",
                "bots": {
                    "planner": {"name": "Planner 规划师", "open_id": "ou_planner", "role": "planner"},
                    "worker-backend": {"name": "Backend Worker 后端工程师", "open_id": "ou_backend", "role": "worker"},
                },
            }
        )
        event = {
            "schema": "2.0",
            "header": {"event_type": "im.message.receive_v1", "event_id": "evt1", "token": "vtoken"},
            "event": {
                "sender": {"sender_type": "user", "sender_id": {"open_id": "ou_human"}},
                "message": {
                    "message_id": "om_1",
                    "chat_id": "oc_chat",
                    "chat_type": "group",
                    "message_type": "text",
                    "content": json.dumps({"text": "@_user_1 帮我写后端 API"}),
                    "mentions": [{"key": "@_user_1", "name": "Backend Worker 后端工程师", "id": {"open_id": "ou_backend"}}],
                },
            },
        }
        resp = provider.handle_webhook("/webhooks/feishu/event", {}, json.dumps(event).encode())
        self.assertEqual(resp.status, 200)
        self.assertEqual(len(resp.events), 1)
        evt = resp.events[0]
        self.assertEqual(evt.mentions, ["worker-backend"])
        self.assertIn("写后端", evt.text)
        self.assertNotIn("_user_1", evt.text)
        self.assertFalse(evt.is_dm)
        self.assertEqual(evt.origin["chat_id"], "oc_chat")

        challenge = provider.handle_webhook("/webhooks/feishu/event", {}, json.dumps({"type": "url_verification", "challenge": "abc", "token": "vtoken"}).encode())
        self.assertEqual(challenge.body, {"challenge": "abc"})

        card = TaskCard(
            kind="delivery",
            title="交付",
            summary="完成",
            status="done",
            artifacts=[{"name": "a.txt", "url": "http://x/a.txt"}],
        )
        rendered = provider._render_card(card)
        text = json.dumps(rendered, ensure_ascii=False)
        self.assertIn("a.txt", text)
        self.assertEqual(rendered["header"]["template"], "green")

        action_resp = provider.handle_webhook(
            "/webhooks/feishu/action",
            {},
            json.dumps({"action": {"value": {"action": "accept", "root_id": "wi_1"}}, "open_id": "ou_human", "open_message_id": "om_1"}).encode(),
        )
        self.assertEqual(len(action_resp.actions), 1)
        self.assertEqual(action_resp.actions[0].action, "accept")
        self.assertEqual(action_resp.actions[0].root_id, "wi_1")

    def test_feishu_card_v2_task_tracker_and_nested_action_callback(self):
        provider = FeishuProvider({"bots": {"planner": {"name": "Planner", "role": "planner"}}})
        card = TaskCard(
            kind="work",
            title="TodoList 全栈开发",
            subtitle="Work · DAG 执行进度",
            summary="正在执行 DAG",
            status="running",
            fields=[("工单", "WO-0100")],
            nodes=[
                {"key": "backend", "title": "后端 API", "status": "done", "attempt": 1},
                {"key": "frontend", "title": "前端页面", "status": "running", "attempt": 2, "deps": ["backend"]},
            ],
            artifacts=[{"name": "server.js", "url": "http://127.0.0.1:8084/api/artifacts/art_1/download"}],
            checks=[{"name": "API 自测", "passed": True}, {"name": "前端构建", "passed": False}],
            actions=[
                {"id": "cancel", "label": "取消", "root_id": "wi_1", "value": {"root_id": "wi_1"}},
                {"id": "view", "label": "打开任务面板", "url": "https://example.feishu.cn/app"},
            ],
            footer="root wi_1",
        )
        rendered = provider._render(card)
        self.assertEqual(rendered["schema"], "2.0")
        self.assertEqual(rendered["header"]["template"], "orange")
        text = json.dumps(rendered, ensure_ascii=False)
        self.assertIn("DAG 执行过程（2 节点）", text)
        self.assertIn("frontend · 前端页面", text)
        self.assertIn("Checks（1/2）", text)
        self.assertIn("server.js", text)
        elements = rendered["body"]["elements"]
        panel = next(e for e in elements if e.get("tag") == "collapsible_panel")
        self.assertTrue(panel["expanded"])
        cols = next(e for e in elements if e.get("tag") == "column_set")
        button_behaviors = [c["elements"][0]["behaviors"][0] for c in cols["columns"]]
        self.assertEqual(button_behaviors[0]["type"], "callback")
        self.assertEqual(button_behaviors[0]["value"]["action"], "cancel")
        self.assertEqual(button_behaviors[1]["type"], "open_url")

        # Event-v2 card.action.trigger callback shape (nested under event).
        callback = {
            "schema": "2.0",
            "header": {"event_type": "card.action.trigger", "token": ""},
            "event": {
                "operator": {"open_id": "ou_human", "name": "张伟"},
                "action": {"tag": "button", "value": {"action": "accept", "root_id": "wi_1"}},
                "context": {"open_message_id": "om_1"},
            },
        }
        resp = provider.handle_webhook("/webhooks/feishu/event", {}, json.dumps(callback).encode())
        self.assertEqual(resp.status, 200)
        self.assertEqual(len(resp.actions), 1)
        act = resp.actions[0]
        self.assertEqual(act.action, "accept")
        self.assertEqual(act.root_id, "wi_1")
        self.assertEqual(act.user_id, "ou_human")
        self.assertEqual(act.user_name, "张伟")

    def test_feishu_cli_provider_parses_event_and_action(self):
        provider = FeishuCliProvider(
            {
                "transport": "lark_cli",
                "bots": {
                    "planner": {"name": "Super Agent Bot", "open_id": "ou_bot", "role": "planner"},
                    "worker": {"name": "Super Agent Bot", "open_id": "ou_bot", "role": "worker"},
                },
            }
        )
        got_actions = []
        provider._ensure_consumers = lambda: None
        provider.on_action = got_actions.append
        provider._on_message_event(
            {
                "type": "im.message.receive_v1",
                "message_id": "om_1",
                "chat_id": "oc_chat1",
                "chat_type": "p2p",
                "content": "@_user_1 帮我看下 SSH 连通性",
                "sender_id": "ou_human",
                "sender_type": "user",
                "mentions": [{"key": "@_user_1", "name": "Super Agent Bot", "id": "ou_bot"}],
                "create_time": "1798369000000",
            }
        )
        events = provider.poll()
        self.assertEqual(len(events), 1)
        evt = events[0]
        self.assertEqual(evt.provider, "feishu")
        self.assertTrue(evt.is_dm)
        self.assertEqual(evt.mentions, ["planner"])
        self.assertIn("SSH", evt.text)
        self.assertNotIn("@_user_1", evt.text)
        self.assertEqual(evt.origin["chat_id"], "oc_chat1")
        self.assertEqual(evt.origin["kind"], "dm")

        provider._on_action_event(
            {
                "type": "card.action.trigger",
                "action_value": json.dumps({"action": "accept", "root_id": "wi_1"}),
                "operator_id": "ou_human",
                "chat_id": "oc_chat1",
                "message_id": "om_1",
            }
        )
        self.assertEqual(len(got_actions), 1)
        self.assertEqual(got_actions[0].action, "accept")
        self.assertEqual(got_actions[0].root_id, "wi_1")
        self.assertEqual(got_actions[0].user_id, "ou_human")

    def test_wecom_xml_event_and_card_render(self):
        provider = WeComProvider(
            {
                "corp_id": "",
                "agent_id": "1000002",
                "webhook_key": "",
                "bots": {
                    "planner": {"name": "Planner 规划师", "role": "planner"},
                    "worker-ops": {"name": "Ops Analyst 运维分析", "role": "worker"},
                },
            }
        )
        xml = """<xml><ToUserName><![CDATA[corp]]></ToUserName><FromUserName><![CDATA[zhangwei]]></FromUserName>
        <CreateTime>1700000000</CreateTime><MsgType><![CDATA[text]]></MsgType>
        <Content><![CDATA[@Planner 规划师 探测 SSH 连通性]]></Content><MsgId>12345</MsgId><AgentID>1000002</AgentID></xml>"""
        resp = provider.handle_webhook("/webhooks/wecom/callback", {}, xml.encode("utf-8"))
        self.assertEqual(resp.status, 200)
        self.assertEqual(len(resp.events), 1)
        evt = resp.events[0]
        self.assertEqual(evt.mentions, ["planner"])
        self.assertEqual(evt.text, "探测 SSH 连通性")
        self.assertEqual(evt.sender_id, "zhangwei")
        self.assertTrue(evt.is_dm)

        verify = provider.handle_webhook("/webhooks/wecom/callback?echostr=hello123", {}, b"")
        self.assertEqual(verify.body, "hello123")

        card = TaskCard(
            kind="delivery",
            title="交付",
            summary="SSH 探测完成",
            status="done",
            artifacts=[{"name": "report.md", "url": "http://127.0.0.1:8084/api/artifacts/a/download"}],
            deployment={"url": "http://127.0.0.1:18420/"},
        )
        md = provider._render_markdown(OutboundMessage(sender_key="worker-ops", card=card))
        self.assertIn("report.md", md)
        self.assertIn("http://127.0.0.1:18420/", md)
        self.assertIn("SSH 探测完成", md)

    def test_feishu_cli_fetches_group_history_and_uses_preceding_task_for_mention_only(self):
        provider = FeishuCliProvider(
            {
                "bots": {
                    "planner": {
                        "open_id": "ou_bot",
                        "name": "侯金鑫的飞书 CLI",
                        "user_id": "u1",
                    }
                }
            }
        )
        payload = {
            "ok": True,
            "data": {
                "messages": [
                    {
                        "message_id": "om_mention",
                        "msg_type": "text",
                        "create_time": "2026-12-27 20:44",
                        "sender": {"sender_type": "user", "name": "金鑫", "id": "ou_me"},
                        "content": "",
                    },
                    {
                        "message_id": "om_task",
                        "msg_type": "text",
                        "create_time": "2026-12-27 20:43",
                        "sender": {"sender_type": "user", "name": "金鑫", "id": "ou_me"},
                        "content": "看看当前有哪些任务在执行",
                    },
                    {
                        "message_id": "om_prev_reply",
                        "msg_type": "interactive",
                        "create_time": "2026-12-27 20:42",
                        "sender": {"sender_type": "app", "name": "侯金鑫的飞书 CLI"},
                        "content": '<card title="x">我在。有什么需要我帮你处理的？</card>',
                    },
                ]
            },
        }
        provider._run_cli = lambda *a, **kw: payload
        provider._on_message_event(
            {
                "sender_type": "user",
                "chat_id": "oc_group",
                "chat_type": "group",
                "content": "@_user_1",
                "mentions": [{"id": "ou_bot", "key": "@_user_1", "name": "侯金鑫的飞书 CLI"}],
                "sender_id": "ou_me",
                "message_id": "om_mention",
                "create_time": str(int(1_790_000_000_000)),
            }
        )
        evt = provider._inbound.get_nowait()
        self.assertEqual(evt.text, "看看当前有哪些任务在执行")
        self.assertGreaterEqual(len(evt.history), 2)
        self.assertEqual(evt.history[-1]["role"], "human")
        self.assertEqual(evt.history[-1]["text"], "看看当前有哪些任务在执行")

    def test_bridge_mention_without_text_or_history_replies_with_hint(self):
        core = object.__new__(BridgeCore)
        core.lock = threading.RLock()
        core.state = {"conversations": {}}
        core.save_state = lambda: None
        core.ensure_conversation = lambda key, title, origin: {
            "platform": "feishu",
            "conversation_id": "c_group",
            "preferred_worker": "worker",
            "origin": origin,
            "seen_agent_msgs": {},
        }
        triggered = []
        core.trigger = lambda conv, text, *a, **kw: triggered.append(text) or True
        sent = []

        class FakeProvider:
            name = "feishu"
            config = {"default_agent": "planner"}

            def pick_worker(self, text, mentioned=""):
                return "worker"

            def send(self, outbound, origin=None):
                sent.append(outbound.text)

        from models import InboundMessage

        evt = InboundMessage(
            provider="feishu",
            event_id="om_mention_only",
            conversation_key="feishu:oc_group:main",
            sender_id="ou_me",
            sender_name="金鑫",
            text="",
            mentions=["planner"],
            is_dm=False,
            history=[],
            created_at="2026-12-27T12:44:00+00:00",
            origin={"platform": "feishu", "kind": "chat", "chat_id": "oc_group"},
        )
        core.handle_inbound(FakeProvider(), evt)
        self.assertEqual(triggered, [])
        self.assertEqual(len(sent), 1)
        self.assertIn("任务", sent[0])

    def test_agent_command_sets_override_and_passes_agent_to_trigger(self):
        core = object.__new__(BridgeCore)
        core.lock = threading.RLock()
        core.state = {"conversations": {}}
        core.save_state = lambda: None
        core._available_agents = lambda: {
            "default_agent": "acp:opencode",
            "agents": [
                {"id": "acp:opencode", "agent": "opencode", "name": "OpenCode (ACP)", "health": {"ok": True}},
                {"id": "acp:dsh", "agent": "dsh", "name": "DSH (ACP)", "health": {"ok": True}},
            ],
        }
        sent = []
        core._send_command_reply = lambda provider, conv, origin, text, sender_key=None: sent.append(text)
        convs = {}
        core.ensure_conversation = lambda key, title, origin: convs.setdefault(
            key,
            {"platform": "feishu", "conversation_id": "c1", "preferred_worker": "worker", "origin": origin, "seen_agent_msgs": {}},
        )
        triggered = []
        core.trigger = lambda conv, text, mid, name, hist, created, agent=None, attachments=None: triggered.append((text, agent)) or True

        class FakeProvider:
            name = "feishu"
            config = {"default_agent": "planner"}

            def pick_worker(self, text, mentioned=""):
                return "worker"

        from models import InboundMessage

        def evt(text, mid):
            return InboundMessage(
                provider="feishu", event_id=mid, conversation_key="feishu:oc:main",
                sender_id="ou", sender_name="金鑫", text=text, mentions=["planner"],
                is_dm=False, history=[], created_at="2026-12-27T12:00:00+00:00",
                origin={"platform": "feishu", "kind": "chat", "chat_id": "oc"},
            )

        # one-shot: /agent dsh <task>
        core.handle_inbound(FakeProvider(), evt("/agent dsh 帮我检查磁盘", "m1"))
        self.assertEqual(triggered[-1], ("帮我检查磁盘", "dsh"))
        # sticky: /agent codex then plain message uses codex
        core.handle_inbound(FakeProvider(), evt("/agent dsh", "m2"))
        self.assertTrue(any("默认 Agent" in x for x in sent))
        core.handle_inbound(FakeProvider(), evt("继续执行", "m3"))
        self.assertEqual(triggered[-1], ("继续执行", "dsh"))
        # /agent auto clears sticky
        core.handle_inbound(FakeProvider(), evt("/agent auto", "m4"))
        core.handle_inbound(FakeProvider(), evt("普通任务", "m5"))
        self.assertEqual(triggered[-1], ("普通任务", None))

    def test_natural_language_agent_routing_without_slash_commands(self):
        core = object.__new__(BridgeCore)
        core.lock = threading.RLock()
        core.state = {"conversations": {}}
        core.save_state = lambda: None
        core._available_agents = lambda: {
            "default_agent": "acp:opencode",
            "agents": [
                {"id": "acp:opencode", "agent": "opencode", "name": "OpenCode", "health": {"ok": True}},
                {"id": "acp:dsh", "agent": "dsh", "name": "DSH", "health": {"ok": True}},
                {"id": "acp:codex", "agent": "codex", "name": "Codex", "health": {"ok": True}},
                {"id": "acp:pi", "agent": "pi", "name": "Pi", "health": {"ok": True}},
                {"id": "acp:zcode", "agent": "zcode", "name": "ZCode", "health": {"ok": True}},
            ],
        }
        sent = []
        core._send_command_reply = lambda provider, conv, origin, text, sender_key=None: sent.append(text)
        convs = {}
        core.ensure_conversation = lambda key, title, origin: convs.setdefault(
            key,
            {"platform": "feishu", "conversation_id": "c1", "preferred_worker": "worker", "origin": origin, "seen_agent_msgs": {}},
        )
        triggered = []
        core.trigger = lambda conv, text, mid, name, hist, created, agent=None, attachments=None: triggered.append((text, agent)) or True

        class FakeProvider:
            name = "feishu"
            config = {"default_agent": "planner"}
            bots = {"planner": {"name": "Super Bot"}}

            def pick_worker(self, text, mentioned=""):
                return "worker"

        from models import InboundMessage

        def evt(text, mid):
            return InboundMessage(
                provider="feishu", event_id=mid, conversation_key="feishu:oc:main",
                sender_id="ou", sender_name="金鑫", text=text, mentions=["planner"],
                is_dm=False, history=[], created_at="2026-12-27T12:00:00+00:00",
                origin={"platform": "feishu", "kind": "chat", "chat_id": "oc"},
            )

        core.handle_inbound(FakeProvider(), evt("用 dsh 帮我创建文件 a.txt", "m1"))
        self.assertEqual(triggered[-1], ("用 dsh 帮我创建文件 a.txt", "dsh"))
        core.handle_inbound(FakeProvider(), evt("让 codex 看看这个项目", "m2"))
        self.assertEqual(triggered[-1], ("让 codex 看看这个项目", "codex"))
        core.handle_inbound(FakeProvider(), evt("zcode 生成一份测试报告", "m3"))
        self.assertEqual(triggered[-1], ("zcode 生成一份测试报告", "zcode"))
        # sticky switch in natural language, then a plain task inherits it
        core.handle_inbound(FakeProvider(), evt("接下来都用 pi", "m4"))
        self.assertEqual(triggered[-1], ("zcode 生成一份测试报告", "zcode"))  # no new trigger
        self.assertTrue(any("pi" in x for x in sent))
        core.handle_inbound(FakeProvider(), evt("帮我看看磁盘空间", "m5"))
        self.assertEqual(triggered[-1], ("帮我看看磁盘空间", "pi"))
        # reset back to default
        core.handle_inbound(FakeProvider(), evt("恢复默认", "m6"))
        core.handle_inbound(FakeProvider(), evt("帮我检查一下服务", "m7"))
        self.assertEqual(triggered[-1], ("帮我检查一下服务", None))


if __name__ == "__main__":
    unittest.main(verbosity=2)
