//! Read-only view of the supervisor's containers, for the dashboard.
use anyhow::{Context, Result};
use bollard::{
    models::ContainerStatsResponse,
    query_parameters::{ListContainersOptionsBuilder, LogsOptionsBuilder, StatsOptionsBuilder},
};
use futures_util::TryStreamExt;
use serde::Serialize;

use bollard::Docker;
use camhub_supervisor::docker::{COMPOSE_LABEL, MANAGED_LABEL};

pub struct Containers {
    docker: Docker,
}

/// A container the supervisor created, running or not.
#[derive(Debug, Clone, Serialize)]
pub struct CameraContainer {
    pub id: String,
    pub name: String,
    /// The `camhub-...` name the camera was given: the container name for
    /// `docker:` rules, the project name for `compose:` rules.
    pub instance: String,
    pub image: String,
    /// "running", "exited", "restarting", ...
    pub state: String,
    /// Human readable, e.g. "Up 5 minutes".
    pub status: String,
    pub restart_count: i64,
    pub exit_code: i64,
    pub oom_killed: bool,
    /// Published TCP ports on the host.
    pub ports: Vec<u16>,
    /// Created with `--gpus` or a compose GPU reservation.
    pub gpu_requested: bool,
}

#[derive(Serialize)]
pub struct Usage {
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    pub memory_limit_bytes: u64,
}

/// The same figures as `docker stats`.
fn usage(s: &ContainerStatsResponse) -> Usage {
    let total = |c: &Option<bollard::models::ContainerCpuStats>| {
        let c = c.as_ref();
        (
            c.and_then(|c| c.cpu_usage.as_ref()?.total_usage).unwrap_or(0),
            c.and_then(|c| c.system_cpu_usage).unwrap_or(0),
        )
    };
    let (cpu, system) = total(&s.cpu_stats);
    let (pre_cpu, pre_system) = total(&s.precpu_stats);
    let cpus = s.cpu_stats.as_ref().and_then(|c| c.online_cpus).unwrap_or(1);
    let cpu_percent = match system.saturating_sub(pre_system) {
        0 => 0.0,
        d => cpu.saturating_sub(pre_cpu) as f64 / d as f64 * f64::from(cpus) * 100.0,
    };
    let memory = s.memory_stats.as_ref();
    // Page cache that can be dropped is not counted as used.
    let cache = memory.and_then(|m| m.stats.as_ref()?.get("inactive_file").copied()).unwrap_or(0);
    Usage {
        cpu_percent,
        memory_bytes: memory.and_then(|m| m.usage).unwrap_or(0).saturating_sub(cache),
        memory_limit_bytes: memory.and_then(|m| m.limit).unwrap_or(0),
    }
}

impl Containers {
    pub fn connect() -> Result<Containers> {
        // Honors DOCKER_HOST, defaults to /var/run/docker.sock. Connects lazily.
        let docker = Docker::connect_with_local_defaults().context("cannot set up Docker client")?;
        Ok(Containers { docker })
    }

    /// Everything the supervisor started, sorted by name.
    pub async fn camera_containers(&self) -> Result<Vec<CameraContainer>> {
        let opts = ListContainersOptionsBuilder::new().all(true).build();
        let mut found = Vec::new();
        for c in self.docker.list_containers(Some(opts)).await.context("list containers")? {
            let labels = c.labels.unwrap_or_default();
            let name = c.names.unwrap_or_default().first().map(|n| n.trim_start_matches('/').to_string());
            let (Some(id), Some(name)) = (c.id, name) else { continue };
            let instance = match labels.get(COMPOSE_LABEL) {
                _ if labels.contains_key(MANAGED_LABEL) => name.clone(),
                Some(project) if project.starts_with("camhub-") => project.clone(),
                _ => continue,
            };
            // It may vanish between the two calls (camera unplugged).
            let Ok(details) = self.docker.inspect_container(&id, None).await else { continue };
            let state = details.state.unwrap_or_default();
            let gpu_requested = details.host_config.is_some_and(|h| {
                h.device_requests.is_some_and(|r| !r.is_empty()) || h.runtime.as_deref() == Some("nvidia")
            });
            let mut ports: Vec<u16> = c.ports.unwrap_or_default().iter().filter_map(|p| p.public_port).collect();
            ports.sort_unstable();
            ports.dedup(); // listed once for IPv4 and once for IPv6
            found.push(CameraContainer {
                id,
                name,
                instance,
                image: c.image.unwrap_or_default(),
                state: c.state.map(|s| s.to_string()).unwrap_or_default(),
                status: c.status.unwrap_or_default(),
                restart_count: details.restart_count.unwrap_or(0),
                exit_code: state.exit_code.unwrap_or(0),
                oom_killed: state.oom_killed.unwrap_or(false),
                ports,
                gpu_requested,
            });
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }

    /// The last `lines` lines of a container's stdout and stderr.
    pub async fn logs(&self, id: &str, lines: u32) -> Result<String> {
        let opts = LogsOptionsBuilder::new().stdout(true).stderr(true).timestamps(true).tail(&lines.to_string()).build();
        let chunks: Vec<_> = self.docker.logs(id, Some(opts)).try_collect().await.context("read logs")?;
        Ok(chunks.iter().map(ToString::to_string).collect())
    }

    /// Host PIDs of a running container's processes.
    pub async fn pids(&self, id: &str) -> Result<Vec<u32>> {
        let top = self.docker.top_processes(id, None).await.context("list processes")?;
        let column = top.titles.unwrap_or_default().iter().position(|t| t == "PID").context("no PID column")?;
        let processes = top.processes.unwrap_or_default();
        Ok(processes.iter().filter_map(|p| p.get(column)?.parse().ok()).collect())
    }

    /// CPU and memory of a running container. Takes about a second.
    pub async fn usage(&self, id: &str) -> Result<Usage> {
        let opts = StatsOptionsBuilder::new().stream(false).build();
        let mut stats: Vec<_> = self.docker.stats(id, Some(opts)).try_collect().await.context("read stats")?;
        Ok(usage(&stats.pop().context("no stats")?))
    }
}
