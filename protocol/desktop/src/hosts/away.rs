//! Playing a PC from outside its home network: what is known of a saved PC for
//! `nightjar_policy::away`, which decides whether it is set up for that and what to do when it
//! cannot be reached from the network this device is on.

use std::net::IpAddr;

use nightjar_core::http::ServerInfo;
use nightjar_policy::away::{self, Advice, Readiness, Setup};
use nightjar_policy::hosts::Whereabouts;

use super::poll::{internet_enabled_for, internet_reply};
use super::wake_relay::{Subnet, on_pc_network_in, pc_local_addresses};
use super::{ANOTHER_PC_ANSWERS, Host, Reach};
use crate::config::HostRecord;

/// How far Play over the internet is set up for the PC, `info` being its last answer.
fn setup(
    record: &HostRecord,
    info: Option<&ServerInfo>,
    reply: Option<&nightjar_core::http::InternetPlay>,
) -> Setup {
    Setup {
        on_here: internet_enabled_for(record),
        // Only a paired device is told.
        host_version: info
            .filter(|info| info.paired)
            .and_then(|info| info.capabilities.internet_play_version()),
        key: reply.is_some_and(|reply| reply.enabled && reply.secret.is_some()),
        pinned: record.pinned_address.is_some(),
    }
}

/// Whether the PC is set up for playing away from home, `info` being its last answer.
pub(super) fn summary(
    record: &HostRecord,
    info: Option<&ServerInfo>,
) -> (Option<Readiness>, Option<away::PrivateNetworkHint>) {
    let reply = internet_reply(record);
    let setup = setup(record, info, reply.as_ref());
    let hint = reply
        .filter(|_| setup.host_version.is_some_and(|v| v > 0))
        .and_then(|reply| reply.private_network_hint());
    (away::readiness(has_own_way(record), setup), hint)
}

/// The address the player typed for the PC, if any. A PC joined through an invite counts as added by
/// hand too, but its address came with the invite.
fn typed(record: &HostRecord) -> Option<&str> {
    let typed = record.manual_endpoint.as_ref().map(|e| e.address.as_str());
    let typed = typed.or(record.manual.then_some(record.address.as_str()))?;
    (!only_over_internet(record) || !given_by_the_pc(record, typed)).then_some(typed)
}

/// Whether `address` is this device's end of a tunnel, or one the PC names for the internet itself.
fn given_by_the_pc(record: &HostRecord, address: &str) -> bool {
    let Ok(ip) = address.parse::<IpAddr>() else {
        return false;
    };
    ip.is_loopback()
        || internet_reply(record).is_some_and(|reply| match ip {
            IpAddr::V4(ip) => reply.external_ipv4 == Some(ip),
            IpAddr::V6(ip) => reply.ipv6.contains(&ip),
        })
}

/// Whether the PC was only ever reached over the internet, as a friend's PC after an invite: it gave
/// this device its key, and no address or name of it is on a local network.
pub(super) fn only_over_internet(record: &HostRecord) -> bool {
    internet_reply(record).is_some_and(|reply| reply.secret.is_some())
        && pc_local_addresses(record).iter().all(|address| {
            address.parse::<IpAddr>().is_ok_and(|ip| {
                // Apple systems bind a tunnel's end to 127.0.0.1, which outlives it here.
                (cfg!(target_vendor = "apple") && ip.is_loopback())
                    || nightjar_policy::hosts::poll::is_wan_address(address)
            })
        })
}

fn has_own_way(record: &HostRecord) -> bool {
    if let Some(chosen) = &record.pinned_address {
        return away::has_own_way(Some(chosen), &[]);
    }
    away::has_own_way(typed(record), &record.other_addresses)
}

/// Whether a wake signal from a device on the subnets `own` usually finds the PC.
pub(super) fn wake_arrives(record: &HostRecord, own: &[Subnet]) -> bool {
    away::wake_arrives(is_away(record, own), typed(record))
}

/// Whether a device on the subnets `own` is on another network than the PC's home network. False
/// when that cannot be told: without a network here, or a PC whose address at home is not known,
/// unless it was never met at home at all.
fn is_away(record: &HostRecord, own: &[Subnet]) -> bool {
    // Its broadcast address may be this network's too: most home routers use the same few ranges.
    if !own.is_empty() && only_over_internet(record) {
        return true;
    }
    let addresses = pc_local_addresses(record);
    let known = !record.wake_broadcasts.is_empty()
        || addresses.iter().any(|address| {
            address
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(nightjar_policy::hosts::is_site_local_ipv4)
        });
    known && !own.is_empty() && !on_pc_network_in(own, &addresses, &record.wake_broadcasts)
}

/// Where a device on the subnets `own` is, for when the PC's path over the internet starts.
pub(super) fn whereabouts(record: &HostRecord, own: &[Subnet]) -> Whereabouts {
    if own.is_empty() {
        Whereabouts::NoNetwork
    } else if is_away(record, own) {
        Whereabouts::Away
    } else {
        Whereabouts::MaybeHome
    }
}

/// What to do about a paired PC that no address reached, `error` being the poll's words for it.
pub(super) fn advice(
    record: &HostRecord,
    info: Option<&ServerInfo>,
    error: &str,
    own: &[Subnet],
) -> Option<Advice> {
    // A pinned address is the only one tried, wherever this device is.
    if record.server_certificate.is_none()
        || record.pinned_address.is_some()
        || error == ANOTHER_PC_ANSWERS
    {
        return None;
    }
    away::advice(
        is_away(record, own),
        has_own_way(record),
        setup(record, info, internet_reply(record).as_ref()),
        nightjar_core::internet::path_failure(error),
    )
}

/// Notes that no address of `host` was reached, `error` being the poll's words for it, from a
/// device on the subnets `own`. The advice is worked out every time: a device that moved to
/// another network can get the same words there.
pub(super) fn unreached(host: &mut Host, error: String, own: &[Subnet]) {
    host.away_advice = advice(&host.record, host.info.as_ref(), &error, own);
    // The local endpoint of an Internet Play tunnel can outlive the tunnel
    // in the cached reply. Once disconnected, it looks like this PC.
    if let Some(info) = &mut host.info {
        info.connected_peer = None;
    }
    host.reach = Reach::Offline;
    host.error = Some(error);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn on(address: [u8; 4]) -> Vec<Subnet> {
        vec![Subnet {
            address: u32::from(Ipv4Addr::from(address)),
            prefix: 24,
        }]
    }

    /// Play over the internet on for this PC: the app's own switch is off until the settings are read.
    fn internet_on() -> Option<crate::config::Overrides> {
        Some(serde_json::from_str(r#"{"internet_play":true}"#).unwrap())
    }

    fn paired() -> HostRecord {
        HostRecord {
            address: "192.168.50.20".into(),
            server_certificate: Some("pinned".into()),
            ..HostRecord::default()
        }
    }

    #[test]
    fn only_another_network_than_the_pcs_gives_advice() {
        let pc = paired();
        let of = |record: &HostRecord, own: &[Subnet]| advice(record, None, "timed out", own);
        assert_eq!(of(&pc, &on([10, 20, 30, 5])), Some(Advice::SetUpAtHome));
        assert_eq!(of(&pc, &on([192, 168, 50, 37])), None, "at home");
        assert_eq!(of(&pc, &[]), None, "no network at all");

        let mut named = paired();
        named.address = "pc.example".into();
        assert_eq!(of(&named, &on([10, 20, 30, 5])), None, "home not known");
        let mut pinned = paired();
        pinned.pinned_address = Some(pinned.address.clone());
        assert_eq!(of(&pinned, &on([10, 20, 30, 5])), None);
        let mut unpaired = paired();
        unpaired.server_certificate = None;
        assert_eq!(of(&unpaired, &on([10, 20, 30, 5])), None);
        assert_eq!(
            advice(&pc, None, ANOTHER_PC_ANSWERS, &on([10, 20, 30, 5])),
            None
        );
    }

    #[test]
    fn a_vpn_address_leads_to_the_vpn() {
        let mut pc = paired();
        pc.other_addresses = vec!["100.101.102.103".into()];
        assert_eq!(
            advice(&pc, None, "timed out", &on([10, 20, 30, 5])),
            Some(Advice::CheckVpn)
        );
    }

    /// A friend's PC, joined through an invite: known by its public address or by this device's end
    /// of a tunnel.
    #[test]
    fn a_friends_pc_that_is_off_says_what_to_do() {
        let silent = "a direct internet path: the PC did not answer in time";
        let reply = format!(
            r#"{{"version":1,"enabled":true,"secret":"{}","externalIpv4":"203.0.113.5","ipv6":["2001:4860::5"],"mappedPorts":true,"ports":{{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#,
            "ab".repeat(32)
        );
        for address in ["203.0.113.5", "127.78.1.2", "2001:4860::5"] {
            let mut pc = paired();
            pc.address = address.into();
            pc.manual = true;
            pc.internet_play = Some(reply.clone());
            pc.settings = internet_on();
            // As its first answer leaves it.
            pc.sync_slots_from_shared();
            assert!(pc.manual_endpoint.is_some());
            // The friend's router uses the same range as the one here.
            pc.wake_broadcasts = vec!["192.168.50.255".into()];
            let here = on([192, 168, 50, 37]);
            assert_eq!(
                advice(&pc, None, silent, &here),
                Some(Advice::PcSilent),
                "{address}"
            );
            assert!(!has_own_way(&pc), "nobody typed {address}");
            assert!(!wake_arrives(&pc, &here), "{address}");
            assert_eq!(advice(&pc, None, silent, &[]), None, "no network at all");
            // A public address the player really typed stays theirs.
            let mut typed_in = pc.clone();
            typed_in.address = "8.8.4.4".into();
            typed_in.manual_endpoint = None;
            typed_in.sync_slots_from_shared();
            assert!(wake_arrives(&typed_in, &here));
            // Met on a local network once, by address or by name: that one is its home.
            for home in ["192.168.50.20", "pc.local"] {
                let mut met = pc.clone();
                met.other_addresses = vec![home.into()];
                assert_eq!(advice(&met, None, silent, &here), None, "{home}");
            }
        }
    }

    #[test]
    fn a_kept_key_makes_a_pc_ready_until_it_says_play_over_the_internet_is_off() {
        let readiness = |record: &HostRecord, info: Option<&ServerInfo>| summary(record, info).0;
        let mut pc = paired();
        assert_eq!(readiness(&pc, None), None);
        pc.internet_play = Some(format!(
            r#"{{"version":1,"enabled":true,"secret":"{}","ports":{{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#,
            "ab".repeat(32)
        ));
        assert!(setup(&pc, None, internet_reply(&pc).as_ref()).key);
        pc.settings = internet_on();
        let says = |version: u8| {
            ServerInfo::parse(
                &format!(
                    r#"<root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state><RustHostInternetPlayVersion>{version}</RustHostInternetPlayVersion></root>"#
                ),
                47989,
            )
            .unwrap()
        };
        assert_eq!(setup(&pc, Some(&says(1)), None).host_version, Some(1));
        assert_eq!(readiness(&pc, Some(&says(0))), Some(Readiness::TurnOnPc));

        // Nothing but the chosen address is tried, wherever this device is.
        assert_eq!(readiness(&pc, Some(&says(1))), Some(Readiness::Ready));
        pc.pinned_address = Some(pc.address.clone());
        assert_eq!(
            readiness(&pc, Some(&says(1))),
            Some(Readiness::AddressChosen)
        );
        pc.pinned_address = Some("100.101.102.103".into());
        assert_eq!(readiness(&pc, Some(&says(1))), None, "a VPN's address");
    }

    #[test]
    fn offline_tunnel_drops_its_cached_loopback_peer() {
        let mut hosts =
            super::super::Hosts::without_discovery(vec![paired()], std::sync::Arc::new(|| {}));
        let host = &mut hosts.list[0];
        let mut info = ServerInfo::parse(
            r#"<root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>"#,
            47989,
        )
        .unwrap();
        info.connected_peer = Some("127.0.0.1:47984".parse().unwrap());
        host.info = Some(info);
        unreached(host, "offline".into(), &[]);
        assert_eq!(host.info.as_ref().unwrap().connected_peer, None);
    }

    /// The PC is Offline as soon as its own addresses said so, and the row says what still runs.
    #[test]
    fn away_a_pc_reads_offline_and_looked_for_until_its_path_has_failed() {
        let mut pc = paired();
        pc.settings = internet_on();
        pc.internet_play = Some(format!(
            r#"{{"version":1,"enabled":true,"secret":"{}","ports":{{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#,
            "ab".repeat(32)
        ));
        let (away, home) = (on([10, 20, 30, 5]), on([192, 168, 50, 37]));
        assert_eq!(whereabouts(&pc, &away), Whereabouts::Away);
        assert_eq!(whereabouts(&pc, &home), Whereabouts::MaybeHome);
        assert_eq!(whereabouts(&pc, &[]), Whereabouts::NoNetwork);

        let mut hosts =
            super::super::Hosts::without_discovery(vec![pc], std::sync::Arc::new(|| {}));
        let host = &mut hosts.list[0];
        let mut poll = |path: &str, own: &[Subnet]| {
            unreached(host, format!("a direct internet path: {path}"), own);
            assert_eq!(host.reach, Reach::Offline);
            host.away_advice
        };
        for standing in ["not tried yet", "still looking for the PC"] {
            assert_eq!(poll(standing, &away), Some(Advice::Looking), "{standing}");
            assert_eq!(poll(standing, &home), None, "asleep at home: {standing}");
        }
        let silent = "the PC did not answer in time";
        assert_eq!(poll(silent, &away), Some(Advice::PcSilent));
    }

    /// The poll says the same words on both networks, and only the network tells them apart.
    #[test]
    fn a_failed_poll_goes_by_the_network_of_that_moment() {
        let mut hosts =
            super::super::Hosts::without_discovery(vec![paired()], std::sync::Arc::new(|| {}));
        let host = &mut hosts.list[0];
        let mut poll = |own: [u8; 4]| {
            unreached(host, "The PC did not answer.".into(), &on(own));
            assert_eq!(host.reach, Reach::Offline);
            host.away_advice
        };
        assert_eq!(poll([10, 20, 30, 5]), Some(Advice::SetUpAtHome));
        assert_eq!(poll([192, 168, 50, 37]), None, "back home");
        assert_eq!(poll([10, 20, 30, 5]), Some(Advice::SetUpAtHome));
    }
}
