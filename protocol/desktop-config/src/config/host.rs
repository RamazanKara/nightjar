//! Persisted paired host records, pace calibrations, layer source resolution, and address parsing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{Overrides, Profile, Settings};
use crate::controller_layers::{
    MappingLayers, PC_SCOPE, ScopeMaps, lenient_maps, remaps, without_empty,
};

use nightjar_policy::http::{App, ServerInfo};

pub use nightjar_policy::hosts::{
    ALIAS_MAX_CHARS, IdentityFile as Identity, NOTICE_FRAME_WARP_UNAVAILABLE,
    NOTICE_PYROWAVE_FALLBACK,
};

/// IDs are allocated locally and can be reused by an imported profile. The UUID
/// identifies the owner of a numeric shortcut even after the PC renumbers a game.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub id: u64,
    pub name: String,
    uuid: String,
}

// Earlier builds wrote bare profile numbers. They cannot establish identity.
fn known_profiles<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, GameProfile>, D::Error> {
    let choices = BTreeMap::<String, serde_json::Value>::deserialize(d)?;
    Ok(choices
        .into_iter()
        .filter_map(|(k, v)| Some((k, serde_json::from_value(v).ok()?)))
        .collect())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostRecord {
    pub pace: Option<PaceCalibration>,
    /// Local registry key. Use [`Self::server_id`] for serverinfo comparisons.
    pub unique_id: String,
    pub name: String,
    /// A name chosen on this device. The PC's own `name` keeps following what it reports.
    pub alias: Option<String>,
    /// This device's last explicit Home choice. Never a grant or a launch request.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub last_home_work: bool,
    /// The monitor of the PC this device's streams start on, by the ID the PC lists it under, or
    /// None for the PC's own choice (`nightjar_policy::launch_monitor`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_monitor: Option<String>,
    /// Last address that answered, then the others it was known by.
    pub address: String,
    pub http_port: u16,
    pub https_port: u16,
    pub other_addresses: Vec<String>,
    /// System VPN addresses reported by a paired host in `/serverinfo` (e.g. Tailscale,
    /// WireGuard, ZeroTier). Kept separate from typed/manual addresses and `other_addresses`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_vpn_addresses: Vec<String>,
    /// Other HTTP ports at its addresses that answered with this PC's unique ID, from a listing
    /// of it there that was merged into this one: a sighting at one of them is this PC.
    pub other_http_ports: Vec<u16>,
    /// The known address the user chose to always connect through, or None for the automatic
    /// pick (`address` first, then `other_addresses`), as Moonlight V+ PC's `pinnedAddress`.
    pub pinned_address: Option<String>,
    /// The WAN address that reaches the PC from outside its network, tried after the others
    /// (Moonlight's remote address): the PC's own `ExternalIP`, else this device's STUN answer
    /// when the PC was found on the LAN.
    pub remote_address: Option<String>,
    /// The certificate pinned at pairing (PEM); None while unpaired.
    pub server_certificate: Option<String>,
    pub mac: Option<String>,
    /// The MACs of the PC's other adapters and the subnet broadcasts that reach them, from its
    /// native `GET /wake` (`wol::targets`); kept so a PC that sleeps can be woken through them.
    pub wake_macs: Vec<String>,
    pub wake_broadcasts: Vec<String>,
    /// MACs the user added for the PC: an adapter that wakes it while the one paired over cannot
    /// (`wol::parse_macs`). What the PC lists never replaces them.
    pub own_wake_macs: Vec<String>,
    /// Added by hand rather than found on the network.
    pub manual: bool,
    pub settings: Option<Overrides>,
    pub app_settings: BTreeMap<String, Overrides>,
    /// Local named profile IDs for this PC's games. Never exported with the PC.
    #[serde(
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "known_profiles"
    )]
    pub app_profiles: BTreeMap<String, GameProfile>,
    /// The PC's own controller remaps under `pc` and its games' under `app_settings`' keys, over
    /// the main ones ([`crate::controller_layers`]).
    /// Share a snapshot with pending launches and reconnects. Only user edits copy the tree.
    #[serde(deserialize_with = "lenient_maps")]
    pub controller_maps: Arc<BTreeMap<String, ScopeMaps>>,
    /// The games whose stream quits them on the PC when the player leaves it, kept as Android's
    /// `AppQuitOnLeave` does: under `uuid:<uuid>` and `id:<id>`.
    pub quit_on_leave: BTreeSet<String>,
    /// The once-per-PC notices already shown for this PC, by Android's `HostNotices` names.
    pub notices: BTreeSet<String>,
    /// What this PC's answers to full chroma left: its last offered modes and whether it refused
    /// the last stream that asked (Android's `HostPackedModes`).
    pub full_chroma: nightjar_policy::full_chroma::Memory,
    /// The paired PC once offered the newer way to pair: it is paired again in no older one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pairs_by_pake: bool,
    /// What "Sound buffer: Automatic" settled on in this PC's streams, for the next one.
    #[serde(skip_serializing_if = "nightjar_policy::audio_memory::Memory::is_empty")]
    pub sound_memory: nightjar_policy::audio_memory::Memory,
    /// The PC's `/internet-play/v1` reply as it came, read on its network while paired: its
    /// rendezvous secret for this device, IPv6 addresses and forwarded ports, for reaching it
    /// from outside (`nightjar_core::internet`). None until a PC that offers it answered.
    pub internet_play: Option<String>,
    /// Typed Android endpoint slots and unknown fields in `hosts.json`, preserved losslessly when
    /// Desktop loads and saves records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_endpoint: Option<nightjar_policy::hosts::EndpointSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_endpoint: Option<nightjar_policy::hosts::EndpointSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_endpoint: Option<nightjar_policy::hosts::EndpointSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6_endpoint: Option<nightjar_policy::hosts::EndpointSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_endpoint: Option<nightjar_policy::hosts::EndpointSlot>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaceCalibration {
    pub pace_mbps: u32,
    pub client_link_mbps: u32,
    pub host_link_mbps: u32,
    pub wifi: bool,
    pub ssid: Option<String>,
    pub qualified: bool,
}

impl PaceCalibration {
    pub fn for_network(&self, network: &crate::network_types::Network, host_link: u32) -> u32 {
        if network.error.is_none()
            && self.client_link_mbps == network.link_mbps
            && self.host_link_mbps == host_link
            && self.wifi == network.wifi
            && (!self.wifi || (self.ssid.is_some() && self.ssid == network.ssid))
            && (1..=9999).contains(&self.pace_mbps)
        {
            self.pace_mbps
        } else {
            0
        }
    }
}

/// Check a response against a previously resolved server ID, including on worker threads.
pub fn verify_server_id(
    expected: &str,
    reported: &str,
) -> Result<(), nightjar_policy::http::Error> {
    if reported.is_empty() || reported != expected {
        return Err(nightjar_policy::http::Error::Malformed(
            crate::strings::tr("A different PC answered at this address.").to_owned(),
        ));
    }
    Ok(())
}

impl HostRecord {
    pub fn server_id(&self) -> &str {
        nightjar_policy::hosts::server_id(&self.unique_id, &self.extra)
    }

    /// Require the saved service's exact wire identity before using a paired response.
    pub fn check_server_id(&self, id: &str) -> Result<(), String> {
        verify_server_id(self.server_id(), id).map_err(|e| e.to_string())
    }

    pub fn set_host_key(&mut self, key: String, id: &str) {
        nightjar_policy::hosts::set_host_key(&mut self.unique_id, &mut self.extra, key, id);
    }

    /// Whether there is a MAC to wake the PC by: serverinfo's, one its `/wake` listed, or one the
    /// user added. Every wake gate asks this.
    pub fn can_wake(&self) -> bool {
        nightjar_policy::wol::can_wake(self.mac.as_deref(), &self.wake_macs, &self.own_wake_macs)
    }

    /// Keeps `text` as this device's name for the PC. Empty (or blank) restores the PC's own name.
    pub fn set_alias(&mut self, text: &str) {
        self.alias = nightjar_policy::hosts::HostNames::normalize_alias(Some(text), None);
    }

    pub fn settings(&self, global: &Settings) -> Settings {
        self.settings
            .as_ref()
            .map_or_else(|| global.clone(), |own| own.apply(global))
    }

    /// True the first time `notice` is shown for this PC, and remembered (Android's `HostNotices.claim`).
    pub fn claim_notice(&mut self, notice: &str) -> bool {
        self.notices.insert(notice.to_owned())
    }

    /// The PC has the feature again: if it loses it later, the notice is shown again. True when it was shown.
    pub fn reset_notice(&mut self, notice: &str) -> bool {
        self.notices.remove(notice)
    }

    /// What this PC keeps over the main settings and profiles: whether it has settings of its
    /// own, and for how many games (each saved under `id:`, and `uuid:` when it has one).
    pub fn own_settings(&self) -> (bool, usize) {
        let settings = self.app_settings.iter().filter(|(_, own)| !own.is_empty());
        let maps = self.controller_maps.iter().filter(|(_, own)| remaps(own));
        let scopes: BTreeSet<&str> = settings
            .map(|(key, _)| key.as_str())
            .chain(maps.map(|(key, _)| key.as_str()))
            .chain(self.app_profiles.keys().map(|key| {
                key.strip_prefix("id:")
                    .and_then(|s| s.split_once(':'))
                    .map_or(key.as_str(), |(id, _)| &key[..3 + id.len()])
            }))
            .collect();
        let count = |prefix: &str| scopes.iter().filter(|key| key.starts_with(prefix)).count();
        (
            self.settings.as_ref().is_some_and(|own| !own.is_empty()) || scopes.contains(PC_SCOPE),
            count("id:").max(count("uuid:")),
        )
    }

    /// Drops the PC's and its games' own settings, so they follow the profile or main settings.
    pub fn clear_own_settings(&mut self) {
        self.settings = None;
        self.app_settings.clear();
        self.app_profiles.clear();
        self.controller_maps = Arc::default();
    }

    /// The PC's own controller remaps, None without any.
    pub fn pc_maps(&self) -> Option<&ScopeMaps> {
        self.controller_maps.get(PC_SCOPE)
    }

    /// The game's own controller remaps, found as [`Self::app_settings`] are.
    pub fn game_maps(&self, uuid: &str, id: i32) -> Option<&ScopeMaps> {
        if uuid.is_empty() && id <= 0 {
            return None;
        }
        self.controller_maps.get(&app_key(uuid, id))
    }

    /// The remaps a stream of the game plays with, over the main ones.
    pub fn mapping_layers(&self, uuid: &str, id: i32) -> MappingLayers {
        MappingLayers {
            pc: self.pc_maps().cloned().unwrap_or_default(),
            game: self.game_maps(uuid, id).cloned().unwrap_or_default(),
        }
    }

    /// The remaps a stream of `app` plays with: of the game it leads to, which for "Resume" and
    /// "Running Game" is the one `info` reports running.
    pub fn stream_layers(&self, app: &App, info: Option<&ServerInfo>) -> MappingLayers {
        let running = info.map_or((0, None), |info| {
            (info.current_game, info.current_game_uuid.as_deref())
        });
        let (id, uuid) = app.played(running.0, running.1);
        self.mapping_layers(uuid, id)
    }

    /// Keep a second record's remaps wherever this one has none.
    pub fn merge_controller_maps(&mut self, other: Arc<BTreeMap<String, ScopeMaps>>) {
        if self.controller_maps.is_empty() {
            self.controller_maps = other;
        } else if !other.is_empty() {
            let saved = Arc::make_mut(&mut self.controller_maps);
            for (key, maps) in Arc::unwrap_or_clone(other) {
                saved.entry(key).or_insert(maps);
            }
        }
    }

    pub fn save_pc_maps(&mut self, maps: ScopeMaps) {
        self.save_maps(vec![PC_SCOPE.to_owned()], maps);
    }

    pub fn save_game_maps(&mut self, uuid: &str, id: i32, maps: ScopeMaps) {
        self.save_maps(app_keys(uuid, id), maps);
    }

    fn save_maps(&mut self, keys: Vec<String>, maps: ScopeMaps) {
        let maps = without_empty(maps);
        let saved = Arc::make_mut(&mut self.controller_maps);
        for key in keys {
            if maps.is_empty() {
                saved.remove(&key);
            } else {
                saved.insert(key, maps.clone());
            }
        }
    }

    pub fn app_settings(&self, uuid: &str, id: i32) -> Option<&Overrides> {
        if uuid.is_empty() && id <= 0 {
            return None;
        }
        self.app_settings.get(&app_key(uuid, id))
    }

    /// The UUID survives a rename. A numeric shortcut must also name the game,
    /// since the PC can reassign its number. Bare numbers from earlier builds are ambiguous.
    pub fn app_profile(&self, uuid: &str, id: i32, title: &str) -> Option<&GameProfile> {
        let key = if !uuid.is_empty() {
            app_key(uuid, id)
        } else if id > 0 && !title.is_empty() {
            format!("id:{id}:{title}")
        } else {
            return None;
        };
        self.app_profiles.get(&key)
    }

    pub fn save_app_profile(
        &mut self,
        uuid: &str,
        id: i32,
        title: &str,
        profile: Option<&Profile>,
    ) {
        let owner = if uuid.is_empty() {
            self.app_profile("", id, title)
                .map_or("", |p| p.uuid.as_str())
        } else {
            uuid
        }
        .to_owned();
        if !owner.is_empty() {
            self.app_profiles.retain(|_, p| p.uuid != owner);
        }
        let number = (id > 0 && !title.is_empty()).then(|| format!("id:{id}:{title}"));
        // Clear a number-only choice too when the game has since acquired a UUID.
        if let Some(key) = &number
            && self
                .app_profiles
                .get(key)
                .is_some_and(|p| p.uuid.is_empty())
        {
            self.app_profiles.remove(key);
        }
        if let Some(p) = profile {
            let choice = GameProfile {
                id: p.id,
                name: p.name.clone(),
                uuid: owner,
            };
            if !choice.uuid.is_empty() {
                self.app_profiles
                    .insert(app_key(&choice.uuid, id), choice.clone());
            }
            if let Some(key) = number {
                self.app_profiles.insert(key, choice);
            }
        }
    }

    pub fn rename_app_profile(&mut self, id: u64, old: &str, name: &str) {
        for p in self
            .app_profiles
            .values_mut()
            .filter(|p| p.id == id && p.name == old)
        {
            name.clone_into(&mut p.name);
        }
    }

    pub fn save_app_settings(&mut self, uuid: &str, id: i32, settings: Overrides) {
        for key in app_keys(uuid, id) {
            if settings.is_empty() {
                self.app_settings.remove(&key);
            } else {
                self.app_settings.insert(key, settings.clone());
            }
        }
    }

    /// Whether leaving this game's stream quits it. An ID can be reused for another game on hosts
    /// with UUIDs, so a known UUID decides alone.
    pub fn quits_on_leave(&self, uuid: &str, id: i32) -> bool {
        if !uuid.is_empty() {
            return self.quit_on_leave.contains(&app_key(uuid, 0));
        }
        id > 0 && self.quit_on_leave.contains(&app_key("", id))
    }

    pub fn set_quit_on_leave(&mut self, uuid: &str, id: i32, enabled: bool) {
        for key in app_keys(uuid, id) {
            if enabled {
                self.quit_on_leave.insert(key);
            } else {
                self.quit_on_leave.remove(&key);
            }
        }
    }

    /// Exports the shared flat host fields represented in `hosts.json`.
    pub fn to_shared_fields(&self) -> nightjar_policy::hosts::SharedHostFields {
        nightjar_policy::hosts::SharedHostFields {
            unique_id: self.unique_id.clone(),
            name: self.name.clone(),
            alias: self.alias.clone(),
            address: self.address.clone(),
            http_port: self.http_port,
            https_port: self.https_port,
            mac: self.mac.clone(),
            server_certificate: self.server_certificate.clone(),
            manual: self.manual,
            other_addresses: self.other_addresses.clone(),
            host_vpn_addresses: self.host_vpn_addresses.clone(),
            other_http_ports: self.other_http_ports.clone(),
            pinned_address: self.pinned_address.clone(),
            remote_address: self.remote_address.clone(),
            wake_macs: self.wake_macs.clone(),
            wake_broadcasts: self.wake_broadcasts.clone(),
            own_wake_macs: self.own_wake_macs.clone(),
            quit_on_leave: self.quit_on_leave.clone(),
            notices: self.notices.clone(),
            full_chroma: self.full_chroma.clone(),
            pairs_by_pake: self.pairs_by_pake,
            internet_play: self.internet_play.clone(),
            // What only the shared host manager keeps: this app polls and saves a list of its own.
            ..Default::default()
        }
    }

    /// Applies updated flat [`nightjar_policy::hosts::SharedHostFields`] back onto `self`.
    pub fn apply_shared_fields(&mut self, shared: &nightjar_policy::hosts::SharedHostFields) {
        self.unique_id = shared.unique_id.clone();
        self.name = shared.name.clone();
        self.alias = shared.alias.clone();
        self.address = shared.address.clone();
        self.http_port = shared.http_port;
        self.https_port = shared.https_port;
        self.mac = shared.mac.clone();
        self.server_certificate = shared.server_certificate.clone();
        self.manual = shared.manual;
        self.other_addresses = shared.other_addresses.clone();
        self.host_vpn_addresses = shared.host_vpn_addresses.clone();
        self.other_http_ports = shared.other_http_ports.clone();
        self.pinned_address = shared.pinned_address.clone();
        self.remote_address = shared.remote_address.clone();
        self.wake_macs = shared.wake_macs.clone();
        self.wake_broadcasts = shared.wake_broadcasts.clone();
        self.own_wake_macs = shared.own_wake_macs.clone();
        self.quit_on_leave = shared.quit_on_leave.clone();
        self.notices = shared.notices.clone();
        self.full_chroma = shared.full_chroma.clone();
        self.pairs_by_pake = shared.pairs_by_pake;
        self.internet_play = shared.internet_play.clone();
    }

    /// Typed Android endpoint slots preserved in `hosts.json`.
    pub fn slots(&self) -> nightjar_policy::hosts::HostSlots {
        nightjar_policy::hosts::HostSlots {
            local: self.local_endpoint.clone(),
            remote: self.remote_endpoint.clone(),
            manual: self.manual_endpoint.clone(),
            ipv6: self.ipv6_endpoint.clone(),
            pinned: self.pinned_endpoint.clone(),
        }
    }

    /// Writes typed endpoint slots back onto `self`.
    pub fn set_slots(&mut self, slots: &nightjar_policy::hosts::HostSlots) {
        self.local_endpoint = slots.local.clone();
        self.remote_endpoint = slots.remote.clone();
        self.manual_endpoint = slots.manual.clone();
        self.ipv6_endpoint = slots.ipv6.clone();
        self.pinned_endpoint = slots.pinned.clone();
    }

    /// Recomputes flat shared fields from populated Android endpoint slots.
    pub fn sync_shared_from_slots(&mut self) {
        let slots = self.slots();
        if slots.has_any() {
            let mut shared = self.to_shared_fields();
            nightjar_policy::hosts::sync_shared_from_slots(&mut shared, &slots);
            self.apply_shared_fields(&shared);
        }
    }

    /// Populates missing typed slots from legacy flat Desktop fields so cross-device sync is lossless.
    pub fn sync_slots_from_shared(&mut self) {
        let mut slots = self.slots();
        let shared = self.to_shared_fields();
        nightjar_policy::hosts::sync_slots_from_shared(&shared, &mut slots);
        self.set_slots(&slots);
    }

    /// Updates the typed primary endpoint slot (`ipv6`, `manual`, or `local`) directly so DHCP
    /// lease changes or mDNS promotions never leave stale addresses in `hosts.json` or WoL.
    pub fn set_primary_endpoint(&mut self, address: &str, port: u16) {
        let port = if port == 0 {
            nightjar_policy::hosts::DEFAULT_HTTP_PORT
        } else {
            port
        };
        let slot = nightjar_policy::hosts::EndpointSlot::new(address, port);
        if nightjar_policy::hosts::literal_ip(address).is_some_and(|ip| ip.is_ipv6()) {
            self.ipv6_endpoint = slot;
        } else if self.manual && self.local_endpoint.is_none() {
            self.manual_endpoint = slot;
        } else {
            self.local_endpoint = slot;
        }
    }

    /// Updates `remote_address` and `remote_endpoint` together so WAN IP changes stay synced.
    pub fn set_remote_endpoint(&mut self, address: String, port: u16) {
        let port = if port == 0 {
            nightjar_policy::hosts::DEFAULT_HTTP_PORT
        } else {
            port
        };
        self.remote_endpoint = nightjar_policy::hosts::EndpointSlot::new(&address, port);
        self.remote_address = Some(address);
    }

    /// Updates `pinned_address` and `pinned_endpoint` together (`None` clears both).
    pub fn set_pinned_endpoint(&mut self, address: Option<&str>, default_port: u16) {
        match address {
            None => {
                self.pinned_address = None;
                self.pinned_endpoint = None;
            }
            Some(addr) => {
                let default_port = if default_port == 0 {
                    nightjar_policy::hosts::DEFAULT_HTTP_PORT
                } else {
                    default_port
                };
                let port = [
                    &self.local_endpoint,
                    &self.manual_endpoint,
                    &self.ipv6_endpoint,
                    &self.remote_endpoint,
                ]
                .into_iter()
                .flatten()
                .find(|s| s.address == addr)
                .map_or(default_port, |s| s.port);
                self.pinned_address = Some(addr.to_owned());
                self.pinned_endpoint = nightjar_policy::hosts::EndpointSlot::new(addr, port);
            }
        }
    }
}

/// The layer a stream setting's value comes from, from the top: the game, the PC, the profile in
/// use, else the main settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Main,
    Profile(String),
    Pc,
    Game,
}

pub fn source(
    keys: &[&str],
    profile: Option<&Profile>,
    pc: Option<&Overrides>,
    game: Option<&Overrides>,
) -> Source {
    if game.is_some_and(|o| o.has(keys)) {
        Source::Game
    } else if pc.is_some_and(|o| o.has(keys)) {
        Source::Pc
    } else {
        profile
            .filter(|p| p.settings.has(keys))
            .map_or(Source::Main, |p| Source::Profile(p.name.clone()))
    }
}

fn app_key(uuid: &str, id: i32) -> String {
    if uuid.is_empty() {
        format!("id:{id}")
    } else {
        format!("uuid:{uuid}")
    }
}

/// The keys a game's own values are saved under: a known UUID decides alone when they are read.
fn app_keys(uuid: &str, id: i32) -> Vec<String> {
    let mut keys = Vec::new();
    if !uuid.is_empty() {
        keys.push(app_key(uuid, id));
    }
    if id > 0 {
        keys.push(app_key("", id));
    }
    keys
}

/// The part of a manual address to correct before trying to reach the PC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressError {
    Host,
    Port,
}

/// Splits "host", "host:port", "[v6]:port" or a bare IPv6 address.
pub fn parse_address(text: &str) -> Option<(String, Option<u16>)> {
    parse_manual_address(text).ok()
}

pub fn parse_manual_address(text: &str) -> Result<(String, Option<u16>), AddressError> {
    use AddressError::{Host, Port};

    let text = text.trim();
    if text.contains(['/', '\\', '?', '#', '@']) {
        return Err(Host);
    }
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or(Host)?;
        (
            host,
            if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':').ok_or(Host)?)
            },
        )
    } else if let Some((host, port)) = text.split_once(':')
        && !port.contains(':')
    {
        (host, Some(port))
    } else {
        (text, None)
    };
    if host.is_empty()
        || host.contains(['[', ']'])
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Host);
    }
    if host.contains(':') || text.starts_with('[') {
        // A zone on a link-local literal belongs to the host, including
        // when there are no brackets and its last field looks like a port.
        let literal = match host.split_once('%') {
            Some((_, "")) => return Err(Host),
            Some((ip, zone)) if !zone.contains(['%', ':']) => ip,
            _ => host,
        };
        if literal.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(Host);
        }
    }
    let port = port
        .map(|s| {
            if !s.bytes().all(|c| c.is_ascii_digit()) {
                return Err(Port);
            }
            s.parse::<u16>().ok().filter(|n| *n != 0).ok_or(Port)
        })
        .transpose()?;
    Ok((host.to_owned(), port))
}
