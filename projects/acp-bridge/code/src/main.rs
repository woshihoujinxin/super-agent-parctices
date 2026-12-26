use acp_bridge::{AppState, Config, bind_and_serve};

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let bind = config.bind.clone();
    let state = AppState::from_config(config);
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[acp-bridge] fatal: {err}");
        std::process::exit(1);
    }
}
