//! Talks to the Docker Engine API (through the `bollard` crate).
mod inspect;
mod lifecycle;

pub use inspect::CameraContainer;

use anyhow::{Context, Result};
use bollard::Docker;

/// Put on every container we create, so leftovers of a killed run can be found.
pub const MANAGED_LABEL: &str = "camhub.managed";
/// Set by `docker compose` on the containers of a project.
const COMPOSE_LABEL: &str = "com.docker.compose.project";

pub struct Engine {
    docker: Docker,
}

impl Engine {
    pub fn connect() -> Result<Engine> {
        // Honors DOCKER_HOST, defaults to /var/run/docker.sock. Connects lazily.
        let docker = Docker::connect_with_local_defaults().context("cannot set up Docker client")?;
        Ok(Engine { docker })
    }
}
