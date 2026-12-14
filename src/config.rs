use anyhow::{Context, Result};
use serde::Deserialize;
use std::{collections::HashMap, path::{Path, PathBuf}};

use crate::device::DeviceInfo;

#[derive(Debug, Deserialize)]
pub struct Config {
    pub cameras: Vec<CameraEntry>,
}

#[derive(Debug, Deserialize)]
pub struct CameraEntry {
    pub name: String,
    #[serde(rename = "match")]
    pub matcher: Matcher,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Debug, Deserialize)]
pub struct Matcher {
    pub connection_type: Option<String>,
    #[serde(default = "wildcard")]
    pub vendor_id: String,
    #[serde(default = "wildcard")]
    pub product_id: String,
    pub serial: Option<String>,
    /// USB socket, as shown by `list`. Tells identical cameras apart.
    pub usb_port: Option<String>,
    /// `CAMHUB_NAME` set by a custom udev rule.
    pub udev_name: Option<String>,
}

fn wildcard() -> String {
    "*".to_string()
}

/// Exactly one of `docker:` or `compose:` per entry.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Docker(DockerRun),
    Compose(DockerCompose),
}

#[derive(Debug, Deserialize)]
pub struct DockerRun {
    pub image: String,
    /// Host device paths to expose, "/dev/x" or "/dev/x:/dev/y" (host:container).
    #[serde(default)]
    pub devices: Vec<String>,
    /// Published ports, "host:container" with optional "/udp" suffix.
    #[serde(default)]
    pub ports: Vec<String>,
    #[serde(default)]
    pub privileged: bool,
    /// Like `docker run --network`, e.g. "host" for ROS 2 discovery.
    pub network_mode: Option<String>,
    /// Like `docker run --ipc`, e.g. "host" for DDS shared memory.
    pub ipc: Option<String>,
    /// Like `docker run -v`: "host:container[:ro]".
    #[serde(default)]
    pub volumes: Vec<String>,
    /// Like `docker run --gpus`: "all", a number of GPUs, or "device=0,1".
    pub gpus: Option<String>,
    /// Overrides the image's default command.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct DockerCompose {
    pub file: PathBuf,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config {}", path.display()))?;
        let mut cfg: Config = serde_yaml_ng::from_str(&text)
            .with_context(|| format!("invalid config {}", path.display()))?;

        // Resolve compose paths relative to the config file's directory.
        let base = path.parent().unwrap_or(Path::new("."));
        for cam in &mut cfg.cameras {
            if let Action::Compose(c) = &mut cam.action {
                if c.file.is_relative() {
                    c.file = base.join(&c.file);
                }
            }
        }
        Ok(cfg)
    }

    /// First entry whose matcher accepts the device.
    pub fn find(&self, dev: &DeviceInfo) -> Option<&CameraEntry> {
        self.cameras.iter().find(|c| c.matcher.accepts(dev))
    }
}

fn field_matches(pattern: &str, value: &str) -> bool {
    pattern == "*" || pattern.eq_ignore_ascii_case(value)
}

impl Matcher {
    pub fn accepts(&self, dev: &DeviceInfo) -> bool {
        self.connection_type
            .as_deref()
            .is_none_or(|t| t == dev.connection_type)
            && field_matches(&self.vendor_id, &dev.vendor_id)
            && field_matches(&self.product_id, &dev.product_id)
            && self
                .serial
                .as_deref()
                .is_none_or(|s| s == dev.serial)
            && self.usb_port.as_deref().is_none_or(|p| p == dev.usb_port)
            && self.udev_name.as_deref().is_none_or(|n| n == dev.udev_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(conn: &str, v: &str, p: &str, s: &str) -> DeviceInfo {
        DeviceInfo {
            syspath: "/sys/x".into(),
            physical: "/sys/x".into(),
            devnode: Some("/dev/x".into()),
            connection_type: conn.into(),
            vendor_id: v.into(),
            product_id: p.into(),
            serial: s.into(),
            usb_port: "usb-0:1".into(),
            udev_name: "cam_left".into(),
        }
    }

    #[test]
    fn matching_rules() {
        let m = Matcher {
            connection_type: Some("usb".into()),
            vendor_id: "8086".into(),
            product_id: "*".into(),
            serial: None,
            usb_port: None,
            udev_name: None,
        };
        assert!(m.accepts(&dev("usb", "8086", "0AD3", "")));
        assert!(!m.accepts(&dev("v4l2", "8086", "0ad3", "")));
        assert!(!m.accepts(&dev("usb", "046d", "0ad3", "")));
    }

    #[test]
    fn identical_cameras_by_port_or_udev_name() {
        let parse = |y: &str| serde_yaml_ng::from_str::<Matcher>(y).unwrap();
        let d = dev("v4l2", "046d", "08e5", "");
        assert!(parse("usb_port: usb-0:1").accepts(&d));
        assert!(!parse("usb_port: usb-0:2").accepts(&d));
        assert!(parse("udev_name: cam_left").accepts(&d));
        assert!(!parse("udev_name: cam_right").accepts(&d));
    }

    #[test]
    fn parses_example_config() {
        let cfg = Config::load(Path::new("config/cameras.yaml")).unwrap();
        assert_eq!(cfg.cameras.len(), 2);
        assert!(matches!(cfg.cameras[0].action, Action::Docker(_)));
        assert!(matches!(cfg.cameras[1].action, Action::Compose(_)));
    }
}
