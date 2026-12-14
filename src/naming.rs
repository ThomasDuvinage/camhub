//! How a camera's container or compose project is named.
use crate::device::DeviceInfo;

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

/// Unique per physical device. Some cheap cameras all report the same serial,
/// so the USB position is always part of the name.
pub fn instance_name(rule: &str, dev: &DeviceInfo) -> String {
    let mut id = short_hash(&dev.physical);
    if !dev.serial.is_empty() {
        id = format!("{}-{id}", sanitize(&dev.serial));
    }
    // Lowercase: compose project names must be.
    format!("camhub-{}-{}", sanitize(rule), id).to_lowercase()
}
