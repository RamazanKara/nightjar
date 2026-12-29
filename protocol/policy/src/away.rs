//! Playing a PC from outside its home network: whether a PC is set up for it ([`readiness`]), asked
//! before the player leaves home, and what to do when it cannot be reached from where this device is
//! now ([`advice`]). Each client shows its own translated words for the answers.

use std::net::IpAddr;

use crate::hosts::{is_overlay_ip, poll::is_wan_address};

/// Last paired reply, independent of which path the client actually uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivateNetworkHint {
    Pending,
    Shared,
}

/// Whether Play over the internet reaches a PC from other networks, and the step that is left if not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Readiness {
    /// Nothing is left to do.
    Ready = 0,
    /// The PC offers it; this device's setting is off.
    TurnOnHere = 1,
    /// The PC has it, turned off.
    TurnOnPc = 2,
    /// Both have it on, but this device was not on the PC's network since and has no key yet.
    ConnectAtHome = 3,
    /// The PC's streaming app has no such thing: a VPN is the way.
    NotOffered = 4,
    /// The player chose one address for the PC, which leads nowhere from outside: only that is tried.
    AddressChosen = 5,
}

/// What is known of Play over the internet for one PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    /// This device's setting, with the PC's override.
    pub on_here: bool,
    /// `HostCapabilities::internet_play_version` of the PC's last answer to this paired device: 0
    /// while the PC has it off, -1 without it. None when the PC gave no answer to go by.
    pub host_version: Option<i32>,
    /// The PC gave this device its key.
    pub key: bool,
    /// The player chose the one address this PC is tried at, so Play over the internet is not.
    pub pinned: bool,
}

/// How far `setup` is, or None while nothing is known of the PC. `own_way` is [`has_own_way`], of
/// the chosen address alone where there is one: a player with a VPN has no step left, so none is
/// named.
pub fn readiness(own_way: bool, setup: Setup) -> Option<Readiness> {
    let readiness = match setup.host_version {
        Some(0) => Readiness::TurnOnPc,
        None if !setup.key => return None,
        // A key it gave before it went back to such a version opens nothing.
        Some(version) if version < 0 => Readiness::NotOffered,
        _ if !setup.on_here => Readiness::TurnOnHere,
        _ if !setup.key => Readiness::ConnectAtHome,
        _ if setup.pinned => Readiness::AddressChosen,
        _ => Readiness::Ready,
    };
    (readiness == Readiness::Ready || !own_way).then_some(readiness)
}

/// Why the direct path over the internet failed, as far as it changes what to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathFailure {
    /// Not tried, or for a reason that is no advice.
    #[default]
    Unknown,
    /// The PC did not answer: off, asleep or without internet.
    PcSilent,
    /// The network this device is on lets no direct path through.
    NetworkBlocks,
    /// It is being tried, or the next check tries it: nothing failed yet.
    Looking,
}

/// What to do about a PC that cannot be reached from another network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Advice {
    /// Nothing leads to the PC from outside its network: set it up at home.
    SetUpAtHome = 0,
    /// The PC has an address outside its network, such as a VPN's: check the VPN.
    CheckVpn = 1,
    /// Turn on Play over the internet on this device.
    TurnOnHere = 2,
    /// Wake the PC or turn it on.
    PcSilent = 3,
    /// Use another network or a VPN.
    NetworkBlocks = 4,
    /// Nothing to do: the PC is still being looked for over the internet.
    Looking = 5,
}

/// What to do about an unreachable PC. `away` says that this device is on another network than the
/// PC's home network: at home, or when that is not known, there is no advice. `own_way` is
/// [`has_own_way`].
pub fn advice(away: bool, own_way: bool, setup: Setup, failure: PathFailure) -> Option<Advice> {
    if !away {
        return None;
    }
    if !setup.key || setup.host_version.is_some_and(|version| version <= 0) {
        return Some(if own_way {
            Advice::CheckVpn
        } else {
            Advice::SetUpAtHome
        });
    }
    if !setup.on_here {
        return Some(if own_way {
            Advice::CheckVpn
        } else {
            Advice::TurnOnHere
        });
    }
    match failure {
        PathFailure::Unknown => None,
        PathFailure::PcSilent => Some(Advice::PcSilent),
        PathFailure::NetworkBlocks => Some(Advice::NetworkBlocks),
        PathFailure::Looking => Some(Advice::Looking),
    }
}

/// Whether the player gave the PC a way in from outside: an address they typed that is a VPN's,
/// public or a public name, or a VPN address among the PC's `others`. Addresses the app found
/// out itself (the router's public one, global IPv6) say nothing of that.
pub fn has_own_way(typed: Option<&str>, others: &[String]) -> bool {
    typed.is_some_and(|address| is_vpn(address) || is_wan_address(address))
        || others.iter().any(|address| is_vpn(address))
}

fn is_vpn(address: &str) -> bool {
    address.parse::<IpAddr>().is_ok_and(is_overlay_ip)
        || address.trim_end_matches('.').ends_with(".ts.net")
}

/// Whether a wake signal sent from here usually finds the PC. It goes to the PC's own network; from
/// another one only the router can let it in, at a public address or name the player typed. A VPN
/// on the PC sleeps with it.
pub fn wake_arrives(away: bool, typed: Option<&str>) -> bool {
    !away || typed.is_some_and(|address| is_wan_address(address) && !is_vpn(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(on_here: bool, host_version: Option<i32>, key: bool) -> Setup {
        Setup {
            on_here,
            host_version,
            key,
            pinned: false,
        }
    }

    #[test]
    fn a_chosen_address_that_leads_nowhere_from_outside_is_the_last_step() {
        let chosen = |version, key| Setup {
            pinned: true,
            ..setup(true, version, key)
        };
        assert_eq!(
            readiness(false, chosen(Some(1), true)),
            Some(Readiness::AddressChosen)
        );
        assert_eq!(
            readiness(false, chosen(Some(0), true)),
            Some(Readiness::TurnOnPc),
            "on the PC first"
        );
        // A VPN's address reaches the PC, but not over the internet by itself.
        assert_eq!(readiness(true, chosen(Some(1), true)), None);
    }

    #[test]
    fn readiness_names_the_one_step_that_is_left() {
        let of = |on, version, key| readiness(false, setup(on, version, key));
        assert_eq!(of(true, Some(1), true), Some(Readiness::Ready));
        assert_eq!(of(false, Some(1), true), Some(Readiness::TurnOnHere));
        assert_eq!(of(true, Some(1), false), Some(Readiness::ConnectAtHome));
        // Off on the PC: the key it once gave opens nothing.
        assert_eq!(of(true, Some(0), true), Some(Readiness::TurnOnPc));
        assert_eq!(of(false, Some(0), false), Some(Readiness::TurnOnPc));
        assert_eq!(of(true, Some(-1), false), Some(Readiness::NotOffered));
        assert_eq!(of(true, Some(-1), true), Some(Readiness::NotOffered));
        // The PC did not answer since the app started: its key is what is known.
        assert_eq!(of(true, None, true), Some(Readiness::Ready));
        assert_eq!(of(true, None, false), None);
        // With a VPN nothing is missing, whatever the PC offers.
        for version in [Some(-1), Some(0), Some(1)] {
            assert_eq!(readiness(true, setup(true, version, false)), None);
        }
        assert_eq!(
            readiness(true, setup(true, Some(1), true)),
            Some(Readiness::Ready)
        );
    }

    #[test]
    fn at_home_there_is_no_advice_whatever_failed() {
        for failure in [
            PathFailure::Unknown,
            PathFailure::PcSilent,
            PathFailure::NetworkBlocks,
            PathFailure::Looking,
        ] {
            assert_eq!(
                advice(false, false, setup(true, Some(1), true), failure),
                None
            );
            assert_eq!(
                advice(false, true, setup(false, None, false), failure),
                None
            );
        }
    }

    #[test]
    fn away_the_advice_is_the_step_that_leads_to_the_pc() {
        let ready = setup(true, Some(1), true);
        let of = |own_way, setup, failure| advice(true, own_way, setup, failure);
        assert_eq!(
            of(false, setup(true, Some(0), false), PathFailure::Unknown),
            Some(Advice::SetUpAtHome)
        );
        assert_eq!(
            of(false, setup(true, None, false), PathFailure::Unknown),
            Some(Advice::SetUpAtHome)
        );
        assert_eq!(
            of(true, setup(true, Some(-1), false), PathFailure::Unknown),
            Some(Advice::CheckVpn)
        );
        assert_eq!(
            of(false, setup(false, Some(1), true), PathFailure::Unknown),
            Some(Advice::TurnOnHere)
        );
        // Turned off here on purpose: the VPN is this player's way.
        assert_eq!(
            of(true, setup(false, Some(1), true), PathFailure::Unknown),
            Some(Advice::CheckVpn)
        );
        assert_eq!(
            of(false, ready, PathFailure::PcSilent),
            Some(Advice::PcSilent)
        );
        assert_eq!(
            of(true, ready, PathFailure::NetworkBlocks),
            Some(Advice::NetworkBlocks)
        );
        // Nothing failed yet, and a VPN of the player's own changes nothing about that.
        for own_way in [false, true] {
            assert_eq!(
                of(own_way, ready, PathFailure::Looking),
                Some(Advice::Looking)
            );
        }
        // Without this device's key there is nothing to look for.
        assert_eq!(
            of(false, setup(true, None, false), PathFailure::Looking),
            Some(Advice::SetUpAtHome)
        );
        assert_eq!(of(false, ready, PathFailure::Unknown), None);
    }

    #[test]
    fn a_wake_signal_leaves_the_network_only_for_a_router_that_lets_it_in() {
        assert!(wake_arrives(false, None));
        assert!(wake_arrives(false, Some("192.168.1.20")));
        assert!(wake_arrives(true, Some("home.example.org")));
        assert!(wake_arrives(true, Some("9.9.9.9")));
        // The PC's own VPN client sleeps with the PC.
        for typed in [
            None,
            Some("192.168.1.20"),
            Some("100.101.102.103"),
            Some("pc.tail1234.ts.net"),
        ] {
            assert!(!wake_arrives(true, typed), "{typed:?}");
        }
    }

    #[test]
    fn only_an_address_the_player_gave_or_a_vpns_counts_as_a_way_in() {
        for typed in ["100.101.102.103", "pc.tail1234.ts.net", "home.example.org"] {
            assert!(has_own_way(Some(typed), &[]), "{typed}");
        }
        for typed in ["192.168.1.20", "gaming-pc.local", "gaming-pc"] {
            assert!(!has_own_way(Some(typed), &[]), "{typed}");
        }
        assert!(has_own_way(None, &["100.101.102.103".into()]));
        assert!(!has_own_way(None, &["2606:4700:4700::1111".into()]));
        assert!(!has_own_way(None, &[]));
    }
}
