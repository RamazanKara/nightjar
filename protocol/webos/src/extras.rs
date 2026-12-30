//! The host's stream extras the Control Center offers on the TV, kept as the desktop keeps them
//! (`desktop-media/src/stream/quick_suspend.rs`, `dvr.rs`): Quick Suspend pauses the game on the
//! PC (control message 0x554B), Instant Replay saves the PC's last moments or records
//! (0x554A), and the stream's bitrate changes (0x553C). Each is offered only when the stream
//! announced its message. Also the PC's night mode and headphone surround switches.

use std::time::{Duration, Instant};

use nightjar_core::http::HostClient;
use nightjar_core::http::native_api::audio::{
    Audio, AudioWrite, HEADPHONE_SURROUND, NIGHT_MODE, reason,
};
use nightjar_core::http::native_api::radeon::{Change, ControlState, Value};
use nightjar_desktop_config::clips;
use nightjar_desktop_config::strings::{tr, trf};
use nightjar_policy::own_rate::own_rate;
use nightjar_policy::quick_suspend as policy;
use rubylight_protocol::quick_suspend::{
    ClientRequest, HostState as SuspendReport, Op as SuspendOp, State as Suspend,
};
use rubylight_protocol::rate_change::{RateChangeRequest, RateChangeResult, Status};
use rubylight_protocol::stream_dvr::{
    ClipResult, HostState as ReplayReport, Op as ReplayOp, Request as ReplayRequest,
    State as Replay,
};

#[derive(Default)]
pub struct QuickSuspend {
    pub offered: bool,
    state: Option<Suspend>,
    last_id: u32,
}

fn suspend_name(state: Suspend) -> &'static str {
    match state {
        Suspend::Unavailable => "unavailable",
        Suspend::Ready => "ready",
        Suspend::Suspended => "suspended",
        Suspend::Resuming => "resuming",
        Suspend::Refused => "refused",
    }
}

impl QuickSuspend {
    pub fn request(&mut self, op: SuspendOp) -> ClientRequest {
        self.last_id = self.last_id.wrapping_add(1).max(1);
        ClientRequest {
            flags: 0,
            request_id: self.last_id,
            op,
        }
    }

    /// The Power card: `Some(false)` offers Suspend game, `Some(true)` Resume game.
    pub fn tile(&self) -> Option<bool> {
        let name = suspend_name(self.state?);
        policy::tile(name).map(|_| policy::paused(name))
    }

    pub fn op_for(id: &str) -> SuspendOp {
        if id == policy::RESUME_TILE {
            SuspendOp::Resume
        } else {
            SuspendOp::Suspend
        }
    }

    pub fn is_tile(id: &str) -> bool {
        id == policy::RESUME_TILE || id == policy::SUSPEND_TILE
    }

    /// Takes the host's answer; the line to show, if any.
    pub fn answered(&mut self, report: SuspendReport) -> Option<String> {
        if report.state == Suspend::Refused {
            let ours = report.request_id != 0 && report.request_id == self.last_id;
            return ours.then(|| {
                let anti_cheat = report.anti_cheat.as_str();
                let words = policy::refusal_naming(report.reason.as_str(), anti_cheat);
                trf(words.en, &[&anti_cheat])
            });
        }
        let was_paused = self.state.is_some_and(|s| policy::paused(suspend_name(s)));
        self.state = Some(report.state);
        if policy::paused(suspend_name(report.state)) && !was_paused {
            return Some(tr(policy::PAUSED.en).to_owned());
        }
        (was_paused && report.state == Suspend::Ready).then(|| tr(policy::RESUMED.en).to_owned())
    }
}

#[derive(Default)]
pub struct InstantReplay {
    pub offered: bool,
    state: Option<Replay>,
    last_id: u32,
    /// The request that stops the recording: its clip is the recording.
    stop_id: Option<u32>,
}

impl InstantReplay {
    pub fn request(&mut self, op: ReplayOp) -> ReplayRequest {
        self.last_id = self.last_id.wrapping_add(1).max(1);
        if op == ReplayOp::StopRecord {
            self.stop_id = Some(self.last_id);
        }
        // 0: the clip length the host is set to.
        ReplayRequest {
            request_id: self.last_id,
            op,
            duration_secs: 0,
        }
    }

    /// The Clips cards: `Some(recording)` while the host offers clips for this stream.
    pub fn offer(&self) -> Option<bool> {
        let usable = !matches!(self.state, None | Some(Replay::Off | Replay::Unsupported));
        (self.offered && usable).then_some(self.state == Some(Replay::Recording))
    }

    pub fn recording(&self) -> bool {
        self.state == Some(Replay::Recording)
    }

    pub fn state(&mut self, report: ReplayReport) {
        self.state = Some(report.state);
    }

    pub fn clip(&self, clip: &ClipResult) -> String {
        clips::result_text(clip, self.stop_id == Some(clip.request_id))
    }
}

/// A bitrate change the PC has not answered in this long is given up on.
const RATE_ANSWER: Duration = Duration::from_secs(5);

/// Bitrate changes over the control stream, kept as the desktop keeps them
/// (`desktop-media/src/stream/rate_change.rs`). The PC counts such a bitrate as it counts a
/// start's. One sent over HTTP is its encoder's own, without error correction and sound: a
/// reconnect, or the next stream, started at that number looks worse.
#[derive(Default)]
pub struct Rates {
    pub offered: bool,
    last_serial: u32,
    /// The question for the stream's bitrate as the PC counts it.
    query: Option<u32>,
    /// The change on its way, and when it went out.
    change: Option<(u32, Instant)>,
    counts_as_start: bool,
}

impl Rates {
    fn serial(&mut self) -> u32 {
        self.last_serial = self.last_serial.wrapping_add(1).max(1);
        self.last_serial
    }

    /// Asks, at the stream's start, what the PC counts its bitrate as; it changes nothing.
    pub fn query(&mut self) -> RateChangeRequest {
        let serial = self.serial();
        self.query = Some(serial);
        RateChangeRequest::query(serial)
    }

    pub fn change(&mut self, kbps: u32, now: Instant) -> RateChangeRequest {
        let serial = self.serial();
        self.change = Some((serial, now));
        RateChangeRequest {
            serial,
            bitrate_kbps: kbps,
            fps_millihz: 0,
        }
    }

    /// Takes the PC's answer: for a change, the bitrate the stream runs at now or why it kept its
    /// own. `started_kbps` is the bitrate the stream was started with.
    pub fn answered(
        &mut self,
        result: &RateChangeResult,
        started_kbps: u32,
    ) -> Option<Result<u32, String>> {
        if self.query == Some(result.serial) {
            self.query = None;
            self.counts_as_start =
                own_rate(result.bitrate_kbps, result.own_kbps, started_kbps, false).counts_as_start;
            return None;
        }
        self.change.filter(|(serial, _)| *serial == result.serial)?;
        self.change = None;
        Some(match result.bitrate.status {
            Status::Applied | Status::Clamped => Ok(result.bitrate_kbps),
            Status::Unchanged | Status::Refused => Err(tr("the PC gave no reason").to_owned()),
        })
    }

    /// Gives up on a change the PC did not answer in [`RATE_ANSWER`]: true once.
    pub fn unanswered(&mut self, now: Instant) -> bool {
        let late = self
            .change
            .is_some_and(|(_, sent)| now.saturating_duration_since(sent) >= RATE_ANSWER);
        if late {
            self.change = None;
        }
        late
    }

    /// The change could not go out.
    pub fn unsent(&mut self) {
        self.change = None;
    }

    /// A bitrate set in this stream gives the next start the same picture, so it may be kept.
    pub fn counts_as_start(&self) -> bool {
        self.counts_as_start
    }
}

/// The PC's night mode and headphone surround (Rubylight's `/audio`), kept as the desktop keeps
/// them (`desktop-media/src/stream/menu_extras.rs`): read as the stream controls open, so they
/// show the PC's state, and changed live for this stream.
#[derive(Default)]
pub struct HostAudio {
    /// The switches the PC offers this device, from its native capabilities; None until read.
    offered: Option<Vec<&'static str>>,
    audio: Option<Audio>,
    /// The PC offers switches but didn't say their state.
    unread: bool,
    /// A read or a change is on its way.
    pub busy: bool,
}

/// What came back from the PC for [`HostAudio`].
pub enum AudioAnswer {
    Read {
        offered: Option<Vec<&'static str>>,
        audio: Result<Option<Audio>, String>,
    },
    Changed(Result<Audio, String>),
}

/// One switch as the stream controls show it.
pub struct Switch {
    pub id: &'static str,
    pub on: bool,
    pub enabled: bool,
    /// Why this stream doesn't apply it now.
    pub note: Option<String>,
}

pub fn audio_label(id: &str) -> &'static str {
    if id == NIGHT_MODE {
        tr("Night mode")
    } else {
        tr("Headphone surround")
    }
}

/// The switches the PC offers, read once per stream, and their state now.
pub fn read_host_audio(client: &HostClient, offered: Option<Vec<&'static str>>) -> AudioAnswer {
    let offered = match offered {
        Some(offered) => offered,
        None => match client.native_capabilities() {
            Ok(capabilities) => {
                let allowed = capabilities.permissions.view || capabilities.permissions.launch;
                [NIGHT_MODE, HEADPHONE_SURROUND]
                    .into_iter()
                    .filter(|id| allowed && capabilities.features.iter().any(|f| f == id))
                    .collect()
            }
            Err(e) => {
                return AudioAnswer::Read {
                    offered: None,
                    audio: Err(e.to_string()),
                };
            }
        },
    };
    let audio = if offered.is_empty() {
        Ok(None)
    } else {
        client.audio().map(Some).map_err(|e| e.to_string())
    };
    AudioAnswer::Read {
        offered: Some(offered),
        audio,
    }
}

/// Turns one switch on or off for this stream.
pub fn write_host_audio(client: &HostClient, id: &str, on: bool) -> AudioAnswer {
    let write = AudioWrite {
        changes: vec![Change {
            id: id.into(),
            value: Value::Bool(on),
        }],
    };
    AudioAnswer::Changed(
        client
            .write_audio(&write)
            .map_err(|e| crate::power::native_error(&e)),
    )
}

impl HostAudio {
    /// Whether opening the stream controls should read the switches: not while one is on its way,
    /// nor again once the PC said it offers none.
    pub fn wants_read(&self) -> bool {
        !self.busy && !self.offered.as_ref().is_some_and(Vec::is_empty)
    }

    pub fn offered(&self) -> Option<Vec<&'static str>> {
        self.offered.clone()
    }

    /// The offered switches the PC's answer has, in the PC's state.
    pub fn switches(&self) -> Vec<Switch> {
        let (Some(offered), Some(audio)) = (&self.offered, &self.audio) else {
            return Vec::new();
        };
        offered
            .iter()
            .filter_map(|&id| {
                let setting = audio.settings.iter().find(|s| s.id == id)?;
                Some(Switch {
                    id,
                    on: setting.value == Some(Value::Bool(true)),
                    enabled: setting.state == ControlState::Configurable && !self.busy,
                    note: match setting.reason.as_deref() {
                        None => None,
                        Some(reason::NEXT_STREAM) => Some(tr("Applies next stream").to_owned()),
                        Some(_) => setting.message.clone(),
                    },
                })
            })
            .collect()
    }

    /// The line the menu shows when the PC offers switches but their state couldn't be read.
    pub fn problem(&self) -> Option<&'static str> {
        self.unread
            .then(|| tr("The PC’s audio settings could not be read"))
    }

    pub fn shown(&self) -> bool {
        !self.switches().is_empty() || self.problem().is_some()
    }

    /// Takes the PC's answer; a failed change is the text to show.
    pub fn answered(&mut self, answer: AudioAnswer) -> Result<(), String> {
        self.busy = false;
        match answer {
            AudioAnswer::Read { offered, audio } => {
                if offered.is_some() {
                    self.offered = offered;
                }
                match audio {
                    Ok(audio) => {
                        self.audio = audio;
                        self.unread = false;
                    }
                    Err(error) => {
                        crate::logf!("the PC's audio settings were not read: {error}");
                        self.audio = None;
                        self.unread = self.offered.as_ref().is_some_and(|o| !o.is_empty());
                    }
                }
            }
            AudioAnswer::Changed(Ok(audio)) => self.audio = Some(audio),
            AudioAnswer::Changed(Err(error)) => {
                return Err(trf("Could not change the PC’s audio: {}", &[&error]));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_protocol::rate_change::{Outcome, Reason};

    #[test]
    fn a_refused_pause_names_the_anti_cheat_where_the_pc_does() {
        use rubylight_protocol::quick_suspend::{Name, Reason};
        let mut quick = QuickSuspend::default();
        let request = quick.request(SuspendOp::Suspend);
        let refused = |name: &str| SuspendReport {
            flags: 0,
            request_id: request.request_id,
            state: Suspend::Refused,
            reason: Reason::AntiCheatDetected,
            suspended_count: 0,
            suspended_since_unix_ms: 0,
            anti_cheat: Name::new(name),
        };
        let said = |quick: &mut QuickSuspend, name| quick.answered(refused(name)).unwrap();
        assert!(said(&mut quick, "BattlEye").contains("(BattlEye)"));
        assert_eq!(said(&mut quick, ""), tr(policy::REFUSALS[0].en));
    }

    fn answer(request: &RateChangeRequest, kbps: u32, bitrate: Outcome) -> RateChangeResult {
        RateChangeResult {
            serial: request.serial,
            bitrate_kbps: kbps,
            fps_millihz: 60_000,
            bitrate,
            fps: Outcome::UNCHANGED,
            own_kbps: 0,
        }
    }

    /// The PC started a 28 Mbps stream at 14 on a slow connection; with a limit of 20 set in the
    /// console, 20 is all it comes back to.
    #[test]
    fn a_careful_start_still_counts_as_the_start_but_a_limit_does_not() {
        for (running, own, kept) in [(14_000, 28_000, true), (14_000, 20_000, false)] {
            let mut rates = Rates::default();
            let query = rates.query();
            let said = RateChangeResult {
                own_kbps: own,
                ..answer(&query, running, Outcome::UNCHANGED)
            };
            assert_eq!(rates.answered(&said, 28_000), None);
            assert_eq!(rates.counts_as_start(), kept, "{running} of {own}");
        }
    }

    #[test]
    fn a_bitrate_is_kept_only_where_the_pc_counts_it_as_a_starts() {
        for (counted, kept) in [(20_000, true), (14_988, false)] {
            let mut rates = Rates::default();
            let query = rates.query();
            assert!(query.is_query() && !rates.counts_as_start());
            let said = rates.answered(&answer(&query, counted, Outcome::UNCHANGED), 20_000);
            assert_eq!(said, None, "it changed nothing");
            assert_eq!(rates.counts_as_start(), kept, "{counted}");
        }
    }

    #[test]
    fn a_change_is_answered_once_or_given_up_on() {
        let now = Instant::now();
        let mut rates = Rates::default();
        let query = rates.query();
        let change = rates.change(30_000, now);
        assert_eq!((change.bitrate_kbps, change.fps_millihz), (30_000, 0));
        assert_ne!(change.serial, query.serial);
        let limited = answer(&change, 25_000, Outcome::clamped(Reason::HostLimit));
        assert_eq!(rates.answered(&limited, 20_000), Some(Ok(25_000)));
        assert_eq!(rates.answered(&limited, 20_000), None);
        assert!(!rates.unanswered(now + RATE_ANSWER));

        let change = rates.change(30_000, now);
        let refused = answer(&change, 20_000, Outcome::refused(Reason::Other));
        assert!(rates.answered(&refused, 20_000).unwrap().is_err());

        let change = rates.change(30_000, now);
        assert!(!rates.unanswered(now));
        assert!(rates.unanswered(now + RATE_ANSWER));
        assert!(!rates.unanswered(now + RATE_ANSWER));
        let late = answer(&change, 30_000, Outcome::APPLIED);
        assert_eq!(rates.answered(&late, 20_000), None);
    }
}
