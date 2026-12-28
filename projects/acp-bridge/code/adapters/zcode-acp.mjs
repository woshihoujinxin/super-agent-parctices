#!/usr/bin/env node
// zcode-acp — ACP adapter for ZCode CLI (ZCode Protocol / headless `zcode -p`).
// Based on ks-clawmate's runtime/zcode/zcode-acp.mjs, extended with native
// session/list (read-only query of ~/.zcode/cli/db/db.sqlite) and session/resume
// so Super Agent can reconnect to existing ZCode sessions.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";
import { spawn } from "node:child_process";
import { pathToFileURL } from "node:url";

const ZCODE_BIN = process.env.ZCODE_BIN || findZcodeBin();
const PERMISSION_MODE = process.env.ZCODE_ACP_PERMISSION_MODE || "yolo";
const SESSION_DB = process.env.ZCODE_SESSION_DB || path.join(os.homedir(), ".zcode", "cli", "db", "db.sqlite");

function findZcodeBin() {
  const pathDirs = (process.env.PATH || "").split(path.delimiter).filter(Boolean);
  for (const dir of pathDirs) {
    for (const name of ["zcode.cmd", "zcode.exe", "zcode.bat", "zcode"]) {
      const p = path.join(dir, name);
      try { if (fs.statSync(p).isFile()) return p; } catch {}
    }
  }
  const known = path.join(os.homedir(), ".local", "bin", "zcode.cmd");
  try { if (fs.statSync(known).isFile()) return known; } catch {}
  return "zcode";
}
const log = (...a) => process.stderr.write(`[zcode-acp] ${a.join(" ")}\n`);
const acpWrite = (obj) => { try { process.stdout.write(JSON.stringify(obj) + "\n"); } catch {} };
const acpResult = (id, result) => acpWrite({ jsonrpc: "2.0", id, result });
const acpError = (id, code, message) => acpWrite({ jsonrpc: "2.0", id, error: { code, message } });
const acpUpdate = (sessionId, update) => acpWrite({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update } });

const sessions = new Map(); // acpSessionId -> { cwd, continue, child, cancelled }

function quoteCmd(s) { return `"${String(s).replace(/"/g, '\\"')}"`; }

// Resolve zcode.cmd to its underlying node.exe + zcode.cjs invocation so long
// prompts are not truncated by cmd.exe's ~8K command-line limit.
function resolveZcodeDirect() {
  const home = os.homedir();
  const runtimeDir = process.env.ZCODE_CLI_RUNTIME || path.join(home, ".zcode-cli-runtime");
  const localAppData = process.env.LOCALAPPDATA || path.join(home, "AppData", "Local");
  const script = path.join(localAppData, "Programs", "ZCode", "resources", "glm", "zcode.cjs");
  const hook = path.join(runtimeDir, "register.mjs");
  let node = "";
  try {
    const entries = fs.readdirSync(runtimeDir).filter((n) => /^node-.*win-x64$/i.test(n));
    for (const e of entries) {
      const cand = path.join(runtimeDir, e, "node.exe");
      if (fs.existsSync(cand)) { node = cand; break; }
    }
  } catch {}
  if (!node || !fs.existsSync(script)) return null;
  const env = {
    ZCODE_CLI_RUNTIME: runtimeDir,
    ZCODE_BUILTIN_PROVIDER_CONFIG_FILE: process.env.ZCODE_BUILTIN_PROVIDER_CONFIG_FILE
      || path.join(localAppData, "Programs", "ZCode", "resources", "config", "provider", "zcode-builtin.json"),
  };
  const pre = ["--import", fs.existsSync(hook) ? pathToFileURL(hook).href : pathToFileURL(path.join(runtimeDir, "register.mjs")).href, script];
  return { command: node, pre, env };
}

function spawnZcode(args, cwd, onStdout, onStderr) {
  let child;
  const direct = process.platform === "win32" && /\.(cmd|bat)$/i.test(ZCODE_BIN) ? resolveZcodeDirect() : null;
  if (direct) {
    child = spawn(direct.command, [...direct.pre, ...args], {
      cwd, env: { ...process.env, ...direct.env }, stdio: ["ignore", "pipe", "pipe"],
    });
  } else if (process.platform === "win32" && /\.(cmd|bat)$/i.test(ZCODE_BIN)) {
    const comspec = process.env.ComSpec || "cmd.exe";
    const line = `"${[ZCODE_BIN, ...args].map(quoteCmd).join(" ")}"`;
    child = spawn(comspec, ["/d", "/s", "/c", line], { cwd, env: process.env, windowsVerbatimArguments: true, stdio: ["ignore", "pipe", "pipe"] });
  } else {
    child = spawn(ZCODE_BIN, args, { cwd, env: process.env, stdio: ["ignore", "pipe", "pipe"] });
  }
  child.stdout.on("data", (d) => onStdout(d.toString()));
  child.stderr.on("data", (d) => onStderr(d.toString()));
  return child;
}

function listZcodeSessions(cwd) {
  try {
    if (!fs.existsSync(SESSION_DB)) return [];
    // node:sqlite is available in Node >=22.5 (shipped with current runtime).
    const { DatabaseSync } = requireSqlite();
    const db = new DatabaseSync(SESSION_DB, { readOnly: true });
    try {
      const rows = db.prepare(
        "SELECT id, directory, title, time_updated FROM session WHERE lower(directory) = lower(?) AND (parent_id IS NULL OR parent_id = '') ORDER BY time_updated DESC LIMIT 20"
      ).all(cwd);
      return rows.map((r) => ({
        sessionId: String(r.id),
        cwd: String(r.directory || cwd),
        title: r.title ? String(r.title).slice(0, 120) : undefined,
        updatedAt: r.time_updated ? new Date(Number(r.time_updated)).toISOString() : undefined,
      }));
    } finally {
      try { db.close(); } catch {}
    }
  } catch (err) {
    log("session/list sqlite unavailable:", String(err));
    return [];
  }
}
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
let _sqlite = null;
function requireSqlite() {
  if (!_sqlite) _sqlite = require("node:sqlite");
  return _sqlite;
}

async function handlePrompt(id, params) {
  const sid = params?.sessionId ?? "";
  const sess = sessions.get(sid);
  if (!sess) { acpError(id, -32603, `session not found: ${sid}`); return; }
  const text = (params?.prompt ?? []).map((b) => (b.type === "text" ? b.text : "")).join("\n");
  const args = [];
  if (sess.continue) args.push("-c");
  args.push("-p", text, "--mode", PERMISSION_MODE, "--cwd", sess.cwd);
  sess.cancelled = false;
  let out = "";
  let errText = "";
  const child = spawnZcode(args, sess.cwd, (chunk) => {
    out += chunk;
    acpUpdate(sid, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: chunk } });
  }, (chunk) => {
    errText = (errText + chunk).slice(-2000);
    if (errText.trim()) log("zcode stderr:", chunk.slice(0, 300));
  });
  sess.child = child;
  await new Promise((resolve) => {
    child.on("close", (code) => {
      sess.child = null;
      if (sess.cancelled) {
        acpResult(id, { stopReason: "cancelled" });
      } else if (code === 0) {
        sess.continue = true; // subsequent turns use `zcode -c` in this cwd
        acpResult(id, { stopReason: "end_turn" });
      } else {
        acpError(id, -32603, `zcode -p exited ${code}: ${(errText || out).slice(-400)}`);
      }
      resolve();
    });
    child.on("error", (err) => {
      sess.child = null;
      acpError(id, -32603, `spawn zcode failed: ${String(err)}`);
      resolve();
    });
  });
}

function handleLine(line) {
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  const { id, method, params } = msg;
  if (!method) return;
  try {
    switch (method) {
      case "initialize":
        acpResult(id, {
          protocolVersion: 1,
          agentCapabilities: {
            loadSession: true,
            promptCapabilities: { image: false, audio: false, embeddedContext: false },
            sessionCapabilities: { list: {}, resume: {} },
          },
          authMethods: [],
          agentInfo: { name: "ZCode", title: "ZCode", version: "acp-adapter-1" },
        });
        break;
      case "session/list": {
        const cwd = params?.cwd || process.cwd();
        acpResult(id, { sessions: listZcodeSessions(cwd) });
        break;
      }
      case "session/new": {
        const cwd = params?.cwd || process.cwd();
        const sid = "sess_zacp_" + crypto.randomUUID().slice(0, 8);
        sessions.set(sid, { cwd, continue: false, child: null, cancelled: false });
        acpResult(id, { sessionId: sid, configOptions: [] });
        break;
      }
      case "session/resume":
      case "session/load": {
        const sid = String(params?.sessionId || "");
        const cwd = params?.cwd || process.cwd();
        if (!sid) { acpError(id, -32602, "sessionId required"); break; }
        sessions.set(sid, { cwd, continue: true, child: null, cancelled: false });
        acpResult(id, { configOptions: [] });
        break;
      }
      case "session/set_config_option":
        acpResult(id, { configOptions: [] });
        break;
      case "session/prompt":
        handlePrompt(id, params).catch((err) => acpError(id, -32603, String(err)));
        break;
      case "session/cancel": {
        const sess = sessions.get(params?.sessionId ?? "");
        if (sess) {
          sess.cancelled = true;
          try { sess.child?.kill(); } catch {}
        }
        if (id !== undefined) acpResult(id, {});
        break;
      }
      case "session/close": {
        const sid = params?.sessionId ?? "";
        const sess = sessions.get(sid);
        try { sess?.child?.kill(); } catch {}
        sessions.delete(sid);
        acpResult(id, {});
        break;
      }
      default:
        if (id !== undefined) acpError(id, -32601, `method not found: ${method}`);
    }
  } catch (err) {
    log("error", method, String(err));
    if (id !== undefined) acpError(id, -32603, String((err && err.message) || err));
  }
}

let buffer = "";
process.stdout.on("error", () => {});
process.stdin.on("data", (d) => {
  buffer += d.toString();
  let i;
  while ((i = buffer.indexOf("\n")) >= 0) {
    const line = buffer.slice(0, i).trim();
    buffer = buffer.slice(i + 1);
    if (line) handleLine(line);
  }
});
process.stdin.on("end", () => {
  for (const sess of sessions.values()) { try { sess.child?.kill(); } catch {} }
  process.exit(0);
});
