//! A webOS stream's link, for matching passive measurements to the next start and telling the
//! host how fast to pace packets. Use kernel facts on the connection worker. No subprocess,
//! network traffic, local addresses or wireless names.

use nightjar_desktop_ui::network_types::Network;
use std::fs;
use std::path::Path;

/// Practical bulk Ethernet throughput ceiling (in Mbps) of a USB 2.0 High-Speed (480 Mbps raw)
/// adapter such as an RTL8153 or AX88179 on a TV's USB 2.0 EHCI port. The Ethernet PHY reports
/// 1000 Mbps in `/sys/class/net/<iface>/speed`, which overstates the real USB 2.0 bulk ceiling
/// (~225-280 Mbps depending on host burst granularity) and would make the host treat the route as
/// a full gigabit link.
const USB2_ETHERNET_CAP_MBPS: u32 = 240;

/// Practical bulk Ethernet throughput ceiling (in Mbps) of a USB 1.1 Full-Speed (12 Mbps raw)
/// adapter.
const USB1_ETHERNET_CAP_MBPS: u32 = 8;

/// Multiple active interfaces, virtual links, unreadable sysfs, or a changing route give no match.
pub fn current() -> Network {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return Network::default();
    };
    let mut active = None;
    for entry in entries {
        let Ok(entry) = entry else {
            return Network::default();
        };
        let path = entry.path();
        let read = |file: &str| fs::read_to_string(path.join(file)).ok();
        if read("type").is_some_and(|kind| kind.trim() == "772") {
            continue; // Loopback.
        }
        let state = read("operstate");
        match state.as_deref().map(str::trim) {
            Some("down" | "notpresent" | "lowerlayerdown") => continue,
            Some("up") if active.is_none() && path.join("device").exists() => {}
            _ => return Network::default(),
        }
        let wifi = path.join("wireless").exists()
            || read("uevent").is_some_and(|s| s.lines().any(|line| line == "DEVTYPE=wlan"));
        let ethernet = read("type").is_some_and(|kind| kind.trim() == "1");
        let usb_speed = if ethernet && !wifi {
            usb_device_speed(&path)
        } else {
            None
        };
        active = Some(classify(
            wifi,
            ethernet,
            read("speed").as_deref(),
            usb_speed.as_deref(),
        ));
    }
    active.unwrap_or_default()
}

/// If `iface_path` (`/sys/class/net/<iface>`) is backed by a USB device, reads the USB bus speed
/// string (`"12"`, `"480"`, `"5000"`, …) from its `DEVTYPE=usb_device` sysfs ancestor.
fn usb_device_speed(iface_path: &Path) -> Option<String> {
    let device = fs::canonicalize(iface_path.join("device")).ok()?;
    usb_speed_from_device(&device)
}

fn usb_speed_from_device(device: &Path) -> Option<String> {
    for dir in device.ancestors().take(4) {
        let is_usb_device = fs::read_to_string(dir.join("uevent"))
            .ok()
            .is_some_and(|s| s.lines().any(|line| line == "DEVTYPE=usb_device"));
        if is_usb_device {
            return fs::read_to_string(dir.join("speed")).ok();
        }
    }
    None
}

/// Caps the reported wired Ethernet link speed when the adapter sits behind a slower USB bus.
/// USB 3.0+ (`>= 5000` Mbps) exceeds common TV Ethernet PHYs and needs no cap.
fn usb_ethernet_cap_mbps(usb_speed: Option<&str>) -> Option<u32> {
    let raw = usb_speed?.trim();
    if raw == "1.5" {
        return Some(1);
    }
    let mbps: u32 = raw.parse().ok()?;
    match mbps {
        0 => None,
        1..=12 => Some(USB1_ETHERNET_CAP_MBPS),
        13..=480 => Some(USB2_ETHERNET_CAP_MBPS),
        _ => None,
    }
}

fn classify(wifi: bool, ethernet: bool, speed: Option<&str>, usb_speed: Option<&str>) -> Network {
    let phy_mbps: u32 = if ethernet && !wifi {
        speed
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or_default()
    } else {
        0
    };
    let link_mbps = if phy_mbps > 0 {
        usb_ethernet_cap_mbps(usb_speed).map_or(phy_mbps, |cap| phy_mbps.min(cap))
    } else {
        0
    };
    Network {
        wifi,
        link_mbps,
        ..Network::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_ethernet_port_supplies_a_link_speed() {
        let wifi = classify(true, true, Some("800"), Some("480"));
        assert!(wifi.wifi);
        assert_eq!(wifi.link_mbps, 0);
        assert_eq!(classify(false, true, Some("100\n"), None).link_mbps, 100);
        assert_eq!(
            classify(false, true, Some("-1"), Some("480")),
            Network::default()
        );
        assert_eq!(
            classify(false, false, Some("100"), None),
            Network::default()
        );
    }

    #[test]
    fn usb2_gigabit_adapter_is_capped_to_usb2_ceiling() {
        assert_eq!(
            classify(false, true, Some("1000\n"), Some("480\n")).link_mbps,
            USB2_ETHERNET_CAP_MBPS
        );
        // A 100 Mbps adapter on USB 2.0 keeps its lower PHY rate.
        assert_eq!(
            classify(false, true, Some("100\n"), Some("480\n")).link_mbps,
            100
        );
        // USB 3.0+ leaves gigabit and 2.5G PHYs untouched.
        assert_eq!(
            classify(false, true, Some("1000\n"), Some("5000\n")).link_mbps,
            1000
        );
        assert_eq!(
            classify(false, true, Some("2500\n"), Some("5000\n")).link_mbps,
            2500
        );
        // USB 1.x caps accordingly.
        assert_eq!(
            classify(false, true, Some("100\n"), Some("12\n")).link_mbps,
            USB1_ETHERNET_CAP_MBPS
        );
        assert_eq!(
            classify(false, true, Some("10\n"), Some("1.5\n")).link_mbps,
            1
        );
    }

    #[test]
    fn usb_speed_is_read_from_usb_device_ancestor() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "nightjar-webos-net-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let usb_dev = root.join("usb3/3-1");
        let usb_if = usb_dev.join("3-1:1.0");
        fs::create_dir_all(&usb_if).unwrap();
        fs::write(usb_dev.join("uevent"), "MAJOR=189\nDEVTYPE=usb_device\n").unwrap();
        fs::write(usb_dev.join("speed"), "480\n").unwrap();
        fs::write(
            usb_if.join("uevent"),
            "DEVTYPE=usb_interface\nDRIVER=r8152\n",
        )
        .unwrap();
        assert_eq!(usb_speed_from_device(&usb_if).as_deref(), Some("480\n"));

        let platform_dev = root.join("soc/c3700000.ethernet");
        fs::create_dir_all(&platform_dev).unwrap();
        fs::write(platform_dev.join("uevent"), "DRIVER=stmmaceth\n").unwrap();
        assert_eq!(usb_speed_from_device(&platform_dev), None);
        fs::remove_dir_all(root).unwrap();
    }
}
