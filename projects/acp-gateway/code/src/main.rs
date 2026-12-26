use acp_gateway::{AppState, Config, bind_and_serve};

#[tokio::main]
async fn main() {
    let bind = std::env::var("GATEWAY_BIND").unwrap_or_else(|_| "127.0.0.1:8085".into());
    let config = Config::from_env();
    let state = AppState::new(config);
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[acp-gateway] fatal: {err}");
        std::process::exit(1);
    }
}
