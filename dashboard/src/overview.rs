//! Pairs plugged-in cameras with containers, the way the supervisor would.
use serde::Serialize;

use crate::gpu::Share;
use crate::containers::CameraContainer;
use camhub_supervisor::{config::Config, device::DeviceInfo, naming::instance_name};

/// One line of the page: a camera, a container, or both.
#[derive(Serialize)]
pub struct Row {
    rule: Option<String>,
    camera: Option<Camera>,
    pub container: Option<CameraContainer>,
    /// What looks wrong, if anything.
    pub problem: Option<String>,
    /// Filled in afterwards, if the container has processes on a GPU.
    pub gpu: Option<Share>,
}

#[derive(Serialize)]
struct Camera {
    devnode: String,
    vendor_id: String,
    product_id: String,
    serial: String,
    usb_port: String,
}

fn container_problem(c: &CameraContainer) -> Option<String> {
    let oom = if c.oom_killed { ", out of memory" } else { "" };
    match c.state.as_str() {
        "restarting" => Some(format!("restart loop (exit code {}{oom})", c.exit_code)),
        "running" if c.restart_count > 0 => Some(format!("restarted {} times", c.restart_count)),
        "running" => None,
        "exited" | "dead" => Some(format!("stopped (exit code {}{oom})", c.exit_code)),
        other => Some(format!("container is {other}")),
    }
}

/// Pair plugged-in cameras with containers, the way the supervisor would.
pub fn overview(config: &Config, devices: &[DeviceInfo], containers: Vec<CameraContainer>) -> Vec<Row> {
    // The nodes of each physical camera, in the order the supervisor sees them.
    let mut cameras: Vec<(&str, Vec<&DeviceInfo>)> = Vec::new();
    for d in devices {
        match cameras.iter_mut().find(|(physical, _)| *physical == d.physical) {
            Some((_, nodes)) => nodes.push(d),
            None => cameras.push((&d.physical, vec![d])),
        }
    }

    let mut unclaimed = containers;
    let mut rows = Vec::new();
    for (_, nodes) in cameras {
        // The first node that matches a rule claims the camera.
        let claim = nodes.iter().find_map(|d| config.find(d).map(|rule| (*d, rule)));
        let video = nodes.iter().find(|d| d.connection_type == "v4l2");
        // Hubs, keyboards and so on: neither a video device nor in the config.
        let Some(shown) = video.copied().or_else(|| claim.map(|(d, _)| d)) else { continue };
        let camera = || {
            Some(Camera {
                devnode: shown.devnode.clone().unwrap_or_default(),
                vendor_id: shown.vendor_id.clone(),
                product_id: shown.product_id.clone(),
                serial: shown.serial.clone(),
                usb_port: shown.usb_port.clone(),
            })
        };
        let Some((dev, rule)) = claim else {
            rows.push(Row { rule: None, camera: camera(), container: None, problem: Some("no rule matches".into()), gpu: None });
            continue;
        };
        let instance = instance_name(&rule.name, dev);
        let (mine, rest): (Vec<_>, Vec<_>) = unclaimed.into_iter().partition(|c| c.instance == instance);
        unclaimed = rest;
        if mine.is_empty() {
            let problem = Some("no container: is the supervisor running? See its log.".into());
            rows.push(Row { rule: Some(rule.name.clone()), camera: camera(), container: None, problem, gpu: None });
        }
        // A compose project may have several services.
        for c in mine {
            let problem = container_problem(&c);
            rows.push(Row { rule: Some(rule.name.clone()), camera: camera(), container: Some(c), problem, gpu: None });
        }
    }
    for c in unclaimed {
        let problem = Some("no plugged-in camera for this container".into());
        rows.push(Row { rule: None, camera: None, container: Some(c), problem, gpu: None });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn dev(physical: &str, conn: &str, vendor: &str) -> DeviceInfo {
        DeviceInfo {
            syspath: format!("{physical}/{conn}"),
            physical: physical.into(),
            devnode: Some(format!("/dev/{conn}")),
            connection_type: conn.into(),
            vendor_id: vendor.into(),
            product_id: "0001".into(),
            serial: String::new(),
            usb_port: String::new(),
            udev_name: String::new(),
        }
    }

    fn container(instance: &str, state: &str) -> CameraContainer {
        CameraContainer {
            id: instance.into(),
            name: instance.into(),
            instance: instance.into(),
            image: "img".into(),
            state: state.into(),
            status: String::new(),
            restart_count: 0,
            exit_code: 1,
            oom_killed: false,
            ports: vec![],
            gpu_requested: false,
        }
    }

    #[test]
    fn pairs_cameras_with_containers() {
        let config = Config::load(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../config/cameras.yaml"))).unwrap();
        let devices = [
            dev("/usb/hub", "usb", "1d6b"), // not a camera
            dev("/usb/1", "usb", "046d"),
            dev("/usb/1", "v4l2", "046d"),
            dev("/usb/2", "v4l2", "046d"),
        ];
        let first = instance_name("webcam", &devices[2]);
        let containers = vec![container(&first, "exited"), container("camhub-webcam-gone", "running")];

        let rows = overview(&config, &devices, containers);
        let problems: Vec<_> = rows.iter().map(|r| r.problem.as_deref().unwrap_or("ok")).collect();
        assert_eq!(
            problems,
            [
                "stopped (exit code 1)",
                "no container: is the supervisor running? See its log.",
                "no plugged-in camera for this container",
            ]
        );
        assert_eq!(rows[0].camera.as_ref().unwrap().devnode, "/dev/v4l2");
    }
}
