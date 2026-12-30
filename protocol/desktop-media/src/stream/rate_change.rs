//! Mid-stream bitrate and frame-rate changes over 0x553C, on a stream whose DESCRIBE lists
//! them: the stream menu's requests, the client-hint bitrate controller's
//! (Lower bitrate's Lower it sooner, ticked once a second), and what the host answered.
//! Time is session-relative milliseconds.

use nightjar_core::http::AppRole;
use nightjar_policy::choices::LowerBitrate;
use nightjar_policy::client_hint;
use nightjar_policy::own_rate::own_rate;
use nightjar_policy::stats::Stats;
use rubylight_protocol::rate_change::{
    Outcome, RATE_CHANGE_MESSAGE_TYPE, RateChangeRequest, RateChangeResult, Reason, Status,
};

use super::negotiate::capped_bitrate;
use crate::strings::{tr, trf};

/// Time between two controller ticks.
pub const TICK_MS: u64 = 1000;
/// A request the host has not answered in this long is given up on, loudly.
pub const ANSWER_MS: u64 = 5000;

/// Whether the launch asks for rate changes (`rlRateChange=1`): full streams only.
pub fn asked_at_launch(role: AppRole) -> bool {
    role == AppRole::Stream
}

/// Whether the stream takes rate changes: the host listed 0x553C, which it does only for a
/// launch with `rlRateChange=1`, and the stream is a full one.
pub fn offered(host_control_messages: &[u16], role: AppRole) -> bool {
    asked_at_launch(role) && host_control_messages.contains(&RATE_CHANGE_MESSAGE_TYPE)
}

/// The stream menu's bitrate and rate controls. On a stream that takes 0x553C, "Change bitrate /
/// frame rate" replaces the HTTP bitrate row and the size editor's frame rate, so each shows once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuControls {
    /// "Change bitrate / frame rate".
    pub rate_change: bool,
    /// The bitrate field and "Apply bitrate" over HTTP.
    pub http_bitrate: bool,
    /// The 0x5532 size editor.
    pub size_editor: bool,
    /// The size editor's frame rate field.
    pub size_editor_fps: bool,
}

pub fn menu_controls(runtime_bitrate: bool, reconfigure: bool, rate_change: bool) -> MenuControls {
    MenuControls {
        rate_change,
        http_bitrate: runtime_bitrate && !rate_change,
        size_editor: reconfigure,
        size_editor_fps: reconfigure && !rate_change,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Menu,
    Hint,
    /// "Never: keep my bitrate": the stream's own bitrate, sent once so the PC stops lowering it.
    Keep,
    /// The query for the stream's bitrate as the PC counts it ([`RateChange::query_request`]).
    Query,
    /// The client-hint controller's question before its first change ([`client_hint::ASK`]).
    Ask,
}

/// What a result changed, for the stream to follow.
#[derive(Debug, Default, PartialEq)]
pub struct Answer {
    /// Shown as a toast.
    pub toast: Option<String>,
    /// The stream's bitrate after the result.
    pub bitrate_kbps: Option<u32>,
    /// The stream's rate after the result, when it changed.
    pub fps_millihz: Option<u32>,
    /// The bitrate the player set in the menu, which a reconnect keeps. Not the stream's any more
    /// when another one was set before the answer came.
    pub by_hand: Option<u32>,
    /// The PC applied or clamped a client bitrate change, so host link-rate/congestion stood back.
    pub took_bitrate: bool,
    /// The client-hint controller's change, now that it knows what the PC runs at.
    pub request: Option<RateChangeRequest>,
}

pub struct RateChange {
    next_serial: u32,
    /// Requests waiting for their result, with when they were sent and the bitrate they ask for (0
    /// for none).
    pending: Vec<(u32, Origin, u64, u32)>,
    /// The serial of the newest request whose result set the bitrate; 0 for none yet.
    bitrate_serial: u32,
    /// The next request's serial when the bitrate was last set another way ([`Self::bitrate_set`]).
    set_before: u32,
    hint: Option<client_hint::Bitrate>,
    /// The controller used at launch can be selected again after Manual or Keep.
    hint_available: bool,
    last_tick_ms: Option<u64>,
    /// "Never: keep my bitrate" is chosen and the takeover has not been sent yet.
    keep_pending: bool,
    /// The PC keeps this stream's bitrate: the takeover, the menu's Keep my bitrate or a bitrate
    /// the player chose in the menu went out (any bitrate change makes the PC stand back).
    kept: bool,
    /// The bitrate the player last chose in this stream's menu, which Keep my bitrate keeps.
    chosen_kbps: Option<u32>,
    /// The stream's bitrate at its start, which Keep my bitrate keeps when none was chosen: the
    /// PC's answer to the query once it came.
    configured_kbps: u32,
    /// The query is out and unanswered: the takeover and the client-hint controller wait for it.
    asking: bool,
    /// The query could not be sent at the start: when it goes once more.
    query_again_at: Option<u64>,
    query_retried: bool,
    /// The PC said it lowered the bitrate before the answer came ([`Self::pc_lowered`]).
    cut_before_answer: bool,
    /// The PC answered the query with the bitrate the stream started with
    /// ([`nightjar_policy::own_rate::OwnRate::counts_as_start`]).
    counts_as_start: bool,
    /// The client-hint controller asks before its first change
    /// ([`nightjar_policy::own_rate::OwnRate::ask_first`]).
    ask_first: bool,
    /// This client's cap on the stream's bitrate, 0 for none.
    limit_kbps: u32,
    /// The client-hint controller's optional codec detail floor, and the cut a reconnect returns
    /// it to, for its start from the PC's answer.
    floor_kbps: u32,
    resume_kbps: Option<u32>,
    bitrate_kbps: u32,
    fps_millihz: u32,
    /// The menu's fields.
    pub menu_kbps: u32,
    /// The menu's last request, its serial, bitrate and rate: of the menu's answers only this one's
    /// moves the slider, and only if the slider still stands there.
    asked: (u32, u32, u32),
    pub menu_fps: f64,
}

impl RateChange {
    /// `hint` runs the client-hint controller from the stream's bitrate. Neither it nor the menu
    /// asks for more than this client's cap `limit_kbps` (0 for none).
    pub fn new(
        bitrate_kbps: u32,
        fps_millihz: u32,
        hint: bool,
        limit_kbps: u32,
        now_ms: u64,
    ) -> Self {
        Self {
            next_serial: 1,
            pending: Vec::new(),
            bitrate_serial: 0,
            set_before: 0,
            hint: hint.then(|| client_hint::Bitrate::new(bitrate_kbps, limit_kbps, now_ms)),
            hint_available: hint,
            last_tick_ms: None,
            keep_pending: false,
            kept: false,
            chosen_kbps: None,
            configured_kbps: bitrate_kbps,
            asking: false,
            query_again_at: None,
            query_retried: false,
            cut_before_answer: false,
            counts_as_start: false,
            ask_first: false,
            limit_kbps,
            floor_kbps: 0,
            resume_kbps: None,
            bitrate_kbps,
            fps_millihz,
            menu_kbps: bitrate_kbps,
            asked: (0, bitrate_kbps, fps_millihz),
            menu_fps: f64::from(fps_millihz) / 1000.0,
        }
    }

    /// Sets an optional codec detail floor (such as PyroWave's `minimum_kbps`) on the client-hint
    /// controller, preserved when the controller restarts from the host's query answer.
    pub fn set_hint_floor_kbps(&mut self, floor_kbps: u32) {
        self.floor_kbps = floor_kbps;
        if let Some(hint) = &mut self.hint {
            hint.set_floor_kbps(floor_kbps);
        }
    }

    /// "Never: keep my bitrate": [`Self::takeover_request`] sends the stream's bitrate once.
    pub fn keep_bitrate(&mut self) {
        self.keep_pending = true;
    }

    /// A new session starts with the saved controller unless the player already set a
    /// bitrate in this stream. In that case Auto stays available but waits to be chosen.
    pub(super) fn for_session(
        kbps: u32,
        fps_millihz: u32,
        lower: LowerBitrate,
        limit_kbps: u32,
        manual: bool,
        resume_kbps: Option<u32>,
    ) -> Self {
        let mut rates = Self::new(kbps, fps_millihz, lower.client_hints(), limit_kbps, 0);
        if manual {
            rates.hint = None;
            // This number came from the PC's previous answer, already in its own units.
            rates.chosen_kbps = Some(kbps);
        }
        if manual || lower.keeps() {
            rates.keep_bitrate();
        } else if let Some(cut) = resume_kbps {
            rates.resume_hint(cut);
        }
        rates
    }

    /// The query (bitrate and rate 0), at the stream's start before anything that sets a
    /// bitrate: every PC that takes 0x553C answers it without changing anything, with the
    /// stream's bitrate as it counts it (Rubylight 6.0.1 and older in the encoder's unit, newer
    /// ones in the launch's). Keep my bitrate and the client-hint controller wait for the answer
    /// and start from it; without one in [`ANSWER_MS`] they go on as before.
    pub fn query_request(&mut self, now_ms: u64) -> RateChangeRequest {
        self.asking = true;
        eprintln!("nightjar: rate change: asking the PC what it counts this stream's bitrate as");
        self.request(Origin::Query, 0, 0, now_ms)
    }

    /// The query could not be sent: once more a second later ([`Self::query_again`]), then the
    /// stream goes on without it. Quietly, as the stream did before it asked.
    pub fn query_unsent(
        &mut self,
        request: &RateChangeRequest,
        error: &dyn std::fmt::Display,
        now_ms: u64,
    ) {
        self.take(request.serial);
        if !std::mem::replace(&mut self.query_retried, true) {
            eprintln!(
                "nightjar: rate change: the bitrate query could not be sent yet ({error}); trying again in a second"
            );
            self.query_again_at = Some(now_ms + TICK_MS);
        } else {
            eprintln!(
                "nightjar: rate change: the bitrate query could not be sent ({error}); the stream goes on from {} kbps",
                self.configured_kbps
            );
            self.asking = false;
        }
    }

    /// The PC said it lowered the bitrate for the network (a 0x5538 notice, limited or floor):
    /// an answer to the query that comes after it may hold that cut, so it is not used.
    pub fn pc_lowered(&mut self) {
        if self.asking {
            self.cut_before_answer = true;
        }
    }

    /// Syncs the client-hint baseline with a host `0x5538` notice before any client takeover.
    pub fn sync_host_link(&mut self, current_kbps: u32, ceiling_kbps: u32) {
        if let Some(hint) = &mut self.hint {
            hint.sync_host_link(current_kbps, ceiling_kbps);
        }
    }

    /// A bitrate set in this stream gives the next start the same picture, so the player may keep
    /// it. Not on Rubylight 6.0.1 and older, nor before the PC answered the query.
    pub fn counts_as_start(&self) -> bool {
        self.counts_as_start
    }

    /// While the query waits, the menu's bitrate cannot change the stream's: a number picked now
    /// would be in the setting's unit, which an older PC takes as its encoder's. The menu shows the
    /// control disabled until the answer, its timeout, or an answer that is not used.
    pub fn bitrate_locked(&self) -> bool {
        self.asking
    }

    /// The stream menu's change, as `Streaming::change_rates` sends it.
    pub fn menu_change(&mut self, now_ms: u64) -> Result<RateChangeRequest, String> {
        self.menu_request(now_ms)
    }
    /// The query once more, a second after it could not be sent.
    pub fn query_again(&mut self, now_ms: u64) -> Option<RateChangeRequest> {
        if !self.query_again_at.is_some_and(|at| now_ms >= at) {
            return None;
        }
        self.query_again_at = None;
        Some(self.request(Origin::Query, 0, 0, now_ms))
    }

    /// The one request that makes the PC's link-rate and congestion controllers stand back for
    /// this stream: the stream's own bitrate as a bitrate change (the PC stops lowering what a
    /// client has set). `None` once sent, while the query waits for its answer, or when "Never"
    /// is not chosen.
    pub fn takeover_request(&mut self, now_ms: u64) -> Option<RateChangeRequest> {
        if self.asking || !std::mem::take(&mut self.keep_pending) {
            return None;
        }
        self.kept = true;
        let kbps = self.keep_kbps();
        eprintln!(
            "nightjar: keep my bitrate: sending the stream's {kbps} kbps as a bitrate change so the PC stops lowering it"
        );
        Some(self.request(Origin::Keep, kbps, 0, now_ms))
    }

    /// The stream's tick: the takeover goes out with the first tick that saw video.
    pub fn takeover_on_tick(
        &mut self,
        recent_video: bool,
        now_ms: u64,
    ) -> Option<RateChangeRequest> {
        if !recent_video {
            return None;
        }
        self.takeover_request(now_ms)
    }

    /// What the stream menu's Keep my bitrate shows: the PC keeps this stream's bitrate (or will,
    /// once the takeover goes out) and no controller of this device steers it.
    pub fn kept(&self) -> bool {
        (self.kept || self.keep_pending) && !self.hint_active()
    }

    /// The stream menu's Keep my bitrate turned on: the bitrate the player last chose in this
    /// stream, else the stream's own, as one bitrate change, and this device's own lowering
    /// stops. `None` when the PC already keeps it, so nothing more goes out.
    pub fn keep_now(&mut self, now_ms: u64) -> Option<RateChangeRequest> {
        let steering = self.hint_active();
        self.hint = None;
        if !steering && (self.kept || self.keep_pending) {
            return None;
        }
        if self.asking {
            // From the stream's bitrate as the PC counts it: the takeover goes out after its answer.
            eprintln!(
                "nightjar: keep my bitrate (stream menu): goes out once the PC answered the bitrate query"
            );
            self.keep_pending = true;
            return None;
        }
        self.keep_pending = false;
        self.kept = true;
        let kbps = self.keep_kbps();
        eprintln!(
            "nightjar: keep my bitrate (stream menu): sending {kbps} kbps as a bitrate change so the PC stops lowering it"
        );
        Some(self.request(Origin::Keep, kbps, 0, now_ms))
    }

    /// The bitrate Keep my bitrate keeps, at the start and from the switch alike: the one the player
    /// last chose in this stream, else the one the stream started with (negotiated).
    fn keep_kbps(&self) -> u32 {
        self.chosen_kbps.unwrap_or(self.configured_kbps)
    }

    /// The stream menu's Keep my bitrate turned off: the switch shows off and nothing is sent.
    /// The PC has no message that gives it control back, so this stream keeps its bitrate.
    pub fn release(&mut self) {
        self.kept = false;
        self.keep_pending = false;
    }

    /// After an automatic reconnect: the client-hint controller returns to the rate the stream
    /// before had cut to.
    pub fn resume_hint(&mut self, kbps: u32) {
        self.resume_kbps = Some(kbps);
        if let Some(hint) = &mut self.hint {
            hint.resume_from(kbps);
        }
    }

    /// The client-hint controller steers this stream's bitrate.
    pub fn hint_active(&self) -> bool {
        self.hint.as_ref().is_some_and(|hint| !hint.stopped())
    }

    pub(super) fn hint_available(&self) -> bool {
        self.hint_available
    }

    /// A live change of controller leaves the negotiated bitrate, cap, codec floor
    /// and frame rate intact. The launch query still gates the first sample.
    pub(super) fn set_hint_enabled(&mut self, enabled: bool, now_ms: u64) {
        self.hint = (enabled && self.hint_available).then(|| {
            let mut hint = client_hint::Bitrate::new(self.bitrate_kbps, self.limit_kbps, now_ms);
            hint.set_floor_kbps(self.floor_kbps);
            if self.ask_first {
                hint.ask_first();
            }
            hint
        });
        self.last_tick_ms = None;
    }

    /// A new mode superseded a slider step that hadn't been sent yet. In particular
    /// a subsequent frame-rate change must not send that step along with it.
    pub(super) fn discard_slider_step(&mut self) {
        self.menu_kbps = self.unanswered_kbps().unwrap_or(self.bitrate_kbps);
    }

    /// The controller can still lower the bitrate before Automatic quality reduces the stream size.
    pub fn hint_has_room(&self) -> bool {
        self.hint
            .as_ref()
            .is_some_and(client_hint::Bitrate::has_room_before_quality_reduction)
    }

    /// A menu request waits for its result.
    pub fn menu_busy(&self) -> bool {
        self.pending
            .iter()
            .any(|(_, origin, ..)| *origin == Origin::Menu)
    }

    /// The bitrate the menu asked for last while the PC has not answered it, nor anything asked
    /// after it: what the stream will run at.
    fn unanswered_kbps(&self) -> Option<u32> {
        self.pending
            .iter()
            .rev()
            .find(|(serial, origin, _, kbps)| {
                *origin == Origin::Menu && *kbps > 0 && self.newest(*serial)
            })
            .map(|(.., kbps)| *kbps)
    }

    /// Whether no answer to a later request than `serial` has set the bitrate.
    fn newest(&self, serial: u32) -> bool {
        self.bitrate_serial == 0 || (serial.wrapping_sub(self.bitrate_serial) as i32) > 0
    }

    fn request(
        &mut self,
        origin: Origin,
        bitrate_kbps: u32,
        fps_millihz: u32,
        now_ms: u64,
    ) -> RateChangeRequest {
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.pending.push((serial, origin, now_ms, bitrate_kbps));
        RateChangeRequest {
            serial,
            bitrate_kbps,
            fps_millihz,
        }
    }

    /// The menu's request: only the fields that differ from the stream's, or from what the PC was
    /// just asked for. `Err` is a toast.
    pub fn menu_request(&mut self, now_ms: u64) -> Result<RateChangeRequest, String> {
        let fps_millihz = (self.menu_fps * 1000.0).round() as u32;
        if self.asking && self.menu_kbps != self.bitrate_kbps {
            eprintln!(
                "nightjar: rate change: {} kbps not sent: the PC has not said yet what it counts this stream's bitrate as",
                self.menu_kbps
            );
            self.menu_kbps = self.bitrate_kbps;
        }
        let running = self.unanswered_kbps().unwrap_or(self.bitrate_kbps);
        if self.menu_kbps != running {
            // The PC does not know this device's limit for mobile data.
            self.menu_kbps = capped_bitrate(self.menu_kbps, self.limit_kbps);
        }
        let bitrate = if self.menu_kbps != running {
            self.menu_kbps
        } else {
            0
        };
        // A rate already on its way is not asked for again with a bitrate: the PC would answer the
        // first request as superseded.
        let on_its_way = self.menu_busy() && self.asked.2 == fps_millihz;
        let fps = if fps_millihz != self.fps_millihz && !on_its_way {
            fps_millihz
        } else {
            0
        };
        if bitrate == 0 && fps == 0 {
            return Err(tr("The stream already runs at this bitrate and frame rate.").to_owned());
        }
        let request = RateChangeRequest {
            serial: 0,
            bitrate_kbps: bitrate,
            fps_millihz: fps,
        };
        if !request.valid() {
            return Err(tr("This stream cannot use the requested size or frame rate.").to_owned());
        }
        let request = self.request(Origin::Menu, bitrate, fps, now_ms);
        self.asked = (request.serial, self.menu_kbps, fps_millihz);
        Ok(request)
    }

    /// Once a second during the stream: the controller's request, if it wants a change.
    pub fn tick(&mut self, stats: &Stats) -> Option<RateChangeRequest> {
        // A change by hand goes first: the controller's would supersede it. Nor before the PC's
        // answer to the query: the controller starts from it.
        if self.menu_busy() || self.asking {
            return None;
        }
        let hint = self.hint.as_mut()?;
        if self
            .last_tick_ms
            .is_some_and(|at| stats.now_ms < at + TICK_MS)
        {
            return None;
        }
        self.last_tick_ms = Some(stats.now_ms);
        let kbps = hint.sample(stats)?;
        let origin = if kbps == client_hint::ASK {
            Origin::Ask
        } else {
            Origin::Hint
        };
        Some(self.request(origin, kbps, 0, stats.now_ms))
    }

    /// Gives up on requests the host has not answered within [`ANSWER_MS`]: their toast. The
    /// controller stops, as for a refusal.
    pub fn expire(&mut self, now_ms: u64) -> Option<String> {
        let mut toast = None;
        while let Some(at) = self
            .pending
            .iter()
            .position(|(_, _, sent, _)| now_ms >= sent + ANSWER_MS)
        {
            let (serial, origin, ..) = self.pending.remove(at);
            eprintln!("nightjar: rate change {serial} got no answer in {ANSWER_MS} ms");
            toast = Some(match origin {
                Origin::Menu => tr("The PC did not answer the rate change.").to_owned(),
                Origin::Hint => {
                    if let Some(hint) = &mut self.hint {
                        hint.refused();
                    }
                    trf(
                        "Loss-based bitrate stopped: {}",
                        &[&tr("the PC did not answer")],
                    )
                }
                Origin::Keep => {
                    eprintln!(
                        "nightjar: keep my bitrate: the PC did not answer; it may still lower the bitrate"
                    );
                    self.kept = false;
                    continue;
                }
                Origin::Ask => {
                    if let Some(hint) = &mut self.hint {
                        hint.host_runs_at(0);
                    }
                    continue;
                }
                Origin::Query => {
                    // Quietly, as before the query: the takeover and the controller start from the stream's own.
                    eprintln!(
                        "nightjar: rate change: the PC did not answer the bitrate query; the stream goes on from {} kbps",
                        self.configured_kbps
                    );
                    self.asking = false;
                    continue;
                }
            });
        }
        toast
    }

    /// `request` could not be sent: its toast. The controller stops, as for a refusal.
    pub fn send_failed(
        &mut self,
        request: &RateChangeRequest,
        error: &dyn std::fmt::Display,
    ) -> String {
        let origin = self.take(request.serial);
        if matches!(origin, Some(Origin::Hint | Origin::Ask)) {
            if let Some(hint) = &mut self.hint {
                hint.refused();
            }
            return trf("Loss-based bitrate stopped: {}", &[error]);
        }
        if origin == Some(Origin::Keep) {
            eprintln!(
                "nightjar: keep my bitrate: the change could not be sent ({error}); the PC may still lower the bitrate"
            );
            self.kept = false;
            return trf("Could not change the stream: {}", &[error]);
        }
        trf("Could not change the stream: {}", &[error])
    }

    fn take(&mut self, serial: u32) -> Option<Origin> {
        let at = self.pending.iter().position(|(s, ..)| *s == serial)?;
        Some(self.pending.remove(at).1)
    }

    /// Whether the bitrate set another way since the menu's request that `result` answers stands.
    /// Only a new bitrate asked for alone is answered at once and counts. With a frame rate the
    /// answer waits for the switch and names the bitrate from when the request came, and a refused
    /// bitrate set none.
    fn overtaken(&self, origin: Origin, result: &RateChangeResult) -> bool {
        let set_at_once = matches!(result.bitrate.status, Status::Applied | Status::Clamped)
            && result.fps.status == Status::Unchanged;
        origin == Origin::Menu
            && !set_at_once
            && (self.set_before.wrapping_sub(result.serial) as i32) > 0
    }

    /// The host's answer to one request.
    pub fn result(&mut self, result: &RateChangeResult, now_ms: u64) -> Answer {
        let Some(origin) = self.take(result.serial) else {
            eprintln!(
                "nightjar: rate change result for serial {} that is not pending, ignored",
                result.serial
            );
            return Answer::default();
        };
        if origin == Origin::Ask {
            // The stream still shows its own bitrate: the change's answer says what it runs at.
            let current = !self.menu_busy() && self.newest(result.serial);
            let runs_at = if current { result.bitrate_kbps } else { 0 };
            let change = self
                .hint
                .as_mut()
                .and_then(|hint| hint.host_runs_at(runs_at));
            return Answer {
                request: change.map(|kbps| self.request(Origin::Hint, kbps, 0, now_ms)),
                ..Answer::default()
            };
        }
        let may_hold_cut = self.query_retried || self.cut_before_answer;
        let own = own_rate(
            result.bitrate_kbps,
            result.own_kbps,
            self.configured_kbps,
            may_hold_cut,
        );
        if origin == Origin::Query && may_hold_cut && own.kbps == 0 {
            // Video ran before the PC handled it (a retried query), or the PC said it lowered the
            // bitrate first: the answer may be a cut, which would be kept for the whole stream.
            eprintln!(
                "nightjar: rate change: the PC's answer to the bitrate query ({} kbps) may hold a cut it made {}; the stream goes on from {} kbps",
                result.bitrate_kbps,
                if self.cut_before_answer {
                    "before it"
                } else {
                    "while the query waited to go out"
                },
                self.configured_kbps
            );
            self.asking = false;
            self.query_again_at = None;
            return Answer::default();
        }
        let mut result = *result;
        if origin == Origin::Query {
            // What the PC runs at meanwhile, below the stream's own, is its matter.
            result.bitrate_kbps = own.kbps;
        }
        let result = &result;
        let mut answer = Answer::default();
        let before_kbps = self.bitrate_kbps;
        // The host answers a request with a rate once its switch ran, with the bitrate it set
        // then, so a bitrate-only request sent after it is answered first: an older result keeps
        // the newer bitrate.
        let counts = result.bitrate_kbps > 0 && self.newest(result.serial);
        let overtaken = counts && self.overtaken(origin, result);
        if counts {
            if !overtaken {
                self.bitrate_serial = result.serial;
                self.bitrate_kbps = result.bitrate_kbps;
                answer.bitrate_kbps = Some(result.bitrate_kbps);
            }
            let (serial, asked_kbps, _) = self.asked;
            let slider_follows = if origin == Origin::Menu {
                (serial, asked_kbps) == (result.serial, self.menu_kbps)
            } else {
                self.unanswered_kbps().is_none()
            };
            if slider_follows {
                self.menu_kbps = self.bitrate_kbps;
            }
        }
        if result.fps_millihz > 0 && result.fps_millihz != self.fps_millihz {
            self.fps_millihz = result.fps_millihz;
            answer.fps_millihz = Some(result.fps_millihz);
        }
        self.menu_fps = f64::from(self.fps_millihz) / 1000.0;
        let changed = matches!(result.bitrate.status, Status::Applied | Status::Clamped);
        if origin != Origin::Query && changed {
            answer.took_bitrate = true;
        }
        match origin {
            // Answered above.
            Origin::Ask => {}
            Origin::Menu => {
                if changed && counts {
                    // A bitrate set by hand: the controller's range follows it.
                    if let Some(hint) = &mut self.hint {
                        hint.overridden(self.bitrate_kbps, now_ms);
                    }
                    answer.by_hand = Some(result.bitrate_kbps);
                    // The PC stands back for a bitrate the player chose, as for the takeover.
                    self.chosen_kbps = answer.by_hand;
                    self.kept = true;
                }
                let mut said = *result;
                if overtaken && changed {
                    // The stream no longer runs at it, and what set the other one said so.
                    said.bitrate = Outcome::UNCHANGED;
                }
                answer.toast = Some(menu_text(&said));
            }
            Origin::Keep => {
                eprintln!(
                    "nightjar: keep my bitrate: the PC answered {:?} at {} kbps{}",
                    result.bitrate.status,
                    result.bitrate_kbps,
                    if changed {
                        "; it no longer lowers the bitrate"
                    } else {
                        "; it may still lower the bitrate"
                    }
                );
                // Refused: the PC still lowers the bitrate, so the switch shows off and the notice may say so.
                if !changed {
                    self.kept = false;
                }
            }
            Origin::Query => {
                self.asking = false;
                self.query_again_at = None;
                self.counts_as_start = own.counts_as_start;
                self.ask_first = own.ask_first;
                if result.bitrate_kbps > 0 {
                    eprintln!(
                        "nightjar: rate change: the PC counts this stream's bitrate as {} kbps; keep my bitrate and the client-hint controller start from it",
                        result.bitrate_kbps
                    );
                    self.configured_kbps = result.bitrate_kbps;
                    // Unless a change by hand was answered first: the controller follows that one.
                    if answer.bitrate_kbps.is_some()
                        && let Some(hint) = &mut self.hint
                    {
                        *hint =
                            client_hint::Bitrate::new(result.bitrate_kbps, self.limit_kbps, now_ms);
                        if self.floor_kbps > 0 {
                            hint.set_floor_kbps(self.floor_kbps);
                        }
                        if self.ask_first {
                            hint.ask_first();
                        }
                        if let Some(kbps) = self.resume_kbps {
                            hint.resume_from(kbps);
                        }
                    }
                } else {
                    eprintln!(
                        "nightjar: rate change: the PC's answer to the bitrate query named no bitrate; the stream goes on from {} kbps",
                        self.configured_kbps
                    );
                }
                // It changed nothing: the stream follows only a count that differs from its own.
                if answer.bitrate_kbps == Some(before_kbps) {
                    answer.bitrate_kbps = None;
                }
            }
            Origin::Hint => {
                let Some(hint) = &mut self.hint else {
                    return answer;
                };
                if changed {
                    hint.applied(self.bitrate_kbps, now_ms);
                } else if result.bitrate.reason == Reason::Superseded {
                    // A change by hand replaced it; that one's result sets the range.
                    hint.overridden(self.bitrate_kbps, now_ms);
                } else {
                    hint.refused();
                    answer.toast = Some(trf(
                        "Loss-based bitrate stopped: {}",
                        &[&reason_text(result.bitrate.reason)],
                    ));
                }
            }
        }
        answer
    }

    /// The bitrate changed another way (by hand over HTTP): the controller's range follows, and the
    /// slider unless the PC still owes the menu an answer.
    pub fn bitrate_set(&mut self, kbps: u32, now_ms: u64) {
        self.set_before = self.next_serial;
        self.bitrate_kbps = kbps;
        if self.unanswered_kbps().is_none() {
            self.menu_kbps = kbps;
        }
        if let Some(hint) = &mut self.hint {
            hint.overridden(kbps, now_ms);
        }
    }

    /// The rate changed another way (a 0x5532 reconfigure).
    pub fn fps_set(&mut self, fps_millihz: u32) {
        self.fps_millihz = fps_millihz;
        self.menu_fps = f64::from(fps_millihz) / 1000.0;
    }
}

/// Whether the stream starts a bitrate controller of this device (the busy-network one, also for
/// automatic quality on a PC without `0x5538` link notices): never under Never or after a bitrate
/// the player chose.
pub fn own_lowering_at_start(
    manual_bitrate: bool,
    keep_bitrate: bool,
    adaptive_bitrate: bool,
    automatic_quality: bool,
    host_link_notice: bool,
) -> bool {
    nightjar_policy::quality::own_lowering_at_start(
        manual_bitrate,
        keep_bitrate,
        adaptive_bitrate,
        automatic_quality,
        host_link_notice,
    )
}

/// What the stream menu's Keep my bitrate shows; `None` hides it, on a PC that did not take this
/// stream's rate changes. Off while this device's busy-network controller steers the bitrate.
pub fn keep_switch(rates: Option<&RateChange>, adaptive_bitrate: bool) -> Option<bool> {
    rates.map(|rates| rates.kept() && !adaptive_bitrate)
}

/// Keep my bitrate as the main settings keep it: Lower bitrate's Never when on, The PC decides
/// when off, stored as choosing them in Settings stores them.
pub fn store_keep(settings: &mut crate::config::Settings, keep: bool) {
    settings.lower_bitrate = if keep {
        LowerBitrate::Keep
    } else {
        LowerBitrate::Off
    };
}

fn fps_text(fps_millihz: u32) -> String {
    let fps = f64::from(fps_millihz) / 1000.0;
    if fps_millihz.is_multiple_of(1000) {
        format!("{fps:.0}")
    } else {
        format!("{fps:.3}")
    }
}

fn reason_text(reason: Reason) -> &'static str {
    match reason {
        Reason::Invalid => tr("the request was not valid"),
        Reason::Disabled => tr("the PC does not change this stream’s rates"),
        Reason::Codec => tr("this stream’s codec keeps its rates"),
        Reason::HostLimit => tr("the PC’s limit"),
        Reason::EncoderLimit => tr("the encoder’s limit"),
        Reason::EncoderFailed => tr("the encoder could not run at it"),
        Reason::Superseded => tr("a later change replaced it"),
        Reason::None | Reason::Other => tr("the PC gave no reason"),
    }
}

/// The toast for a menu request's result: what became of each value asked for.
fn menu_text(result: &RateChangeResult) -> String {
    let mbps = f64::from(result.bitrate_kbps) / 1000.0;
    let fps = fps_text(result.fps_millihz);
    let bitrate = match result.bitrate.status {
        Status::Unchanged => None,
        Status::Applied => Some(trf("Bitrate set to {} Mbps.", &[&mbps])),
        Status::Clamped => Some(trf(
            "Bitrate limited to {} Mbps: {}.",
            &[&mbps, &reason_text(result.bitrate.reason)],
        )),
        Status::Refused => Some(trf(
            "Bitrate not changed: {}.",
            &[&reason_text(result.bitrate.reason)],
        )),
    };
    let rate = match result.fps.status {
        Status::Unchanged => None,
        Status::Applied => Some(trf("Frame rate set to {} fps.", &[&fps])),
        Status::Clamped => Some(trf(
            "Frame rate limited to {} fps: {}.",
            &[&fps, &reason_text(result.fps.reason)],
        )),
        Status::Refused => Some(trf(
            "Frame rate not changed: {}.",
            &[&reason_text(result.fps.reason)],
        )),
    };
    match (bitrate, rate) {
        (Some(a), Some(b)) => format!("{a} {b}"),
        (Some(text), None) | (None, Some(text)) => text,
        (None, None) => tr("The PC changed nothing.").to_owned(),
    }
}

#[cfg(test)]
mod tests;
