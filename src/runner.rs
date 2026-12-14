use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use tokio::process::Command;

use crate::config::{Action, CameraEntry, DockerRun};
use crate::docker::Engine;
use crate::device::DeviceInfo;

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
            d.devices.iter().any(has) || d.ports.iter().any(has) || d.command.iter().any(has) || d.env.values().any(has)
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
        // Capture output so it lands in the log file instead of the terminal.
        let out = cmd.output().await.context("failed to run docker (is it installed?)")?;
        for (stream, bytes) in [("stdout", &out.stdout), ("stderr", &out.stderr)] {
            // docker compose redraws progress with \r; treat it as a line break.
            for l in String::from_utf8_lossy(bytes).split(['\n', '\r']).map(str::trim).filter(|l| !l.is_empty()) {
                if out.status.success() {
                    tracing::debug!("docker {stream}: {l}");
                } else {
                    tracing::warn!("docker {stream}: {l}");
                }
            }
        }
        if !out.status.success() {
            bail!("command exited with {}", out.status);
        }
        Ok(())
    }

    pub async fn start(&mut self, entry: &CameraEntry, dev: &DeviceInfo) -> Result<()> {
        self.nodes.insert(dev.syspath.clone(), dev.physical.clone());
        if !self.claimed.insert(dev.physical.clone()) {
            return Ok(()); // this camera is already handled by an earlier event/rule
        }
        // Unique per physical device: prefer serial, else the kernel path.
        let id = if dev.serial.is_empty() { short_hash(&dev.physical) } else { sanitize(&dev.serial) };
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
        };
        assert_eq!(expand("{port}:80 {devnode} {serial}", &entry, &dev, Some(8081)), "8081:80 /dev/x 42");
        assert_eq!(expand("{port}", &entry, &dev, None), "");
    }
}
