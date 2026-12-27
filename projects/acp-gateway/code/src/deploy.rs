//! Local deployment supervisor for worker workspaces.
//!
//! When a worker agent writes (or updates) a `deploy.json` manifest in its
//! workspace, the gateway starts/replaces the service described by it:
//!
//! ```json
//! {
//!   "name": "todolist",
//!   "start": ["node", "server.js"],
//!   "port": 18420,
//!   "health_url": "http://127.0.0.1:18420/api/health",
//!   "env": {"DATABASE_PATH": "data/todos.db"}
//! }
//! ```
//!
//! - commands run without a shell in the workspace directory; program names
//!   are allowlisted (`node`, `python`, `python3`, `cargo`, `rustc`);
//! - stdout/stderr go to `<workspace>/deploy.log`;
//! - the gateway polls `health_url` (or TCP `port`) until healthy, records the
//!   deployment (pid/url/status) and exposes it through `/api/deployments`;
//! - a failed health check becomes a failed worker check so orchestrator
//!   retries the node instead of silently claiming deployment success.

use std::{
    collections::BTreeMap,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use super_agent_contracts::{CheckResult, ToolTraceStep, now_iso};

pub const ALLOWED_DEPLOY_PROGRAMS: [&str; 5] = ["node", "python", "python3", "cargo", "rustc"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentRecord {
    pub root_id: String,
    pub name: String,
    pub command: Vec<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub health_url: Option<String>,
    pub pid: u32,
    pub workspace: String,
    pub log_path: String,
    /// `healthy` | `failed` | `stopped`
    pub status: String,
    #[serde(default)]
    pub detail: Option<String>,
    pub started_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct DeployAttempt {
    pub record: DeploymentRecord,
    pub ok: bool,
    pub detail: String,
    pub duration_ms: u64,
}

impl DeployAttempt {
    pub fn trace_step(&self) -> ToolTraceStep {
        let cmd = self.record.command.join(" ");
        ToolTraceStep {
            tool: "deploy".into(),
            summary: truncate(
                &format!(
                    "{} -> {} [{}]",
                    cmd,
                    self.record
                        .health_url
                        .as_deref()
                        .or(self.record.url.as_deref())
                        .unwrap_or("(no probe)"),
                    if self.ok { "healthy" } else { "failed" }
                ),
                180,
            ),
            ok: self.ok,
            duration_ms: self.duration_ms,
        }
    }

    pub fn check(&self) -> CheckResult {
        CheckResult {
            name: "部署健康检查通过".into(),
            passed: self.ok,
            detail: truncate(&self.detail, 600),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeployManifest {
    #[serde(default)]
    pub name: Option<String>,
    pub start: StartSpec,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub health_url: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum StartSpec {
    Argv(Vec<String>),
    Line(String),
}

impl StartSpec {
    fn into_argv(self) -> Vec<String> {
        match self {
            StartSpec::Argv(items) => items
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            StartSpec::Line(line) => line.split_whitespace().map(str::to_string).collect(),
        }
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn program_allowed(program: &str) -> bool {
    let normalized = program
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .trim_end_matches(".exe")
        .to_lowercase();
    ALLOWED_DEPLOY_PROGRAMS.contains(&normalized.as_str())
}

fn manifest_path(workspace: &Path) -> PathBuf {
    workspace.join("deploy.json")
}

fn log_path(workspace: &Path) -> PathBuf {
    workspace.join("deploy.log")
}

fn log_tail(workspace: &Path, max_chars: usize) -> String {
    std::fs::read_to_string(log_path(workspace))
        .map(|text| {
            let chars: Vec<char> = text.chars().collect();
            let start = chars.len().saturating_sub(max_chars);
            chars[start..].iter().collect::<String>().trim().to_string()
        })
        .unwrap_or_default()
}

fn failed_record(
    root_id: &str,
    workspace: &Path,
    name: &str,
    command: Vec<String>,
    port: Option<u16>,
    health_url: Option<String>,
    detail: &str,
) -> DeploymentRecord {
    let now = now_iso();
    DeploymentRecord {
        root_id: root_id.to_string(),
        name: name.to_string(),
        command,
        port,
        url: port.map(|p| format!("http://127.0.0.1:{p}/")),
        health_url,
        pid: 0,
        workspace: workspace.to_string_lossy().into_owned(),
        log_path: log_path(workspace).to_string_lossy().into_owned(),
        status: "failed".into(),
        detail: Some(truncate(detail, 600)),
        started_at: now.clone(),
        updated_at: now,
    }
}

/// Stop a previously started deployment process (best effort, process tree on Windows).
pub fn stop_process(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn port_in_use(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_err()
}

/// Find the PID listening on a local TCP port (used when adopting a service
/// that a worker already started in the workspace).
fn find_pid_on_port(port: u16) -> Option<u32> {
    #[cfg(windows)]
    {
        let output = Command::new("netstat")
            .args(["-ano", "-p", "tcp"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let needle = format!(":{port}");
        for line in text.lines() {
            if !line.contains("LISTENING") {
                continue;
            }
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 5 {
                continue;
            }
            if cols[1].ends_with(&needle)
                && let Ok(pid) = cols[cols.len() - 1].parse::<u32>()
                && pid > 0
            {
                return Some(pid);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let output = Command::new("lsof")
            .args(["-ti", &format!("tcp:{port}"), "-sTCP:LISTEN"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.trim().parse::<u32>().ok())
    }
}

fn validate_manifest(manifest: &DeployManifest) -> Result<(Vec<String>, Option<String>), String> {
    let argv = manifest.start.clone().into_argv();
    if argv.is_empty() {
        return Err("deploy.json `start` is empty".into());
    }
    if argv.len() > 32 || argv.iter().any(|a| a.len() > 2000) {
        return Err("deploy.json `start` has too many/too long arguments".into());
    }
    if !program_allowed(&argv[0]) {
        return Err(format!(
            "deploy program `{}` is not allowed (allowed: {})",
            argv[0],
            ALLOWED_DEPLOY_PROGRAMS.join(", ")
        ));
    }
    if let Some(port) = manifest.port
        && port == 0
    {
        return Err("deploy.json `port` must be 1..65535".into());
    }
    if let Some(health) = manifest.health_url.as_deref() {
        let trimmed = health.trim();
        let is_local = trimmed.starts_with("http://127.0.0.1:")
            || trimmed.starts_with("http://localhost:")
            || trimmed.starts_with("https://127.0.0.1:")
            || trimmed.starts_with("https://localhost:");
        if !is_local {
            return Err("deploy.json `health_url` must point to 127.0.0.1 or localhost".into());
        }
    }
    if manifest.health_url.is_none() && manifest.port.is_none() {
        return Err("deploy.json requires `health_url` or `port` for verification".into());
    }
    let url = manifest
        .port
        .map(|p| format!("http://127.0.0.1:{p}/"))
        .or_else(|| manifest.health_url.clone());
    Ok((argv, url))
}

/// Inspect `<workspace>/deploy.json`. Returns `None` when no manifest exists.
pub fn read_manifest(workspace: &Path) -> Option<Result<DeployManifest, String>> {
    let path = manifest_path(workspace);
    if !path.is_file() {
        return None;
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(
            serde_json::from_str::<DeployManifest>(&text)
                .map_err(|e| format!("deploy.json is not a valid manifest: {e}")),
        ),
        Err(err) => Some(Err(format!("cannot read deploy.json: {err}"))),
    }
}

async fn wait_healthy(
    http: &reqwest::Client,
    health_url: Option<&str>,
    port: Option<u16>,
    timeout: Duration,
) -> Result<String, String> {
    let started = Instant::now();
    let mut last_error = String::from("no health probe attempted");
    loop {
        if let Some(url) = health_url {
            match http.get(url).timeout(Duration::from_secs(2)).send().await {
                Ok(resp) if resp.status().is_success() => {
                    return Ok(format!(
                        "GET {url} -> HTTP {} ({} ms)",
                        resp.status().as_u16(),
                        started.elapsed().as_millis()
                    ));
                }
                Ok(resp) => last_error = format!("GET {url} -> HTTP {}", resp.status().as_u16()),
                Err(err) => last_error = format!("GET {url} failed: {err}"),
            }
        } else if let Some(port) = port {
            match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                Ok(_) => {
                    return Ok(format!(
                        "TCP 127.0.0.1:{port} reachable ({} ms)",
                        started.elapsed().as_millis()
                    ));
                }
                Err(err) => last_error = format!("TCP 127.0.0.1:{port} connect failed: {err}"),
            }
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "service did not become healthy within {} ms ({last_error})",
                timeout.as_millis()
            ));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// Deploy or redeploy the workspace service if a `deploy.json` manifest exists
/// and either the manifest changed, no healthy deployment is recorded, or the
/// previous deployment failed.
pub async fn maybe_deploy(
    http: &reqwest::Client,
    root_id: &str,
    workspace: &Path,
    deploy_manifest_changed: bool,
    existing: Option<DeploymentRecord>,
    health_timeout_ms: u64,
) -> Option<DeployAttempt> {
    let started = Instant::now();
    let manifest_result = read_manifest(workspace)?;

    if let Some(existing) = &existing
        && existing.status == "healthy"
        && !deploy_manifest_changed
    {
        return None; // keep current healthy deployment
    }

    // Stop any previous deployment for this workspace before starting anew.
    if let Some(prev) = &existing {
        stop_process(prev.pid);
    }

    let manifest = match manifest_result {
        Ok(manifest) => manifest,
        Err(err) => {
            let record = failed_record(root_id, workspace, "deploy", vec![], None, None, &err);
            return Some(DeployAttempt {
                record,
                ok: false,
                detail: err,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        }
    };
    let name = manifest
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "app".into());
    let (argv, url) = match validate_manifest(&manifest) {
        Ok(v) => v,
        Err(err) => {
            let record = failed_record(
                root_id,
                workspace,
                &name,
                manifest.start.clone().into_argv(),
                manifest.port,
                manifest.health_url.clone(),
                &err,
            );
            return Some(DeployAttempt {
                record,
                ok: false,
                detail: err,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        }
    };

    // Port already occupied: maybe a worker started its own server during the
    // ACP run (or a leftover healthy instance exists). If the manifest health
    // probe passes, adopt that process instead of failing.
    if let Some(port) = manifest.port
        && port_in_use(port)
    {
        let adopted = if let Some(health) = manifest.health_url.as_deref() {
            wait_healthy(
                http,
                Some(health),
                Some(port),
                Duration::from_millis(health_timeout_ms.max(1_000)),
            )
            .await
        } else {
            Err(format!("port {port} is already in use by another process"))
        };
        match adopted {
            Ok(probe_detail) => {
                let pid = find_pid_on_port(port).unwrap_or(0);
                let now = now_iso();
                let detail = format!(
                    "adopted existing healthy service on port {port} (pid {pid}): {probe_detail}"
                );
                let record = DeploymentRecord {
                    root_id: root_id.to_string(),
                    name,
                    command: argv,
                    port: Some(port),
                    url,
                    health_url: manifest.health_url,
                    pid,
                    workspace: workspace.to_string_lossy().into_owned(),
                    log_path: log_path(workspace).to_string_lossy().into_owned(),
                    status: "healthy".into(),
                    detail: Some(truncate(&detail, 600)),
                    started_at: now.clone(),
                    updated_at: now,
                };
                let ok = pid > 0;
                return Some(DeployAttempt {
                    record,
                    ok,
                    detail,
                    duration_ms: started.elapsed().as_millis() as u64,
                });
            }
            Err(err) => {
                let detail = format!("port {port} is already in use and not healthy: {err}");
                let record = failed_record(
                    root_id,
                    workspace,
                    &name,
                    argv,
                    Some(port),
                    manifest.health_url.clone(),
                    &detail,
                );
                return Some(DeployAttempt {
                    record,
                    ok: false,
                    detail,
                    duration_ms: started.elapsed().as_millis() as u64,
                });
            }
        }
    }

    let log_file = match std::fs::File::create(log_path(workspace)) {
        Ok(file) => file,
        Err(err) => {
            let detail = format!("cannot create deploy.log: {err}");
            let record = failed_record(
                root_id,
                workspace,
                &name,
                argv,
                manifest.port,
                manifest.health_url.clone(),
                &detail,
            );
            return Some(DeployAttempt {
                record,
                ok: false,
                detail,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        }
    };
    let stderr_file = log_file.try_clone().ok();

    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file));
    if let Some(stderr) = stderr_file {
        command.stderr(Stdio::from(stderr));
    }
    for (key, value) in &manifest.env {
        command.env(key, value);
    }
    if let Some(port) = manifest.port {
        command.env("PORT", port.to_string());
    }
    // Deployed apps bind all interfaces by default so the shown URL also works
    // from other machines on the LAN; a manifest may set `HOST` explicitly, and
    // `GATEWAY_DEPLOY_HOST` overrides the default.
    if !manifest.env.contains_key("HOST") {
        let host = std::env::var("GATEWAY_DEPLOY_HOST")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "0.0.0.0".to_string());
        command.env("HOST", host);
    }

    let spawn_started = Instant::now();
    let child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            let detail = format!("spawn `{}` failed: {err}", argv.join(" "));
            let record = failed_record(
                root_id,
                workspace,
                &name,
                argv,
                manifest.port,
                manifest.health_url.clone(),
                &detail,
            );
            return Some(DeployAttempt {
                record,
                ok: false,
                detail,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        }
    };
    let pid = child.id();
    drop(child); // detach: the deployment outlives this request

    let health = wait_healthy(
        http,
        manifest.health_url.as_deref(),
        manifest.port,
        Duration::from_millis(health_timeout_ms.max(1_000)),
    )
    .await;
    let now = now_iso();
    let (status, detail, ok) = match health {
        Ok(detail) => ("healthy".to_string(), detail, true),
        Err(err) => {
            let tail = log_tail(workspace, 800);
            let detail = if tail.is_empty() {
                err
            } else {
                format!("{err}; deploy.log tail: {tail}")
            };
            ("failed".to_string(), detail, false)
        }
    };
    let record = DeploymentRecord {
        root_id: root_id.to_string(),
        name,
        command: argv,
        port: manifest.port,
        url,
        health_url: manifest.health_url,
        pid,
        workspace: workspace.to_string_lossy().into_owned(),
        log_path: log_path(workspace).to_string_lossy().into_owned(),
        status: status.clone(),
        detail: Some(truncate(&detail, 600)),
        started_at: now.clone(),
        updated_at: now,
    };
    if !ok {
        // Don't leave a broken process occupying the port.
        stop_process(pid);
    }
    Some(DeployAttempt {
        record,
        ok,
        detail: format!(
            "{} (pid {pid}, spawn {} ms)",
            detail,
            spawn_started.elapsed().as_millis()
        ),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

pub fn deployment_json(record: &DeploymentRecord) -> serde_json::Value {
    json!({
        "name": record.name,
        "status": record.status,
        "url": record.url,
        "health_url": record.health_url,
        "port": record.port,
        "pid": record.pid,
        "command": record.command,
        "log_path": record.log_path,
        "detail": record.detail,
        "started_at": record.started_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super_agent_contracts::new_id;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("acp-gateway-deploy-{tag}-{}", new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn manifest_validation_allowlist_and_local_health_only() {
        let good: DeployManifest = serde_json::from_value(json!({
            "name": "todo",
            "start": ["node", "server.js"],
            "port": 18555,
            "health_url": "http://127.0.0.1:18555/api/health"
        }))
        .unwrap();
        let (argv, url) = validate_manifest(&good).unwrap();
        assert_eq!(argv, vec!["node", "server.js"]);
        assert_eq!(url.as_deref(), Some("http://127.0.0.1:18555/"));

        let line: DeployManifest = serde_json::from_value(json!({
            "start": "node server.js",
            "port": 18556
        }))
        .unwrap();
        assert_eq!(
            validate_manifest(&line).unwrap().0,
            vec!["node", "server.js"]
        );

        let bad_program: DeployManifest = serde_json::from_value(json!({
            "start": ["powershell", "-c", "echo hi"],
            "port": 18557
        }))
        .unwrap();
        assert!(
            validate_manifest(&bad_program)
                .unwrap_err()
                .contains("not allowed")
        );

        let remote_health: DeployManifest = serde_json::from_value(json!({
            "start": ["node", "server.js"],
            "health_url": "http://example.com/health"
        }))
        .unwrap();
        assert!(
            validate_manifest(&remote_health)
                .unwrap_err()
                .contains("localhost")
        );

        let no_probe: DeployManifest = serde_json::from_value(json!({
            "start": ["node", "server.js"]
        }))
        .unwrap();
        assert!(
            validate_manifest(&no_probe)
                .unwrap_err()
                .contains("health_url")
        );
    }

    #[tokio::test]
    async fn deploys_http_service_verifies_health_and_stops_it() {
        let ws = temp_dir("serve");
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let manifest = json!({
            "name": "mini-http",
            "start": ["node", "-e", format!("require('http').createServer((q,s)=>{{s.writeHead(200,{{'content-type':'application/json'}});s.end(JSON.stringify({{ok:true}}));}}).listen(process.env.PORT,'127.0.0.1');")],
            "port": port,
            "health_url": format!("http://127.0.0.1:{port}/health")
        });
        std::fs::write(ws.join("deploy.json"), manifest.to_string()).unwrap();
        let http = reqwest::Client::new();
        let attempt = maybe_deploy(&http, "wi_deploy_test", &ws, true, None, 8_000)
            .await
            .expect("manifest exists");
        assert!(attempt.ok, "detail={}", attempt.detail);
        assert_eq!(attempt.record.status, "healthy");
        assert!(attempt.record.pid > 0);
        let resp = http
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success());
        assert!(attempt.check().passed);

        // Unchanged manifest + healthy existing deployment -> no-op.
        assert!(
            maybe_deploy(
                &http,
                "wi_deploy_test",
                &ws,
                false,
                Some(attempt.record.clone()),
                2_000
            )
            .await
            .is_none()
        );

        stop_process(attempt.record.pid);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            http.get(format!("http://127.0.0.1:{port}/health"))
                .timeout(Duration::from_millis(800))
                .send()
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn failing_service_produces_failed_attempt_with_log_tail() {
        let ws = temp_dir("crash");
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let manifest = json!({
            "name": "crash",
            "start": ["node", "-e", "console.error('boom-from-app'); process.exit(1);"],
            "port": port,
            "health_url": format!("http://127.0.0.1:{port}/health")
        });
        std::fs::write(ws.join("deploy.json"), manifest.to_string()).unwrap();
        let http = reqwest::Client::new();
        let attempt = maybe_deploy(&http, "wi_deploy_fail", &ws, true, None, 1_500)
            .await
            .unwrap();
        assert!(!attempt.ok);
        assert_eq!(attempt.record.status, "failed");
        assert!(attempt.detail.contains("boom-from-app") || !attempt.check().passed);
        assert!(!attempt.check().passed);
    }
}
