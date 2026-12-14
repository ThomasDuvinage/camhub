//! Talks to the Docker Engine API (through the `bollard` crate) for `docker:` rules.
use anyhow::{Context, Result, bail};
use bollard::{
    Docker,
    errors::Error as BollardError,
    models::{ContainerCreateBody, DeviceMapping, DeviceRequest, HostConfig, PortBinding},
    query_parameters::{ListContainersOptionsBuilder, CreateContainerOptionsBuilder, CreateImageOptionsBuilder, RemoveContainerOptionsBuilder},
};
use futures_util::TryStreamExt;
use std::collections::{BTreeSet, HashMap};

use crate::config::DockerRun;

/// Put on every container we create, so leftovers of a killed run can be found.
pub const MANAGED_LABEL: &str = "camhub.managed";

/// What a previous run (killed before it could clean up) left behind.
#[derive(Default)]
pub struct Leftovers {
    pub containers: Vec<String>,
    pub compose_projects: BTreeSet<String>,
}

pub struct Engine {
    docker: Docker,
}

/// "8080:80" or "8080:80/udp" -> ("80/udp", "8080")
fn parse_port(spec: &str) -> Result<(String, String)> {
    let (ports, proto) = spec.split_once('/').unwrap_or((spec, "tcp"));
    let (host, container) = ports
        .split_once(':')
        .with_context(|| format!("port '{spec}' must look like HOST:CONTAINER"))?;
    Ok((format!("{container}/{proto}"), host.to_string()))
}

/// The Engine API pulls every tag of a name that has none; `docker pull` only `latest`.
fn with_tag(image: &str) -> String {
    let last = image.rsplit('/').next().unwrap_or(image);
    if last.contains([':', '@']) {
        image.to_string()
    } else {
        format!("{image}:latest")
    }
}

/// "/dev/video0" or "/dev/video0:/dev/cam" -> DeviceMapping
fn parse_device(spec: &str) -> DeviceMapping {
    let (host, container) = spec.split_once(':').unwrap_or((spec, spec));
    DeviceMapping {
        path_on_host: Some(host.to_string()),
        path_in_container: Some(container.to_string()),
        cgroup_permissions: Some("rwm".to_string()),
    }
}

/// "all", "2" or "device=0,1" -> the API request behind `docker run --gpus`
fn parse_gpus(spec: &str) -> Result<DeviceRequest> {
    let mut request = DeviceRequest {
        capabilities: Some(vec![vec!["gpu".to_string()]]),
        ..Default::default()
    };
    if spec == "all" {
        request.count = Some(-1);
    } else if let Some(ids) = spec.strip_prefix("device=").filter(|ids| !ids.is_empty()) {
        request.device_ids = Some(ids.split(',').map(str::to_string).collect());
    } else {
        match spec.parse() {
            Ok(n) if n > 0 => request.count = Some(n),
            _ => bail!("gpus '{spec}' must be \"all\", a number or \"device=0,1\""),
        }
    }
    Ok(request)
}

/// Translate our config into the API's create-container body.
fn build_body(run: &DockerRun) -> Result<ContainerCreateBody> {
    // Docker silently drops published ports on the host network.
    if run.network_mode.as_deref() == Some("host") && !run.ports.is_empty() {
        bail!("ports cannot be published with network_mode: host");
    }
    let mut exposed = Vec::new();
    let mut bindings = HashMap::new();
    for p in &run.ports {
        let (container, host) = parse_port(p)?;
        exposed.push(container.clone());
        bindings.insert(
            container,
            Some(vec![PortBinding { host_ip: None, host_port: Some(host) }]),
        );
    }
    let gpus = run.gpus.as_deref().map(parse_gpus).transpose()?;
    Ok(ContainerCreateBody {
        image: Some(run.image.clone()),
        env: Some(run.env.iter().map(|(k, v)| format!("{k}={v}")).collect()),
        labels: Some(HashMap::from([(MANAGED_LABEL.to_string(), "true".to_string())])),
        cmd: if run.command.is_empty() { None } else { Some(run.command.clone()) },
        exposed_ports: Some(exposed),
        host_config: Some(HostConfig {
            devices: Some(run.devices.iter().map(|d| parse_device(d)).collect()),
            port_bindings: Some(bindings),
            privileged: Some(run.privileged),
            device_requests: gpus.map(|g| vec![g]),
            network_mode: run.network_mode.clone(),
            ipc_mode: run.ipc.clone(),
            binds: Some(run.volumes.clone()),
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn is_not_found(e: &BollardError) -> bool {
    matches!(e, BollardError::DockerResponseServerError { status_code: 404, .. })
}

impl Engine {
    pub fn connect() -> Result<Engine> {
        // Honors DOCKER_HOST, defaults to /var/run/docker.sock. Connects lazily.
        let docker = Docker::connect_with_local_defaults().context("cannot set up Docker client")?;
        Ok(Engine { docker })
    }

    async fn ensure_image(&self, image: &str) -> Result<()> {
        if self.docker.inspect_image(image, None::<bollard::query_parameters::InspectImageOptions>).await.is_ok() {
            return Ok(());
        }
        tracing::info!("pulling {image}");
        let opts = CreateImageOptionsBuilder::new().from_image(&with_tag(image)).build();
        self.docker
            .create_image(Some(opts), None, None)
            .try_collect::<Vec<_>>()
            .await
            .with_context(|| format!("cannot pull image {image}"))?;
        Ok(())
    }

    pub async fn start(&self, name: &str, run: &DockerRun) -> Result<()> {
        if run.image.is_empty() {
            bail!("docker rule has an empty image");
        }
        self.ensure_image(&run.image).await?;
        // A leftover container from a crashed run would make the name clash.
        self.remove(name).await?;

        let opts = CreateContainerOptionsBuilder::new().name(name).build();
        self.docker.create_container(Some(opts), build_body(run)?).await.context("create container")?;
        self.docker.start_container(name, None).await.context("start container")?;
        Ok(())
    }

    /// Our labelled containers and compose projects named `camhub-*`.
    pub async fn find_leftovers(&self) -> Result<Leftovers> {
        let opts = ListContainersOptionsBuilder::new().all(true).build();
        let mut found = Leftovers::default();
        for c in self.docker.list_containers(Some(opts)).await.context("list containers")? {
            let labels = c.labels.unwrap_or_default();
            if labels.contains_key(MANAGED_LABEL) {
                found.containers.extend(c.id);
            } else if let Some(project) = labels.get("com.docker.compose.project") {
                if project.starts_with("camhub-") {
                    found.compose_projects.insert(project.clone());
                }
            }
        }
        Ok(found)
    }

    /// Force-remove; a missing container is not an error.
    pub async fn remove(&self, name: &str) -> Result<()> {
        let opts = RemoveContainerOptionsBuilder::new().force(true).build();
        match self.docker.remove_container(name, Some(opts)).await {
            Err(e) if !is_not_found(&e) => Err(e).context("remove container"),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_and_devices() {
        assert_eq!(parse_port("8080:80").unwrap(), ("80/tcp".into(), "8080".into()));
        assert_eq!(parse_port("53:53/udp").unwrap(), ("53/udp".into(), "53".into()));
        assert!(parse_port("8080").is_err());
        let d = parse_device("/dev/video0:/dev/cam");
        assert_eq!(d.path_in_container.as_deref(), Some("/dev/cam"));
        assert_eq!(parse_device("/dev/x").path_on_host.as_deref(), Some("/dev/x"));
    }

    #[test]
    fn untagged_images_pull_latest_only() {
        assert_eq!(with_tag("debian"), "debian:latest");
        assert_eq!(with_tag("localhost:5000/cam"), "localhost:5000/cam:latest");
        assert_eq!(with_tag("ghcr.io/me/cam:1.0"), "ghcr.io/me/cam:1.0");
        assert_eq!(with_tag("me/cam@sha256:abc"), "me/cam@sha256:abc");
    }

    #[test]
    fn gpus() {
        assert_eq!(parse_gpus("all").unwrap().count, Some(-1));
        assert_eq!(parse_gpus("2").unwrap().count, Some(2));
        assert_eq!(parse_gpus("device=0,1").unwrap().device_ids.unwrap(), ["0", "1"]);
        assert!(parse_gpus("0").is_err());
        assert!(parse_gpus("device=").is_err());
        assert!(parse_gpus("yes").is_err());
        // A bare number in YAML is accepted too.
        let run: DockerRun = serde_yaml_ng::from_str("{ image: x, gpus: 1 }").unwrap();
        assert_eq!(run.gpus.as_deref(), Some("1"));
    }

    #[test]
    fn host_network_rejects_ports() {
        let run: DockerRun = serde_yaml_ng::from_str("{ image: x, network_mode: host, ports: ['1:1'] }").unwrap();
        assert!(build_body(&run).is_err());
    }

    /// Needs Docker: `cargo test -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn ros_settings_reach_the_container() {
        let engine = Engine::connect().unwrap();
        let name = "ros-test-camhub";
        let run: DockerRun = serde_yaml_ng::from_str(
            "{ image: 'debian:trixie-slim', network_mode: host, ipc: host, volumes: ['/dev:/dev'], command: ['true'] }",
        )
        .unwrap();
        engine.start(name, &run).await.unwrap();
        let host = engine.docker.inspect_container(name, None).await.unwrap().host_config.unwrap();
        engine.remove(name).await.unwrap();
        assert_eq!(host.network_mode.as_deref(), Some("host"));
        assert_eq!(host.ipc_mode.as_deref(), Some("host"));
        assert_eq!(host.binds.unwrap(), ["/dev:/dev"]);
    }

    /// Needs Docker, the NVIDIA Container Toolkit and a GPU: `cargo test -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn gpu_reaches_the_container() {
        let engine = Engine::connect().unwrap();
        let name = "gpu-test-camhub";
        // Privileged so it also passes with `no-cgroups = true` (see README);
        // `nvidia-smi` is only there if `gpus` worked.
        let run: DockerRun = serde_yaml_ng::from_str(
            "{ image: 'debian:trixie-slim', gpus: all, privileged: true, command: [nvidia-smi, -L] }",
        )
        .unwrap();
        engine.start(name, &run).await.unwrap();
        let exit: Vec<_> = engine.docker.wait_container(name, None::<bollard::query_parameters::WaitContainerOptions>).try_collect().await.unwrap();
        engine.remove(name).await.unwrap();
        assert_eq!(exit[0].status_code, 0);
    }
}
