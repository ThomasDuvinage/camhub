use anyhow::{Context, Result};
use std::{
    os::fd::AsRawFd,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc::UnboundedSender;
use udev::{EventType, MonitorBuilder};

use crate::device::DeviceInfo;

pub enum Event {
    Added(DeviceInfo),
    Removed(DeviceInfo),
}

/// Currently connected cameras (initial snapshot).
pub fn enumerate() -> Result<Vec<DeviceInfo>> {
    let mut en = udev::Enumerator::new()?;
    en.match_subsystem("usb")?;
    en.match_subsystem("video4linux")?;
    Ok(en
        .scan_devices()?
        .filter_map(|d| DeviceInfo::from_udev(&d, false))
        .collect())
}

/// Blocks, sending every camera plug/unplug to `tx` until `stop` is set.
/// Meant to run on its own thread (udev's socket is polled, not async).
pub fn watch(stop: &AtomicBool, tx: UnboundedSender<Event>) -> Result<()> {
    let on_event = |ev: Event| {
        let _ = tx.send(ev); // receiver gone = shutting down
    };
    // Create the monitor *before* the initial scan so no event is missed.
    let socket = MonitorBuilder::new()?
        .match_subsystem_devtype("usb", "usb_device")?
        .match_subsystem("video4linux")?
        .listen()
        .context("cannot listen to udev events")?;

    for dev in enumerate()? {
        on_event(Event::Added(dev));
    }

    let mut pfd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };

    while !stop.load(Ordering::SeqCst) {
        // Wake up every 500 ms so Ctrl-C is noticed.
        let n = unsafe { libc::poll(&mut pfd, 1, 500) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
        if n == 0 {
            continue;
        }
        for ev in socket.iter() {
            let removal = ev.event_type() == EventType::Remove;
            let Some(info) = DeviceInfo::from_udev(&ev.device(), removal) else { continue };
            match ev.event_type() {
                EventType::Add => on_event(Event::Added(info)),
                EventType::Remove => on_event(Event::Removed(info)),
                _ => {}
            }
        }
    }
    Ok(())
}
