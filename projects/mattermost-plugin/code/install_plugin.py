#!/usr/bin/env python3
"""Upload + enable the Super Agent Mattermost plugin via the official Plugin API.

Mattermost v12 blocks local-only installs (it syncs plugins from the filestore), so the
supported path is: upload the .tar.gz bundle via POST /api/v4/plugins (requires
PluginSettings.EnableUploads=true), then POST /api/v4/plugins/{id}/enable.

Usage:
    python projects/mattermost-plugin/code/install_plugin.py \
        --config .run/im-poc/bridge/config.json \
        --bundle projects/mattermost-plugin/code/dist/com.superagent.mattermost-0.1.0.tar.gz
"""
from __future__ import annotations

import argparse
import json
import os
import secrets
import sys
import urllib.error
import urllib.request

PLUGIN_ID = "com.superagent.mattermost"


def _http(method, url, token, body=None, headers=None, timeout=30):
    hdrs = {"Authorization": "Bearer " + token}
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(url, data=body, method=method, headers=hdrs)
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


def _multipart(field: str, filename: str, content: bytes):
    boundary = "----superagent" + secrets.token_hex(12)
    parts = [
        f"--{boundary}\r\n".encode(),
        f'Content-Disposition: form-data; name="{field}"; filename="{filename}"\r\n'.encode(),
        b"Content-Type: application/gzip\r\n\r\n",
        content,
        f"\r\n--{boundary}--\r\n".encode(),
    ]
    return b"".join(parts), "multipart/form-data; boundary=" + boundary


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", default=os.path.join(".run", "im-poc", "bridge", "config.json"))
    ap.add_argument("--bundle", default=os.path.join("projects", "mattermost-plugin", "code", "dist", f"{PLUGIN_ID}-0.1.0.tar.gz"))
    args = ap.parse_args()

    with open(args.config, encoding="utf-8") as fh:
        cfg = json.load(fh)
    mm = cfg.get("mattermost") or {}
    base = (mm.get("base_url") or "http://127.0.0.1:8065").rstrip("/")
    token = mm.get("admin_token") or ""
    if not token:
        print("ERROR: mattermost.admin_token missing in bridge config", file=sys.stderr)
        return 2
    if not os.path.exists(args.bundle):
        print(f"ERROR: bundle not found: {args.bundle} (run build.ps1 first)", file=sys.stderr)
        return 2

    # Remove existing installation (Mattermost rejects same-version upload with 400).
    st, body = _http("DELETE", f"{base}/api/v4/plugins/{PLUGIN_ID}", token)
    if st in (200, 204):
        print(f"[install] removed existing plugin {PLUGIN_ID}")
    elif st not in (404,):
        print(f"WARN: delete existing plugin returned HTTP {st}: {str(body)[:200]}", file=sys.stderr)

    with open(args.bundle, "rb") as fh:
        content = fh.read()
    payload, ctype = _multipart("plugin", os.path.basename(args.bundle), content)
    st, body = _http("POST", f"{base}/api/v4/plugins", token, body=payload, headers={"Content-Type": ctype}, timeout=120)
    if st not in (200, 201):
        print(f"ERROR: upload failed HTTP {st}: {str(body)[:500]}", file=sys.stderr)
        if "EnableUploads" in str(body):
            print("HINT: set PluginSettings.EnableUploads=true in Mattermost config.json and restart", file=sys.stderr)
        return 1
    print(f"[install] uploaded {PLUGIN_ID} ({os.path.basename(args.bundle)})")

    st, body = _http("POST", f"{base}/api/v4/plugins/{PLUGIN_ID}/enable", token)
    if st != 200:
        print(f"ERROR: enable failed HTTP {st}: {str(body)[:500]}", file=sys.stderr)
        return 1
    print(f"[install] enabled {PLUGIN_ID}")

    st, body = _http("GET", f"{base}/api/v4/plugins", token)
    if st == 200 and isinstance(body, dict):
        active = [p.get("id") for p in body.get("active", [])]
        print(f"[install] active plugins: {active}")
        if PLUGIN_ID not in active:
            print("WARN: plugin uploaded but not active; check Mattermost logs", file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
