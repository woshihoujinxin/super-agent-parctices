// Realtime WebSocket check: connects to /ws, sends a DM to the agent over REST,
// and asserts that both `message.created` (user) and the agent reply arrive as
// `message.created` events without polling.
//
// Usage: node scripts/ws-check.mjs   (stack must be running; deterministic or ACP mode both work)

const IM = process.env.IM_URL || "http://127.0.0.1:8081";
const WS = IM.replace(/^http/, "ws") + "/ws";

const timeoutMs = 25_000;
const timer = setTimeout(() => {
  console.error(`[ws-check] TIMEOUT (hello=${state.hello} created=${state.created} reply=${state.reply})`);
  process.exit(1);
}, timeoutMs);

const state = { hello: false, created: false, reply: false };
let finished = false;

function maybeFinish() {
  if (finished) return;
  if (state.hello && state.created && state.reply) {
    finished = true;
    clearTimeout(timer);
    console.log("[ws-check] PASS hello + message.created(user) + message.created(agent reply)");
    ws.close();
    process.exit(0);
  }
}

const ws = new WebSocket(WS);

ws.onopen = async () => {
  try {
    const res = await fetch(`${IM}/api/conversations/c_agent/messages`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ sender_id: "u_me", content: "你好" }),
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
  } catch (err) {
    clearTimeout(timer);
    console.error("[ws-check] failed to post message:", err.message);
    process.exit(1);
  }
};

ws.onmessage = (event) => {
  let evt;
  try {
    evt = JSON.parse(event.data);
  } catch {
    return;
  }
  if (evt.type === "hello") {
    state.hello = true;
  } else if (evt.type === "message.created" && evt.data) {
    const msg = evt.data;
    if (msg.sender_id === "u_me" && msg.content === "你好") state.created = true;
    if (msg.sender_kind === "agent" && typeof msg.content === "string" && msg.content.includes("直接告诉我你要完成什么")) {
      state.reply = true;
    }
  }
  maybeFinish();
};

ws.onerror = (err) => {
  clearTimeout(timer);
  console.error("[ws-check] websocket error:", err?.message || err);
  process.exit(1);
};
