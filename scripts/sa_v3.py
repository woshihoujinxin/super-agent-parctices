#!/usr/bin/env python3
"""Super Agent v3 context/task CLI (used by ACP workers via shell; same HTTP as MCP tools later).

Env:
  SA_CONTEXT_URL (default http://127.0.0.1:8091)
  SA_V3_URL      (default http://127.0.0.1:8092)
  SA_TASK_ID     (required for write/spawn/report unless passed as --task)

Commands:
  pack   --purpose router.route|worker.start|worker.continue [--task ID] [--conversation ID] [--member ID] [--project ID]
  read   --uri URI [--mode auto|summary|content|children] [--max-chars N]
  search --query TEXT [--types experience,memory] [--limit N]
  write  --uri URI --content TEXT [--mode append|put] [--etag ETAG]
  spawn  --goal TEXT [--title T] [--acceptance A]
  report --status done|needs_input|needs_permission|blocked|waiting_children|failed --summary TEXT [--permission-action ACTION] [--artifact PATH ...]
"""
import argparse, json, os, sys, urllib.request, urllib.error

CTX = os.environ.get("SA_CONTEXT_URL", "http://127.0.0.1:8091").rstrip("/")
V3 = os.environ.get("SA_V3_URL", "http://127.0.0.1:8092").rstrip("/")
TASK = os.environ.get("SA_TASK_ID", "")


def call(method, url, body=None):
    data = json.dumps(body, ensure_ascii=False).encode("utf-8") if body is not None else None
    req = urllib.request.Request(url, data=data, method=method, headers={"Content-Type": "application/json; charset=utf-8"})
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8") or "{}")
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", errors="replace")
        try: payload = json.loads(raw or "{}")
        except Exception: payload = {"error": raw}
        return e.code, payload
    except Exception as e:
        return 0, {"error": str(e)}


def emit(status, payload):
    print(json.dumps(payload, ensure_ascii=False, indent=2))
    sys.exit(0 if 200 <= status < 300 else 1)


def main():
    p = argparse.ArgumentParser(description="Super Agent v3 context/task CLI")
    sub = p.add_subparsers(dest="cmd", required=True)

    sp = sub.add_parser("pack"); sp.add_argument("--purpose", required=True)
    sp.add_argument("--task", default=TASK); sp.add_argument("--conversation"); sp.add_argument("--member"); sp.add_argument("--project"); sp.add_argument("--budget", type=int)

    sr = sub.add_parser("read"); sr.add_argument("--uri", required=True); sr.add_argument("--mode", default="auto"); sr.add_argument("--max-chars", type=int)

    ss = sub.add_parser("search"); ss.add_argument("--query", required=True); ss.add_argument("--types", default=""); ss.add_argument("--limit", type=int, default=5)

    sw = sub.add_parser("write"); sw.add_argument("--uri", required=True); sw.add_argument("--content", required=True); sw.add_argument("--mode", default="append"); sw.add_argument("--etag")

    ssp = sub.add_parser("spawn"); ssp.add_argument("--goal", required=True); ssp.add_argument("--title"); ssp.add_argument("--acceptance"); ssp.add_argument("--task", default=TASK)

    srep = sub.add_parser("report"); srep.add_argument("--status", required=True); srep.add_argument("--summary", default=""); srep.add_argument("--permission-action", default=None); srep.add_argument("--artifact", action="append", default=[]); srep.add_argument("--task", default=TASK); srep.add_argument("--question")

    a = p.parse_args()
    if a.cmd == "pack":
        body = {"purpose": a.purpose}
        for k in ("task", "conversation", "member", "project"):
            v = getattr(a, k)
            if v: body[{"task": "task_id", "conversation": "conversation_id", "member": "member_id", "project": "project_id"}[k]] = v
        if a.budget: body["budget_tokens"] = a.budget
        emit(*call("POST", CTX + "/api/context/pack", body))
    elif a.cmd == "read":
        body = {"uri": a.uri, "mode": a.mode}
        if a.max_chars: body["max_chars"] = a.max_chars
        emit(*call("POST", CTX + "/api/context/read", body))
    elif a.cmd == "search":
        types = [t.strip() for t in a.types.split(",") if t.strip()]
        emit(*call("POST", CTX + "/api/context/search", {"query": a.query, "types": types, "limit": a.limit}))
    elif a.cmd == "write":
        body = {"uri": a.uri, "mode": a.mode, "content": a.content}
        if a.etag: body["etag"] = a.etag
        emit(*call("POST", CTX + "/api/context/write", body))
    elif a.cmd == "spawn":
        if not a.task: emit(400, {"error": "--task or SA_TASK_ID is required"})
        body = {"goal": a.goal}
        if a.title: body["title"] = a.title
        if a.acceptance: body["acceptance"] = a.acceptance
        emit(*call("POST", f"{V3}/api/v3/tasks/{a.task}/spawn", body))
    elif a.cmd == "report":
        if not a.task: emit(400, {"error": "--task or SA_TASK_ID is required"})
        body = {"status": a.status, "summary": a.summary, "artifacts": a.artifact, "permission_action": a.permission_action}
        if a.question: body["question"] = a.question
        emit(*call("POST", f"{V3}/api/v3/tasks/{a.task}/report", body))


if __name__ == "__main__":
    main()
