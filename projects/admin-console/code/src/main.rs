use admin_console::{AppState, Config, bind_and_serve};

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let bind = config.bind.clone();
    let state = AppState::new(config);
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[admin-console] fatal: {err}");
        std::process::exit(1);
    }
}
