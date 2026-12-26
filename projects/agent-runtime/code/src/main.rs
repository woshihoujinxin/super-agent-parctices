use agent_runtime::{AppState, bind_and_serve};

#[tokio::main]
async fn main() {
    let bind = std::env::var("RUNTIME_BIND").unwrap_or_else(|_| "127.0.0.1:8083".into());
    let state = AppState::from_env();
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[agent-runtime] fatal: {err}");
        std::process::exit(1);
    }
}
