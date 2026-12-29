use experience_service::{AppState, Config, bind_and_serve};

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let bind = config.bind.clone();
    let state = AppState::load(config).await;
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[experience-service] fatal: {err}");
        std::process::exit(1);
    }
}
