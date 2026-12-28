//! Artifact service: the single store for deliverables referenced by the agent.
//!
//! Content is written once and addressed by an immutable id + SHA-256 digest;
//! IM messages and delivery bundles only carry references (`ArtifactMeta`).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as AxumPath, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use base64::Engine as _;
use super_agent_contracts::{ArtifactMeta, ArtifactUpload, new_id, now_iso};
use tower_http::cors::{Any, CorsLayer};

#[derive(Clone)]
pub struct AppState {
    pub dir: PathBuf,
    pub public_base_url: String,
    pub artifacts: Arc<tokio::sync::RwLock<HashMap<String, StoredArtifact>>>,
}

#[derive(Debug, Clone)]
pub struct StoredArtifact {
    pub meta: ArtifactMeta,
    /// Raw blob bytes (text or binary: images/PDF/etc).
    pub content: Vec<u8>,
}

impl AppState {
    pub async fn load(dir: PathBuf, public_base_url: String) -> Self {
        std::fs::create_dir_all(&dir).ok();
        let index_path = dir.join("index.json");
        let metas: Vec<ArtifactMeta> = std::fs::read_to_string(&index_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let base = public_base_url.trim_end_matches('/').to_string();
        let mut map = HashMap::new();
        for mut meta in metas {
            let file = dir.join(format!("{}.blob", meta.id));
            if let Ok(content) = std::fs::read(file) {
                // Keep download URLs valid when the public base URL changes
                // (e.g. switching from 127.0.0.1 to a LAN address).
                meta.url = format!("{base}/api/artifacts/{}/download", meta.id);
                map.insert(meta.id.clone(), StoredArtifact { meta, content });
            }
        }
        Self {
            dir,
            public_base_url,
            artifacts: Arc::new(tokio::sync::RwLock::new(map)),
        }
    }

    async fn persist(&self) -> std::io::Result<()> {
        let map = self.artifacts.read().await;
        let metas: Vec<&ArtifactMeta> = map.values().map(|a| &a.meta).collect();
        let json = serde_json::to_string_pretty(&metas).unwrap_or_else(|_| "[]".into());
        std::fs::write(self.dir.join("index.json"), json)
    }
}

pub fn app(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);
    Router::new()
        .route("/health", get(health))
        .route("/api/artifacts", post(upload_artifact).get(list_artifacts))
        .route("/api/artifacts/{id}", get(get_artifact))
        .route("/api/artifacts/{id}/download", get(download_artifact))
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .layer(cors)
        .with_state(state)
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok", "service": "artifact-service" }))
}

async fn upload_artifact(
    State(state): State<AppState>,
    Json(upload): Json<ArtifactUpload>,
) -> Result<(StatusCode, Json<ArtifactMeta>), (StatusCode, Json<serde_json::Value>)> {
    let bytes: Vec<u8> = if let Some(encoded) = upload
        .content_base64
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let raw = encoded.split(',').last().unwrap_or("").trim();
        match base64::engine::general_purpose::STANDARD.decode(raw) {
            Ok(bytes) => bytes,
            Err(_) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": "content_base64 is not valid base64" })),
                ));
            }
        }
    } else {
        upload.content.as_bytes().to_vec()
    };
    if upload.name.trim().is_empty() || bytes.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "name and content are required" })),
        ));
    }
    let id = new_id("art");
    let digest = sha256_hex(&bytes);
    let meta = ArtifactMeta {
        url: format!(
            "{}/api/artifacts/{}/download",
            state.public_base_url.trim_end_matches('/'),
            id
        ),
        id: id.clone(),
        root_id: upload.root_id,
        name: upload.name,
        media_type: upload.media_type,
        size_bytes: bytes.len() as u64,
        digest: digest.clone(),
        created_at: now_iso(),
    };
    if let Err(err) = std::fs::write(state.dir.join(format!("{id}.blob")), &bytes) {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("write artifact failed: {err}") })),
        ));
    }
    state.artifacts.write().await.insert(
        id.clone(),
        StoredArtifact {
            meta: meta.clone(),
            content: bytes,
        },
    );
    let _ = state.persist().await;
    Ok((StatusCode::CREATED, Json(meta)))
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    root_id: Option<String>,
}

async fn list_artifacts(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Json<Vec<ArtifactMeta>> {
    let map = state.artifacts.read().await;
    let mut list: Vec<ArtifactMeta> = map
        .values()
        .filter(|a| match &query.root_id {
            Some(root) => a.meta.root_id.as_deref() == Some(root.as_str()),
            None => true,
        })
        .map(|a| a.meta.clone())
        .collect();
    list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Json(list)
}

async fn get_artifact(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ArtifactMeta>, (StatusCode, Json<serde_json::Value>)> {
    let map = state.artifacts.read().await;
    map.get(&id)
        .map(|a| Json(a.meta.clone()))
        .ok_or_else(not_found)
}

async fn download_artifact(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, (StatusCode, Json<serde_json::Value>)> {
    let map = state.artifacts.read().await;
    let stored = map.get(&id).ok_or_else(not_found)?;
    let encoded = percent_encode(&stored.meta.name);
    let disposition = format!(
        "attachment; filename=\"artifact{}\"; filename*=UTF-8''{}",
        storage_extension(&stored.meta.name),
        encoded
    );
    let mut response = stored.content.clone().into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&stored.meta.media_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(
        header::HeaderName::from_static("x-artifact-digest"),
        HeaderValue::from_str(&stored.meta.digest)
            .unwrap_or_else(|_| HeaderValue::from_static("unknown")),
    );
    Ok(response)
}

fn not_found() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({ "error": "artifact not found" })),
    )
}

fn storage_extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", percent_encode(e)))
        .unwrap_or_default()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub async fn bind_and_serve(bind: &str, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("[artifact-service] listening on http://{bind}");
    axum::serve(listener, app(state)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upload_stores_and_lists_artifact() {
        let dir = std::env::temp_dir().join(format!("sa-artifacts-{}", new_id("t")));
        let state = AppState::load(dir.clone(), "http://127.0.0.1:8084".into()).await;
        let router = app(state);
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/api/artifacts")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                serde_json::json!({
                    "root_id": "wi_root",
                    "name": "report.md",
                    "media_type": "text/markdown",
                    "content": "# hello"
                })
                .to_string(),
            ))
            .unwrap();
        let response = tower::ServiceExt::oneshot(router, request).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let meta: ArtifactMeta = serde_json::from_slice(&body).unwrap();
        assert_eq!(meta.name, "report.md");
        assert_eq!(meta.size_bytes, 7);
        assert_eq!(meta.digest, sha256_hex(b"# hello"));
        let blob = std::fs::read_to_string(dir.join(format!("{}.blob", meta.id))).unwrap();
        assert_eq!(blob, "# hello");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn percent_encoding_handles_chinese_names() {
        let encoded = percent_encode("报告.md");
        assert!(encoded.ends_with(".md"));
        assert!(encoded.starts_with('%'));
    }
}
