//! The JSON and text the page fetches.
use anyhow::{Context, Result};
use axum::{
    Json,
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Arc,
};

use super::App;
use super::overview::{Row, overview};
use crate::docker::CameraContainer;
use crate::monitor;

/// Errors are shown on the page, so send their text.
pub struct Failure(anyhow::Error);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (StatusCode::INTERNAL_SERVER_ERROR, format!("{:#}", self.0)).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(e: E) -> Self {
        Failure(e.into())
    }
}

pub async fn cameras(State(app): State<Arc<App>>) -> Result<Json<Vec<Row>>, Failure> {
    let containers = app.engine.camera_containers().await?;
    let devices = tokio::task::spawn_blocking(monitor::enumerate).await??;
    Ok(Json(overview(&app.config, &devices, containers)))
}

/// Only the supervisor's containers can be inspected, not the host's others.
async fn camera_container(app: &App, id: &str) -> Result<CameraContainer, Response> {
    let all = app.engine.camera_containers().await.map_err(|e| Failure(e).into_response())?;
    all.into_iter().find(|c| c.id == id).ok_or_else(|| (StatusCode::NOT_FOUND, "no such camera container").into_response())
}

pub async fn logs(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Response, Response> {
    let c = camera_container(&app, &id).await?;
    Ok(app.engine.logs(&c.id, 300).await.map_err(|e| Failure(e).into_response())?.into_response())
}

pub async fn usage(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Response, Response> {
    let c = camera_container(&app, &id).await?;
    Ok(Json(app.engine.usage(&c.id).await.map_err(|e| Failure(e).into_response())?).into_response())
}

/// The end of a text file, starting at a line boundary.
fn tail(path: &Path, max_bytes: u64) -> Result<String> {
    let mut file = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let start = file.metadata()?.len().saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(match text.split_once('\n') {
        Some((_, rest)) if start > 0 => rest.to_string(),
        _ => text.into_owned(),
    })
}

pub async fn supervisor_log(State(app): State<Arc<App>>) -> Result<String, Failure> {
    Ok(tail(&app.log_file, 32 * 1024)?)
}
