use std::path::PathBuf;

use artifact_service::{AppState, bind_and_serve};

#[tokio::main]
async fn main() {
    let bind = std::env::var("ARTIFACT_BIND").unwrap_or_else(|_| "127.0.0.1:8084".into());
    let dir = PathBuf::from(
        std::env::var("ARTIFACT_DATA_DIR")
            .unwrap_or_else(|_| "projects/artifact-service/artifacts/data".into()),
    );
    let public_base_url =
        std::env::var("ARTIFACT_PUBLIC_URL").unwrap_or_else(|_| format!("http://{bind}"));
    let state = AppState::load(dir, public_base_url).await;
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[artifact-service] fatal: {err}");
        std::process::exit(1);
    }
}
