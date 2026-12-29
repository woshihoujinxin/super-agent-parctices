#!/usr/bin/env node
// Doubao CLI login helper with auto-refreshing QR + local web page.
//
//   node scripts/doubao-login.mjs [--port 8099] [--bind 127.0.0.1] [--timeout-min 15]
//
// - Runs `doubao login --qr=png`, copies the QR to .run/doubao-login/qr.png,
//   decodes the one-time auth URL with Python OpenCV (if available) and serves
//   both on http://127.0.0.1:8099/ (auto-refresh every 3s).
// - If the QR/login process expires before confirmation, starts a fresh login
//   automatically until `doubao auth status --verify` succeeds or timeout.
// - Remote access: keep the default 127.0.0.1 bind and use an SSH tunnel:
//     ssh -L 8099:127.0.0.1:8099 user@host
//   If you must bind non-loopback (-Bind 0.0.0.0), a random ?k= access key is
//   required and written to .run/doubao-login/access-url.txt.
import http from "node:http";
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import crypto from "node:crypto";
import path from "node:path";

const argv = process.argv.slice(2);
function arg(name, fallback) {
  const idx = argv.indexOf(name);
  return idx >= 0 && argv[idx + 1] ? argv[idx + 1] : fallback;
}
const PORT = Number(arg("--port", process.env.DOUBAO_LOGIN_PORT || "8099"));
const BIND = arg("--bind", process.env.DOUBAO_LOGIN_BIND || "127.0.0.1");
const TIMEOUT_MIN = Number(arg("--timeout-min", "15"));
const IS_WIN = process.platform === "win32";
const DOUBAO = process.env.DOUBAO_BIN || "doubao";
const OUT_DIR = path.join(process.cwd(), ".run", "doubao-login");
mkdirSync(OUT_DIR, { recursive: true });
const QR_FILE = path.join(OUT_DIR, "qr.png");
const URL_FILE = path.join(OUT_DIR, "url.txt");
const STATUS_FILE = path.join(OUT_DIR, "status.txt");
const ACCESS_FILE = path.join(OUT_DIR, "access-url.txt");
const loopback = ["127.0.0.1", "localhost", "::1"].includes(BIND);
const accessKey = loopback ? "" : crypto.randomBytes(9).toString("hex");
const startedAt = Date.now();
let child = null;
let stopping = false;
let refreshCount = 0;
const state = {
  status: "starting",
  updatedAt: new Date().toISOString(),
  url: "",
  qrVersion: 0,
};

function setStatus(status) {
  state.status = status;
  state.updatedAt = new Date().toISOString();
  try {
    writeFileSync(STATUS_FILE, `${status} ${state.updatedAt}\n`);
  } catch {
    /* ignore */
  }
}

function runDoubao(args, timeout = 15000) {
  const cmd = IS_WIN ? "cmd.exe" : DOUBAO;
  const cmdArgs = IS_WIN ? ["/c", `${DOUBAO} ${args}`] : args.split(" ");
  return spawnSync(cmd, cmdArgs, {
    cwd: process.cwd(),
    encoding: "utf8",
    timeout,
    windowsHide: true,
    env: { ...process.env, DOUBAO_CLI_NO_UPDATE_CHECK: "1" },
  });
}

function checkAuth() {
  return runDoubao("auth status --verify")?.status === 0;
}

function decodeQr(file) {
  const code =
    "import cv2,sys; img=cv2.imread(sys.argv[1]); d=cv2.QRCodeDetector(); data,pts,_=d.detectAndDecode(img); print(data or '')";
  try {
    const res = spawnSync("python", ["-c", code, file], { encoding: "utf8", timeout: 8000 });
    return res.status === 0 ? (res.stdout || "").trim() : "";
  } catch {
    return "";
  }
}

function killChildTree() {
  if (!child || child.exitCode != null) return;
  if (IS_WIN && child.pid) {
    spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], { windowsHide: true });
  } else {
    try {
      child.kill("SIGTERM");
    } catch {
      /* ignore */
    }
  }
}

function launchLogin() {
  return new Promise((resolve) => {
    const cmd = IS_WIN ? "cmd.exe" : DOUBAO;
    const cmdArgs = IS_WIN ? ["/c", `${DOUBAO} login --qr=png`] : ["login", "--qr=png"];
    child = spawn(cmd, cmdArgs, {
      cwd: process.cwd(),
      windowsHide: true,
      env: { ...process.env, DOUBAO_CLI_NO_UPDATE_CHECK: "1" },
    });
    let buf = "";
    let gotQr = false;
    const handleLine = (line) => {
      const m = line.match(/^QR_IMAGE=(.+)$/);
      if (m) {
        const src = m[1].trim();
        if (existsSync(src)) {
          copyFileSync(src, QR_FILE);
          refreshCount += 1;
          state.qrVersion = Date.now();
          state.url = decodeQr(QR_FILE);
          if (state.url) writeFileSync(URL_FILE, state.url);
          setStatus("waiting-scan");
          console.log(
            `[doubao-login] QR ready #${refreshCount}${state.url ? " (auth URL decoded)" : ""} -> ${QR_FILE}`,
          );
          gotQr = true;
        }
      } else if (line.trim()) {
        console.log(`[doubao-login] ${line.trim()}`);
      }
    };
    child.stdout.on("data", (chunk) => {
      buf += chunk.toString();
      let idx;
      while ((idx = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, idx).replace(/\r$/, "");
        buf = buf.slice(idx + 1);
        handleLine(line);
      }
    });
    child.stderr.on("data", (chunk) => {
      const text = chunk.toString().trim();
      if (text) console.log(`[doubao-login] ${text}`);
    });
    child.on("error", (err) => resolve({ code: 1, error: String(err) }));
    child.on("close", (code) => {
      if (buf.trim()) handleLine(buf);
      resolve({ code: code ?? 1 });
    });
  });
}

const esc = (value) =>
  String(value).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

function authQueryBase() {
  return accessKey ? `?k=${accessKey}` : "";
}

function page() {
  const keyQuery = authQueryBase();
  const qr = state.qrVersion
    ? `<img src="/qr.png${accessKey ? `?k=${accessKey}&v=${state.qrVersion}` : `?v=${state.qrVersion}`}" alt="Doubao login QR" width="300" height="300"/>`
    : `<p class="muted">正在生成登录二维码…</p>`;
  const urlBlock = state.url
    ? `<p class="url"><a href="${esc(state.url)}" target="_blank" rel="noopener">在浏览器打开认证地址</a></p><textarea readonly rows="3">${esc(state.url)}</textarea>`
    : `<p class="muted">暂时没有解码出 URL（可直接用豆包 App 扫上方二维码）。</p>`;
  return `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="refresh" content="3"><title>豆包 CLI 登录</title><style>body{font:15px/1.6 system-ui,-apple-system,"Segoe UI","Microsoft YaHei",sans-serif;background:#f5f6f7;color:#1f2329;margin:0;padding:24px}.card{max-width:560px;margin:0 auto;background:#fff;border:1px solid #e4e7ec;border-radius:14px;padding:20px;text-align:center}h1{font-size:18px;margin:0 0 4px}p{margin:8px 0}.muted{color:#646a73;font-size:13px}.qr img{border:1px solid #e4e7ec;border-radius:12px;max-width:100%;height:auto}.url a{color:#3370ff;font-weight:600;word-break:break-all}textarea{width:100%;box-sizing:border-box;font:12px/1.5 ui-monospace,Consolas,monospace;border:1px solid #e4e7ec;border-radius:8px;padding:8px;color:#334155;background:#f8f9fb}.dot{display:inline-block;width:7px;height:7px;border-radius:50%;background:#2ea121;margin-right:6px}</style></head><body><div class="card"><h1>豆包 CLI 登录</h1><p class="muted"><span class="dot"></span>状态：${esc(state.status)} · 更新于 ${esc(state.updatedAt)}</p><div class="qr">${qr}</div><p class="muted">二维码约 2 分钟有效，过期会自动刷新；页面每 3 秒自动刷新。请用豆包 App 扫码并确认。</p>${urlBlock}<p class="muted">本页包含一次性登录信息，默认只监听 127.0.0.1；远程访问请用 SSH 端口转发（ssh -L ${PORT}:127.0.0.1:${PORT} user@host），不要公开到公网。</p></div></body></html>`;
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url || "/", "http://localhost");
  if (accessKey && url.searchParams.get("k") !== accessKey) {
    res.writeHead(403, { "content-type": "text/plain; charset=utf-8" });
    res.end("403 forbidden");
    return;
  }
  if (url.pathname === "/qr.png") {
    if (!existsSync(QR_FILE)) {
      res.writeHead(404);
      res.end("qr not ready");
      return;
    }
    res.writeHead(200, { "content-type": "image/png", "cache-control": "no-store" });
    res.end(readFileSync(QR_FILE));
    return;
  }
  if (url.pathname === "/status") {
    res.writeHead(200, { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" });
    res.end(JSON.stringify({ status: state.status, updatedAt: state.updatedAt, qrVersion: state.qrVersion }));
    return;
  }
  if (url.pathname === "/url") {
    if (!state.url) {
      res.writeHead(404);
      res.end("url not ready");
      return;
    }
    res.writeHead(200, { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" });
    res.end(state.url);
    return;
  }
  res.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" });
  res.end(page());
});

function shutdown(code) {
  if (stopping) return;
  stopping = true;
  killChildTree();
  try {
    server.close();
  } catch {
    /* ignore */
  }
  process.exit(code);
}

process.on("SIGINT", () => shutdown(1));
process.on("SIGTERM", () => shutdown(1));

server.on("error", (err) => {
  console.error(`[doubao-login] server error: ${err.message}`);
  process.exit(1);
});

server.listen(PORT, BIND, async () => {
  (async () => {
    console.log(`[doubao-login] page: http://127.0.0.1:${PORT}/${accessKey ? `?k=${accessKey}` : ""}`);
    if (accessKey) {
      const url = `http://127.0.0.1:${PORT}/?k=${accessKey}`;
      writeFileSync(ACCESS_FILE, `${url}\n`);
      console.log(`[doubao-login] non-loopback bind ${BIND}; access URL with key written to ${ACCESS_FILE}`);
    }
    while (!stopping && Date.now() - startedAt < TIMEOUT_MIN * 60_000) {
      if (checkAuth()) {
        setStatus("logged-in");
        try {
          writeFileSync(ACCESS_FILE, "logged-in\n");
        } catch {
          /* ignore */
        }
        console.log("[doubao-login] login succeeded (doubao auth status verified)");
        setTimeout(() => shutdown(0), 1500);
        return;
      }
      setStatus("starting-login");
      const res = await launchLogin();
      if (checkAuth()) {
        setStatus("logged-in");
        console.log("[doubao-login] login succeeded (doubao auth status verified)");
        setTimeout(() => shutdown(0), 1500);
        return;
      }
      if (stopping) return;
      setStatus("refreshing-qr");
      console.log(`[doubao-login] login not completed (exit=${res.code}); refreshing QR...`);
      await new Promise((r) => setTimeout(r, 1200));
    }
    if (!stopping) {
      setStatus("timeout");
      console.error(`[doubao-login] timed out after ${TIMEOUT_MIN} minute(s) without login`);
      shutdown(1);
    }
  })();
});
