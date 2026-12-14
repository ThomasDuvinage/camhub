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

use crate::App;
use crate::cpu::{self, Cpu};
use crate::gpu::{self, Gpu};
use crate::overview::{Row, overview};
use crate::containers::CameraContainer;
use camhub_supervisor::monitor;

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
    let containers = app.containers.camera_containers().await?;
    let devices = tokio::task::spawn_blocking(monitor::enumerate).await??;
    let mut rows = overview(&app.config, &devices, containers);
    if let Some(nvml) = &app.nvml {
        let processes = gpu::snapshot(nvml).processes;
        for row in &mut rows {
            let Some(c) = row.container.as_ref().filter(|c| c.state == "running") else { continue };
            // It may have just stopped.
            let Ok(pids) = app.containers.pids(&c.id).await else { continue };
            row.gpu = gpu::share(&processes, &pids);
            // It has probably fallen back to the CPU.
            if c.gpu_requested && row.gpu.is_none() && row.problem.is_none() {
                row.problem = Some("has a GPU but is not using it".into());
            }
        }
    }
    Ok(Json(rows))
}

pub async fn cpu() -> Result<Json<Cpu>, Failure> {
    Ok(Json(cpu::sample().await?))
}

/// The machine's GPUs; empty without the NVIDIA driver.
pub async fn gpus(State(app): State<Arc<App>>) -> Json<Vec<Gpu>> {
    Json(app.nvml.as_ref().map(|nvml| gpu::snapshot(nvml).gpus).unwrap_or_default())
}

/// Only the supervisor's containers can be inspected, not the host's others.
async fn camera_container(app: &App, id: &str) -> Result<CameraContainer, Response> {
    let all = app.containers.camera_containers().await.map_err(|e| Failure(e).into_response())?;
    all.into_iter().find(|c| c.id == id).ok_or_else(|| (StatusCode::NOT_FOUND, "no such camera container").into_response())
}

pub async fn logs(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Response, Response> {
    let c = camera_container(&app, &id).await?;
    Ok(app.containers.logs(&c.id, 300).await.map_err(|e| Failure(e).into_response())?.into_response())
}

pub async fn usage(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Response, Response> {
    let c = camera_container(&app, &id).await?;
    Ok(Json(app.containers.usage(&c.id).await.map_err(|e| Failure(e).into_response())?).into_response())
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
