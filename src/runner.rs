use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::{process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

use crate::config::{Action, CameraEntry, DockerRun};
use crate::docker::Engine;
use crate::device::DeviceInfo;

/// How often to say that a silent command is still running.
const HEARTBEAT: Duration = Duration::from_secs(15);

/// Log each line of a command's output as soon as it is printed.
async fn log_lines(stream: &str, output: Option<impl AsyncRead + Unpin>) {
    let Some(output) = output else { return };
    let mut chunks = BufReader::new(output).split(b'\n');
    while let Ok(Some(chunk)) = chunks.next_segment().await {
        // docker compose redraws progress with \r; treat it as a line break.
        for l in String::from_utf8_lossy(&chunk).split('\r').map(str::trim).filter(|l| !l.is_empty()) {
            tracing::info!("docker {stream}: {l}");
        }
    }
}

/// Something we started and must tear down when the camera goes away.
struct Instance {
    name: String,
    kind: Teardown,
}

enum Teardown {
    Container(String),
    Compose { project: String, file: std::path::PathBuf },
}

pub struct Runner {
    dry_run: bool,
    engine: Engine,
    /// physical device syspath -> running instance
    active: HashMap<String, Instance>,
    /// device node syspath -> physical device syspath (learned at plug-in,
    /// because the USB parent may already be gone at unplug time)
    nodes: HashMap<String, String>,
    /// Physical devices already taken by a rule, even if starting it failed.
    /// Stops e.g. a RealSense's video nodes from matching a generic webcam rule.
    claimed: HashSet<String>,
    /// physical device syspath -> host port handed out for `{port}`
    ports: HashMap<String, u16>,
}

const FIRST_PORT: u16 = 8080;
const LAST_PORT: u16 = 8999;

fn expand(s: &str, entry: &CameraEntry, dev: &DeviceInfo, port: Option<u16>) -> String {
    let port = port.map(|p| p.to_string()).unwrap_or_default();
    s.replace("{port}", &port)
        .replace("{devnode}", dev.devnode.as_deref().unwrap_or(""))
        .replace("{vendor_id}", &dev.vendor_id)
        .replace("{product_id}", &dev.product_id)
        .replace("{serial}", &dev.serial)
        .replace("{name}", &entry.name)
}

/// Does any templated field of the rule mention `{port}`?
fn uses_port(entry: &CameraEntry) -> bool {
    let has = |s: &String| s.contains("{port}");
    match &entry.action {
        Action::Docker(d) => {
            d.devices.iter().any(has) || d.ports.iter().any(has) || d.command.iter().any(has) || d.volumes.iter().any(has) || d.env.values().any(has)
        }
        Action::Compose(c) => c.env.values().any(has),
    }
}

/// Docker names allow only [a-zA-Z0-9_.-].
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect()
}

fn short_hash(s: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    format!("{:08x}", h.finish() as u32)
}

impl Runner {
    pub fn new(dry_run: bool) -> Result<Self> {
        Ok(Runner { dry_run, engine: Engine::connect()?, active: HashMap::new(), nodes: HashMap::new(), claimed: HashSet::new(), ports: HashMap::new() })
    }

    /// Remove containers/projects a previous run left behind (e.g. after SIGKILL).
    pub async fn cleanup_leftovers(&self) -> Result<()> {
        if self.dry_run {
            tracing::info!("[dry-run] skipping cleanup of leftovers");
            return Ok(());
        }
        let found = self.engine.find_leftovers().await?;
        for id in &found.containers {
            tracing::warn!("removing leftover container {id}");
            self.engine.remove(id).await?;
        }
        for project in &found.compose_projects {
            tracing::warn!("removing leftover compose project {project}");
            if let Err(e) = self.exec(Command::new("docker").args(["compose", "-p", project, "down"])).await {
                tracing::error!("{e:#}");
            }
        }
        Ok(())
    }

    /// First host port in range that we haven't handed out and that is free.
    fn alloc_port(&mut self, physical: &str) -> Result<u16> {
        let taken: HashSet<u16> = self.ports.values().copied().collect();
        let port = (FIRST_PORT..=LAST_PORT)
            .find(|p| !taken.contains(p) && std::net::TcpListener::bind(("0.0.0.0", *p)).is_ok())
            .with_context(|| format!("no free host port in {FIRST_PORT}-{LAST_PORT}"))?;
        self.ports.insert(physical.to_string(), port);
        Ok(port)
    }

    async fn exec(&self, cmd: &mut Command) -> Result<()> {
        let line = format!("{:?}", cmd.as_std());
        if self.dry_run {
            tracing::info!("[dry-run] {line}");
            return Ok(());
        }
        tracing::info!("run {line}");
        // Piped so that it reaches the log file too. A first `up` may build an
        // image for minutes, so show the output as it comes.
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to run docker (is it installed?)")?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let run = async {
            tokio::join!(log_lines("stdout", stdout), log_lines("stderr", stderr));
            child.wait().await
        };
        tokio::pin!(run);
        let started = tokio::time::Instant::now();
        let mut heartbeat = tokio::time::interval_at(started + HEARTBEAT, HEARTBEAT);
        let status = loop {
            tokio::select! {
                status = &mut run => break status.context("cannot wait for docker")?,
                _ = heartbeat.tick() => tracing::info!("still running after {} s", started.elapsed().as_secs()),
            }
        };
        if !status.success() {
            bail!("command exited with {status}");
        }
        Ok(())
    }

    pub async fn start(&mut self, entry: &CameraEntry, dev: &DeviceInfo) -> Result<()> {
        self.nodes.insert(dev.syspath.clone(), dev.physical.clone());
        if !self.claimed.insert(dev.physical.clone()) {
            return Ok(()); // this camera is already handled by an earlier event/rule
        }
        // Unique per physical device. Some cheap cameras all report the same
        // serial, so the USB position is always part of the name.
        let mut id = short_hash(&dev.physical);
        if !dev.serial.is_empty() {
            id = format!("{}-{id}", sanitize(&dev.serial));
        }
        // Lowercase: compose project names must be.
        let unique = format!("camhub-{}-{}", sanitize(&entry.name), id).to_lowercase();

        let port = if uses_port(entry) {
            match self.alloc_port(&dev.physical) {
                Ok(p) => {
                    tracing::info!("host port {p}");
                    Some(p)
                }
                Err(e) => return Err(e),
            }
        } else {
            None
        };

        let result = self.launch(entry, dev, &unique, port).await;
        if result.is_err() {
            self.ports.remove(&dev.physical); // give the port back
        }
        result
    }

    async fn launch(&mut self, entry: &CameraEntry, dev: &DeviceInfo, unique: &str, port: Option<u16>) -> Result<()> {
        let unique = unique.to_string();
        let teardown = match &entry.action {
            Action::Docker(d) => {
                let run = DockerRun {
                    image: d.image.clone(),
                    devices: d.devices.iter().map(|v| expand(v, entry, dev, port)).collect(),
                    ports: d.ports.iter().map(|v| expand(v, entry, dev, port)).collect(),
                    privileged: d.privileged,
                    gpus: d.gpus.clone(),
                    network_mode: d.network_mode.clone(),
                    ipc: d.ipc.clone(),
                    volumes: d.volumes.iter().map(|v| expand(v, entry, dev, port)).collect(),
                    command: d.command.iter().map(|v| expand(v, entry, dev, port)).collect(),
                    env: d.env.iter().map(|(k, v)| (k.clone(), expand(v, entry, dev, port))).collect(),
                };
                tracing::info!("start container {unique} ({run:?})");
                if !self.dry_run {
                    self.engine.start(&unique, &run).await?;
                }
                Teardown::Container(unique)
            }
            Action::Compose(c) => {
                let mut cmd = Command::new("docker");
                cmd.args(["compose", "-p", &unique, "-f"]).arg(&c.file).args(["up", "-d"]);
                for (k, v) in &c.env {
                    cmd.env(k, expand(v, entry, dev, port));
                }
                let teardown = Teardown::Compose { project: unique, file: c.file.clone() };
                if let Err(e) = self.exec(&mut cmd).await {
                    // Don't leave a half-created project behind.
                    let _ = self.teardown(teardown).await;
                    return Err(e);
                }
                teardown
            }
        };
        self.active.insert(dev.physical.clone(), Instance { name: entry.name.clone(), kind: teardown });
        Ok(())
    }

    /// A device node disappeared; stop the camera's container (if any).
    pub async fn stop(&mut self, node_syspath: &str) -> Result<()> {
        let Some(physical) = self.nodes.remove(node_syspath) else { return Ok(()) };
        self.stop_physical(&physical).await
    }

    async fn stop_physical(&mut self, physical: &str) -> Result<()> {
        self.nodes.retain(|_, p| p != physical);
        self.claimed.remove(physical);
        self.ports.remove(physical);
        let Some(inst) = self.active.remove(physical) else { return Ok(()) };
        tracing::info!("stopping {}", inst.name);
        self.teardown(inst.kind).await
    }

    async fn teardown(&self, kind: Teardown) -> Result<()> {
        match kind {
            Teardown::Container(name) => {
                tracing::info!("remove container {name}");
                if self.dry_run { Ok(()) } else { self.engine.remove(&name).await }
            }
            Teardown::Compose { project, file } => {
                self.exec(
                    Command::new("docker")
                        .args(["compose", "-p", &project, "-f"])
                        .arg(file)
                        .arg("down"),
                )
                .await
            }
        }
    }

    pub async fn stop_all(&mut self) {
        let keys: Vec<String> = self.active.keys().cloned().collect();
        for k in keys {
            if let Err(e) = self.stop_physical(&k).await {
                tracing::error!("{e:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_placeholders() {
        let entry = crate::config::Config::load(std::path::Path::new("config/cameras.yaml"))
            .unwrap()
            .cameras
            .remove(0);
        let dev = DeviceInfo {
            syspath: "/s".into(),
            physical: "/s".into(),
            devnode: Some("/dev/x".into()),
            connection_type: "usb".into(),
            vendor_id: "8086".into(),
            product_id: "0ad3".into(),
            serial: "42".into(),
            usb_port: String::new(),
            udev_name: String::new(),
        };
        assert_eq!(expand("{port}:80 {devnode} {serial}", &entry, &dev, Some(8081)), "8081:80 /dev/x 42");
        assert_eq!(expand("{port}", &entry, &dev, None), "");
    }

    fn node(syspath: &str, physical: &str, conn: &str, serial: &str) -> DeviceInfo {
        DeviceInfo {
            syspath: syspath.into(),
            physical: physical.into(),
            devnode: Some("/dev/video0".into()),
            connection_type: conn.into(),
            vendor_id: "0c45".into(),
            product_id: "6732".into(),
            serial: serial.into(),
            usb_port: String::new(),
            udev_name: String::new(),
        }
    }

    #[tokio::test]
    async fn unplug_stops_the_camera_once_and_frees_everything() {
        let cfg = crate::config::Config::load(std::path::Path::new("config/cameras.yaml")).unwrap();
        let webcam = &cfg.cameras[1]; // compose rule using {port}
        let mut r = Runner::new(true).unwrap();

        // Two video nodes of one USB webcam -> a single instance.
        let a = node("/sys/usb/3-6/video0", "/sys/usb/3-6", "v4l2", "");
        let b = node("/sys/usb/3-6/video2", "/sys/usb/3-6", "v4l2", "");
        r.start(webcam, &a).await.unwrap();
        r.start(webcam, &b).await.unwrap();
        assert_eq!(r.active.len(), 1);
        assert_eq!(r.ports.len(), 1);

        // Unplug: nodes vanish one after the other.
        r.stop(&a.syspath).await.unwrap();
        assert!(r.active.is_empty() && r.ports.is_empty() && r.claimed.is_empty() && r.nodes.is_empty());
        r.stop(&b.syspath).await.unwrap(); // second removal event: harmless

        // Plugging it back in works again.
        r.start(webcam, &a).await.unwrap();
        assert_eq!(r.active.len(), 1);
        r.stop_all().await;
        assert!(r.active.is_empty());
    }

    #[tokio::test]
    async fn child_nodes_do_not_match_a_second_rule() {
        let cfg = crate::config::Config::load(std::path::Path::new("config/cameras.yaml")).unwrap();
        let mut r = Runner::new(true).unwrap();
        // The usb device is claimed by rule 0 ...
        let usb = node("/sys/usb/4-1", "/sys/usb/4-1", "usb", "42");
        r.start(&cfg.cameras[0], &usb).await.unwrap();
        // ... so its video node must not start the generic webcam rule.
        let v4l = node("/sys/usb/4-1/video6", "/sys/usb/4-1", "v4l2", "42");
        r.start(&cfg.cameras[1], &v4l).await.unwrap();
        assert_eq!(r.active.len(), 1);
    }
}
