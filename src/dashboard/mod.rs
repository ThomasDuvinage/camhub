//! A read-only web page showing each camera next to the container it got.
mod api;
mod cpu;
mod gpu;
mod overview;

use anyhow::{Context, Result};
use axum::{
    Router,
    extract::Request,
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use nvml_wrapper::Nvml;
use std::{net::Ipv4Addr, path::PathBuf, sync::Arc};

use crate::config::Config;
use crate::docker::Engine;

struct App {
    config: Config,
    engine: Engine,
    log_file: PathBuf,
    /// Absent without the NVIDIA driver.
    nvml: Option<Nvml>,
}

/// Is this `Host` header a name for the local machine?
fn is_local(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.parse::<u16>().is_ok() { name } else { host }
    });
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

/// Stops a web site from reading the logs through a domain that resolves to
/// 127.0.0.1 (DNS rebinding).
async fn local_only(request: Request, next: Next) -> Response {
    match request.headers().get(header::HOST).and_then(|h| h.to_str().ok()) {
        Some(host) if is_local(host) => next.run(request).await,
        _ => StatusCode::FORBIDDEN.into_response(),
    }
}

pub async fn serve(config: Config, port: u16, log_file: PathBuf) -> Result<()> {
    let app = Arc::new(App { config, engine: Engine::connect()?, log_file, nvml: Nvml::init().ok() });
    let router = Router::new()
        .route("/", get(|| async { Html(include_str!("web/index.html")) }))
        .route("/style.css", get(|| async { ([(header::CONTENT_TYPE, "text/css")], include_str!("web/style.css")) }))
        .route("/app.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], include_str!("web/app.js")) }))
        .route("/api/cameras", get(api::cameras))
        .route("/api/cpu", get(api::cpu))
        .route("/api/gpus", get(api::gpus))
        .route("/api/containers/{id}/logs", get(api::logs))
        .route("/api/containers/{id}/usage", get(api::usage))
        .route("/api/supervisor-log", get(api::supervisor_log))
        .layer(middleware::from_fn(local_only))
        .with_state(app);
    // Never on the network: there is no password and the logs may be private.
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .with_context(|| format!("cannot listen on port {port}"))?;
    println!("dashboard on http://localhost:{}", listener.local_addr()?.port());
    axum::serve(listener, router).await.context("web server")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_host_headers() {
        for host in ["localhost", "127.0.0.1:7878", "[::1]:7878", "[::1]"] {
            assert!(is_local(host), "{host}");
        }
        for host in ["evil.example:7878", "127.0.0.1.evil.example", "192.168.1.2:7878"] {
            assert!(!is_local(host), "{host}");
        }
    }
}
