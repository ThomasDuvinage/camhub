use udev::Device;

/// What we know about a camera, independent of udev types.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    /// Stable kernel path; used as the identity key (still known at removal).
    pub syspath: String,
    /// Syspath of the physical USB device this node belongs to (own syspath
    /// when there is no USB parent). Several V4L2 nodes share one value.
    pub physical: String,
    pub devnode: Option<String>,
    /// "usb" or "v4l2"
    pub connection_type: String,
    pub vendor_id: String,
    pub product_id: String,
    pub serial: String,
    /// Which USB socket it is plugged into, e.g. "pci-0000:00:14.0-usb-0:1.4".
    pub usb_port: String,
    /// `CAMHUB_NAME` property, if a custom udev rule set one.
    pub udev_name: String,
}

fn prop(dev: &Device, key: &str) -> Option<String> {
    dev.property_value(key).map(|v| v.to_string_lossy().into_owned())
}

impl DeviceInfo {
    /// Convert a udev device; returns None for devices that aren't cameras
    /// (e.g. USB hubs, V4L2 metadata nodes).
    pub fn from_udev(dev: &Device, removal: bool) -> Option<DeviceInfo> {
        let subsystem = dev.subsystem()?.to_string_lossy().into_owned();
        let connection_type = match subsystem.as_str() {
            "usb" if dev.devtype().is_some_and(|t| t == "usb_device") => "usb",
            "video4linux" => {
                // Only the capture node of a webcam (not its metadata node).
                // On removal don't filter: the property may be gone, and the
                // runner ignores nodes it never started anything for.
                let caps = prop(dev, "ID_V4L_CAPABILITIES").unwrap_or_default();
                if !removal && !caps.contains(":capture:") {
                    return None;
                }
                "v4l2"
            }
            _ => return None,
        };

        // Properties survive in udev's db on "remove"; sysattrs do not.
        let vendor_id = prop(dev, "ID_VENDOR_ID")
            .or_else(|| dev.attribute_value("idVendor").map(|v| v.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let product_id = prop(dev, "ID_MODEL_ID")
            .or_else(|| dev.attribute_value("idProduct").map(|v| v.to_string_lossy().into_owned()))
            .unwrap_or_default();

        let syspath = dev.syspath().to_string_lossy().into_owned();
        // A USB device is its own physical device. A V4L2 node belongs to the
        // nearest USB device above it (note: the lookup returns the *parent*,
        // so it must not be used for the USB device itself).
        let parent = if connection_type == "usb" {
            None
        } else {
            dev.parent_with_subsystem_devtype("usb", "usb_device").ok().flatten()
        };
        let usb_device = parent.as_ref().unwrap_or(dev);
        let physical = usb_device.syspath().to_string_lossy().into_owned();
        // Read from the USB device: a video node's ID_PATH also has the
        // interface number ("...:1.0") appended.
        let usb_port = prop(usb_device, "ID_PATH").unwrap_or_default();

        Some(DeviceInfo {
            syspath,
            physical,
            devnode: dev.devnode().map(|p| p.to_string_lossy().into_owned()),
            connection_type: connection_type.to_string(),
            vendor_id,
            product_id,
            serial: prop(dev, "ID_SERIAL_SHORT").unwrap_or_default(),
            usb_port,
            udev_name: prop(dev, "CAMHUB_NAME").unwrap_or_default(),
        })
    }
}
