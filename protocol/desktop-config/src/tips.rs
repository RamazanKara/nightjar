//! The stream tips on this device: the book of streams and answers with the change that can still
//! be undone (`tips.json`), and what surrounds the shared decision (`rubylight_native_api::advice`):
//! where a stream ran, what the settings offer, and one PC's setting changed and put back.
//!
//! A tip is written into the PC's own settings only. The main settings, profiles and games keep
//! theirs, and no other PC changes.

use rubylight_native_api::advice::{
    Answer, Book, Change, Codec, Finding, Here, Link, Pacing, Place, Record, mark,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{CodecPreference, FramePacing, HostRecord, Overrides, Settings, Store};
use crate::network_types::Network;
use nightjar_policy::advice::{Auto, TestSpeed};

/// Unix seconds, shared by the stream worker and Home.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// The settings a tip changes, and those that decide what a stream shows with them. A change of
/// any of them by hand silences the tips until a stream ran with it.
const KEYS: &[&str] = &[
    "codec",
    "bitrate_kbps",
    "lower_bitrate",
    "adaptive_quality",
    "fps",
    "width",
    "height",
    "native_scale",
    "hdr",
    "frame_pacing",
    "vrr",
    "vsync",
    "fractional_vsync",
    "upscaling",
    "decoder",
    "native_decoding",
];

/// A setting of one PC that a tip changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Changed {
    /// [`HostRecord::server_id`].
    host: String,
    key: String,
    /// The PC's own value before; `None` when it had none and followed the main settings.
    before: Option<Value>,
    after: Value,
    /// The player has read that it was changed: Home says it no more.
    #[serde(default)]
    closed: bool,
}

pub(crate) enum Restore {
    Changed,
    AlreadyBack,
    Different,
}

impl Changed {
    /// Selecting Manual on the PC's bitrate row may keep the exact rate the trial suggested.
    fn pinned(&self, host: &HostRecord) -> bool {
        self.key == "bitrate_kbps"
            && own_value(host, "lower_bitrate").and_then(Value::as_str)
                == Some(nightjar_policy::choices::LowerBitrate::Keep.as_str())
    }

    pub(crate) fn put_back_automatic(&self, host: &mut HostRecord) -> bool {
        !self.pinned(host) && self.put_back(host)
    }

    fn put_back(&self, host: &mut HostRecord) -> bool {
        if self.host != host.server_id() || own_value(host, &self.key) != Some(&self.after) {
            return false;
        }
        write(host, &self.key, self.before.clone());
        true
    }

    /// Apply exactly the same comparison to the latest file and to this window's last snapshot.
    /// Leave every unrelated field as it was written, including fields from a newer version.
    pub(crate) fn put_back_saved(
        &self,
        hosts: &mut Value,
        automatic: bool,
    ) -> std::io::Result<Restore> {
        let rows = hosts
            .as_array_mut()
            .ok_or_else(|| std::io::Error::other("expected a list of PCs"))?;
        for row in rows {
            let current = row["settings"].get(&self.key);
            if current != Some(&self.after) && current != self.before.as_ref() {
                continue;
            }
            let host = HostRecord::deserialize(&*row)?;
            if host.server_id() != self.host || (automatic && self.pinned(&host)) {
                continue;
            }
            if current == self.before.as_ref() {
                // The original save of the trial may itself have failed.
                return Ok(Restore::AlreadyBack);
            }
            // Re-serializing the whole layer would also migrate unrelated settings.
            if let Some(before) = &self.before {
                row["settings"][&self.key] = before.clone();
            } else if let Some(fields) = row["settings"].as_object_mut() {
                fields.remove(&self.key);
                if fields.is_empty() {
                    row["settings"] = Value::Null;
                }
            }
            return Ok(Restore::Changed);
        }
        Ok(Restore::Different)
    }
}

/// `tips.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tips {
    book: Book,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<Changed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    test: Option<TestSpeed>,
}

/// Where a stream ran, as the app knows it when it ends.
pub struct Ran<'a> {
    pub record: Record,
    pub decoder: &'a str,
    pub host: &'a HostRecord,
    /// The address the stream used.
    pub address: &'a str,
    pub network: &'a Network,
    /// The display's size and refresh rate.
    pub display: (u32, u32, u32),
    /// The settings in force for the PC, without its games' own.
    pub settings: &'a Settings,
    /// The played game's own settings, if any.
    pub game: Option<&'a Overrides>,
    pub now: u64,
}

fn settings_mark(settings: &Settings) -> String {
    let mut values = Overrides::default();
    values.capture(settings, KEYS);
    let text = serde_json::to_string(&values).unwrap_or_default();
    mark(&["settings", &text])
}

fn peer(host: &HostRecord) -> String {
    mark(&["pc", host.server_id()])
}

/// The network toward `address`: its kind, its name where the system tells it, and the part of the
/// address that names the network. Only its mark is kept.
pub fn network_mark(network: &Network, address: &str) -> String {
    let address = address.trim_matches(['[', ']']);
    let prefix = match address.parse() {
        Ok(std::net::IpAddr::V4(ip)) => {
            let [a, b, c, _] = ip.octets();
            format!("{a}.{b}.{c}")
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}")
        }
        Err(_) => address.to_ascii_lowercase(),
    };
    let ssid = network.ssid.as_deref().unwrap_or_default();
    mark(&["network", &format!("{:?}", link(network)), ssid, &prefix])
}

fn link(network: &Network) -> Link {
    if network.cellular || network.metered {
        Link::Metered
    } else if network.wifi {
        Link::Wifi
    } else if network.link_mbps > 0 {
        Link::Wired
    } else {
        Link::Unknown
    }
}

/// The setting `change` leads to, as the settings file spells it.
fn target(change: Change) -> Option<(&'static str, Value)> {
    let mut settings = Settings::default();
    let key = match change {
        Change::Codec { to, .. } => {
            settings.codec = match to {
                Codec::H264 => CodecPreference::H264,
                Codec::Hevc => CodecPreference::Hevc,
                Codec::Av1 => CodecPreference::Av1,
                Codec::Pyrowave | Codec::Unknown => return None,
            };
            "codec"
        }
        Change::Bitrate { to, .. } => {
            settings.bitrate_kbps = to;
            "bitrate_kbps"
        }
        Change::FrameRate { to, .. } => {
            settings.fps = to;
            "fps"
        }
        Change::Pacing { to, .. } => {
            settings.frame_pacing = match to {
                Pacing::Latency => FramePacing::Latency,
                Pacing::Balanced => FramePacing::Balanced,
                Pacing::Capped => FramePacing::CapFps,
                Pacing::Smoothest => FramePacing::Smoothness,
                Pacing::Other => return None,
            };
            "frame_pacing"
        }
        Change::Hdr { to, .. } => {
            settings.hdr = to;
            "hdr"
        }
        Change::Router => return None,
    };
    let mut one = Overrides::default();
    one.capture(&settings, &[key]);
    Some((key, one.value(key)?.clone()))
}

/// Sets or clears one of the PC's own values.
fn write(host: &mut HostRecord, key: &str, value: Option<Value>) {
    let mut own = host.settings.take().unwrap_or_default();
    own.set(key, value);
    host.settings = (!own.is_empty()).then_some(own);
}

fn own_value<'a>(host: &'a HostRecord, key: &str) -> Option<&'a Value> {
    host.settings.as_ref()?.value(key)
}

/// The bits of a PC's `ServerCodecModeSupport` for plain HEVC and AV1 (`nightjar_core::sdp`).
pub const HEVC_MODE: u32 = 0x0000_0100;
pub const AV1_MODE: u32 = 0x0001_0000;

/// The codecs a PC encodes. Every one encodes H.264.
pub fn codecs(modes: u32) -> Vec<Codec> {
    [
        (Codec::H264, true),
        (Codec::Hevc, modes & HEVC_MODE != 0),
        (Codec::Av1, modes & AV1_MODE != 0),
    ]
    .into_iter()
    .filter_map(|(codec, has)| has.then_some(codec))
    .collect()
}

/// What the settings and the PC offer for the tips. `codecs` are the ones the PC encodes.
pub fn here(
    settings: &Settings,
    codecs: &[Codec],
    display: (u32, u32, u32),
    automatic: bool,
) -> Here {
    let (width, height, hz) = display;
    Here {
        settings: settings_mark(settings),
        codecs: codecs.to_vec(),
        frame_rates: [60, 72, 90, 120, 144, 165, 240]
            .into_iter()
            .filter(|&rate| hz == 0 || rate <= hz)
            .collect(),
        screen_hz: (hz > 0).then_some(hz).into_iter().collect(),
        vrr: settings.vrr,
        pacings: if settings.vrr {
            Vec::new()
        } else {
            vec![Pacing::Latency, Pacing::Balanced, Pacing::Smoothest]
        },
        usual_kbps: nightjar_policy::bitrate::default_kbps(
            if settings.width == 0 {
                width
            } else {
                settings.width
            },
            if settings.height == 0 {
                height
            } else {
                settings.height
            },
            if settings.fps == 0 { hz } else { settings.fps },
        ),
        automatic_bitrate: automatic,
    }
}

impl Tips {
    /// Only the pickers with an Auto position delegate their choice. In particular, even a fresh
    /// installation has an explicit pacing preference on desktop.
    pub fn automatic(settings: &Settings, finding: &Finding) -> bool {
        Auto {
            codec: settings.codec == CodecPreference::Auto,
            bitrate: settings.bitrate_kbps == 0 && !settings.lower_bitrate.keeps(),
            frame_rate: settings.fps == 0,
            ..Auto::default()
        }
        .accepts(finding)
    }

    /// The saved tips; damaged ones, or those of another version, are empty.
    pub fn read(text: &str) -> Self {
        let mut changed = None;
        let mut test = None;
        let book = Book::read(text, |text| {
            let tips: Self = serde_json::from_str(text).ok()?;
            changed = tips.changed;
            test = tips.test;
            Some(tips.book)
        });
        Self {
            book,
            changed,
            test,
        }
    }

    /// Keep a completed Connection test. A delay-only test says nothing about throughput.
    pub fn tested(
        &mut self,
        pc: &HostRecord,
        address: &str,
        network: &Network,
        mbps: f64,
        at: u64,
    ) {
        if mbps.is_finite()
            && mbps > 0.
            && !pc.server_id().is_empty()
            && link(network) != Link::Unknown
        {
            self.test = Some(TestSpeed {
                peer: peer(pc),
                network: network_mark(network, address),
                kbps: (mbps * 1000.) as u32,
                at,
            });
        }
    }

    /// A fresh Auto start uses measurements on this PC and network only.
    pub fn start(&self, pc: &HostRecord, network: &Network, usual: u32, now: u64) -> u32 {
        self.start_on(pc.server_id(), &pc.address, network, usual, now)
    }

    /// Connection workers can use the selected endpoint without copying the entire paired record.
    pub fn start_on(
        &self,
        server: &str,
        address: &str,
        network: &Network,
        usual: u32,
        now: u64,
    ) -> u32 {
        if server.is_empty() || address.is_empty() || link(network) == Link::Unknown {
            return usual;
        }
        nightjar_policy::advice::measured_start(
            usual,
            &mark(&["pc", server]),
            &network_mark(network, address),
            now,
            self.test.as_ref(),
            self.book.records(),
        )
    }

    /// Adds an ended stream.
    pub fn add(&mut self, ran: Ran<'_>) {
        let (width, height, hz) = ran.display;
        let record = Record {
            ended: ran.now,
            place: Place {
                peer: peer(ran.host),
                network: network_mark(ran.network, ran.address),
                screen: mark(&["screen", &format!("{width}x{height}@{hz}")]),
                decoder: mark(&["decoder", ran.decoder]),
                system: String::new(),
                link: link(ran.network),
            },
            settings: settings_mark(ran.settings),
            own_settings: ran.record.own_settings || ran.game.is_some_and(|own| own.has(KEYS)),
            ..ran.record
        };
        self.book.add(record, ran.now);
        // Judged, or changed by hand: there is nothing left to take back.
        if self.book.checking().is_none() {
            self.changed = None;
        }
    }

    /// Whether a tip would be about `host`: the newest stream that counts came from it, or a change
    /// made for it is being checked.
    pub fn about(&self, host: &HostRecord) -> bool {
        let place = match self.book.checking() {
            Some((place, _)) => Some(place),
            None => self.book.newest().map(|record| &record.place),
        };
        place.is_some_and(|place| place.peer == peer(host))
    }

    pub fn peek(&self, here: &Here, now: u64) -> Option<Finding> {
        self.book.peek(here, now)
    }

    /// The tip is on the screen: counts the day.
    pub fn show(&mut self, here: &Here, now: u64) -> Option<Finding> {
        self.book.show(here, now)
    }

    /// The change made on a tip for `host`, while it can be undone.
    pub fn undoable(&self, host: &HostRecord) -> Option<Change> {
        let changed = self.changed.as_ref()?;
        let (place, change) = self.book.checking()?;
        (changed.host == host.server_id()
            && place.peer == peer(host)
            && !(self.book.automatic_trial() && changed.pinned(host))
            && own_value(host, &changed.key) == Some(&changed.after))
        .then_some(change)
    }

    /// [`Self::undoable`], until the player closed it.
    pub fn just_changed(&self, host: &HostRecord) -> Option<Change> {
        let open = self.changed.as_ref().is_some_and(|changed| !changed.closed);
        open.then(|| self.undoable(host)).flatten()
    }

    /// The player has read what was changed. The check goes on.
    pub fn close(&mut self) {
        if let Some(changed) = &mut self.changed {
            changed.closed = true;
        }
    }

    /// The player's answer to `finding`. True when `host`'s settings changed and need saving.
    pub fn answer(
        &mut self,
        finding: &Finding,
        answer: Answer,
        host: &mut HostRecord,
        now: u64,
    ) -> bool {
        self.respond(finding, answer, host, now, false)
    }

    /// The same single-setting change and Undo as accepting a suggestion, marked for rollback if
    /// the video fails on the next launch.
    pub fn apply_automatic(
        &mut self,
        finding: &Finding,
        settings: &Settings,
        host: &mut HostRecord,
        now: u64,
    ) -> bool {
        Self::automatic(settings, finding) && self.respond(finding, Answer::Accept, host, now, true)
    }

    fn respond(
        &mut self,
        finding: &Finding,
        answer: Answer,
        host: &mut HostRecord,
        now: u64,
        automatic: bool,
    ) -> bool {
        // Nothing to write, nothing to accept.
        let target = match answer {
            Answer::Accept => match target(finding.change) {
                Some(target) if peer(host) == finding.place.peer => Some(target),
                _ => return false,
            },
            Answer::Dismiss => None,
        };
        let accepted = if automatic {
            self.book.accept_automatic(&finding.id, now)
        } else {
            self.book.answer(&finding.id, answer, now)
        };
        if !accepted {
            return false;
        }
        let taken = self.changed.take();
        let Some((key, value)) = target else {
            return false;
        };
        if finding.missed
            && let Some(taken) = taken
            && taken.put_back(host)
        {
            return true;
        }
        let before = own_value(host, key).cloned();
        write(host, key, Some(value.clone()));
        if !finding.missed {
            self.changed = Some(Changed {
                host: host.server_id().to_owned(),
                key: key.to_owned(),
                before,
                after: value,
                closed: false,
            });
        }
        true
    }

    /// Takes the last change back. True when `host`'s settings changed and need saving; false when
    /// the player has set something else since, which stays.
    pub fn undo(&mut self, host: &mut HostRecord, now: u64) -> bool {
        if self.undoable(host).is_none() {
            return false;
        }
        self.book.undo(now);
        self.changed
            .take()
            .is_some_and(|changed| changed.put_back(host))
    }

    /// Failed video may undo the client's own trial, never a setting chosen by the player.
    pub fn undo_failed_trial(&mut self, host: &mut HostRecord, now: u64) -> bool {
        self.book.automatic_trial() && self.undo(host, now)
    }

    /// Also restore just that setting in the retry. A game or one-off command-line
    /// choice may have hidden the trial, in which case this failure cannot judge it.
    pub fn undo_failed_stream(
        &mut self,
        host: &mut HostRecord,
        game: (&str, i32),
        base: &Settings,
        active: &mut Settings,
        now: u64,
    ) -> bool {
        let Some(changed) = self.changed.as_ref() else {
            return false;
        };
        let key = changed.key.clone();
        if self
            .undoable(host)
            .and_then(target)
            .is_none_or(|(field, _)| field != key)
        {
            return false;
        }
        if host
            .app_settings(game.0, game.1)
            .is_some_and(|own| own.has(&[&key]))
        {
            return false;
        }
        let mut one = Overrides::default();
        one.capture(active, &[&key]);
        if one.value(&key) != Some(&changed.after) || !self.undo_failed_trial(host, now) {
            return false;
        }
        one.capture(&host.settings(base), &[&key]);
        *active = one.apply(active);
        true
    }

    /// Validate the setting saved with Undo against the change still being checked.
    pub(crate) fn pending(&self) -> Option<(&Changed, bool)> {
        let changed = self.changed.as_ref()?;
        let (place, change) = self.book.checking()?;
        let (key, after) = target(change)?;
        (place.peer == mark(&["pc", &changed.host]) && changed.key == key && changed.after == after)
            .then_some((changed, self.book.automatic_trial()))
    }
}

impl Store {
    /// Desktop and webOS retry with the previous setting only once the PC has it on disk.
    pub fn undo_failed_stream_tip(
        &self,
        host: &mut HostRecord,
        game: (&str, i32),
        base: &Settings,
        used_kbps: u32,
        active: &mut Settings,
        now: u64,
    ) -> std::io::Result<bool> {
        let mut retry = active.clone();
        let restored = self.restore_tip(host, |tips, pc| {
            // A mobile cap or an older decoder can have hidden a fixed PC bitrate.
            // Check the trial again under the same lock as its Undo.
            if let Some((_, Change::Bitrate { to, .. })) = tips.book.checking()
                && to != used_kbps
            {
                return false;
            }
            tips.undo_failed_stream(pc, game, base, &mut retry, now)
        })?;
        if restored {
            *active = retry;
        }
        Ok(restored)
    }
}

#[cfg(test)]
mod tests;
