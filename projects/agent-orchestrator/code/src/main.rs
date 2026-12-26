use std::path::PathBuf;

use agent_orchestrator::{AppState, Config, bind_and_serve};

#[tokio::main]
async fn main() {
    let bind = std::env::var("ORCH_BIND").unwrap_or_else(|_| "127.0.0.1:8082".into());
    let data_dir = PathBuf::from(
        std::env::var("ORCH_DATA_DIR")
            .unwrap_or_else(|_| "projects/agent-orchestrator/artifacts/data".into()),
    );
    let config = Config::from_env();
    let state = AppState::load(config, data_dir).await;
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[agent-orchestrator] fatal: {err}");
        std::process::exit(1);
    }
}
