use std::path::PathBuf;

use workitem_service::{AppState, bind_and_serve};

#[tokio::main]
async fn main() {
    let bind = std::env::var("WORKITEM_BIND").unwrap_or_else(|_| "127.0.0.1:8087".into());
    let data_dir = PathBuf::from(
        std::env::var("WORKITEM_DATA_DIR")
            .unwrap_or_else(|_| "projects/workitem-service/artifacts/data".into()),
    );
    let state = AppState::load(data_dir).await;
    if let Err(err) = bind_and_serve(&bind, state).await {
        eprintln!("[workitem-service] fatal: {err}");
        std::process::exit(1);
    }
}
