use std::net::UdpSocket;
use std::path::PathBuf;

use artifact_service::{AppState, bind_and_serve};

/// Best-effort current LAN IPv4 (UDP connect picks the default route without
/// sending packets). Used when ARTIFACT_PUBLIC_URL is unset or `auto`, so
/// moving to another machine / DHCP lease does not keep a stale IP in
/// artifact download URLs.
fn detect_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        None
    } else {
        Some(ip.to_string())
    }
}

#[tokio::main]
async fn main() {
    let bind = std::env::var("ARTIFACT_BIND").unwrap_or_else(|_| "127.0.0.1:8084".into());
    let dir = PathBuf::from(
        std::env::var("ARTIFACT_DATA_DIR")
            .unwrap_or_else(|_| "projects/artifact-service/artifacts/data".into()),
    );
    let configured = std::env::var("ARTIFACT_PUBLIC_URL").unwrap_or_default();
    let configured = configured.trim().trim_end_matches('/');
    let port = bind.rsplit(':').next().unwrap_or("8084");
    let public_base_url = if configured.is_empty() || configured.eq_ignore_ascii_case("auto") || bind.starts_with("0.0.0.0") {
        match detect_lan_ip() {
            Some(ip) => format!("http://{ip}:{port}"),
            None => format!("http://{bind}"),
        }
    } else {
        configured.to_string()
    };
    println!("[artifact-service] public base url: {public_base_url}");
    let state = AppState::load(dir, public_base_url).await;
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[artifact-service] fatal: {err}");
        std::process::exit(1);
    }
}
