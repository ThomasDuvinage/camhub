//! The camera registry's `index.json` and the config rules made from it.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_URL: &str =
    "https://raw.githubusercontent.com/ThomasDuvinage/camhub-rust/master/registry/index.json";

#[derive(Debug, Deserialize)]
pub struct Camera {
    pub name: String,
    pub description: String,
    pub author: String,
    pub repository: String,
    #[serde(rename = "ref")]
    pub tag: String,
    pub image: String,
    pub manifest: Manifest,
}

/// The reviewed manifest, as far as it decides how the container runs.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub connection_type: String,
    pub supported_ids: Vec<(String, String)>,
    pub docker_port: Option<u16>,
    pub requires_devices: Vec<String>,
    pub requires_network: bool,
    pub requires_privileged: bool,
    pub requires_ipc_host: bool,
    pub requires_gpu: Option<String>,
    pub volumes: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub command: Vec<String>,
}

#[derive(Serialize)]
struct Rule<'a> {
    name: &'a str,
    #[serde(rename = "match")]
    matcher: Match<'a>,
    docker: Docker<'a>,
}

#[derive(Serialize)]
struct Match<'a> {
    connection_type: &'a str,
    vendor_id: &'a str,
    product_id: &'a str,
}

#[derive(Serialize)]
struct Docker<'a> {
    image: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    devices: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ports: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    privileged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_mode: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ipc: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpus: Option<&'a str>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    volumes: &'a [String],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    command: &'a [String],
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: &'a BTreeMap<String, String>,
}

/// `source` is an http(s) URL or a local file.
pub fn load(source: &str) -> Result<Vec<Camera>> {
    let text = if source.starts_with("https://") || source.starts_with("http://") {
        ureq::get(source)
            .call()
            .and_then(|mut r| r.body_mut().read_to_string())
            .with_context(|| format!("cannot fetch the registry from {source}"))?
    } else {
        std::fs::read_to_string(source).with_context(|| format!("cannot read registry {source}"))?
    };
    serde_json::from_str(&text).with_context(|| format!("invalid registry {source}"))
}

impl Camera {
    /// Whether a rule would match any device of its connection type.
    pub fn matches_anything(&self) -> bool {
        self.manifest.supported_ids.iter().any(|(v, p)| v == "*" && p == "*")
    }

    /// One config rule per supported USB ID, as a YAML list.
    pub fn rules(&self) -> Result<String> {
        let m = &self.manifest;
        let name_ok = self.name.starts_with(|c: char| c.is_ascii_lowercase())
            && self.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !name_ok {
            bail!("invalid camera name in the registry: {:?}", self.name);
        }
        if !self.image.contains("@sha256:") {
            bail!("'{}' is not pinned by digest: {:?}", self.name, self.image);
        }
        if m.supported_ids.is_empty() || !["usb", "v4l2"].contains(&m.connection_type.as_str()) {
            bail!("'{}' does not say which devices it supports", self.name);
        }

        let host_network = m.requires_network;
        let rules: Vec<Rule> = m
            .supported_ids
            .iter()
            .map(|(vendor_id, product_id)| Rule {
                name: &self.name,
                matcher: Match { connection_type: &m.connection_type, vendor_id, product_id },
                docker: Docker {
                    image: &self.image,
                    // A privileged container already has every device. A video
                    // node in the manifest means "the camera", whatever its number.
                    devices: m
                        .requires_devices
                        .iter()
                        .filter(|_| !m.requires_privileged)
                        .map(|d| {
                            if m.connection_type == "v4l2" && d.starts_with("/dev/video") {
                                format!("{{devnode}}:{d}")
                            } else {
                                d.clone()
                            }
                        })
                        .collect(),
                    ports: m
                        .docker_port
                        .filter(|_| !host_network)
                        .map(|p| format!("{{port}}:{p}"))
                        .into_iter()
                        .collect(),
                    privileged: m.requires_privileged,
                    network_mode: host_network.then_some("host"),
                    ipc: m.requires_ipc_host.then_some("host"),
                    gpus: m.requires_gpu.as_deref(),
                    volumes: &m.volumes,
                    command: &m.command,
                    env: &m.env,
                },
            })
            .collect();
        Ok(serde_yaml_ng::to_string(&rules)?)
    }

    /// What the container gets from the host, for the user to accept.
    pub fn permissions(&self) -> Vec<String> {
        let m = &self.manifest;
        let mut out = Vec::new();
        if m.requires_privileged {
            out.push("privileged: full control of this machine".to_owned());
        }
        if m.requires_network {
            out.push("host network".to_owned());
        }
        if m.requires_ipc_host {
            out.push("host IPC".to_owned());
        }
        if let Some(gpu) = &m.requires_gpu {
            out.push(format!("GPU: {gpu:?}"));
        }
        out.extend(m.requires_devices.iter().map(|d| format!("device {d:?}")));
        out.extend(m.volumes.iter().map(|v| format!("host folder {v:?}")));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camhub_supervisor::config::{Action, Config};

    fn camera(manifest: &str) -> Camera {
        serde_json::from_str(&format!(
            r#"{{"name":"cam","description":"d","author":"a","repository":"r","ref":"v1.0.0",
                "image":"ghcr.io/me/cam@sha256:abc","manifest":{manifest}}}"#
        ))
        .unwrap()
    }

    fn parse(c: &Camera) -> Config {
        serde_yaml_ng::from_str(&format!("cameras:\n{}", c.rules().unwrap())).unwrap()
    }

    #[test]
    fn v4l2_camera() {
        let c = camera(
            r#"{"connection_type":"v4l2","supported_ids":[["046d","08e5"],["046d","0825"]],
                "docker_port":8080,"requires_devices":["/dev/video0"],"env":{"A":"{serial}"}}"#,
        );
        let cfg = parse(&c);
        assert_eq!(cfg.cameras.len(), 2);
        assert_eq!(cfg.cameras[1].matcher.product_id, "0825");
        let Action::Docker(d) = &cfg.cameras[0].action else { panic!() };
        assert_eq!(d.devices, ["{devnode}:/dev/video0"]);
        assert_eq!(d.ports, ["{port}:8080"]);
        assert!(!d.privileged && d.network_mode.is_none());
    }

    #[test]
    fn privileged_host_camera() {
        let c = camera(
            r#"{"connection_type":"usb","supported_ids":[["8086","0ad3"]],"docker_port":8080,
                "requires_devices":["/dev/bus/usb"],"requires_privileged":true,
                "requires_network":true,"requires_ipc_host":true,"volumes":["/dev:/dev"]}"#,
        );
        let cfg = parse(&c);
        let Action::Docker(d) = &cfg.cameras[0].action else { panic!() };
        assert!(d.privileged && d.devices.is_empty() && d.ports.is_empty());
        assert_eq!(d.network_mode.as_deref(), Some("host"));
        assert_eq!(d.ipc.as_deref(), Some("host"));
        assert_eq!(d.volumes, ["/dev:/dev"]);
        assert_eq!(c.permissions().len(), 5);
    }

    #[test]
    fn refuses_an_unpinned_image() {
        let mut c = camera(r#"{"connection_type":"usb","supported_ids":[["1","2"]]}"#);
        c.image = "ghcr.io/me/cam:latest".into();
        assert!(c.rules().is_err());
    }
}
