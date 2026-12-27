#!/usr/bin/env python3
"""Create a Mattermost bot (Agent persona) and register it in the Bridge config.

This uses only the official Mattermost REST API and the Bridge config file; it
does not touch the Mattermost container/image or Super Agent services.

Example:
    python projects/im-bridge/code/create_mattermost_bot.py \
        --config .run/im-poc/bridge/config.json \
        --key worker-docs --username docs-writer \
        --display-name "Docs Worker 文档工程师" \
        --description "Worker Agent（文档）：文档撰写、README 与规范整理" \
        --keywords "文档|docs|readme|写作|规范"

After it succeeds, restart the Bridge so the new bot joins the poll/persona map.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys
import urllib.error
import urllib.request


def _http(method: str, url: str, body=None, token: str = "", timeout: int = 15):
    data = json.dumps(body).encode("utf-8") if body is not None else None
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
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


def _save_config(path: str, cfg: dict):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(cfg, fh, ensure_ascii=False, indent=2)
    os.replace(tmp, path)


def main() -> int:
    ap = argparse.ArgumentParser(description="Create a Mattermost Agent bot and register it in im-bridge config")
    ap.add_argument("--config", default=os.path.join(".run", "im-poc", "bridge", "config.json"))
    ap.add_argument("--key", required=True, help="Bridge agent key, e.g. worker-docs")
    ap.add_argument("--username", required=True, help="Mattermost username (lowercase, no spaces), e.g. docs-writer")
    ap.add_argument("--display-name", required=True, help="Display name shown in Mattermost")
    ap.add_argument("--description", default="", help="Bot description shown in Mattermost profile")
    ap.add_argument("--keywords", default="", help="Regex (or '|'-joined terms) for auto worker routing; explicit @mention always works")
    ap.add_argument("--role", default="worker", choices=["worker"], help="Bridge role (only worker personas are supported for new bots)")
    ap.add_argument("--channels", default="", help="Comma-separated channel names to join; default: all mattermost.channels in config")
    ap.add_argument("--no-channels", action="store_true", help="Only add the bot to the team, do not join channels")
    args = ap.parse_args()

    if not re.fullmatch(r"[a-z0-9][a-z0-9._-]{1,63}", args.username):
        print("ERROR: username must be lowercase letters/digits/._- (2-64 chars)", file=sys.stderr)
        return 2
    with open(args.config, encoding="utf-8") as fh:
        cfg = json.load(fh)
    mm = cfg.get("mattermost") or {}
    base = (mm.get("base_url") or "").rstrip("/")
    admin = mm.get("admin_token") or ""
    if not base or not admin:
        print("ERROR: mattermost.base_url / admin_token missing in config", file=sys.stderr)
        return 2
    bots = mm.setdefault("bots", {})
    if args.key in bots:
        print(f"ERROR: bot key '{args.key}' already exists in config", file=sys.stderr)
        return 2
    if any(b.get("username") == args.username for b in bots.values()):
        print(f"ERROR: username '{args.username}' already registered in config", file=sys.stderr)
        return 2

    status, bot = _http(
        "POST",
        f"{base}/api/v4/bots",
        {"username": args.username, "display_name": args.display_name, "description": args.description},
        token=admin,
    )
    if status not in (200, 201) or not isinstance(bot, dict) or not bot.get("user_id"):
        print(f"ERROR: create bot failed: HTTP {status} {bot}", file=sys.stderr)
        return 1
    user_id = bot["user_id"]
    token = bot.get("token") or ""

    # Add bot to the team (needed before channel membership / DMs).
    team_ok = False
    st, teams = _http("GET", f"{base}/api/v4/users/me/teams", token=admin)
    if st == 200 and isinstance(teams, list):
        for team in teams:
            st2, body = _http(
                "POST",
                f"{base}/api/v4/teams/{team['id']}/members",
                {"team_id": team["id"], "user_id": user_id},
                token=admin,
            )
            if st2 in (200, 201) or (isinstance(body, dict) and body.get("id") == user_id):
                team_ok = True
                print(f"team joined: {team.get('name')}")
            elif st2 == 400 and isinstance(body, dict) and "already" in str(body.get("message", "")).lower():
                team_ok = True
            else:
                print(f"WARN: team join {team.get('name')} failed: HTTP {st2} {body}", file=sys.stderr)
    else:
        print(f"WARN: cannot list teams: HTTP {st} {teams}", file=sys.stderr)

    joined = []
    if not args.no_channels:
        all_channels = mm.get("channels") or {}
        wanted = [c.strip() for c in args.channels.split(",") if c.strip()] or list(all_channels.keys())
        for name in wanted:
            cid = all_channels.get(name)
            if not cid:
                print(f"WARN: unknown channel '{name}' (not in config)", file=sys.stderr)
                continue
            st3, body = _http(
                "POST",
                f"{base}/api/v4/channels/{cid}/members",
                {"user_id": user_id},
                token=admin,
            )
            if st3 in (200, 201) or (isinstance(body, dict) and str(body.get("user_id")) == user_id):
                joined.append(name)
                print(f"channel joined: {name}")
            elif st3 == 400 and isinstance(body, dict) and "already" in str(body.get("message", "")).lower():
                joined.append(name)
            else:
                print(f"WARN: channel join {name} failed: HTTP {st3} {body}", file=sys.stderr)

    entry = {
        "user_id": user_id,
        "username": args.username,
        "display_name": args.display_name,
        "token": token,
        "role": args.role,
    }
    if args.keywords:
        entry["keywords"] = args.keywords
    bots[args.key] = entry
    _save_config(args.config, cfg)

    print("\ncreated Agent bot:")
    print(json.dumps({k: v for k, v in entry.items() if k != "token"}, ensure_ascii=False, indent=2))
    print(f"token: {token[:6]}... (saved into {args.config})")
    print(f"team joined={team_ok}, channels={joined}")
    print("Next: restart im-bridge, then @%s or DM it in Mattermost." % args.username)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
