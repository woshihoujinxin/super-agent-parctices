// Minimal ACP agent used by acp-bridge tests. Speaks newline-delimited
// JSON-RPC over stdio: initialize -> session/new -> (session/set_config_option)
// -> session/prompt. Streams a message chunk, asks the client for permission,
// emits tool call updates and finishes. Prompt containing "HANG" never finishes
// so tests can exercise timeouts.

import readline from "node:readline";

const rl = readline.createInterface({ input: process.stdin });
const pendingPrompt = new Map();
let nextClientReqId = 9000;
let configuredModel = null;
let activeSession = "ses_mock_1";
const sessionCwd = process.cwd();
const disableResume = process.env.MOCK_ACP_NO_RESUME === "1";

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + "\n");
}

function sendResult(id, result) {
  send({ jsonrpc: "2.0", id, result });
}

function notify(sessionId, update) {
  send({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update } });
}

rl.on("line", (line) => {
  const text = line.trim();
  if (!text) return;
  let msg;
  try {
    msg = JSON.parse(text);
  } catch {
    return;
  }
  // Response from client (permission request) has no method.
  if (msg.method == null && msg.id != null) {
    const ctx = pendingPrompt.get(msg.id);
    if (ctx) {
      pendingPrompt.delete(msg.id);
      const sessionId = ctx.sessionId;
      const outcome = msg.result?.outcome?.outcome || "cancelled";
      notify(sessionId, {
        sessionUpdate: "tool_call",
        toolCallId: "call_1",
        title: "Run node test.js",
        name: "bash",
        kind: "execute",
        status: "in_progress",
      });
      notify(sessionId, {
        sessionUpdate: "tool_call_update",
        toolCallId: "call_1",
        status: "completed",
        content: [{ type: "content", content: { type: "text", text: "permission=" + outcome } }],
      });
      notify(sessionId, {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: "done permission=" + outcome + " model=" + (configuredModel || "default"),
        },
      });
      sendResult(ctx.promptId, { stopReason: "end_turn" });
    }
    return;
  }

  switch (msg.method) {
    case "initialize":
      sendResult(msg.id, {
        protocolVersion: 1,
        agentCapabilities: {
          loadSession: true,
          promptCapabilities: {},
          sessionCapabilities: disableResume ? { list: {} } : { list: {}, resume: {} },
        },
        authMethods: [],
        agentInfo: { name: "Mock ACP Agent", version: "0.1.0" },
      });
      break;
    case "session/new":
      activeSession = "ses_mock_1";
      sendResult(msg.id, { sessionId: activeSession, configOptions: [] });
      break;
    case "session/list":
      sendResult(msg.id, {
        sessions: [
          {
            sessionId: "ses_mock_1",
            cwd: msg.params?.cwd || sessionCwd,
            title: "Mock session",
            updatedAt: "2026-12-27T00:00:00.000Z",
          },
        ],
      });
      break;
    case "session/resume": {
      activeSession = msg.params?.sessionId || activeSession;
      sendResult(msg.id, { configOptions: [] });
      break;
    }
    case "session/load": {
      activeSession = msg.params?.sessionId || activeSession;
      // Replay historical updates like real ACP agents do; the bridge must
      // suppress these while loading so they do not pollute this turn's output.
      notify(activeSession, {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "REPLAYED_OLD_OUTPUT " },
      });
      sendResult(msg.id, { configOptions: [] });
      break;
    }
    case "session/set_config_option":
      if (msg.params?.configId === "model") configuredModel = msg.params.value;
      sendResult(msg.id, { configOptions: [] });
      break;
    case "session/prompt": {
      const sessionId = msg.params.sessionId || activeSession;
      activeSession = sessionId;
      const prompt = (msg.params.prompt || []).map((b) => b.text || "").join("\n");
      if (prompt.includes("HANG")) {
        // Intentionally never respond (timeout test).
        break;
      }
      notify(sessionId, {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "mock says: " },
      });
      const permId = nextClientReqId++;
      pendingPrompt.set(permId, { sessionId, promptId: msg.id });
      send({
        jsonrpc: "2.0",
        id: permId,
        method: "session/request_permission",
        params: {
          sessionId,
          toolCall: {
            toolCallId: "call_1",
            title: "Run node test.js",
            kind: "execute",
            status: "pending",
          },
          options: [
            { optionId: "opt_reject", name: "Reject", kind: "reject_once" },
            { optionId: "opt_allow", name: "Allow once", kind: "allow_once" },
          ],
        },
      });
      break;
    }
    default:
      if (msg.id != null) {
        send({ jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: "method not found" } });
      }
  }
});
