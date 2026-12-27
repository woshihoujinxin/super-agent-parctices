"""Generate a dynamic deliverable renderer package with a real ACP worker.

POC flow (later to be orchestrated as deliverable-enablement DAG nodes):
  unknown deliverable type -> agent generates extractor.py + renderer/{index.html,renderer.js,styles.css}
  -> extractor is run on the sample artifact -> package published to the Renderer Registry (experimental)
"""
from __future__ import annotations

import json
import os
import sys
import time
import urllib.error
import urllib.request

from deliverables import RendererRegistry, safe_type_id, safe_rel_path, run_extractor, entry_dir

ALLOWED_PREFIXES = ("type.json", "extractor.py", "renderer/", "tests/", "README.md")


def _http_json(method, url, body=None, timeout=30):
    data = json.dumps(body).encode("utf-8") if body is not None else None
    headers = {"Content-Type": "application/json"}
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", "ignore")
            return resp.status, json.loads(raw) if raw else {}
    except urllib.error.HTTPError as err:
        raw = err.read().decode("utf-8", "ignore")
        try:
            return err.code, json.loads(raw) if raw else {"error": raw}
        except Exception:
            return err.code, {"error": raw}


def build_prompt(type_id, sample_name, sample_text):
    return f"""为新的交付物类型 `{type_id}` 写一个最小可用的渲染器包。**严格控制时间**：只创建下面 5 个文件，不要写 tests/、README、不要重构、不要装依赖，总代码尽量 < 220 行，一次写完即可。当前目录新建：

1. `type.json`（一行 JSON 也可）：
{{"type_id":"{type_id}","name":"思维导图","version":"1","api_version":"deliverable-renderer/v1","detect":{{"extensions":[".mindmap.json"]}},"renderer":{{"entry":"renderer/index.html"}}}}

2. `extractor.py`（Python 3 标准库，精简）：`python extractor.py <file>`，读取 JSON，向 stdout 输出一行：
{{"title":"...","nodes":[{{"id":"n1","label":"...","note":""}}],"edges":[{{"from":"n1","to":"n2"}}]}}
只需支持下面样例的格式：`nodes` 数组（id/label，label 缺失时取 name/title），`edges` 数组（from/to）；不打印其他内容。

3. `renderer/index.html`：`<div id="app"></div>` + 相对引用 `styles.css`、`renderer.js`；无外部资源。

4. `renderer/renderer.js`：原生 JS，无网络。加载完成发 `parent.postMessage({{source:'superagent-renderer',type:'ready'}},'*')`；监听 `e.data.source==='superagent-host' && e.data.type==='render'`，用 `e.data.data`（extractor 输出）画一个左到右的 SVG 思维导图（节点框 + 贝塞尔连线；简单按 edges 深度分层布局；窗口内自适应/可滚动；用 `var(--center-channel-color,#1b1d22)`、`var(--center-channel-bg,#fff)` 等带 fallback 的颜色）。完成后发 `{{source:'superagent-renderer',type:'rendered',nodes:n}}`；异常发 `{{source:'superagent-renderer',type:'error',message:String(err)}}`。空数据也要安全。

5. `renderer/styles.css`：简单样式（背景透明、节点圆角、文字不溢出）。

样例文件 `{sample_name}`：
```json
{sample_text[:4000]}
```

完成后简短说明，并输出 fenced JSON：{{"summary":"...","checks":[{{"name":"renderer files created","passed":true,"detail":"type.json extractor.py renderer/*"}}]}}。
"""


def _normalize_files(raw_files):
    """Strip common top-level prefix and keep only allowed package files."""
    files = {}
    for name, content in raw_files.items():
        if not isinstance(content, str):
            continue
        rel = str(name).replace("\\", "/").lstrip("./")
        if not rel:
            continue
        files[rel] = content
    # If the agent wrapped outputs in a single folder, strip that prefix.
    markers = [p for p in files if p.endswith("renderer/index.html") or p.endswith("extractor.py")]
    if markers:
        prefix = None
        for m in markers:
            if "/" in m:
                candidate = m.split("/")[0] + "/"
                if all(p.startswith(candidate) or p == candidate.rstrip("/") for p in files):
                    prefix = candidate
                    break
        if prefix:
            files = {p[len(prefix):]: c for p, c in files.items() if p.startswith(prefix)}
    out = {}
    for rel, content in files.items():
        try:
            rel = safe_rel_path(rel)
        except ValueError:
            continue
        if rel in ALLOWED_PREFIXES or any(rel.startswith(p) for p in ("renderer/", "tests/")):
            out[rel] = content
    # Some models put files directly at root instead of renderer/ subfolder.
    if "renderer/index.html" not in out and "index.html" in out:
        for src, dst in (("index.html", "renderer/index.html"), ("renderer.js", "renderer/renderer.js"), ("styles.css", "renderer/styles.css")):
            if src in files:
                out[dst] = files[src]
    return out


def run_enablement(config, registry: RendererRegistry, type_id, artifact_id, artifact_meta=None, log_fn=None):
    """Run one agent-backed renderer enablement; returns (ok, message/entry)."""
    log = log_fn or (lambda *a: print("[renderer-enablement]", *a, flush=True))
    type_id = safe_type_id(type_id)
    started = time.time()
    registry.write_job(type_id, state="running", artifact_id=artifact_id, started_at=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()))

    artifact_base = (config.get("artifact_service_url") or "http://127.0.0.1:8084").rstrip("/")
    gateway_base = (config.get("gateway_url") or "http://127.0.0.1:8085").rstrip("/")
    meta = artifact_meta or {}
    name = meta.get("name") or "sample.mindmap.json"
    try:
        with urllib.request.urlopen(f"{artifact_base}/api/artifacts/{artifact_id}/download", timeout=20) as resp:
            sample_bytes = resp.read()
    except Exception as exc:
        msg = f"fetch sample artifact failed: {exc}"
        registry.write_job(type_id, state="failed", error=msg, artifact_id=artifact_id)
        return False, msg
    sample_text = sample_bytes.decode("utf-8", "ignore")
    prompt = build_prompt(type_id, name, sample_text)
    root_id = f"renderer_{type_id}_{int(time.time())}"
    payload = {
        "work_item_id": f"wn_{root_id}",
        "root_work_item_id": root_id,
        "attempt": 1,
        "key": "build_renderer",
        "title": f"Build {type_id} deliverable renderer",
        "kind": "act",
        "description": "Generate a sandboxed deliverable renderer package for a new deliverable type.",
        "instruction": prompt,
        "request_text": f"Create a {type_id} deliverable renderer package (extractor.py + sandboxed renderer).",
        "conversation_kind": "group",
        "dependency_results": [],
        "revision_note": None,
        "shared_context": [],
    }
    try:
        status, data = _http_json("POST", f"{gateway_base}/api/worker/execute", payload, timeout=360)
    except Exception as exc:
        msg = f"gateway worker error: {exc}"
        registry.write_job(type_id, state="failed", error=msg, artifact_id=artifact_id)
        return False, msg
    if status != 200 or not isinstance(data, dict):
        msg = f"gateway worker failed: HTTP {status} {str(data)[:400]}"
        registry.write_job(type_id, state="failed", error=msg, artifact_id=artifact_id)
        return False, msg

    raw_files = {}
    for art in data.get("artifacts") or []:
        if isinstance(art, dict) and isinstance(art.get("name"), str) and isinstance(art.get("content"), str):
            raw_files[art["name"]] = art["content"]
    files = _normalize_files(raw_files)
    debug_dir = os.path.join(registry.jobs_dir, type_id + "-raw")
    try:
        os.makedirs(debug_dir, exist_ok=True)
        with open(os.path.join(debug_dir, "response.json"), "w", encoding="utf-8") as fh:
            json.dump(data, fh, ensure_ascii=False, indent=2)
        with open(os.path.join(debug_dir, "files.json"), "w", encoding="utf-8") as fh:
            json.dump({k: v[:2000] for k, v in files.items()}, fh, ensure_ascii=False, indent=2)
    except Exception:
        pass
    missing = [p for p in ("extractor.py", "renderer/index.html", "renderer/renderer.js") if p not in files]
    if missing:
        msg = f"agent output missing files: {missing}; got {sorted(raw_files.keys())[:20]}"
        registry.write_job(type_id, state="failed", error=msg, artifact_id=artifact_id, gateway_root=root_id)
        return False, msg
    if "type.json" not in files:
        files["type.json"] = json.dumps({
            "type_id": type_id,
            "name": type_id,
            "version": "1",
            "api_version": "deliverable-renderer/v1",
            "detect": {"extensions": [".mindmap.json"] if type_id == "mindmap" else []},
            "renderer": {"entry": "renderer/index.html"},
        }, ensure_ascii=False, indent=2)

    # Validate extractor against the real sample before publishing.
    version = "1"
    edir = entry_dir(registry.registry_dir, type_id, version)
    # Publish first to a staging entry then validate via a temp directory read.
    meta_entry = registry.publish(
        type_id,
        files,
        version=version,
        status="experimental",
        source_root=root_id,
        generator={
            "via": "gateway-worker",
            "gateway_root": root_id,
            "summary": data.get("summary") or "",
            "duration_ms": int((time.time() - started) * 1000),
            "prompt_chars": len(prompt),
        },
    )
    entry_file = registry.file_path(type_id, version, "extractor.py")
    if not entry_file:
        msg = "published package has no extractor.py"
        registry.write_job(type_id, state="failed", error=msg, artifact_id=artifact_id)
        return False, msg
    sample_out = run_extractor({"type": type_id, "version": version, "_dir": entry_dir(registry.registry_dir, type_id, version)}, sample_bytes, name)
    if sample_out is None:
        # Keep package for inspection but mark failed.
        msg = "extractor.py failed on sample artifact"
        registry.write_job(type_id, state="failed", error=msg, artifact_id=artifact_id, gateway_root=root_id)
        return False, msg
    # Store sample output alongside package for debugging/fixtures.
    try:
        test_dir = os.path.join(entry_dir(registry.registry_dir, type_id, version), "tests")
        os.makedirs(test_dir, exist_ok=True)
        with open(os.path.join(test_dir, "sample.normalized.json"), "w", encoding="utf-8") as fh:
            json.dump(sample_out, fh, ensure_ascii=False, indent=2)
    except Exception:
        pass
    registry.write_job(
        type_id,
        state="done",
        artifact_id=artifact_id,
        version=version,
        gateway_root=root_id,
        duration_ms=meta_entry.get("generator", {}).get("duration_ms"),
        summary=data.get("summary") or "",
    )
    log("published", type_id, "v" + version, "files:", sorted(files.keys()), "sample nodes:", len(sample_out.get("nodes") or []) if isinstance(sample_out, dict) else "?")
    return True, meta_entry
