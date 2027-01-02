//! Protocol pairing helper backed directly by `nightjar-core` and `nightjar-desktop-config`.
//!
//! Generates the 4-digit PIN using `nightjar_core::hosts::pairing::try_random_pin()` (real OS
//! CSPRNG, never passed on argv), runs the real PAKE or GameStream pairing handshake, and writes
//! `identity.json` and `hosts.json` into the shared `NIGHTJAR_CONFIG_DIR` read by
//! `nightjar-desktop` (including pinned 8.3.1 builds without a CLI `pair` subcommand).

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use nightjar_core::hosts::pairing::{pair_error_kind, pair_outcome_kind, try_random_pin};
use nightjar_core::http::{ClientIdentity, HostClient};
use nightjar_desktop_config::config::{HostRecord, Identity, Store};
use nightjar_policy::hosts::PairFailureKind;
use nightjar_policy::http::Feature;
use serde_json::json;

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

    let existing = hosts.iter_mut().find(|h| {
        (!server_info.unique_id.is_empty() && h.server_id() == server_info.unique_id)
            || (h.address == address && h.http_port == http_port)
    });

    if let Some(record) = existing {
        if !server_info.unique_id.is_empty() && record.unique_id.is_empty() {
            record.unique_id = server_info.unique_id.clone();
        }
        record.name = display_name.clone();
        record.address = address.to_owned();
        record.http_port = http_port;
        record.https_port = server_info.https_port;
        record.server_certificate = Some(cert_pem);
        if server_info.mac_address.is_some() {
            record.mac = server_info.mac_address.clone();
        }
        record.pairs_by_pake |= server_info.capabilities.has(Feature::PakePairing);
    } else {
        hosts.push(HostRecord {
            unique_id: server_info.unique_id.clone(),
            name: display_name.clone(),
            address: address.to_owned(),
            http_port,
            https_port: server_info.https_port,
            server_certificate: Some(cert_pem),
            mac: server_info.mac_address.clone(),
            pairs_by_pake: server_info.capabilities.has(Feature::PakePairing),
            ..HostRecord::default()
        });
    }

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
}
