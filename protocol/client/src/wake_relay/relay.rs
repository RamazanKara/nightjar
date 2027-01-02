//! Shared LAN wake-relay helpers for Desktop and Android: which IPv4 interfaces can send
//! magic packets, which addresses of a paired PC are on this network, enrolling and refreshing
//! an assignment, and leaving the PC. Everything here works over the shared `hosts.json`
//! [`HostEntry`], so both apps decide the same way.

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;

use super::driver::{self, Ask, Outcome};
use crate::hosts::poll::{away_address, desktop_poll_addresses, parse_internet_reply};
use crate::hosts::{HostEntry, HostStore};
use crate::http::native_api::error::ErrorCode;
#[cfg(test)]
use crate::http::native_api::wake_relay::RelayAssignment;
use crate::http::native_api::wake_relay::RelayEnroll;
use crate::http::{ClientIdentity, Error, HostClient, pem_decode_certificate};
use nightjar_policy::hosts::{DEFAULT_HTTP_PORT, SharedHostFields, server_id};
use rubylight_traverse::wake_relay::{Interface, is_lan};

use super::saved::{self, Saved};

/// This device's IPv4 interfaces that are up, without loopback, for magic packets.
#[cfg(not(target_arch = "wasm32"))]
pub fn interfaces() -> Vec<Interface> {
    match if_addrs::get_if_addrs() {
        Ok(list) => list
            .iter()
            .filter(|iface| iface.is_oper_up() && !iface.is_loopback())
            .filter_map(|iface| match &iface.addr {
                if_addrs::IfAddr::V4(v4) => interface_of(v4.ip, v4.netmask),
                if_addrs::IfAddr::V6(_) => None,
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// This device's IPv4 interfaces that are up, without loopback, for magic packets.
#[cfg(target_arch = "wasm32")]
pub fn interfaces() -> Vec<Interface> {
    Vec::new()
}

/// An interface from its address and netmask; `None` for loopback, unspecified, or non-prefix masks.
pub fn interface_of(ip: Ipv4Addr, netmask: Ipv4Addr) -> Option<Interface> {
    let mask = u32::from(netmask);
    let prefix = mask.leading_ones();
    if ip.is_loopback() || ip.is_unspecified() || mask.checked_shl(prefix).unwrap_or(0) != 0 {
        return None;
    }
    Some(Interface {
        ip,
        prefix: u8::try_from(prefix).ok()?,
    })
}

/// Whether the relay asks a PC at `address`: a LAN IPv4 address or a hostname.
pub fn on_this_network(address: &str) -> bool {
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(trimmed);
    let (candidate, stripped_zone) = match unbracketed.split_once('%') {
        Some((host, _)) if host.contains(':') => (host, true),
        _ => (unbracketed, false),
    };
    match candidate.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) if !stripped_zone => is_lan(ip),
        Ok(IpAddr::V4(_)) | Ok(IpAddr::V6(_)) => false,
        Err(_) => true,
    }
}

/// The PC's addresses the relay asks it at, in the order a poll tries them.
pub fn addresses(shared: &SharedHostFields) -> Vec<String> {
    let reply = parse_internet_reply(shared.internet_play.as_deref());
    desktop_poll_addresses(shared, reply.as_ref())
        .into_iter()
        .filter(|address| on_this_network(address))
        .filter(|address| !away_address(shared, reply.as_ref(), address))
        .collect()
}

pub fn display_name(shared: &SharedHostFields) -> String {
    shared
        .alias
        .clone()
        .filter(|alias| !alias.trim().is_empty())
        .unwrap_or_else(|| shared.name.clone())
}

/// Saved paired PCs in `dir`, in `hosts.json`.
pub fn paired_entries(dir: &Path, read_only: bool) -> Vec<HostEntry> {
    HostStore::open(dir)
        .with_read_only(read_only)
        .all()
        .into_iter()
        .filter(|entry| {
            entry.shared.server_certificate.is_some() && !entry.shared.unique_id.is_empty()
        })
        .collect()
}

fn http_port(port: u16) -> u16 {
    if port == 0 { DEFAULT_HTTP_PORT } else { port }
}

/// A client for one paired PC, pinned to its certificate.
pub fn client_for_entry(
    identity: &Arc<ClientIdentity>,
    entry: &HostEntry,
    address: &str,
    device_name: &str,
    second_screen: bool,
) -> Result<HostClient, String> {
    let shared = &entry.shared;
    let der = shared
        .server_certificate
        .as_deref()
        .map(pem_decode_certificate)
        .transpose()
        .map_err(|e| e.to_string())?;
    let mut client = HostClient::new(address, http_port(shared.http_port), Arc::clone(identity))
        .map_err(|e| e.to_string())?;
    if shared.https_port != 0 {
        client = client.with_https_port(shared.https_port);
    }
    if let Some(der) = der {
        client.pin_server_certificate_der(Some(der));
    }
    if !device_name.is_empty() {
        client = client.with_device_name(device_name);
    }
    if second_screen {
        client = client.with_second_screen();
    }
    Ok(client)
}

/// Asks the PC; the first address that answers at all decides.
pub fn ask(
    identity: &Arc<ClientIdentity>,
    entry: &HostEntry,
    asking: Ask,
    name: Option<&str>,
    device_name: &str,
    second_screen: bool,
) -> Outcome {
    let shared = &entry.shared;
    let mut last = Outcome::Unreachable("no address of the PC on this network".into());
    for address in addresses(shared) {
        let client = match client_for_entry(identity, entry, &address, device_name, second_screen) {
            Ok(client) => client,
            Err(why) => {
                last = Outcome::Unreachable(why);
                continue;
            }
        };
        if asking == Ask::Enroll {
            let caps = client.native_capabilities();
            if let Ok(caps) = &caps
                && let Err(why) = verify_server_id(
                    server_id(&shared.unique_id, &entry.extra),
                    &caps.host.unique_id,
                )
            {
                last = Outcome::Unreachable(why);
                continue;
            }
            match driver::offered(caps) {
                Ok(()) => {}
                Err(outcome @ Outcome::Unreachable(_)) => {
                    last = outcome;
                    continue;
                }
                Err(outcome) => return outcome,
            }
        }
        match driver::outcome(client.enroll_wake_relay(&asking.request(name))) {
            outcome @ Outcome::Unreachable(_) => last = outcome,
            outcome => return outcome,
        }
    }
    last
}

fn verify_server_id(expected: &str, reported: &str) -> Result<(), String> {
    if reported.is_empty() || reported != expected {
        return Err("A different PC answered at this address.".into());
    }
    Ok(())
}

/// Whether a `leave` failed only because the PC no longer has this relay.
pub fn left_already(error: &Error) -> bool {
    match error {
        Error::Api { status, error } => *status == 404 || error.code == ErrorCode::NotFound,
        Error::NotFound(_) | Error::Status { code: 404, .. } => true,
        _ => false,
    }
}

/// Leaves one PC: whether it had this relay enrolled, or why it could not be told.
fn leave_one(
    identity: &Arc<ClientIdentity>,
    entry: &HostEntry,
    device_name: &str,
    second_screen: bool,
) -> Result<bool, String> {
    let mut last = Err("no address of the PC on this network".to_owned());
    for address in addresses(&entry.shared) {
        let client = match client_for_entry(identity, entry, &address, device_name, second_screen) {
            Ok(client) => client,
            Err(why) => {
                last = Err(why);
                continue;
            }
        };
        let error = match client.enroll_wake_relay(&RelayEnroll::Leave) {
            Ok(_) => return Ok(true),
            Err(error) => error,
        };
        if left_already(&error) {
            return Ok(false);
        }
        match driver::of_error(&error) {
            Outcome::Unreachable(why) => last = Err(why),
            Outcome::Refused(why) | Outcome::Failed(why) | Outcome::NotOffered(why) => {
                return Err(why);
            }
            Outcome::Assigned(_) => return Err("the PC answered with an assignment".into()),
        }
    }
    last
}

pub enum LeaveStep {
    Left { name: String },
    AlreadyGone { name: String },
    NotPaired { name: String },
    Failed { name: String, why: String },
}

pub struct LeaveReport {
    pub steps: Vec<LeaveStep>,
    pub remove_error: Option<String>,
    pub had_failures: bool,
}

/// Leaves every enrolled PC and deletes the saved file when every PC confirmed the leave.
pub fn leave_saved(
    saved: &Saved,
    identity: &Arc<ClientIdentity>,
    dir: &Path,
    read_only: bool,
    device_name: &str,
    second_screen: bool,
) -> LeaveReport {
    let records = paired_entries(dir, read_only);
    let mut steps = Vec::new();
    let mut had_failures = false;
    for host in saved.hosts.iter().filter(|host| host.assignment.is_some()) {
        let Some(entry) = records
            .iter()
            .find(|entry| entry.shared.unique_id == host.host)
        else {
            had_failures = true;
            steps.push(LeaveStep::NotPaired {
                name: host.name.clone(),
            });
            continue;
        };
        let name = display_name(&entry.shared);
        match leave_one(identity, entry, device_name, second_screen) {
            Ok(true) => steps.push(LeaveStep::Left { name }),
            Ok(false) => steps.push(LeaveStep::AlreadyGone { name }),
            Err(why) => {
                had_failures = true;
                steps.push(LeaveStep::Failed { name, why });
            }
        }
    }
    // The local assignment goes only once every PC confirmed the leave (or already
    // had no relay enrolled): a PC that could not be told, or is not paired here,
    // keeps its saved assignment, so the stale state stays visible and the leave
    // can be retried instead of silently forgetting a PC that still lists this
    // device as its wake relay.
    let remove_error = if had_failures {
        None
    } else {
        match saved::remove(dir) {
            Ok(()) => None,
            Err(e) => {
                had_failures = true;
                Some(e.to_string())
            }
        }
    };
    LeaveReport {
        steps,
        remove_error,
        had_failures,
    }
}

/// Used by tests and callers that need a valid assignment's fields without secrets.
#[cfg(test)]
fn test_assignment() -> RelayAssignment {
    RelayAssignment {
        target_id: "PC-UNIQUE".into(),
        target_name: "Desktop".into(),
        epoch: 2,
        secret: "ab".repeat(32),
        macs: vec!["10:7B:44:00:00:01".into()],
        broadcasts: vec!["192.168.6.255".into()],
        address: Some("192.168.6.20".into()),
        http_port: 47989,
        devices: vec!["cd".repeat(32)],
        refresh_seconds: 300,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nightjar-leave-saved-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn interfaces_take_their_prefix_from_the_netmask() {
        let ip = Ipv4Addr::new(192, 168, 6, 10);
        let lan = interface_of(ip, Ipv4Addr::new(255, 255, 255, 0)).unwrap();
        assert_eq!((lan.ip, lan.prefix), (ip, 24));
        assert_eq!(lan.broadcast(), Some(Ipv4Addr::new(192, 168, 6, 255)));
        assert!(interface_of(Ipv4Addr::LOCALHOST, Ipv4Addr::new(255, 0, 0, 0)).is_none());
        assert!(interface_of(ip, Ipv4Addr::new(255, 0, 255, 0)).is_none());
    }

    #[test]
    fn only_lan_ipv4_and_names_are_asked() {
        for here in [
            "192.168.6.20",
            "10.1.2.3",
            "172.16.0.9",
            "169.254.1.1",
            "desktop.local",
        ] {
            assert!(on_this_network(here), "{here}");
        }
        for away in [
            "8.8.8.8",
            "100.64.0.1",
            "127.0.0.1",
            "fe80::1%eth0",
            "2001:db8::1",
            "",
        ] {
            assert!(!on_this_network(away), "{away}");
        }
    }

    #[test]
    fn a_leave_the_pc_no_longer_knows_counts_as_left() {
        let api = |status, code| Error::Api {
            status,
            error: Box::new(crate::http::native_api::error::ApiError::new(
                code,
                "That wake relay is not enrolled on this PC.",
            )),
        };
        assert!(left_already(&api(404, ErrorCode::NotFound)));
        assert!(left_already(&Error::NotFound("/wake/relay/enroll".into())));
        assert!(!left_already(&api(403, ErrorCode::HostControlRequired)));
        assert!(!left_already(&Error::Io(
            std::io::ErrorKind::TimedOut.into()
        )));
    }

    #[test]
    fn a_leave_that_could_not_be_told_keeps_the_saved_assignment() {
        let dir = temp_dir("kept");
        let saved = Saved {
            hosts: vec![saved::SavedHost {
                host: "PC-UNIQUE".into(),
                name: "Desktop".into(),
                assignment: Some(test_assignment()),
                refused: None,
            }],
        };
        saved::save(&dir, &saved).unwrap();
        let identity = Arc::new(ClientIdentity::generate().expect("a key"));
        let report = leave_saved(&saved, &identity, &dir, true, "Nightjar", false);
        assert!(report.had_failures);
        assert!(report.remove_error.is_none());
        assert!(matches!(
            report.steps.first(),
            Some(LeaveStep::NotPaired { .. })
        ));
        assert!(saved::path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_leave_with_nothing_to_tell_clears_the_saved_assignment() {
        let dir = temp_dir("cleared");
        let saved = Saved::default();
        saved::save(&dir, &saved).unwrap();
        let identity = Arc::new(ClientIdentity::generate().expect("a key"));
        let report = leave_saved(&saved, &identity, &dir, true, "Nightjar", false);
        assert!(!report.had_failures);
        assert!(report.remove_error.is_none());
        assert!(!saved::path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
