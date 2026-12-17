//! Where a module sits on the base.
//!
//! The base is a tree of USB hubs, and every connector on it hangs off its own hub port. So the
//! chain of hub ports from the base's top hub down to a module names the connector it is plugged
//! into: the keypad in the stock layout is at port 2 then port 3, slot `"23"`. The vendor app
//! names slots the same way, which is how its layouts line up with ours.
//!
//! Only Windows says yet; on macOS and Linux every module is in no known slot.

// The path readers are Windows' (and their tests run everywhere).
#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::CStr;

/// Hub chips inside the base (Prolific).
const BASE_HUB: &str = "USB\\VID_067B&PID_2586";

/// The slot a module's HID interface is plugged into (hub ports below the base's top hub, as
/// digits), or `None` if it isn't on a base or Windows won't say.
pub fn slot(hid_path: &CStr) -> Option<String> {
    #[cfg(windows)]
    {
        win::slot(hid_path)
    }
    #[cfg(not(windows))]
    {
        let _ = hid_path;
        None
    }
}

/// Hub port numbers in a Windows location path, e.g.
/// `PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(3)#USB(1)#USB(2)#USB(3)` gives `[3, 1, 2, 3]`.
fn usb_ports(location: &str) -> Option<Vec<u32>> {
    let (_, rest) = location.split_once("#USBROOT(")?;
    let mut ports = Vec::new();
    for part in rest.split('#').skip(1) {
        let n = part.strip_prefix("USB(")?.strip_suffix(')')?;
        ports.push(n.parse().ok()?);
    }
    Some(ports)
}

/// A module's slot given its own and the top hub's location paths.
fn slot_from(module: &str, hub: &str) -> Option<String> {
    let m = usb_ports(module)?;
    let h = usb_ports(hub)?;
    let below = m.strip_prefix(h.as_slice())?;
    if below.is_empty() || below.iter().any(|&p| !(1..=9).contains(&p)) {
        return None;
    }
    Some(below.iter().map(u32::to_string).collect())
}

fn is_base_hub(id: &str) -> bool {
    let n = BASE_HUB.len();
    id.get(..n)
        .is_some_and(|p| p.eq_ignore_ascii_case(BASE_HUB))
        && id.get(n..).is_some_and(|rest| rest.starts_with('\\'))
}

/// A USB device node (not one interface of a composite device).
fn is_usb_device(id: &str) -> bool {
    let up = id.to_ascii_uppercase();
    up.starts_with("USB\\VID_") && !up.contains("&MI_")
}

#[cfg(windows)]
mod win {
    use std::ffi::CStr;

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent,
        CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
    };
    use windows::Win32::Devices::Properties::{
        DEVPKEY_Device_InstanceId, DEVPKEY_Device_LocationPaths, DEVPROPTYPE,
    };
    use windows::Win32::Foundation::DEVPROPKEY;
    use windows::core::PCWSTR;

    use super::{is_base_hub, is_usb_device, slot_from};

    pub fn slot(hid_path: &CStr) -> Option<String> {
        let path: Vec<u16> = hid_path
            .to_str()
            .ok()?
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let instance = interface_string(&path, &DEVPKEY_Device_InstanceId)?;
        let mut node = locate(&instance)?;
        // Up to the module's USB device node.
        let module = loop {
            node = parent(node)?;
            if is_usb_device(&node_string(node, &DEVPKEY_Device_InstanceId)?) {
                break node;
            }
        };
        // Then on up to the base's topmost hub.
        let mut top = None;
        let mut up = module;
        while let Some(p) = parent(up) {
            match node_string(p, &DEVPKEY_Device_InstanceId) {
                Some(id) if is_base_hub(&id) => top = Some(p),
                Some(id) if is_usb_device(&id) => {}
                _ => break,
            }
            up = p;
        }
        slot_from(&location(module)?, &location(top?)?)
    }

    /// The location path that runs through the USB root, e.g. `...#USBROOT(0)#USB(3)#USB(1)`.
    fn location(node: u32) -> Option<String> {
        node_strings(node, &DEVPKEY_Device_LocationPaths)?
            .into_iter()
            .find(|p| p.contains("#USBROOT("))
    }

    fn locate(instance: &str) -> Option<u32> {
        let id: Vec<u16> = instance.encode_utf16().chain(Some(0)).collect();
        let mut node = 0;
        let r =
            unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) };
        (r == CR_SUCCESS).then_some(node)
    }

    fn parent(node: u32) -> Option<u32> {
        let mut p = 0;
        let r = unsafe { CM_Get_Parent(&mut p, node, 0) };
        (r == CR_SUCCESS).then_some(p)
    }

    fn interface_string(path: &[u16], key: &DEVPROPKEY) -> Option<String> {
        let raw = read(|ty, buf, len| unsafe {
            CM_Get_Device_Interface_PropertyW(PCWSTR(path.as_ptr()), key, ty, buf, len, 0)
        })?;
        strings(&raw).into_iter().next()
    }

    fn node_string(node: u32, key: &DEVPROPKEY) -> Option<String> {
        node_strings(node, key)?.into_iter().next()
    }

    fn node_strings(node: u32, key: &DEVPROPKEY) -> Option<Vec<String>> {
        let raw =
            read(|ty, buf, len| unsafe { CM_Get_DevNode_PropertyW(node, key, ty, buf, len, 0) })?;
        Some(strings(&raw))
    }

    /// Run a CM property getter twice: once for the size, once for the data.
    fn read(
        get: impl Fn(
            *mut DEVPROPTYPE,
            Option<*mut u8>,
            *mut u32,
        ) -> windows::Win32::Devices::DeviceAndDriverInstallation::CONFIGRET,
    ) -> Option<Vec<u16>> {
        let mut ty = DEVPROPTYPE::default();
        let mut len = 0u32;
        get(&mut ty, None, &mut len);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        if get(&mut ty, Some(buf.as_mut_ptr().cast()), &mut len) != CR_SUCCESS {
            return None;
        }
        buf.truncate(len as usize / 2);
        Some(buf)
    }

    /// One string or a NUL-separated list of them.
    fn strings(raw: &[u16]) -> Vec<String> {
        raw.split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUB: &str = "PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(3)#USB(1)";

    #[test]
    fn slots_are_the_ports_below_the_top_hub() {
        let keypad = "PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(3)#USB(1)#USB(2)#USB(3)";
        let dial = "PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(3)#USB(1)#USB(1)#USB(3)#USB(4)";
        assert_eq!(slot_from(keypad, HUB).as_deref(), Some("23"));
        assert_eq!(slot_from(dial, HUB).as_deref(), Some("134"));
    }

    #[test]
    fn not_below_the_hub() {
        let elsewhere = "PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(4)#USB(2)";
        assert_eq!(slot_from(elsewhere, HUB), None);
        assert_eq!(slot_from(HUB, HUB), None);
        assert_eq!(slot_from("ACPI(_SB_)#ACPI(PCI0)", HUB), None);
    }

    #[test]
    fn node_kinds() {
        assert!(is_base_hub("USB\\VID_067B&PID_2586\\6&1A2B3C&0&1"));
        assert!(!is_base_hub("USB\\VID_067B&PID_25860\\x"));
        assert!(is_usb_device(
            "USB\\VID_2516&PID_01FE\\MHKD15AA000000000123"
        ));
        assert!(!is_usb_device("USB\\VID_2516&PID_01FE&MI_00\\7&1&0&0000"));
        assert!(!is_usb_device("HID\\VID_2516&PID_01FE&MI_00\\8&2&0&0000"));
    }
}
