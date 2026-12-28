// Shared helpers for Super Agent ACP adapter wrappers.
// Reads local credentials at runtime so no secrets are stored in the repo.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawn as nodeSpawn } from "node:child_process";

export const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..");

/** Parse `~/.dsh/.credentials.yaml` refs (indented map under `refs:`) into env values. */
export function loadDshRefs() {
  const home = process.env.DSH_HOME || path.join(os.homedir(), ".dsh");
  const file = path.join(home, ".credentials.yaml");
  const refs = {};
  let text = "";
  try {
    text = fs.readFileSync(file, "utf8");
  } catch {
    return refs;
  }
  let inRefs = false;
  for (const raw of text.split(/\r?\n/)) {
    if (/^refs:\s*$/.test(raw)) { inRefs = true; continue; }
    if (inRefs && /^\S/.test(raw)) { inRefs = false; }
    if (!inRefs) continue;
    const m = raw.match(/^\s{2,}([A-Za-z0-9_]+):\s*(.*)$/);
    if (!m) continue;
    let v = m[2].trim();
    if (v.length >= 2 && v[0] === v[v.length - 1] && (v[0] === '"' || v[0] === "'")) v = v.slice(1, -1);
    if (v) refs[m[1]] = v;
  }
  return refs;
}

/** Credential/token accepted by the local Claude Code Router (CCR, port 3456). */
export function loadCcrToken() {
  const refs = loadDshRefs();
  if (refs.CUS_API_KEY) return refs.CUS_API_KEY;
  const cfgPath = path.join(os.homedir(), ".codex", "config.toml");
  try {
    const cfg = fs.readFileSync(cfgPath, "utf8");
    const m = cfg.match(/\[model_providers\.claude-code-router\][\s\S]*?experimental_bearer_token\s*=\s*"([^"]+)"/);
    if (m) return m[1];
  } catch {}
  return "";
}

export function findInPath(names) {
  const dirs = (process.env.PATH || "").split(path.delimiter).filter(Boolean);
  for (const dir of dirs) {
    for (const name of names) {
      const p = path.join(dir, name);
      try { if (fs.statSync(p).isFile()) return p; } catch {}
    }
  }
  return "";
}

/** Spawn a command (supports .cmd/.bat shims on Windows) with inherited stdio. */
export function spawnInherit(command, args, options = {}) {
  const env = { ...process.env, ...(options.env || {}) };
  const cwd = options.cwd || process.cwd();
  if (process.platform === "win32" && /\.(cmd|bat)$/i.test(command)) {
    const quote = (s) => `"${String(s).replace(/"/g, '\\"')}"`;
    const line = `"${[command, ...args].map(quote).join(" ")}"`;
    const comspec = process.env.ComSpec || "cmd.exe";
    return nodeSpawn(comspec, ["/d", "/s", "/c", line], { stdio: "inherit", cwd, env, windowsVerbatimArguments: true });
  }
  return nodeSpawn(command, args, { stdio: "inherit", cwd, env });
}

export function forwardExit(child) {
  child.on("exit", (code, signal) => {
    if (signal) process.kill(process.pid, signal);
    else process.exit(code ?? 0);
  });
}
