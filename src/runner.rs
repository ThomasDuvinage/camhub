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
}

fn expand(s: &str, entry: &CameraEntry, dev: &DeviceInfo) -> String {
    s.replace("{devnode}", dev.devnode.as_deref().unwrap_or(""))
        .replace("{vendor_id}", &dev.vendor_id)
        .replace("{product_id}", &dev.product_id)
        .replace("{serial}", &dev.serial)
        .replace("{name}", &entry.name)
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
        Ok(Runner { dry_run, engine: Engine::connect()?, active: HashMap::new(), nodes: HashMap::new(), claimed: HashSet::new() })
    }

    async fn exec(&self, cmd: &mut Command) -> Result<()> {
        println!("  $ {cmd:?}");
        if self.dry_run {
            return Ok(());
        }
        let status = cmd.status().await.context("failed to run docker (is it installed?)")?;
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
        // Unique per physical device: prefer serial, else the kernel path.
        let id = if dev.serial.is_empty() { short_hash(&dev.physical) } else { sanitize(&dev.serial) };
        // Lowercase: compose project names must be.
        let unique = format!("camhub-{}-{}", sanitize(&entry.name), id).to_lowercase();

        let teardown = match &entry.action {
            Action::Docker(d) => {
                let run = DockerRun {
                    image: d.image.clone(),
                    devices: d.devices.iter().map(|v| expand(v, entry, dev)).collect(),
                    ports: d.ports.clone(),
                    privileged: d.privileged,
                    command: d.command.iter().map(|v| expand(v, entry, dev)).collect(),
                    env: d.env.iter().map(|(k, v)| (k.clone(), expand(v, entry, dev))).collect(),
                };
                println!("  start container {unique} ({run:?})");
                if !self.dry_run {
                    self.engine.start(&unique, &run).await?;
                }
                Teardown::Container(unique)
            }
            Action::Compose(c) => {
                let mut cmd = Command::new("docker");
                cmd.args(["compose", "-p", &unique, "-f"]).arg(&c.file).args(["up", "-d"]);
                for (k, v) in &c.env {
                    cmd.env(k, expand(v, entry, dev));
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
        let Some(inst) = self.active.remove(physical) else { return Ok(()) };
        println!("stopping {}", inst.name);
        self.teardown(inst.kind).await
    }

    async fn teardown(&self, kind: Teardown) -> Result<()> {
        match kind {
            Teardown::Container(name) => {
                println!("  remove container {name}");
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
                eprintln!("error: {e:#}");
            }
        }
    }
}
