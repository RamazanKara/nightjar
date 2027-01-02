//! Protocol pairing and private-LAN mDNS discovery helpers backed directly by `nightjar-core`,
//! `nightjar-desktop-config`, and `mdns-sd`.
//!
//! Generates the 4-digit PIN using `nightjar_core::hosts::pairing::try_random_pin()` (real OS
//! CSPRNG, never passed on argv), runs the real PAKE or GameStream pairing handshake, and writes
//! `identity.json` and `hosts.json` into the shared `NIGHTJAR_CONFIG_DIR` read by
//! `nightjar-desktop` (including pinned 8.3.1 builds without a CLI `pair` subcommand).

use std::collections::BTreeMap;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nightjar_core::hosts::pairing::{pair_error_kind, pair_outcome_kind, try_random_pin};
use nightjar_core::http::{ClientIdentity, HostClient};
use nightjar_desktop_config::config::{HostRecord, Identity, Store};
use nightjar_policy::hosts::PairFailureKind;
use nightjar_policy::http::Feature;
use serde_json::{Value, json};

use crate::options::DEFAULT_HTTP_PORT;

const MDNS_SERVICE: &str = "_nvstream._tcp.local.";

/// True strictly for RFC1918 private unicast IPv4 addresses (rejects public, loopback,
/// link-local, multicast, unspecified, and reserved addresses).
pub fn is_private_lan_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_unspecified()
        && !ip.is_broadcast()
        && !ip.is_documentation()
}

/// Filter a set of discovered addresses to the first RFC1918 private IPv4 address.
pub fn pick_private_lan_ipv4(addrs: impl IntoIterator<Item = IpAddr>) -> Option<Ipv4Addr> {
    addrs.into_iter().find_map(|addr| match addr {
        IpAddr::V4(v4) if is_private_lan_ipv4(v4) => Some(v4),
        _ => None,
    })
}

/// Browse `_nvstream._tcp.local.` for `timeout` and write discovered private-LAN hosts as JSON.
pub fn run_discover(timeout: Duration, out: &mut impl Write) -> Result<(), String> {
    let daemon =
        mdns_sd::ServiceDaemon::new().map_err(|e| format!("could not start mDNS browser: {e}"))?;
    let rx = daemon
        .browse(MDNS_SERVICE)
        .map_err(|e| format!("could not browse {MDNS_SERVICE}: {e}"))?;

    let mut found: BTreeMap<(String, u16, String), Value> = BTreeMap::new();
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(mdns_sd::ServiceEvent::ServiceResolved(info)) => {
                let Some(ip) = pick_private_lan_ipv4(
                    info.get_addresses()
                        .iter()
                        .map(|scoped| scoped.to_ip_addr()),
                ) else {
                    continue;
                };
                let name = info
                    .get_fullname()
                    .split("._nvstream")
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if name.is_empty() {
                    continue;
                }
                let port = if info.get_port() > 0 {
                    info.get_port()
                } else {
                    DEFAULT_HTTP_PORT
                };
                let ip_str = ip.to_string();
                let key = (ip_str.clone(), port, name.to_ascii_lowercase());
                found.insert(
                    key,
                    json!({
                        "id": "",
                        "name": name,
                        "address": ip_str,
                        "http_port": port,
                        "state": "unpaired",
                        "paired": false,
                        "can_wake": false,
                    }),
                );
            }
            Ok(_) => {}
            Err(_) if Instant::now() < deadline => {}
            Err(_) => break,
        }
    }
    let _ = daemon.shutdown();

    let hosts: Vec<Value> = found.into_values().collect();
    writeln!(out, "{}", json!({ "ok": true, "hosts": hosts }))
        .and_then(|()| out.flush())
        .map_err(|e| format!("could not write discovery output: {e}"))
}

/// Load the existing client identity from `store`, or generate and persist a fresh RSA-2048
/// identity using `ClientIdentity::generate()`.
pub fn load_or_create_identity(store: &Store) -> Result<Arc<ClientIdentity>, String> {
    match store.identity()? {
        Some(saved) => ClientIdentity::from_pem(
            &saved.unique_id,
            &saved.certificate_pem,
            &saved.private_key_pem,
        )
        .map(Arc::new)
        .map_err(|e| format!("saved identity is unusable: {e}")),
        None => {
            let generated =
                ClientIdentity::generate().map_err(|e| format!("key generation failed: {e}"))?;
            let record = Identity {
                unique_id: generated.unique_id().to_owned(),
                certificate_pem: generated.certificate_pem().to_owned(),
                private_key_pem: generated.private_key_pem().to_owned(),
            };
            store
                .save_identity(&record)
                .map_err(|e| format!("could not save identity: {e}"))?;
            Ok(Arc::new(generated))
        }
    }
}

/// Upsert a newly paired PC into `hosts`, replacing any stale `unique_id` when a reinstalled PC
/// answers at the same `address:http_port`.
pub fn upsert_paired_host(hosts: &mut Vec<HostRecord>, paired: HostRecord) {
    let existing = hosts.iter_mut().find(|h| {
        (!paired.unique_id.is_empty() && h.server_id() == paired.unique_id)
            || (h.address == paired.address && h.http_port == paired.http_port)
    });

    if let Some(record) = existing {
        if !paired.unique_id.is_empty() {
            record.set_host_key(paired.unique_id.clone(), &paired.unique_id);
        }
        record.name = paired.name;
        record.address = paired.address;
        record.http_port = paired.http_port;
        record.https_port = paired.https_port;
        record.server_certificate = paired.server_certificate;
        if paired.mac.is_some() {
            record.mac = paired.mac;
        }
        record.pairs_by_pake |= paired.pairs_by_pake;
    } else {
        hosts.push(paired);
    }
}

/// Pair with the host at `address:http_port`, streaming two JSON lines to `out`:
/// 1. `{"event":"pin","pin":"XXXX"}` (flushed immediately before blocking on user entry)
/// 2. `{"event":"done","ok":true,"host_id":"...","name":"..."}` or
///    `{"event":"done","ok":false,"kind":"pin_wrong"|"failed","message":"..."}`
pub fn run_pair(
    config_dir: &Path,
    address: &str,
    http_port: u16,
    out: &mut impl Write,
) -> Result<(), String> {
    let store = Store::at(config_dir.to_path_buf())
        .map_err(|e| format!("could not open config folder: {e}"))?;
    let identity = load_or_create_identity(&store)?;

    let client = HostClient::new(address, http_port, Arc::clone(&identity))
        .map_err(|e| format!("invalid host address: {e}"))?
        .with_device_name("Nightjar (Kodi)");

    let server_info = client.server_info(true).map_err(|e| {
        let _ = emit_done_err(out, "failed", &e.to_string());
        format!("could not reach host: {e}")
    })?;

    let pin = try_random_pin().map_err(|e| {
        let _ = emit_done_err(out, "failed", e);
        e.to_owned()
    })?;

    let _ = writeln!(out, "{}", json!({ "event": "pin", "pin": pin }));
    let _ = out.flush();

    let pair_result = client.pair(&server_info, &pin);
    let cert_pem = match pair_result {
        Ok(outcome) => match pair_outcome_kind(outcome, false, false) {
            Ok(pem) => pem,
            Err(kind) => {
                let tag = failure_tag(kind);
                let msg = format!("{kind:?}");
                let _ = emit_done_err(out, tag, &msg);
                return Err(msg);
            }
        },
        Err(err) => {
            let tag = pair_error_kind(&err).map(failure_tag).unwrap_or("failed");
            let msg = err.to_string();
            let _ = emit_done_err(out, tag, &msg);
            return Err(msg);
        }
    };

    let mut hosts = store.hosts();
    let display_name = if server_info.hostname.is_empty()
        || server_info.hostname.eq_ignore_ascii_case("UNKNOWN")
    {
        address.to_owned()
    } else {
        server_info.hostname.clone()
    };

    upsert_paired_host(
        &mut hosts,
        HostRecord {
            unique_id: server_info.unique_id.clone(),
            name: display_name.clone(),
            address: address.to_owned(),
            http_port,
            https_port: server_info.https_port,
            server_certificate: Some(cert_pem),
            mac: server_info.mac_address.clone(),
            pairs_by_pake: server_info.capabilities.has(Feature::PakePairing),
            ..HostRecord::default()
        },
    );

    store
        .save_hosts(&hosts)
        .and_then(|()| store.finish_saves())
        .map_err(|e| {
            let msg = format!("could not save paired host: {e}");
            let _ = emit_done_err(out, "failed", &msg);
            msg
        })?;

    let _ = writeln!(
        out,
        "{}",
        json!({
            "event": "done",
            "ok": true,
            "host_id": server_info.unique_id,
            "name": display_name,
        })
    );
    let _ = out.flush();
    Ok(())
}

fn failure_tag(kind: PairFailureKind) -> &'static str {
    match kind {
        PairFailureKind::PinWrong
        | PairFailureKind::OneTimePinWrong
        | PairFailureKind::LinkPinWrong => "pin_wrong",
        _ => "failed",
    }
}

fn emit_done_err(out: &mut impl Write, kind: &str, message: &str) -> std::io::Result<()> {
    writeln!(
        out,
        "{}",
        json!({
            "event": "done",
            "ok": false,
            "kind": kind,
            "message": message,
        })
    )?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_reuses_persisted_identity_in_shared_store() {
        let dir = std::env::temp_dir().join(format!("nightjar-kodi-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).expect("store opens");
        let first = load_or_create_identity(&store).expect("identity created");
        let second = load_or_create_identity(&store).expect("identity reloaded");
        assert_eq!(first.unique_id(), second.unique_id());
        assert_eq!(first.certificate_pem(), second.certificate_pem());
        assert!(dir.join("identity.json").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_lan_filter_rejects_public_loopback_link_local_and_multicast() {
        assert!(is_private_lan_ipv4(Ipv4Addr::new(192, 168, 1, 50)));
        assert!(is_private_lan_ipv4(Ipv4Addr::new(10, 0, 2, 2)));
        assert!(is_private_lan_ipv4(Ipv4Addr::new(172, 16, 0, 10)));
        for forbidden in [
            Ipv4Addr::new(8, 8, 8, 8),
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(169, 254, 1, 10),
            Ipv4Addr::new(224, 0, 0, 251),
            Ipv4Addr::new(0, 0, 0, 0),
        ] {
            assert!(!is_private_lan_ipv4(forbidden), "must reject {forbidden}");
        }
        assert_eq!(
            pick_private_lan_ipv4([
                IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
                IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
            ]),
            Some(Ipv4Addr::new(192, 168, 1, 50))
        );
    }

    #[test]
    fn repairing_reinstalled_pc_updates_unique_id() {
        let mut hosts = vec![HostRecord {
            unique_id: "OLD-UUID".to_owned(),
            name: "LivingRoom".to_owned(),
            address: "192.168.1.50".to_owned(),
            http_port: 47989,
            https_port: 47984,
            server_certificate: Some("OLD-CERT".to_owned()),
            ..HostRecord::default()
        }];
        upsert_paired_host(
            &mut hosts,
            HostRecord {
                unique_id: "NEW-UUID".to_owned(),
                name: "LivingRoom".to_owned(),
                address: "192.168.1.50".to_owned(),
                http_port: 47989,
                https_port: 47984,
                server_certificate: Some("NEW-CERT".to_owned()),
                pairs_by_pake: true,
                ..HostRecord::default()
            },
        );
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].unique_id, "NEW-UUID");
        assert_eq!(hosts[0].server_id(), "NEW-UUID");
        assert_eq!(hosts[0].server_certificate.as_deref(), Some("NEW-CERT"));
    }
}
