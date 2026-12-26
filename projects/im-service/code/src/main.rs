use std::path::PathBuf;

use im_service::{AppState, Config, bind_and_serve};

#[tokio::main]
async fn main() {
    let bind = std::env::var("IM_BIND").unwrap_or_else(|_| "127.0.0.1:8081".into());
    let data_dir = PathBuf::from(
        std::env::var("IM_DATA_DIR")
            .unwrap_or_else(|_| "projects/im-service/artifacts/data".into()),
    );
    let state = AppState::load(Config::from_env(), data_dir).await;
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[im-service] fatal: {err}");
        std::process::exit(1);
    }
}
