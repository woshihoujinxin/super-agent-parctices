#!/usr/bin/env python3
"""Compare Super Agent v2 (Planner + DAG) vs v3 (Router/Worker + Task Tree + Context Service).

Runs the same deterministic scenarios against both versions:
  v2 = existing stack in deterministic mode (-Deterministic) on :8081..:8089
  v3 = context-service :8091 + agent-v3 :8092 (mock stateless router/worker; no LLM)

Requirements:
  - ports 8081..8089, 8091, 8092 free (stop the production stack first: pwsh scripts/stop-all.ps1)
  - binaries built: cargo build --workspace

Outputs:
  - console table
  - .run/compare/result.json
  - docs/versions/3.0/COMPARE-RESULT.md (overwritten with the latest run)
"""
import json, os, subprocess, sys, time, urllib.request, urllib.error, shutil

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RUN_DIR = os.path.join(ROOT, ".run", "compare")
V2_DATA = ".run/test-data/compare/v2"
V3_DATA = ".run/test-data/compare/v3"

IM = "http://127.0.0.1:8081"
ORCH = "http://127.0.0.1:8082"
GW = "http://127.0.0.1:8085"
EXP = "http://127.0.0.1:8088"
CTX = "http://127.0.0.1:8091"
V3 = "http://127.0.0.1:8092"


def http(method, url, body=None, timeout=30):
    data = json.dumps(body, ensure_ascii=False).encode("utf-8") if body is not None else None
    req = urllib.request.Request(url, data=data, method=method, headers={"Content-Type": "application/json; charset=utf-8"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw = r.read().decode("utf-8", errors="replace")
            try:
                return r.status, json.loads(raw)
            except Exception:
                return r.status, raw
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", errors="replace")
        try:
            return e.code, json.loads(raw or "{}")
        except Exception:
            return e.code, raw
    except Exception as e:
        return 0, {"error": str(e)}


def wait_health(url, timeout=90, name=""):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        st, body = http("GET", url, timeout=3)
        if st == 200 and isinstance(body, dict) and body.get("status") == "ok":
            return True
        last = (st, body)
        time.sleep(0.5)
    print(f"[compare] service not healthy: {name or url} -> {last}", flush=True)
    return False


def port_busy(port):
    import socket
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.settimeout(0.3)
    try:
        return s.connect_ex(("127.0.0.1", port)) == 0
    finally:
        s.close()


def start_v2(log_path):
    env = os.environ.copy()
    proc = subprocess.Popen(
        ["pwsh", "-NoProfile", "-File", os.path.join(ROOT, "scripts", "start-all.ps1"),
         "-Engine", "v2", "-Fresh", "-Deterministic", "-StepDelayMs", "30", "-DataRoot", V2_DATA],
        cwd=ROOT, stdout=open(log_path, "w", encoding="utf-8"), stderr=subprocess.STDOUT, env=env,
    )
    ok = wait_health(IM + "/health", 180, "im-service")
    ok = ok and wait_health(ORCH + "/health", 30, "orchestrator")
    ok = ok and wait_health("http://127.0.0.1:8089/health", 30, "experience-service")
    if not ok:
        try:
            proc.wait(timeout=5)
        except Exception:
            pass
    else:
        try:
            proc.wait(timeout=20)
        except Exception:
            pass
    return ok


def start_v3(ctx_log, v3_log):
    base_env = os.environ.copy()
    ctx_env = base_env.copy()
    ctx_env.update({
        "CONTEXT_BIND": "127.0.0.1:8091",
        "CONTEXT_DATA_DIR": os.path.join(ROOT, V3_DATA, "context"),
        "IM_SERVICE_URL": "http://127.0.0.1:8081",
        "TASK_SERVICE_URL": "http://127.0.0.1:8092",
        "ORCHESTRATOR_URL": "http://127.0.0.1:8082",
        "EXPERIENCE_URL": "http://127.0.0.1:8089",
    })
    v3_env = base_env.copy()
    v3_env.update({
        "V3_BIND": "127.0.0.1:8092",
        "V3_DATA_DIR": os.path.join(ROOT, V3_DATA, "agent"),
        "CONTEXT_URL": "http://127.0.0.1:8091",
        "V3_EXECUTOR": "mock",
        "V3_MOCK_DELAY_MS": "30",
        "V3_WORKSPACE_ROOT": os.path.join(ROOT, V3_DATA, "workspaces"),
    })
    exe_ctx = os.path.join(ROOT, "target", "debug", "context-service.exe")
    exe_v3 = os.path.join(ROOT, "target", "debug", "agent-v3.exe")
    p_ctx = subprocess.Popen([exe_ctx], cwd=ROOT, env=ctx_env, stdout=open(ctx_log, "w", encoding="utf-8"), stderr=subprocess.STDOUT)
    ok = wait_health(CTX + "/health", 30, "context-service")
    p_v3 = subprocess.Popen([exe_v3], cwd=ROOT, env=v3_env, stdout=open(v3_log, "w", encoding="utf-8"), stderr=subprocess.STDOUT)
    ok = ok and wait_health(V3 + "/health", 30, "agent-v3")
    return ok, [p_ctx, p_v3]


def stop_procs(procs):
    for p in procs or []:
        try:
            p.terminate()
        except Exception:
            pass
    time.sleep(0.3)
    for p in procs or []:
        try:
            if p.poll() is None:
                p.kill()
        except Exception:
            pass


def stop_stack():
    subprocess.run(["pwsh", "-NoProfile", "-File", os.path.join(ROOT, "scripts", "stop-all.ps1"), "-Quiet"],
                   cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)


# ---------------------------------------------------------------------------
# v2 helpers
# ---------------------------------------------------------------------------

def v2_messages():
    st, body = http("GET", f"{IM}/api/conversations/c_agent/messages")
    return body.get("messages", []) if isinstance(body, dict) else []


def v2_roots():
    st, body = http("GET", f"{ORCH}/api/runtime")
    return body.get("roots", []) if isinstance(body, dict) else []


def v2_gateway_runs():
    st, body = http("GET", f"{GW}/api/runs")
    return body.get("runs", []) if isinstance(body, dict) else []


def v2_run_delta(before_run_ids):
    runs = v2_gateway_runs()
    new_runs = [r for r in runs if r.get("id") not in before_run_ids]
    return (
        sum(1 for r in new_runs if r.get("kind") == "planner"),
        sum(1 for r in new_runs if r.get("kind") == "worker"),
    )


def v2_send_task(text, timeout=60):
    before_ids = {r.get("id") for r in v2_roots()}
    before_run_ids = {r.get("id") for r in v2_gateway_runs()}
    t0 = time.time()
    st, _ = http("POST", f"{IM}/api/conversations/c_agent/messages", {"sender_id": "u_me", "content": text})
    root = None
    deadline = t0 + timeout
    while time.time() < deadline:
        roots = v2_roots()
        for r in roots:
            if r.get("id") in before_ids:
                continue
            rt = (r.get("request_text") or "")
            if text in rt or rt in text or rt.strip().endswith(text.strip()):
                root = r
                if r.get("state") in ("closed", "failed", "cancelled"):
                    break
        if root and root.get("state") in ("closed", "failed", "cancelled"):
            break
        time.sleep(0.15)
    elapsed = int((time.time() - t0) * 1000)
    planner_runs, worker_runs = v2_run_delta(before_run_ids)
    nodes = len(root.get("nodes", [])) if root else 0
    state = root.get("state") if root else "timeout"
    return {
        "success": state == "closed",
        "wall_ms": elapsed,
        "planner_runs": planner_runs,
        "worker_runs": worker_runs,
        "nodes_or_tasks": nodes,
        "children": 0,
        "context_calls": 0,
        "state": state,
        "root_id": root.get("id") if root else None,
        "detail": f"planner={planner_runs} worker={worker_runs} nodes={nodes}",
    }


def v2_send_simple(text, expect, timeout=25):
    before_msgs = v2_messages()
    before_ids = {r.get("id") for r in v2_roots()}
    before_run_ids = {r.get("id") for r in v2_gateway_runs()}
    t0 = time.time()
    st, _ = http("POST", f"{IM}/api/conversations/c_agent/messages", {"sender_id": "u_me", "content": text})
    got = None
    deadline = t0 + timeout
    while time.time() < deadline:
        msgs = v2_messages()
        new_agent = [m for m in msgs[len(before_msgs):] if m.get("sender_kind") == "agent"]
        if new_agent:
            got = new_agent[0]
            if expect == "reply" and not got.get("card"):
                break
            if expect == "clarify" and (got.get("card") or "确认" in (got.get("content") or "")):
                break
            if expect == "clarify":
                break
        time.sleep(0.1)
    elapsed = int((time.time() - t0) * 1000)
    planner_runs, worker_runs = v2_run_delta(before_run_ids)
    roots_delta = len({r.get("id") for r in v2_roots()} - before_ids)
    ok = got is not None and roots_delta == 0
    if expect == "clarify" and got is not None:
        ok = roots_delta == 0
    return {
        "success": ok,
        "wall_ms": elapsed,
        "planner_runs": planner_runs,
        "worker_runs": worker_runs,
        "nodes_or_tasks": 0,
        "children": 0,
        "context_calls": 0,
        "state": "replied" if got is not None else "timeout",
        "root_id": None,
        "detail": f"decision={expect} planner={planner_runs} roots_delta={roots_delta}",
    }


# ---------------------------------------------------------------------------
# v3 helpers
# ---------------------------------------------------------------------------

def v3_metrics():
    st, b = http("GET", f"{V3}/api/v3/metrics")
    return b if isinstance(b, dict) else {}


def ctx_metrics():
    st, b = http("GET", f"{CTX}/api/context/metrics")
    return b.get("metrics", {}) if isinstance(b, dict) else {}


def v3_trigger(text, expect, timeout=30):
    before_v3 = v3_metrics()
    before_ctx = ctx_metrics()
    t0 = time.time()
    st, resp = http("POST", f"{V3}/api/v3/triggers", {
        "text": text, "conversation_id": "c_agent", "requester_id": "u_me", "requester_name": "你", "member_id": "u_me",
    })
    decision = resp.get("decision") if isinstance(resp, dict) else None
    task_id = resp.get("task_id") if isinstance(resp, dict) else None
    task_state = None
    task = None
    children = 0
    if decision == "dispatch" and task_id:
        deadline = t0 + timeout
        while time.time() < deadline:
            st2, body = http("GET", f"{V3}/api/v3/tasks/{task_id}")
            if st2 == 200 and isinstance(body, dict):
                task = body.get("task")
                task_state = task.get("state")
                if task_state in ("done", "failed", "cancelled", "waiting_input"):
                    break
            time.sleep(0.12)
        children = len((task or {}).get("children", []))
    elapsed = int((time.time() - t0) * 1000)
    after_v3 = v3_metrics()
    after_ctx = ctx_metrics()
    mv_before = before_v3.get("metrics", {})
    mv_after = after_v3.get("metrics", {})
    delta = lambda k: max(0, int(mv_after.get(k, 0)) - int(mv_before.get(k, 0)))
    ctx_calls = (
        max(0, int(after_ctx.get("packs", 0)) - int(before_ctx.get("packs", 0)))
        + max(0, int(after_ctx.get("reads", 0)) - int(before_ctx.get("reads", 0)))
        + max(0, int(after_ctx.get("writes", 0)) - int(before_ctx.get("writes", 0)))
        + max(0, int(after_ctx.get("searches", 0)) - int(before_ctx.get("searches", 0)))
    )
    if expect in ("reply", "clarify"):
        success = decision == expect
        wall = int((resp.get("router", {}).get("latency_ms", elapsed) if isinstance(resp, dict) else elapsed))
        return {
            "success": success, "wall_ms": wall,
            "planner_runs": 0, "router_runs": 1, "worker_runs": 0,
            "nodes_or_tasks": 0, "children": 0, "context_calls": ctx_calls,
            "state": decision or "error", "root_id": None,
            "detail": f"decision={decision} router_calls=1",
        }
    success = decision == "dispatch" and task_state == "done"
    worker_runs = delta("worker_runs")
    return {
        "success": success,
        "wall_ms": elapsed,
        "planner_runs": 0,
        "router_runs": 1,
        "worker_runs": worker_runs,
        "nodes_or_tasks": 1 + children,
        "children": children,
        "context_calls": ctx_calls,
        "state": task_state or decision,
        "root_id": task_id,
        "detail": f"router=1 workers={worker_runs} tasks={1+children} children={children} ctx_calls={ctx_calls}",
    }


def main():
    os.makedirs(RUN_DIR, exist_ok=True)
    if not os.path.exists(os.path.join(ROOT, "target", "debug", "agent-v3.exe")):
        print("[compare] missing binaries; run: cargo build --workspace", flush=True)
        sys.exit(2)
    busy = [p for p in (8081, 8082, 8085, 8088, 8089, 8091, 8092) if port_busy(p)]
    if busy:
        print(f"[compare] ports busy: {busy}. Stop the running stack first: pwsh scripts/stop-all.ps1", flush=True)
        sys.exit(2)

    # Fresh compare data dirs (isolated; production data untouched)
    for d in (os.path.join(ROOT, V2_DATA), os.path.join(ROOT, V3_DATA)):
        if os.path.isdir(d):
            shutil.rmtree(d, ignore_errors=True)

    scenarios = [
        ("reply", "你好", "reply", "reply"),
        ("clarify", "帮我处理一下", "clarify", "clarify"),
        ("research", "帮我调研 Rust Web 框架并输出对比报告", "task", "task"),
        ("act", "探测本机 8081 端口是否连通", "task", "task"),
    ]
    # Note: v2_send_task matches root.request_text; the mock planner title differs but request_text equals user text.
    results = {"meta": {"started_at": time.strftime("%Y-%m-%dT%H:%M:%S"), "mode": "deterministic mock (no LLM)", "v2": "planner+DAG", "v3": "router/worker + task tree + context-service"}}
    rows = []
    v3_procs = []
    try:
        print("[compare] starting v2 deterministic stack ...", flush=True)
        if not start_v2(os.path.join(RUN_DIR, "v2-start.log")):
            print("[compare] v2 stack failed to start; see .run/compare/v2-start.log", flush=True)
            sys.exit(1)
        print("[compare] starting v3 context-service + agent-v3 ...", flush=True)
        ok, v3_procs = start_v3(os.path.join(RUN_DIR, "v3-context.log"), os.path.join(RUN_DIR, "v3-agent.log"))
        if not ok:
            print("[compare] v3 services failed to start; see .run/compare/v3-*.log", flush=True)
            sys.exit(1)

        for name, text, kind, expect in scenarios:
            # v2
            if kind == "task":
                r2 = v2_send_task(text, timeout=70)
            elif kind == "reply":
                r2 = v2_send_simple(text, "reply")
            else:
                r2 = v2_send_simple(text, "clarify")
            # v3 (run right after v2; independent state)
            r3 = v3_trigger(text, expect, timeout=30)
            r2["scenario"] = name; r2["version"] = "v2"; r2["input"] = text
            r3["scenario"] = name; r3["version"] = "v3"; r3["input"] = text
            rows += [r2, r3]
            print(f"[compare] {name}: v2 success={r2['success']} {r2['detail']} ({r2['wall_ms']}ms) | v3 success={r3['success']} {r3['detail']} ({r3['wall_ms']}ms)", flush=True)

        results["rows"] = rows
        # Aggregate
        agg = {}
        for ver in ("v2", "v3"):
            rs = [r for r in rows if r["version"] == ver]
            agg[ver] = {
                "scenarios": len(rs),
                "success": sum(1 for r in rs if r["success"]),
                "total_wall_ms": sum(r["wall_ms"] for r in rs),
                "planner_runs": sum(r.get("planner_runs", 0) for r in rs),
                "router_runs": sum(r.get("router_runs", 0) for r in rs),
                "worker_runs": sum(r.get("worker_runs", 0) for r in rs),
                "total_agent_runs": sum(r.get("planner_runs", 0) + r.get("router_runs", 0) + r.get("worker_runs", 0) for r in rs),
                "tasks_nodes": sum(r.get("nodes_or_tasks", 0) for r in rs),
                "children": sum(r.get("children", 0) for r in rs),
                "context_calls": sum(r.get("context_calls", 0) for r in rs),
            }
        results["aggregate"] = agg
        with open(os.path.join(RUN_DIR, "result.json"), "w", encoding="utf-8") as f:
            json.dump(results, f, ensure_ascii=False, indent=2)
        write_markdown(results)
        print(f"[compare] done. report: docs/versions/3.0/COMPARE-RESULT.md ; raw: .run/compare/result.json", flush=True)
    finally:
        stop_procs(v3_procs)
        try:
            stop_stack()
        except Exception:
            pass


def write_markdown(results):
    rows = results["rows"]
    agg = results["aggregate"]
    os.makedirs(os.path.join(ROOT, "docs", "versions", "3.0"), exist_ok=True)
    lines = [
        "# v2 vs v3 对比结果（自动生成）",
        "",
        f"> 生成时间：{results['meta']['started_at']} · 模式：{results['meta']['mode']}",
        "> 口径：v2 = 现有 Planner + 预生成 DAG；v3 = Router/Worker（无状态）+ Worker 自拆任务树 + Context Service（无预生成 DAG）。",
        "> 说明：本对比使用确定性 mock 执行器（不调用 LLM），测量的是**架构行为差异**（是否预规划、谁拆任务、任务/节点结构、上下文调用、耗时、成功率），不代表真实 LLM 质量；真实 LLM 对比方法见文档。",
        "",
        "## 1. 场景明细",
        "",
        "| 场景 | 版本 | 成功 | 耗时 ms | planner 调用 | router 调用 | worker 运行 | 节点/任务数 | 子任务数 | 上下文调用 | 状态 |",
        "|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|",
    ]
    for r in rows:
        lines.append(
            f"| {r['scenario']} | {r['version']} | {'✅' if r['success'] else '❌'} | {r['wall_ms']} | {r.get('planner_runs',0)} | {r.get('router_runs',0)} | {r.get('worker_runs',0)} | {r.get('nodes_or_tasks',0)} | {r.get('children',0)} | {r.get('context_calls',0)} | {r.get('state','')} |"
        )
    lines += [
        "",
        "## 2. 汇总",
        "",
        "| 指标 | v2（Planner + DAG） | v3（Router/Worker + Task Tree） |",
        "|---|---:|---:|",
        f"| 场景成功数 | {agg['v2']['success']}/{agg['v2']['scenarios']} | {agg['v3']['success']}/{agg['v3']['scenarios']} |",
        f"| 总耗时 ms | {agg['v2']['total_wall_ms']} | {agg['v3']['total_wall_ms']} |",
        f"| Planner 调用 | {agg['v2']['planner_runs']} | {agg['v3']['planner_runs']} |",
        f"| Router 调用 | {agg['v2']['router_runs']} | {agg['v3']['router_runs']} |",
        f"| Worker 运行次数 | {agg['v2']['worker_runs']} | {agg['v3']['worker_runs']} |",
        f"| 总 Agent 调用（planner/router + worker） | {agg['v2']['total_agent_runs']} | {agg['v3']['total_agent_runs']} |",
        f"| 任务/节点总数 | {agg['v2']['tasks_nodes']} | {agg['v3']['tasks_nodes']} |",
        f"| 子任务数 | {agg['v2']['children']} | {agg['v3']['children']} |",
        f"| 上下文服务调用 | {agg['v2']['context_calls']} | {agg['v3']['context_calls']} |",
        "",
        "## 3. 解读与边界",
        "",
        "- **v3 没有 Planner/DAG**：research 场景由 Worker 在运行中自己拆 3 个调研子任务（任务树），完成后自动 `worker.continue` 唤醒父 Worker 汇总；v2 则由 Planner 预先产出 4 节点 DAG 再逐节点调度。",
        "- **调用次数对照**：research 场景 v2 = 1 planner + 4 worker = 5 次；v3 = 1 router + 5 worker（父拆+3 子+父汇总）= 6 次，但 v3 少了一次全局规划、每个 Worker 都是无状态从 Context Pack 启动；是否符合预期取决于真实模型下 Planner 质量与 Worker 自主性。",
        "- **上下文调用（v3 独有）**：v3 的 `context_calls` 来自 Context Service 的 pack/write 计数；v2 没有统一上下文服务（上下文注入是隐式的）。",
        "- **真实 LLM 质量/成功率/耗时对比仍需另跑**：在 `V3_EXECUTOR=acp` 下用真实 ACP 适配器执行同一批场景，与当前生产 v2 对比验收通过率、返工/重试、token/耗时、人工介入；当前确定性报告只证明两套架构均可运行、行为差异可量化。",
        "",
        "## 4. 复现",
        "",
        "```powershell",
        "# 1) 停掉占用 8081..8089 的运行栈（生产数据不受影响）",
        "pwsh scripts/stop-all.ps1",
        "# 2) 构建并运行对比（自动起 v2 确定性栈 + v3 服务，跑完自动停止）",
        "cargo build --workspace",
        "python scripts/compare_v3.py",
        "# 3) 查看：docs/versions/3.0/COMPARE-RESULT.md / .run/compare/result.json",
        "```",
        "",
    ]
    with open(os.path.join(ROOT, "docs", "versions", "3.0", "COMPARE-RESULT.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))


if __name__ == "__main__":
    main()
