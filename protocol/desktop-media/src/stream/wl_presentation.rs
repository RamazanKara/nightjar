//! What reaches the glass on Wayland: one `wp_presentation` feedback per presented picture tells
//! when the compositor showed it (or that it never did) and how: on a vertical blank (VSYNC) and
//! straight from our buffer without a composition pass (ZERO_COPY). Modelled on Nonary's
//! moonlight-qt fork (`waylandfeedback/wayland.cpp`): SDL's wl_display and wl_surface, a private
//! event queue whose objects are created through a display wrapper (so SDL's event thread never
//! dispatches them), one request before each present (the swap's own commit carries it), and a
//! bounded socket wait while a picture is due. libwayland-client is the one SDL loaded.
//! X11, and compositors without the protocol, get a clean "not offered" and nothing else.

use super::stage_times::percentile;

/// `wp_presentation_feedback.kind` bits.
pub const VSYNC: u32 = 0x1;
pub const HW_CLOCK: u32 = 0x2;
pub const HW_COMPLETION: u32 = 0x4;
pub const ZERO_COPY: u32 = 0x8;

/// A feedback unanswered this long is given up, as Nonary does (a hidden window gets none).
pub const TIMEOUT_NS: u64 = 250_000_000;
/// Requests in flight at most; the oldest is given up beyond it.
pub const MAX_PENDING: usize = 32;

/// Stands for a generated picture (`frame_gen`) in place of a frame number of the stream's.
pub const GENERATED: u32 = u32::MAX;
/// The frame number of the held picture shown again, for the menu, the overlay or the pointer.
#[cfg(target_os = "linux")]
pub const HELD: u32 = u32::MAX - 1;

/// How one presented picture went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// On the glass `to_glass_ns` after the feedback request (None when the compositor's clock is not
    /// a monotonic one), with the feedback's kind bits.
    Presented {
        to_glass_ns: Option<u64>,
        flags: u32,
    },
    /// Replaced before it was shown.
    Discarded,
    /// No answer within [`TIMEOUT_NS`], or more than [`MAX_PENDING`] waiting.
    Unanswered,
}

/// One answered request: the stream's frame number, the PC's time for its picture (RTP, 90 kHz),
/// when it was decoded (session clock, µs), when feedback was requested (session clock, µs), and the outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub frame: u32,
    pub rtp: u32,
    pub ready_us: u64,
    pub requested_us: u64,
    pub refresh_ns: u32,
    pub outcome: Outcome,
}

impl Shown {
    /// When the picture reached the glass on the session clock, if known.
    pub fn glass_us(&self) -> Option<u64> {
        match self.outcome {
            Outcome::Presented {
                to_glass_ns: Some(ns),
                ..
            } => Some(self.requested_us + ns / 1000),
            _ => None,
        }
    }
}

/// The kind bits by name, `|`-separated, for the timing CSV.
pub fn flag_names(flags: u32) -> String {
    let mut out = String::new();
    write_flag_names(&mut out, flags);
    out
}

pub(crate) fn write_flag_names(out: &mut String, flags: u32) {
    let names = [
        (VSYNC, "vsync"),
        (HW_CLOCK, "hw_clock"),
        (HW_COMPLETION, "hw_completion"),
        (ZERO_COPY, "zero_copy"),
    ];
    let mut separator = "";
    for (bit, name) in names {
        if flags & bit != 0 {
            out.push_str(separator);
            out.push_str(name);
            separator = "|";
        }
    }
}

/// Present to glass from the feedback's timestamp and the request's, both in the compositor's
/// clock (ns). A clock other than CLOCK_MONOTONIC or CLOCK_MONOTONIC_RAW can jump, and a
/// timestamp before the request is not this present's: both give None.
pub fn to_glass_ns(monotonic: bool, requested_ns: u64, presented_ns: u64) -> Option<u64> {
    (monotonic && presented_ns >= requested_ns).then(|| presented_ns - requested_ns)
}

/// The 64-bit seconds of a `presented` event and its nanoseconds as one count, None when out of range.
pub fn timestamp_ns(seconds_hi: u32, seconds_lo: u32, nanoseconds: u32) -> Option<u64> {
    let seconds = u64::from(seconds_hi) << 32 | u64::from(seconds_lo);
    if nanoseconds >= 1_000_000_000 {
        return None;
    }
    seconds
        .checked_mul(1_000_000_000)?
        .checked_add(u64::from(nanoseconds))
}

/// Histogram resolution and range of present to glass (longer counts in the last bucket); the
/// same 10 µs buckets as `stage_times`.
const BUCKET_US: u32 = 10;
const BUCKETS: usize = 10_000;

/// The stream's tally for the end-of-stream line.
pub struct Stats {
    presented: u64,
    discarded: u64,
    unanswered: u64,
    zero_copy: u64,
    vsync: u64,
    glass: Vec<u32>,
    timed: usize,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            presented: 0,
            discarded: 0,
            unanswered: 0,
            zero_copy: 0,
            vsync: 0,
            glass: vec![0; BUCKETS],
            timed: 0,
        }
    }
}

impl Stats {
    pub fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Presented { to_glass_ns, flags } => {
                self.presented += 1;
                self.zero_copy += u64::from(flags & ZERO_COPY != 0);
                self.vsync += u64::from(flags & VSYNC != 0);
                if let Some(ns) = to_glass_ns {
                    let us = (ns / 1000).min(u64::from(u32::MAX)) as u32;
                    self.glass[((us / BUCKET_US) as usize).min(BUCKETS - 1)] += 1;
                    self.timed += 1;
                }
            }
            Outcome::Discarded => self.discarded += 1,
            Outcome::Unanswered => self.unanswered += 1,
        }
    }

    /// `presentation: zero-copy x%, vsync y%, present-to-glass p50/p95 a/b ms over n presents (...)`.
    pub fn line(&self) -> String {
        let tail = format!(
            "{} discarded, {} unanswered",
            self.discarded, self.unanswered
        );
        if self.presented == 0 {
            return format!("presentation: no picture reported shown ({tail})");
        }
        let share = |n: u64| n as f64 * 100.0 / self.presented as f64;
        let glass = if self.timed == 0 {
            "present-to-glass unknown (the compositor's clock is not monotonic)".to_owned()
        } else {
            let at = |p| f64::from(percentile(&self.glass, self.timed, p)) / 1000.0;
            format!("present-to-glass p50/p95 {:.2}/{:.2} ms", at(50), at(95))
        };
        format!(
            "presentation: zero-copy {:.1}%, vsync {:.1}%, {glass} over {} presents ({tail})",
            share(self.zero_copy),
            share(self.vsync),
            self.presented
        )
    }
}

#[cfg(target_os = "linux")]
mod wait;
#[cfg(target_os = "linux")]
pub use wait::wake;

#[cfg(target_os = "linux")]
impl super::Streaming {
    /// An answer can arrive before any SDL event. Read into the display's queues,
    /// then leave SDL and the presenter to dispatch their own callbacks as usual.
    pub fn wait_for_presentation(&self, limit: std::time::Duration) -> bool {
        if !self.turns {
            return false;
        }
        let now = nightjar_core::session::now_us();
        let Some(until) = self.glass_turn_us(now) else {
            return false;
        };
        let Some(Ok(feedback)) = &self.glass.feedback else {
            return false;
        };
        feedback.read(Some(
            limit.min(std::time::Duration::from_micros(until - now)),
        ));
        true
    }
}

#[cfg(target_os = "linux")]
pub use wayland::Feedback;

/// A stream's feedback: opened on its first picture, a request per picture, the answers tallied.
#[cfg(target_os = "linux")]
#[derive(Default)]
pub struct Glass {
    feedback: Option<Result<Feedback, String>>,
    /// The picture the coming present shows: its frame number, RTP timestamp and decode time (session
    /// clock, µs).
    next: Option<(u32, u32, u64)>,
    stats: Stats,
    /// Generated pictures shown, until they are asked for.
    generated: u32,
    /// The last present, for the next one to wait for.
    pub(super) turn: super::glass_turn::GlassTurn,
    evenness: super::evenness::Evenness,
    /// The display's lowest VRR rate, read when a line first asks (`drm_vrr::vrr_floor_hz`).
    floor_hz: std::cell::OnceCell<Option<f64>>,
    /// When the last picture was reported on the glass with a time (session clock, µs).
    last_timed_us: Option<u64>,
    /// The actual glass presentation timestamp of the last shown picture (session clock, µs).
    last_glass_us: Option<u64>,
    /// The compositor's reported display refresh period (ns) from the last presented event.
    last_refresh_ns: Option<u32>,
    /// Ignore feedback requested on a previous display, even if it arrives after the move.
    display_since_us: u64,
    /// The first request since the last answer with a time or for a replaced picture (session
    /// clock, µs).
    unanswered_us: Option<u64>,
    /// What the compositor says about direct scanout, opened with the feedback; None while
    /// switched off (`NIGHTJAR_WAYLAND_SCANOUT_PROBE=0`) or before the first picture.
    scanout: Option<Result<super::wl_scanout::Probe, String>>,
    /// The swapchain as of the last pictures.
    facts: super::wl_scanout::SwapFacts,
    pictures: u64,
    /// The display's shortest refresh (µs), 0 while unknown.
    refresh_us: u64,
    /// Whether the compositor throws pictures away that ask for tearing.
    tearing: super::present::TearingWatch,
    tearing_loss: Option<super::present::TearingLoss>,
    /// The log said that the renderer went on tearing all the same (`Streaming::leave_tearing`).
    pub(super) still_tears_said: bool,
}

/// Logs how many presents may be on their way now, if that changed (`GlassTurn::at_a_time`).
#[cfg(target_os = "linux")]
fn say_turns(before: Option<usize>, now: Option<usize>) {
    if now != before {
        eprintln!(
            "nightjar: pacing: from now on {} to the screen",
            match now {
                Some(1) => "one present at a time is on its way".to_owned(),
                Some(n) => format!("up to {n} presents are on their way"),
                None => "as many presents as fit are on their way".to_owned(),
            }
        );
    }
}

#[cfg(target_os = "linux")]
impl Glass {
    pub fn reset_timing(&mut self, now_us: u64) {
        self.display_since_us = now_us;
        self.unanswered_us = None;
        self.turn = Default::default();
        self.last_timed_us = None;
        self.last_glass_us = None;
        self.last_refresh_ns = None;
        self.tearing.new_display();
        self.evenness.new_display();
        self.floor_hz = std::cell::OnceCell::new();
        self.tearing_loss = None;
    }

    /// The display's shortest refresh interval (µs), which the answers are read against.
    pub fn set_refresh_us(&mut self, refresh_us: Option<i64>) {
        self.refresh_us = refresh_us.map_or(0, |us| us.max(0) as u64);
    }

    /// Whether the compositor threw a clear share of the pictures away since the last call.
    pub fn take_tearing_loss(&mut self) -> Option<super::present::TearingLoss> {
        self.tearing_loss.take()
    }

    /// The coming present shows frame `frame`, which the PC stamped `rtp`, decoded at `ready_us`.
    pub fn next_picture(&mut self, frame: u32, rtp: u32, ready_us: u64) {
        self.next = Some((frame, rtp, ready_us));
    }

    /// Right before the present: asks for its feedback if it shows a picture (`next_picture`).
    pub fn request(&mut self, window: *mut sdl3_sys::everything::SDL_Window, now_us: u64) {
        let next = self.next.take();
        self.tearing
            .presented(next.map(|(frame, ..)| frame), now_us);
        let Some((frame, rtp, ready_us)) = next else {
            return;
        };
        self.evenness.presented(frame, rtp);
        if self.feedback.is_none() {
            let begun = Feedback::begin(window);
            if let Err(why) = &begun {
                eprintln!("nightjar: presentation: feedback not offered ({why})");
            }
            self.feedback = Some(begun);
        }
        self.check_feedback_setup();
        if let Some(Ok(feedback)) = &mut self.feedback
            && feedback.request(frame, rtp, ready_us, now_us)
        {
            self.turn.presented(now_us);
        }
        self.unanswered_us.get_or_insert(now_us);
        use super::wl_scanout::{Probe, SCANOUT_PROBE_ENV, env_on};
        if self.pictures == 0 && env_on(SCANOUT_PROBE_ENV) {
            self.scanout = Some(Probe::begin(window));
        }
        // The swapchain's format and mode, now and then (a few property reads).
        if self.pictures.is_multiple_of(256) {
            self.facts = crate::sdl::swap_facts(window);
        }
        self.pictures += 1;
    }

    /// Right before the present of a generated picture. It counts for nothing but
    /// [`Self::take_generated`].
    pub fn request_generated(&mut self, now_us: u64) {
        if let Some(Ok(feedback)) = &mut self.feedback {
            feedback.request(GENERATED, 0, now_us, now_us);
        }
    }

    /// Right before a present without a new picture. It counts for nothing but the next one's
    /// turn.
    pub fn request_held(&mut self, now_us: u64) {
        if let Some(Ok(feedback)) = &mut self.feedback
            && feedback.request(HELD, 0, now_us, now_us)
        {
            self.turn.presented(now_us);
        }
    }

    /// Whether the compositor answers for the presents and says when each was shown.
    pub fn answers(&self) -> bool {
        matches!(&self.feedback, Some(Ok(feedback)) if feedback.timed())
    }

    /// `GlassTurn::left_out`.
    pub fn left_out(&mut self, now_us: u64) {
        let before = self.turn.at_a_time();
        self.turn.left_out(self.refresh_us, now_us);
        say_turns(before, self.turn.at_a_time());
    }

    /// Generated pictures the screen showed since the last call.
    pub fn take_generated(&mut self) -> u32 {
        std::mem::take(&mut self.generated)
    }

    fn check_feedback_setup(&mut self) {
        let transition = match &mut self.feedback {
            Some(Ok(feedback)) => feedback.take_setup_transition(),
            _ => None,
        };
        match transition {
            Some(Ok(true)) => {
                eprintln!("nightjar: presentation: wp_presentation feedback on every picture");
            }
            Some(Ok(false)) => {
                eprintln!(
                    "nightjar: presentation: wp_presentation feedback on every picture, without times (the compositor's clock is not monotonic)"
                );
            }
            Some(Err(why)) => {
                eprintln!("nightjar: presentation: feedback not offered ({why})");
                self.feedback = Some(Err(why));
            }
            None => {}
        }
    }

    /// The pictures answered since the last call, tallied for the end of the stream.
    pub fn poll(&mut self, now_us: u64) -> &[Shown] {
        if let Some(Ok(probe)) = &mut self.scanout {
            probe.poll();
        }
        super::wl_scanout::pump_installed();
        if let Some(Ok(feedback)) = &mut self.feedback {
            feedback.pump(now_us);
        }
        self.check_feedback_setup();
        let Some(Ok(feedback)) = &mut self.feedback else {
            return &[];
        };
        let shown = feedback.take_out(self.display_since_us);
        for answer in shown {
            if answer.outcome != Outcome::Unanswered && answer.frame != GENERATED {
                let before = self.turn.at_a_time();
                (self.turn).answered(answer.requested_us, answer.glass_us(), self.refresh_us);
                say_turns(before, self.turn.at_a_time());
            }
            if answer.frame == HELD {
                continue;
            }
            if answer.frame == GENERATED {
                self.generated += u32::from(matches!(answer.outcome, Outcome::Presented { .. }));
                continue;
            }
            self.stats.add(answer.outcome);
            let loss = self.tearing.answered(answer, self.refresh_us);
            self.tearing_loss = self.tearing_loss.or(loss);
            self.evenness.answered(answer, self.refresh_us);
            if let Some(glass_us) = answer.glass_us() {
                self.unanswered_us = None;
                self.last_timed_us = Some(now_us);
                self.last_glass_us = Some(glass_us);
                self.last_refresh_ns = (answer.refresh_ns > 0).then_some(answer.refresh_ns);
            } else if answer.outcome == Outcome::Discarded {
                // An answer all the same: a redraw took the picture's place.
                self.unanswered_us = None;
            }
        }
        shown
    }

    /// Latest Wayland presentation timestamp and refresh period for 1:1 phase lock (`held == 1`).
    pub fn phase_timing(&self, now_us: u64, refresh_hz: f32) -> Option<(i64, i64)> {
        super::phase::glass_phase_timing(
            self.last_glass_us,
            self.last_refresh_ns,
            now_us,
            refresh_hz,
        )
    }

    /// Validated display refresh period in nanoseconds from Wayland presentation feedback, or nominal.
    pub fn refresh_ns(&self, refresh_hz: f32) -> Option<i64> {
        super::phase::choose_period_ns(self.last_refresh_ns.map(i64::from), refresh_hz)
    }

    /// Whether the glass times stand in for the present call's return (a timed answer within
    /// the last second), so the doctor's display time runs to the glass.
    pub fn timing(&self, now_us: u64) -> bool {
        self.last_timed_us
            .is_some_and(|at| now_us.saturating_sub(at) < 1_000_000)
    }

    /// Whether the glass times can count fractional V-Sync's turns (`phase::glass_times`): not
    /// known until an answer was due.
    pub fn times(&self, now_us: u64) -> super::phase::HeldTimes {
        let offered = self.feedback.as_ref().and_then(|feedback| match feedback {
            Ok(feedback) => feedback.timed_known(),
            Err(_) => Some(false),
        });
        let answered = self.last_timed_us.is_some();
        super::phase::glass_times(offered, answered, self.unanswered_us, now_us)
    }

    /// How evenly the pictures came on the screen (`evenness::Evenness`), None before the compositor
    /// told of two. A stream that runs VRR on `vrr_display` reads the display's lowest rate for it.
    pub fn evenness_line(&self, vrr_display: Option<&super::drm_vrr::Display>) -> Option<String> {
        let floor_hz = vrr_display.and_then(|display| {
            *self
                .floor_hz
                .get_or_init(|| super::drm_vrr::vrr_floor_hz(display))
        });
        self.evenness.line(floor_hz)
    }

    /// The end-of-stream line, None when no picture was presented.
    pub fn line(&self) -> Option<String> {
        match self.feedback.as_ref()? {
            Ok(_) => Some(self.stats.line()),
            Err(why) => Some(format!("presentation: not offered ({why})")),
        }
    }

    /// The end-of-stream lines: presentation, then what stood for or against direct scanout;
    /// none when no picture was presented.
    pub fn lines(&mut self) -> Vec<String> {
        let Some(presentation) = self.line() else {
            return Vec::new();
        };
        let scanout = match &mut self.scanout {
            None => format!(
                "scanout: not looked at ({} is 0)",
                super::wl_scanout::SCANOUT_PROBE_ENV
            ),
            Some(Err(why)) => format!("scanout: not looked at ({why})"),
            Some(Ok(probe)) => {
                let label = super::wl_scanout::label();
                let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
                    desktop
                        .split(':')
                        .any(|name| name.eq_ignore_ascii_case("KDE"))
                });
                super::wl_scanout::Report {
                    seen: probe.seen(),
                    label: label.as_ref(),
                    facts: self.facts,
                    zero_copy_seen: self.stats.zero_copy > 0,
                    kde,
                }
                .line()
            }
        };
        vec![presentation, scanout]
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod wayland {
    use std::collections::VecDeque;
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};

    use sdl3_sys::everything::*;

    use super::{MAX_PENDING, Outcome, Shown, TIMEOUT_NS, timestamp_ns, to_glass_ns};

    #[repr(C)]
    pub(crate) struct Message {
        pub(crate) name: *const c_char,
        pub(crate) signature: *const c_char,
        pub(crate) types: *const *const Interface,
    }

    #[repr(C)]
    pub(crate) struct Interface {
        pub(crate) name: *const c_char,
        pub(crate) version: c_int,
        pub(crate) method_count: c_int,
        pub(crate) methods: *const Message,
        pub(crate) event_count: c_int,
        pub(crate) events: *const Message,
    }

    /// The protocol tables are immutable data shared with libwayland.
    #[repr(transparent)]
    pub(crate) struct Shared<T>(pub(crate) T);
    // SAFETY: never written after initialisation; libwayland only reads them.
    unsafe impl<T> Sync for Shared<T> {}

    // presentation-time.xml, version 1: what wayland-scanner would generate.
    static NO_TYPES: Shared<[*const Interface; 7]> = Shared([null(); 7]);
    static FEEDBACK_REQUEST_TYPES: Shared<[*const Interface; 2]> =
        Shared([null(), &FEEDBACK_INTERFACE.0]);
    static PRESENTATION_REQUESTS: Shared<[Message; 2]> = Shared([
        Message {
            name: c"destroy".as_ptr(),
            signature: c"".as_ptr(),
            types: NO_TYPES.0.as_ptr(),
        },
        Message {
            name: c"feedback".as_ptr(),
            signature: c"on".as_ptr(),
            types: FEEDBACK_REQUEST_TYPES.0.as_ptr(),
        },
    ]);
    static PRESENTATION_EVENTS: Shared<[Message; 1]> = Shared([Message {
        name: c"clock_id".as_ptr(),
        signature: c"u".as_ptr(),
        types: NO_TYPES.0.as_ptr(),
    }]);
    static PRESENTATION_INTERFACE: Shared<Interface> = Shared(Interface {
        name: c"wp_presentation".as_ptr(),
        version: 1,
        method_count: 2,
        methods: PRESENTATION_REQUESTS.0.as_ptr(),
        event_count: 1,
        events: PRESENTATION_EVENTS.0.as_ptr(),
    });
    static FEEDBACK_EVENTS: Shared<[Message; 3]> = Shared([
        Message {
            name: c"sync_output".as_ptr(),
            signature: c"o".as_ptr(),
            types: NO_TYPES.0.as_ptr(),
        },
        Message {
            name: c"presented".as_ptr(),
            signature: c"uuuuuuu".as_ptr(),
            types: NO_TYPES.0.as_ptr(),
        },
        Message {
            name: c"discarded".as_ptr(),
            signature: c"".as_ptr(),
            types: NO_TYPES.0.as_ptr(),
        },
    ]);
    static FEEDBACK_INTERFACE: Shared<Interface> = Shared(Interface {
        name: c"wp_presentation_feedback".as_ptr(),
        version: 1,
        method_count: 0,
        methods: null(),
        event_count: 3,
        events: FEEDBACK_EVENTS.0.as_ptr(),
    });
    static CALLBACK_EVENTS: Shared<[Message; 1]> = Shared([Message {
        name: c"done".as_ptr(),
        signature: c"u".as_ptr(),
        types: NO_TYPES.0.as_ptr(),
    }]);
    static CALLBACK_INTERFACE: Shared<Interface> = Shared(Interface {
        name: c"wl_callback".as_ptr(),
        version: 1,
        method_count: 0,
        methods: null(),
        event_count: 1,
        events: CALLBACK_EVENTS.0.as_ptr(),
    });

    pub(crate) const DISPLAY_SYNC: u32 = 0;
    pub(crate) const DISPLAY_GET_REGISTRY: u32 = 1;
    pub(crate) const REGISTRY_BIND: u32 = 0;
    const PRESENTATION_DESTROY: u32 = 0;
    const PRESENTATION_FEEDBACK: u32 = 1;
    pub(crate) const MARSHAL_FLAG_DESTROY: u32 = 1;

    pub(crate) type Proxy = c_void;
    pub(crate) type Queue = c_void;
    pub(crate) type MarshalFlags =
        unsafe extern "C" fn(*mut Proxy, u32, *const Interface, u32, u32, ...) -> *mut Proxy;

    /// libwayland-client's calls, from the library SDL's Wayland driver already loaded (also
    /// `wl_scanout`'s).
    pub(crate) struct Api {
        pub(crate) marshal_flags: MarshalFlags,
        pub(crate) add_listener:
            unsafe extern "C" fn(*mut Proxy, *const c_void, *mut c_void) -> c_int,
        pub(crate) destroy: unsafe extern "C" fn(*mut Proxy),
        pub(crate) get_version: unsafe extern "C" fn(*mut Proxy) -> u32,
        pub(crate) create_wrapper: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        pub(crate) wrapper_destroy: unsafe extern "C" fn(*mut c_void),
        pub(crate) set_queue: unsafe extern "C" fn(*mut Proxy, *mut Queue),
        pub(crate) create_queue: unsafe extern "C" fn(*mut c_void) -> *mut Queue,
        pub(crate) queue_destroy: unsafe extern "C" fn(*mut Queue),
        pub(crate) roundtrip_queue: unsafe extern "C" fn(*mut c_void, *mut Queue) -> c_int,
        pub(crate) dispatch_queue_pending: unsafe extern "C" fn(*mut c_void, *mut Queue) -> c_int,
        pub(crate) prepare_read_queue: unsafe extern "C" fn(*mut c_void, *mut Queue) -> c_int,
        pub(crate) read_events: unsafe extern "C" fn(*mut c_void) -> c_int,
        pub(crate) cancel_read: unsafe extern "C" fn(*mut c_void),
        pub(crate) flush: unsafe extern "C" fn(*mut c_void) -> c_int,
        pub(crate) get_fd: unsafe extern "C" fn(*mut c_void) -> c_int,
        pub(crate) registry_interface: *const Interface,
        pub(crate) _library: Option<libloading::Library>,
    }

    impl Api {
        pub(crate) fn load() -> Result<Self, String> {
            // SAFETY: libwayland-client's exported functions with their wayland-client-core.h
            // signatures, and its wl_registry_interface table.
            unsafe {
                let library = libloading::Library::new("libwayland-client.so.0")
                    .map_err(|e| format!("cannot load libwayland-client.so.0: {e}"))?;
                macro_rules! get {
                    ($name:literal) => {
                        *library
                            .get(concat!($name, "\0").as_bytes())
                            .map_err(|e| format!("{}: {e}", $name))?
                    };
                }
                let registry: libloading::Symbol<*const Interface> = library
                    .get(b"wl_registry_interface\0")
                    .map_err(|e| format!("wl_registry_interface: {e}"))?;
                let registry_interface = *registry;
                Ok(Self {
                    marshal_flags: get!("wl_proxy_marshal_flags"),
                    add_listener: get!("wl_proxy_add_listener"),
                    destroy: get!("wl_proxy_destroy"),
                    get_version: get!("wl_proxy_get_version"),
                    create_wrapper: get!("wl_proxy_create_wrapper"),
                    wrapper_destroy: get!("wl_proxy_wrapper_destroy"),
                    set_queue: get!("wl_proxy_set_queue"),
                    create_queue: get!("wl_display_create_queue"),
                    queue_destroy: get!("wl_event_queue_destroy"),
                    roundtrip_queue: get!("wl_display_roundtrip_queue"),
                    dispatch_queue_pending: get!("wl_display_dispatch_queue_pending"),
                    prepare_read_queue: get!("wl_display_prepare_read_queue"),
                    read_events: get!("wl_display_read_events"),
                    cancel_read: get!("wl_display_cancel_read"),
                    flush: get!("wl_display_flush"),
                    get_fd: get!("wl_display_get_fd"),
                    registry_interface,
                    _library: Some(library),
                })
            }
        }
    }

    /// What the registry and presentation listeners fill in during the set-up round trips.
    struct Globals {
        presentation: *mut Proxy,
        clock: Option<u32>,
        api: *const Api,
    }

    /// One request in flight; its address is the listener's data, so it lives in `Feedback::slots`
    /// (a heap-pinned slice allocation that never moves or retags), one slot per request that can be in flight.
    #[derive(Clone, Copy)]
    struct Pending {
        proxy: *mut Proxy,
        frame: u32,
        rtp: u32,
        ready_us: u64,
        requested_us: u64,
        requested_ns: u64,
        answer: Option<Answer>,
    }

    #[derive(Clone, Copy)]
    enum Answer {
        Presented {
            ns: Option<u64>,
            refresh_ns: u32,
            flags: u32,
        },
        Discarded,
    }

    /// Non-blocking `wl_display.sync` fence whose `done` callback marks asynchronous setup steps.
    pub(crate) struct SyncFence {
        proxy: *mut Proxy,
        done: *mut AtomicBool,
    }

    impl SyncFence {
        /// Sends `wl_display.sync` on `queue` without blocking.
        ///
        /// # Safety
        /// `display` and `queue` must be live libwayland objects.
        pub(crate) unsafe fn issue(
            api: &Api,
            display: *mut c_void,
            queue: *mut Queue,
        ) -> Option<Self> {
            unsafe {
                let wrapper = (api.create_wrapper)(display);
                if wrapper.is_null() {
                    return None;
                }
                (api.set_queue)(wrapper, queue);
                let version = (api.get_version)(wrapper);
                let proxy = (api.marshal_flags)(
                    wrapper,
                    DISPLAY_SYNC,
                    &CALLBACK_INTERFACE.0,
                    version,
                    0,
                    null_mut::<c_void>(),
                );
                (api.wrapper_destroy)(wrapper);
                if proxy.is_null() {
                    return None;
                }
                let done = Box::into_raw(Box::new(AtomicBool::new(false)));
                (api.add_listener)(proxy, CALLBACK_LISTENER.0.as_ptr().cast(), done.cast());
                Some(Self { proxy, done })
            }
        }

        pub(crate) fn is_done(&self) -> bool {
            // SAFETY: `self.done` stays live until `SyncFence` drops after `destroy` tears down `proxy`.
            unsafe { (*self.done).load(Ordering::Acquire) }
        }

        /// Destroys the callback proxy.
        ///
        /// # Safety
        /// `self` was created against `api` and has not been destroyed yet.
        pub(crate) unsafe fn destroy(self, api: &Api) {
            unsafe { (api.destroy)(self.proxy) };
        }
    }

    impl Drop for SyncFence {
        fn drop(&mut self) {
            // SAFETY: `self.done` was allocated with `Box::into_raw` in `issue` and is freed
            // once here after `destroy` tears down `self.proxy`.
            unsafe { drop(Box::from_raw(self.done)) };
        }
    }

    enum SetupState {
        Registry(SyncFence),
        Clock(SyncFence),
        Ready,
        Failed,
    }

    /// The feedback of one window's presents.
    pub struct Feedback {
        api: *mut Api,
        display: *mut c_void,
        surface: *mut Proxy,
        queue: *mut Queue,
        registry: *mut Proxy,
        globals: *mut Globals,
        setup: SetupState,
        setup_transition: Option<Result<bool, String>>,
        clock: libc::clockid_t,
        monotonic: bool,
        /// The requests in flight (slot numbers), oldest first, and the slots not in use.
        pending: VecDeque<usize>,
        free: Vec<usize>,
        slots: *mut [Pending],
        /// The answers since the last `poll`, and the ones it handed out: both keep their
        /// storage, so a poll allocates nothing.
        done: Vec<Shown>,
        out: Vec<Shown>,
    }

    // SAFETY: libwayland's proxies and queues may be used from any thread; the feedback is used
    // from one at a time (the stream's presenting thread).
    unsafe impl Send for Feedback {}

    unsafe extern "C" fn global(
        data: *mut c_void,
        registry: *mut Proxy,
        name: u32,
        interface: *const c_char,
        version: u32,
    ) {
        let globals = data.cast::<Globals>();
        // SAFETY: `data` is `Feedback::globals`, alive while the registry is, and `api` outlives it;
        // `interface` is a string from libwayland.
        unsafe {
            let api = (*globals).api;
            if !(*globals).presentation.is_null() || CStr::from_ptr(interface) != c"wp_presentation"
            {
                return;
            }
            // Version 1 is all this needs (Nonary binds the same).
            let bound = ((*api).marshal_flags)(
                registry,
                REGISTRY_BIND,
                &PRESENTATION_INTERFACE.0,
                1,
                0,
                name,
                PRESENTATION_INTERFACE.0.name,
                version.min(1),
                null_mut::<c_void>(),
            );
            if bound.is_null() {
                return;
            }
            (*globals).presentation = bound;
            ((*api).add_listener)(bound, PRESENTATION_LISTENER.0.as_ptr().cast(), data);
        }
    }

    unsafe extern "C" fn global_remove(_data: *mut c_void, _registry: *mut Proxy, _name: u32) {}

    unsafe extern "C" fn clock_id(data: *mut c_void, _presentation: *mut Proxy, clock: u32) {
        // SAFETY: the Globals box, alive while the presentation object is.
        unsafe { (*data.cast::<Globals>()).clock = Some(clock) };
    }

    unsafe extern "C" fn sync_output(
        _data: *mut c_void,
        _feedback: *mut Proxy,
        _output: *mut Proxy,
    ) {
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C" fn presented(
        data: *mut c_void,
        _feedback: *mut Proxy,
        hi: u32,
        lo: u32,
        ns: u32,
        refresh: u32,
        _seq_hi: u32,
        _seq_lo: u32,
        flags: u32,
    ) {
        // SAFETY: the Pending slot the feedback was given; the slot outlives the proxy.
        unsafe {
            (*data.cast::<Pending>()).answer = Some(Answer::Presented {
                ns: timestamp_ns(hi, lo, ns),
                refresh_ns: refresh,
                flags,
            })
        };
    }

    unsafe extern "C" fn discarded(data: *mut c_void, _feedback: *mut Proxy) {
        // SAFETY: as in `presented`.
        unsafe { (*data.cast::<Pending>()).answer = Some(Answer::Discarded) };
    }

    unsafe extern "C" fn sync_done(data: *mut c_void, _callback: *mut Proxy, _serial: u32) {
        // SAFETY: `data` points to `SyncFence::done`, alive until `SyncFence` drops after `proxy` is destroyed.
        unsafe { (*data.cast::<AtomicBool>()).store(true, Ordering::Release) };
    }

    type GlobalFn = unsafe extern "C" fn(*mut c_void, *mut Proxy, u32, *const c_char, u32);
    type RemoveFn = unsafe extern "C" fn(*mut c_void, *mut Proxy, u32);
    type ClockFn = unsafe extern "C" fn(*mut c_void, *mut Proxy, u32);
    type SyncCallbackFn = unsafe extern "C" fn(*mut c_void, *mut Proxy, u32);
    type SyncFn = unsafe extern "C" fn(*mut c_void, *mut Proxy, *mut Proxy);
    type PresentedFn =
        unsafe extern "C" fn(*mut c_void, *mut Proxy, u32, u32, u32, u32, u32, u32, u32);
    type DiscardedFn = unsafe extern "C" fn(*mut c_void, *mut Proxy);

    /// wl_registry_listener and wp_presentation_feedback_listener, laid out as C does.
    #[repr(C)]
    struct RegistryListener {
        global: GlobalFn,
        global_remove: RemoveFn,
    }

    #[repr(C)]
    struct FeedbackListener {
        sync_output: SyncFn,
        presented: PresentedFn,
        discarded: DiscardedFn,
    }

    static REGISTRY_LISTENER: RegistryListener = RegistryListener {
        global,
        global_remove,
    };
    static PRESENTATION_LISTENER: Shared<[ClockFn; 1]> = Shared([clock_id]);
    static CALLBACK_LISTENER: Shared<[SyncCallbackFn; 1]> = Shared([sync_done]);
    static FEEDBACK_LISTENER: FeedbackListener = FeedbackListener {
        sync_output,
        presented,
        discarded,
    };

    fn clock_ns(clock: libc::clockid_t) -> Option<u64> {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: a valid out pointer.
        (unsafe { libc::clock_gettime(clock, &mut now) } == 0)
            .then(|| now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64)
    }

    impl Feedback {
        fn api(&self) -> &Api {
            // SAFETY: `self.api` stays heap-pinned until `Feedback::drop` destroys all proxies
            // and `queue`, and no `&mut Api` is created while `self` lives.
            unsafe { &*self.api }
        }

        fn slot_ptr(&self, slot: usize) -> *mut Pending {
            assert!(slot < self.slots.len());
            // SAFETY: `slot < self.slots.len()` stays within the `MAX_PENDING` slice owned by `self`.
            unsafe { self.slots.cast::<Pending>().add(slot) }
        }

        /// Starts non-blocking presentation feedback discovery on `window` without synchronous
        /// compositor round trips; finishes asynchronously across `request`/`poll`.
        pub fn begin(window: *mut SDL_Window) -> Result<Self, String> {
            // SAFETY: a live window; the pointers are SDL's own Wayland objects.
            let (display, surface) = unsafe {
                let props = SDL_GetWindowProperties(window);
                (
                    SDL_GetPointerProperty(
                        props,
                        SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER,
                        null_mut(),
                    ),
                    SDL_GetPointerProperty(
                        props,
                        SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER,
                        null_mut(),
                    ),
                )
            };
            if display.is_null() || surface.is_null() {
                return Err("the window is not a Wayland one".into());
            }
            Self::begin_with_api(Api::load()?, display, surface)
        }

        pub(super) fn begin_with_api(
            api: Api,
            display: *mut c_void,
            surface: *mut Proxy,
        ) -> Result<Self, String> {
            let api = Box::into_raw(Box::new(api));
            // SAFETY: live display; every object made here belongs to the private queue, and any
            // early return after constructing `Feedback` tears down via `Feedback::drop`.
            unsafe {
                let queue = ((*api).create_queue)(display);
                if queue.is_null() {
                    drop(Box::from_raw(api));
                    return Err("no Wayland event queue".into());
                }
                let globals = Box::into_raw(Box::new(Globals {
                    presentation: null_mut(),
                    clock: None,
                    api: api.cast_const(),
                }));
                let slots = Box::into_raw(
                    vec![
                        Pending {
                            proxy: null_mut(),
                            frame: 0,
                            rtp: 0,
                            ready_us: 0,
                            requested_us: 0,
                            requested_ns: 0,
                            answer: None,
                        };
                        MAX_PENDING
                    ]
                    .into_boxed_slice(),
                );
                let mut feedback = Feedback {
                    api,
                    display,
                    surface,
                    queue,
                    registry: null_mut(),
                    globals,
                    setup: SetupState::Failed,
                    setup_transition: None,
                    clock: libc::CLOCK_MONOTONIC,
                    monotonic: false,
                    pending: VecDeque::with_capacity(MAX_PENDING),
                    free: (0..MAX_PENDING).rev().collect(),
                    slots,
                    done: Vec::with_capacity(MAX_PENDING),
                    out: Vec::with_capacity(MAX_PENDING),
                };
                // Through a wrapper the registry is on the private queue from its creation, before
                // SDL's thread could read an event for it.
                let wrapper = (feedback.api().create_wrapper)(display);
                if wrapper.is_null() {
                    return Err("no Wayland display wrapper".into());
                }
                (feedback.api().set_queue)(wrapper, queue);
                let version = (feedback.api().get_version)(wrapper);
                feedback.registry = (feedback.api().marshal_flags)(
                    wrapper,
                    DISPLAY_GET_REGISTRY,
                    feedback.api().registry_interface,
                    version,
                    0,
                    null_mut::<c_void>(),
                );
                (feedback.api().wrapper_destroy)(wrapper);
                if feedback.registry.is_null() {
                    return Err("no Wayland registry".into());
                }
                (feedback.api().add_listener)(
                    feedback.registry,
                    (&raw const REGISTRY_LISTENER).cast(),
                    feedback.globals.cast(),
                );
                let Some(sync) = SyncFence::issue(feedback.api(), display, queue) else {
                    return Err("no Wayland sync callback".into());
                };
                feedback.setup = SetupState::Registry(sync);
                (feedback.api().flush)(display);
                Ok(feedback)
            }
        }

        /// Feedback for `window`'s presents, or why there is none ("not offered").
        #[cfg_attr(not(test), allow(dead_code))]
        pub fn open(window: *mut SDL_Window) -> Result<Self, String> {
            let mut feedback = Self::begin(window)?;
            while matches!(
                feedback.setup,
                SetupState::Registry(_) | SetupState::Clock(_)
            ) {
                // SAFETY: live display and private queue owned by `feedback`.
                if unsafe { (feedback.api().roundtrip_queue)(feedback.display, feedback.queue) } < 0
                {
                    return Err("the Wayland presentation round trip failed".into());
                }
                feedback.advance_setup();
            }
            if let Some(Err(why)) = feedback.take_setup_transition() {
                return Err(why);
            }
            Ok(feedback)
        }

        fn advance_setup(&mut self) {
            // SAFETY: `self.globals` stays live until `Feedback::drop` after queue teardown,
            // and no queue dispatch runs concurrently with `advance_setup`.
            let (presentation, clock) =
                unsafe { ((*self.globals).presentation, (*self.globals).clock) };
            let prev = std::mem::replace(&mut self.setup, SetupState::Ready);
            self.setup = match prev {
                SetupState::Registry(sync) => {
                    if !sync.is_done() && presentation.is_null() {
                        SetupState::Registry(sync)
                    } else if let Some(clock) = clock {
                        // SAFETY: `sync` belongs to `self.api`.
                        unsafe { sync.destroy(self.api()) };
                        self.clock = clock as libc::clockid_t;
                        self.monotonic = self.clock == libc::CLOCK_MONOTONIC
                            || self.clock == libc::CLOCK_MONOTONIC_RAW;
                        self.setup_transition = Some(Ok(self.monotonic));
                        SetupState::Ready
                    } else if !presentation.is_null() {
                        // SAFETY: `sync` and `display`/`queue` are live on `self`.
                        unsafe {
                            sync.destroy(self.api());
                            match SyncFence::issue(self.api(), self.display, self.queue) {
                                Some(clock_sync) => {
                                    (self.api().flush)(self.display);
                                    SetupState::Clock(clock_sync)
                                }
                                None => {
                                    self.setup_transition =
                                        Some(Err("no Wayland sync callback".into()));
                                    SetupState::Failed
                                }
                            }
                        }
                    } else {
                        // `sync.is_done()` fired without `wp_presentation` in the registry.
                        // SAFETY: `sync` belongs to `self.api`.
                        unsafe { sync.destroy(self.api()) };
                        self.setup_transition =
                            Some(Err("the compositor does not offer wp_presentation".into()));
                        SetupState::Failed
                    }
                }
                SetupState::Clock(sync) => {
                    if let Some(clock) = clock {
                        // SAFETY: `sync` belongs to `self.api`.
                        unsafe { sync.destroy(self.api()) };
                        self.clock = clock as libc::clockid_t;
                        self.monotonic = self.clock == libc::CLOCK_MONOTONIC
                            || self.clock == libc::CLOCK_MONOTONIC_RAW;
                        self.setup_transition = Some(Ok(self.monotonic));
                        SetupState::Ready
                    } else if sync.is_done() {
                        // SAFETY: `sync` belongs to `self.api`.
                        unsafe { sync.destroy(self.api()) };
                        self.setup_transition =
                            Some(Err("the compositor sent no presentation clock".into()));
                        SetupState::Failed
                    } else {
                        SetupState::Clock(sync)
                    }
                }
                other => other,
            };
        }

        pub(super) fn take_setup_transition(&mut self) -> Option<Result<bool, String>> {
            self.setup_transition.take()
        }

        /// Whether present to glass can be timed (the compositor's clock is monotonic).
        pub fn timed(&self) -> bool {
            matches!(self.setup, SetupState::Ready) && self.monotonic
        }

        /// `None` while async setup is still waiting on the compositor, else `Some(timed)`.
        pub fn timed_known(&self) -> Option<bool> {
            match self.setup {
                SetupState::Ready => Some(self.monotonic),
                SetupState::Failed => Some(false),
                SetupState::Registry(_) | SetupState::Clock(_) => None,
            }
        }

        /// Asks for the feedback of the next commit, the coming present's: call right before it.
        /// `frame`, `rtp` and `ready_us` come back with the answer; `now_us` is the session clock.
        /// Returns whether there will be one.
        pub fn request(&mut self, frame: u32, rtp: u32, ready_us: u64, now_us: u64) -> bool {
            if !matches!(self.setup, SetupState::Ready) {
                self.pump(now_us);
                if !matches!(self.setup, SetupState::Ready) {
                    return false;
                }
            }
            // The poll before the present read what had arrived; only a full queue reads again.
            if self.pending.len() >= MAX_PENDING {
                self.pump(now_us);
            }
            if self.pending.len() >= MAX_PENDING
                && let Some(oldest) = self.pending.pop_front()
            {
                self.finish(oldest, Some(Outcome::Unanswered));
            }
            let Some(requested_ns) = clock_ns(self.clock) else {
                return false;
            };
            // The slots are as many as the requests allowed in flight, so one is free here.
            let Some(slot) = self.free.pop() else {
                return false;
            };
            // SAFETY: live objects on the private queue; the slot outlives the proxy (`finish`).
            unsafe {
                let presentation = (*self.globals).presentation;
                let proxy = (self.api().marshal_flags)(
                    presentation,
                    PRESENTATION_FEEDBACK,
                    &FEEDBACK_INTERFACE.0,
                    (self.api().get_version)(presentation),
                    0,
                    self.surface,
                    null_mut::<c_void>(),
                );
                if proxy.is_null() {
                    self.free.push(slot);
                    return false;
                }
                let slot_ptr = self.slot_ptr(slot);
                slot_ptr.write(Pending {
                    proxy,
                    frame,
                    rtp,
                    ready_us,
                    requested_us: now_us,
                    requested_ns,
                    answer: None,
                });
                (self.api().add_listener)(
                    proxy,
                    (&raw const FEEDBACK_LISTENER).cast(),
                    slot_ptr.cast(),
                );
            }
            // No commit here: the present's own swap commits the surface and carries the request.
            // The match is by order, not by identity: the feedback belongs to the surface's next
            // commit, so it describes the coming present only while nothing else commits the
            // surface in between. A commit SDL or the driver makes for itself (a resize, a
            // presentation the WSI defers past this call, MAILBOX replacing a picture before the
            // compositor latched it) takes the request instead, and is answered as this frame or
            // as discarded. The statistics carry that error; they never stall a present.
            self.pending.push_back(slot);
            true
        }

        /// Reads what arrived without blocking and returns the requests answered since the last
        /// call, valid until the next one.
        pub fn poll(&mut self, now_us: u64) -> &[Shown] {
            self.pump(now_us);
            self.take_out(0)
        }

        pub(super) fn take_out(&mut self, since_us: u64) -> &[Shown] {
            self.out.clear();
            std::mem::swap(&mut self.done, &mut self.out);
            self.out.retain(|answer| answer.requested_us >= since_us);
            &self.out
        }

        pub(super) fn read(&self, timeout: Option<std::time::Duration>) {
            // SAFETY: every successful prepare ends with exactly one read or cancel.
            // If SDL has already read our answer, prepare fails and we dispatch at once.
            unsafe {
                let api = self.api();
                if (api.prepare_read_queue)(self.display, self.queue) != 0 {
                    return;
                }
                (api.flush)(self.display);
                let fd = (api.get_fd)(self.display);
                let ready = if let Some(timeout) = timeout {
                    super::wait::readable(fd, timeout)
                } else {
                    let mut fd = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    libc::poll(&mut fd, 1, 0) > 0 && fd.revents & libc::POLLIN != 0
                };
                if ready {
                    (api.read_events)(self.display);
                } else {
                    (api.cancel_read)(self.display);
                }
            }
        }

        pub(super) fn pump(&mut self, now_us: u64) {
            self.read(None);
            // SAFETY: the presenting thread owns this queue. No read is prepared now.
            unsafe {
                let api = self.api();
                (api.dispatch_queue_pending)(self.display, self.queue);
            }
            if !matches!(self.setup, SetupState::Ready | SetupState::Failed) {
                self.advance_setup();
            }
            // One pass over the queue in place: each request leaves from the front and the
            // waiting ones go back to the back, in order, without a queue of its own.
            for _ in 0..self.pending.len() {
                let Some(slot) = self.pending.pop_front() else {
                    break;
                };
                // SAFETY: `slot` is an in-flight index (`< MAX_PENDING`) read between dispatches.
                let pending = unsafe { *self.slot_ptr(slot) };
                let expired = now_us.saturating_sub(pending.requested_us) * 1000 > TIMEOUT_NS;
                match (pending.answer, expired) {
                    (Some(_), _) => self.finish(slot, None),
                    (None, true) => self.finish(slot, Some(Outcome::Unanswered)),
                    (None, false) => self.pending.push_back(slot),
                }
            }
        }

        /// Destroys the request's proxy, keeps its answer and frees its slot.
        fn finish(&mut self, slot: usize, outcome: Option<Outcome>) {
            // SAFETY: `slot` is an in-flight index (`< MAX_PENDING`) read between dispatches.
            let pending = unsafe { *self.slot_ptr(slot) };
            // SAFETY: the feedback proxy, destroyed once; later events for it are dropped.
            unsafe { (self.api().destroy)(pending.proxy) };
            let (refresh_ns, default_outcome) = match pending.answer {
                Some(Answer::Presented {
                    ns,
                    refresh_ns,
                    flags,
                }) => (
                    refresh_ns,
                    Outcome::Presented {
                        to_glass_ns: ns
                            .and_then(|ns| to_glass_ns(self.monotonic, pending.requested_ns, ns)),
                        flags,
                    },
                ),
                Some(Answer::Discarded) => (0, Outcome::Discarded),
                None => (0, Outcome::Unanswered),
            };
            let outcome = outcome.unwrap_or(default_outcome);
            self.done.push(Shown {
                frame: pending.frame,
                rtp: pending.rtp,
                ready_us: pending.ready_us,
                requested_us: pending.requested_us,
                refresh_ns,
                outcome,
            });
            self.free.push(slot);
        }

        #[cfg(test)]
        pub(crate) fn test_stub_api() -> Api {
            unsafe extern "C" fn noop_marshal(
                _: *mut Proxy,
                _: u32,
                _: *const Interface,
                _: u32,
                _: u32,
            ) -> *mut Proxy {
                null_mut()
            }
            unsafe extern "C" fn noop_add_listener(
                _: *mut Proxy,
                _: *const c_void,
                _: *mut c_void,
            ) -> c_int {
                0
            }
            unsafe extern "C" fn noop_destroy(_: *mut Proxy) {}
            unsafe extern "C" fn noop_get_version(_: *mut Proxy) -> u32 {
                0
            }
            unsafe extern "C" fn noop_create_wrapper(_: *mut c_void) -> *mut c_void {
                null_mut()
            }
            unsafe extern "C" fn noop_wrapper_destroy(_: *mut c_void) {}
            unsafe extern "C" fn noop_set_queue(_: *mut Proxy, _: *mut Queue) {}
            unsafe extern "C" fn noop_create_queue(_: *mut c_void) -> *mut Queue {
                null_mut()
            }
            unsafe extern "C" fn noop_queue_destroy(_: *mut Queue) {}
            unsafe extern "C" fn noop_display_ret(_: *mut c_void, _: *mut Queue) -> c_int {
                0
            }
            unsafe extern "C" fn noop_prepare_read(_: *mut c_void, _: *mut Queue) -> c_int {
                -1
            }
            unsafe extern "C" fn noop_read_events(_: *mut c_void) -> c_int {
                0
            }
            unsafe extern "C" fn noop_cancel_read(_: *mut c_void) {}
            unsafe extern "C" fn noop_flush(_: *mut c_void) -> c_int {
                0
            }
            unsafe extern "C" fn noop_get_fd(_: *mut c_void) -> c_int {
                -1
            }

            // SAFETY: test-only stub pointer matching C variadic `MarshalFlags` signature.
            let marshal_flags: MarshalFlags = unsafe {
                std::mem::transmute::<
                    unsafe extern "C" fn(*mut Proxy, u32, *const Interface, u32, u32) -> *mut Proxy,
                    MarshalFlags,
                >(noop_marshal)
            };
            Api {
                marshal_flags,
                add_listener: noop_add_listener,
                destroy: noop_destroy,
                get_version: noop_get_version,
                create_wrapper: noop_create_wrapper,
                wrapper_destroy: noop_wrapper_destroy,
                set_queue: noop_set_queue,
                create_queue: noop_create_queue,
                queue_destroy: noop_queue_destroy,
                roundtrip_queue: noop_display_ret,
                dispatch_queue_pending: noop_display_ret,
                prepare_read_queue: noop_prepare_read,
                read_events: noop_read_events,
                cancel_read: noop_cancel_read,
                flush: noop_flush,
                get_fd: noop_get_fd,
                registry_interface: null(),
                _library: None,
            }
        }

        #[cfg(test)]
        pub(super) fn test_ready_with_presented(
            frame: u32,
            ready_us: u64,
            requested_us: u64,
            requested_ns: u64,
            presented_ns: Option<u64>,
            refresh_ns: u32,
            flags: u32,
        ) -> Self {
            let api = Box::into_raw(Box::new(Self::test_stub_api()));
            let globals = Box::into_raw(Box::new(Globals {
                presentation: null_mut(),
                clock: None,
                api: api.cast_const(),
            }));
            let slot = 0;
            let free: Vec<usize> = (1..MAX_PENDING).rev().collect();
            let slots = Box::into_raw(
                vec![
                    Pending {
                        proxy: null_mut(),
                        frame: 0,
                        rtp: 0,
                        ready_us: 0,
                        requested_us: 0,
                        requested_ns: 0,
                        answer: None
                    };
                    MAX_PENDING
                ]
                .into_boxed_slice(),
            );
            // SAFETY: `slot < MAX_PENDING` within the newly allocated `slots` slice.
            unsafe {
                slots.cast::<Pending>().add(slot).write(Pending {
                    proxy: null_mut(),
                    frame,
                    rtp: 0,
                    ready_us,
                    requested_us,
                    requested_ns,
                    answer: Some(Answer::Presented {
                        ns: presented_ns,
                        refresh_ns,
                        flags,
                    }),
                });
            }
            let mut pending = VecDeque::with_capacity(MAX_PENDING);
            pending.push_back(slot);
            let _ = free.capacity();
            Self {
                api,
                display: null_mut(),
                surface: null_mut(),
                queue: null_mut(),
                registry: null_mut(),
                globals,
                setup: SetupState::Ready,
                setup_transition: None,
                clock: libc::CLOCK_MONOTONIC,
                monotonic: true,
                pending,
                free,
                slots,
                done: Vec::with_capacity(MAX_PENDING),
                out: Vec::with_capacity(MAX_PENDING),
            }
        }

        /// The picture of [`Self::test_ready_with_presented`], replaced before it was shown.
        #[cfg(test)]
        pub(super) fn test_discarded(self) -> Self {
            // SAFETY: the helper's one slot in flight, which nothing else reads now.
            unsafe { (*self.slot_ptr(0)).answer = Some(Answer::Discarded) };
            self
        }

        /// As if the compositor's clock were another than ours.
        #[cfg(test)]
        pub(super) fn test_other_clock(&mut self) {
            self.monotonic = false;
        }

        /// The same picture, which the PC stamped `rtp`.
        #[cfg(test)]
        pub(super) fn test_stamped(self, rtp: u32) -> Self {
            // SAFETY: as above.
            unsafe { (*self.slot_ptr(0)).rtp = rtp };
            self
        }
    }

    impl Drop for Feedback {
        fn drop(&mut self) {
            // SAFETY: our own objects, destroyed once, children first; heap-pinned allocations
            // (`globals`, `slots`, `api`) are reclaimed strictly after proxy and queue teardown.
            unsafe {
                let setup = std::mem::replace(&mut self.setup, SetupState::Failed);
                match setup {
                    SetupState::Registry(sync) | SetupState::Clock(sync) => {
                        sync.destroy(self.api())
                    }
                    SetupState::Ready | SetupState::Failed => {}
                }
                while let Some(slot) = self.pending.pop_front() {
                    (self.api().destroy)((*self.slot_ptr(slot)).proxy);
                }
                let presentation = (*self.globals).presentation;
                if !presentation.is_null() {
                    (self.api().marshal_flags)(
                        presentation,
                        PRESENTATION_DESTROY,
                        null(),
                        (self.api().get_version)(presentation),
                        MARSHAL_FLAG_DESTROY,
                    );
                }
                if !self.registry.is_null() {
                    (self.api().destroy)(self.registry);
                }
                (self.api().flush)(self.display);
                (self.api().queue_destroy)(self.queue);
                drop(Box::from_raw(self.globals));
                drop(Box::from_raw(self.slots));
                drop(Box::from_raw(self.api));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_give_shares_and_percentiles_of_the_presented() {
        let mut stats = Stats::default();
        for i in 0..100u64 {
            let flags = VSYNC | if i < 75 { ZERO_COPY } else { 0 };
            stats.add(Outcome::Presented {
                to_glass_ns: Some((1_000 + i * 100) * 1000),
                flags,
            });
        }
        stats.add(Outcome::Discarded);
        stats.add(Outcome::Unanswered);
        stats.add(Outcome::Unanswered);
        assert_eq!(
            stats.line(),
            "presentation: zero-copy 75.0%, vsync 100.0%, present-to-glass p50/p95 6.00/10.40 ms over 100 presents (1 discarded, 2 unanswered)"
        );
    }

    #[test]
    fn stats_without_answers_or_a_monotonic_clock_say_so() {
        let mut stats = Stats::default();
        stats.add(Outcome::Unanswered);
        assert_eq!(
            stats.line(),
            "presentation: no picture reported shown (0 discarded, 1 unanswered)"
        );
        stats.add(Outcome::Presented {
            to_glass_ns: None,
            flags: ZERO_COPY,
        });
        assert!(
            stats.line().starts_with(
                "presentation: zero-copy 100.0%, vsync 0.0%, present-to-glass unknown"
            ),
            "{}",
            stats.line()
        );
    }

    #[test]
    fn a_long_present_counts_in_the_last_bucket() {
        let mut stats = Stats::default();
        stats.add(Outcome::Presented {
            to_glass_ns: Some(5_000_000_000),
            flags: 0,
        });
        assert!(
            stats.line().contains("p50/p95 99.99/99.99 ms"),
            "{}",
            stats.line()
        );
    }

    #[test]
    fn glass_time_needs_a_monotonic_clock_and_a_later_timestamp() {
        assert_eq!(to_glass_ns(true, 1_000, 7_000), Some(6_000));
        assert_eq!(to_glass_ns(true, 7_000, 1_000), None);
        assert_eq!(to_glass_ns(false, 1_000, 7_000), None);
        assert_eq!(timestamp_ns(0, 2, 5), Some(2_000_000_005));
        assert_eq!(timestamp_ns(1, 0, 0), Some((1u64 << 32) * 1_000_000_000));
        assert_eq!(timestamp_ns(0, 1, 1_000_000_000), None);
        assert_eq!(timestamp_ns(u32::MAX, u32::MAX, 0), None);
    }

    #[test]
    fn shown_puts_the_glass_on_the_session_clock() {
        let shown = Shown {
            frame: 7,
            rtp: 0,
            ready_us: 900,
            requested_us: 1_000,
            refresh_ns: 0,
            outcome: Outcome::Presented {
                to_glass_ns: Some(6_500_000),
                flags: VSYNC,
            },
        };
        assert_eq!(shown.glass_us(), Some(7_500));
        assert_eq!(
            Shown {
                outcome: Outcome::Discarded,
                ..shown
            }
            .glass_us(),
            None
        );
        assert_eq!(
            Shown {
                outcome: Outcome::Presented {
                    to_glass_ns: None,
                    flags: 0
                },
                ..shown
            }
            .glass_us(),
            None
        );
    }

    /// The binding against a real compositor: SDL's Wayland window, its software renderer's
    /// presents, and the answers through the private queue. Run it under a headless Weston:
    /// `weston --backend=headless --socket=nj-test & WAYLAND_DISPLAY=nj-test cargo test -p
    /// nightjar-desktop -- --ignored stream::wl_presentation`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a Wayland compositor (WAYLAND_DISPLAY)"]
    fn a_compositor_answers_each_present() {
        use nightjar_core::session::now_us;
        use sdl3_sys::everything::*;
        // SAFETY: plain SDL calls on objects made here, on this thread.
        unsafe {
            SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"wayland".as_ptr());
            assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
            let window = SDL_CreateWindow(c"glass".as_ptr(), 320, 240, SDL_WindowFlags::default());
            assert!(!window.is_null(), "{}", crate::sdl::error());
            let renderer = SDL_CreateRenderer(window, c"software".as_ptr());
            assert!(!renderer.is_null(), "{}", crate::sdl::error());
            let mut feedback =
                Feedback::open(window).expect("the compositor offers wp_presentation");
            let mut answers = Vec::new();
            for frame in 0..90u32 {
                SDL_PumpEvents();
                SDL_SetRenderDrawColor(renderer, (frame * 2) as u8, 0, 0, 255);
                SDL_RenderClear(renderer);
                feedback.request(frame, 0, now_us(), now_us());
                SDL_RenderPresent(renderer);
                std::thread::sleep(std::time::Duration::from_millis(16));
                answers.extend_from_slice(feedback.poll(now_us()));
            }
            for _ in 0..20 {
                SDL_PumpEvents();
                std::thread::sleep(std::time::Duration::from_millis(16));
                answers.extend_from_slice(feedback.poll(now_us()));
            }
            let mut stats = Stats::default();
            answers.iter().for_each(|answer| stats.add(answer.outcome));
            eprintln!("{} (clock monotonic: {})", stats.line(), feedback.timed());
            let presented: Vec<&Shown> = answers
                .iter()
                .filter(|answer| matches!(answer.outcome, Outcome::Presented { .. }))
                .collect();
            assert!(
                presented.len() >= 30,
                "{} of 90 presents answered as shown",
                presented.len()
            );
            assert!(
                presented
                    .windows(2)
                    .all(|pair| pair[0].frame < pair[1].frame),
                "answers come back in present order"
            );
            if feedback.timed() {
                assert!(presented.iter().all(|answer| answer.glass_us().is_some()));
            }
            drop(feedback);
            SDL_DestroyRenderer(renderer);
            SDL_DestroyWindow(window);
            SDL_Quit();
        }
    }

    #[test]
    fn flags_read_by_name() {
        assert_eq!(flag_names(0), "");
        assert_eq!(flag_names(VSYNC | ZERO_COPY), "vsync|zero_copy");
        assert_eq!(flag_names(0xf), "vsync|hw_clock|hw_completion|zero_copy");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn glass_poll_returns_and_tallies_feedback_without_double_take_out() {
        let mut glass = Glass {
            feedback: Some(Ok(Feedback::test_ready_with_presented(
                7,
                900,
                1_000,
                2_000_000,
                Some(8_500_000),
                16_666_667,
                VSYNC | ZERO_COPY,
            ))),
            ..Default::default()
        };
        let shown = glass.poll(10_000);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].frame, 7);
        assert_eq!(shown[0].glass_us(), Some(7_500));
        assert!(glass.timing(10_000));
        assert_eq!(glass.last_refresh_ns, Some(16_666_667));
        // Presents take turns only with answers that say when (`Streaming::sync_turns`).
        assert!(glass.answers());
        assert!(!Glass::default().answers());
        if let Some(Ok(feedback)) = &mut glass.feedback {
            feedback.test_other_clock();
        }
        assert!(!glass.answers());
        assert!(
            glass.stats.line().contains("over 1 presents"),
            "{}",
            glass.stats.line()
        );
        assert!(glass.poll(10_100).is_empty());
    }

    /// The render loop reads the last picture's answer when it next has one to show. A second later
    /// the display counted as giving no times: the picture went out without its hold, and the log
    /// blamed the display.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_pause_without_pictures_leaves_fractional_v_syncs_turns_alone() {
        use crate::stream::phase::HeldTimes;
        let answered = || {
            Feedback::test_ready_with_presented(
                7,
                900,
                1_000,
                2_000_000,
                Some(8_500_000),
                16_666_667,
                VSYNC,
            )
        };
        // Shown, and replaced by a redraw before it was.
        for feedback in [answered(), answered().test_discarded()] {
            let mut glass = Glass {
                feedback: Some(Ok(feedback)),
                last_timed_us: Some(500),
                unanswered_us: Some(1_000),
                // Past the first picture, which looks at the window's swapchain.
                pictures: 1,
                ..Default::default()
            };
            // A minute without a picture, in which nothing reads the answer.
            assert_eq!(glass.times(60_000_000), HeldTimes::Untold);
            assert_eq!(glass.poll(60_000_000).len(), 1);
            assert_eq!(glass.times(60_000_000), HeldTimes::Told);
            for at_us in [60_000_000, 60_500_000] {
                glass.next_picture(8, 0, at_us);
                glass.request(std::ptr::null_mut(), at_us);
            }
            assert_eq!(glass.times(60_999_999), HeldTimes::Told);
            assert_eq!(
                glass.times(61_000_000),
                HeldTimes::Untold,
                "a second after the oldest request without an answer"
            );
        }
    }

    /// 60 pictures 17 ms apart on a 120 Hz screen, every third thrown away before the next one comes.
    /// Both readers of them get each present and each answer.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_watch_and_the_evenness_read_every_present_and_every_answer() {
        let stream = |drawn_again: bool| {
            let mut glass = Glass {
                // Past the first picture, which looks at the window's swapchain.
                pictures: 1,
                ..Default::default()
            };
            glass.set_refresh_us(Some(8_333));
            for frame in 1..=60_u32 {
                let at_us = u64::from(frame) * 17_000;
                let rtp = frame * 1_530;
                // No window to ask for an answer: it is put there after the present.
                glass.feedback = Some(Err("a test".to_owned()));
                glass.next_picture(frame, rtp, at_us);
                glass.request(std::ptr::null_mut(), at_us);
                if drawn_again {
                    glass.request(std::ptr::null_mut(), at_us + 2_000);
                }
                let at_ns = at_us * 1_000;
                let told = Feedback::test_ready_with_presented(
                    frame,
                    at_us,
                    at_us,
                    at_ns,
                    Some(at_ns + 4_000_000),
                    0,
                    VSYNC,
                )
                .test_stamped(rtp);
                glass.feedback = Some(Ok(if frame % 3 == 1 {
                    told.test_discarded()
                } else {
                    told
                }));
                assert_eq!(glass.poll(at_us + 10_000).len(), 1);
            }
            glass
        };
        let mut glass = stream(false);
        let loss = glass.take_tearing_loss().expect("ten of thirty are lost");
        assert_eq!(loss.lost, 10);
        assert_eq!(glass.take_tearing_loss(), None, "told once");
        let line = glass.evenness_line(None).unwrap();
        assert!(line.contains(", 0.0% of 39 by more than"), "{line}");
        assert!(line.contains(" ms over 59"), "{line}");
        // The overlay drawn over a picture takes its place: it is a present too.
        assert_eq!(stream(true).take_tearing_loss(), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_display_move_discards_previous_wayland_timing_and_in_flight_answers() {
        let mut glass = Glass {
            feedback: Some(Ok(Feedback::test_ready_with_presented(
                7,
                900,
                1_000,
                2_000_000,
                Some(8_500_000),
                16_666_667,
                VSYNC,
            ))),
            last_glass_us: Some(950),
            last_timed_us: Some(970),
            last_refresh_ns: Some(16_666_667),
            ..Default::default()
        };
        glass.reset_timing(2_000);
        assert!(glass.poll(10_000).is_empty());
        assert!(!glass.timing(10_000));
        assert_eq!(glass.last_refresh_ns, None);
        assert_eq!(glass.phase_timing(10_000, 120.0), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sync_fence_survives_moves_before_callback_and_destroy() {
        use std::ffi::{c_int, c_void};
        use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

        static LISTENER_FN: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        static LISTENER_DATA: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
        static DESTROY_CALLS: AtomicUsize = AtomicUsize::new(0);
        static DUMMY_PROXY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

        unsafe extern "C" fn stub_create_wrapper(_: *mut c_void) -> *mut c_void {
            (&raw const DUMMY_PROXY).cast_mut().cast()
        }
        unsafe extern "C" fn stub_marshal(
            _: *mut wayland::Proxy,
            _: u32,
            _: *const wayland::Interface,
            _: u32,
            _: u32,
        ) -> *mut wayland::Proxy {
            (&raw const DUMMY_PROXY).cast_mut().cast()
        }
        unsafe extern "C" fn stub_add_listener(
            _: *mut wayland::Proxy,
            listener: *const c_void,
            data: *mut c_void,
        ) -> c_int {
            LISTENER_FN.store(listener.cast_mut(), Ordering::SeqCst);
            LISTENER_DATA.store(data, Ordering::SeqCst);
            0
        }
        unsafe extern "C" fn stub_destroy(_: *mut wayland::Proxy) {
            DESTROY_CALLS.fetch_add(1, Ordering::SeqCst);
        }

        let mut api = wayland::Feedback::test_stub_api();
        api.create_wrapper = stub_create_wrapper;
        // SAFETY: stub signature matches variadic `MarshalFlags` when no extra args are read.
        api.marshal_flags = unsafe {
            std::mem::transmute::<
                unsafe extern "C" fn(
                    *mut wayland::Proxy,
                    u32,
                    *const wayland::Interface,
                    u32,
                    u32,
                ) -> *mut wayland::Proxy,
                wayland::MarshalFlags,
            >(stub_marshal)
        };
        api.add_listener = stub_add_listener;
        api.destroy = stub_destroy;

        let fence =
            unsafe { wayland::SyncFence::issue(&api, std::ptr::null_mut(), std::ptr::null_mut()) }
                .expect("stub SyncFence::issue");
        // Move the fence through a heap slot (the pattern that retagged `Box<bool>`).
        let mut slot = Vec::from([fence]);
        let moved = slot.pop().expect("moved SyncFence");
        assert!(!moved.is_done());
        let data = LISTENER_DATA.load(Ordering::SeqCst);
        let listener = LISTENER_FN.load(Ordering::SeqCst)
            as *const unsafe extern "C" fn(*mut c_void, *mut wayland::Proxy, u32);
        unsafe {
            (*listener)(data, (&raw const DUMMY_PROXY).cast_mut().cast(), 1);
        }
        assert!(moved.is_done());
        unsafe { moved.destroy(&api) };
        assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn feedback_async_setup_and_concurrent_slots_survive_moves_and_early_drop() {
        use std::collections::HashMap;
        use std::ffi::{CStr, c_char, c_int, c_void};
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        #[derive(Clone, Copy)]
        struct ListenerPtrs(*const c_void, *mut c_void);
        // SAFETY: `StubWorld` is guarded by a mutex and used only by this single-thread test.
        unsafe impl Send for ListenerPtrs {}

        #[derive(Default)]
        struct StubWorld {
            next_id: usize,
            fail_at: Option<&'static str>,
            listeners: HashMap<usize, ListenerPtrs>,
            destroyed_proxies: Vec<usize>,
            queue_destroys: usize,
            destroyed_before_queue: usize,
        }

        static WORLD: Mutex<Option<StubWorld>> = Mutex::new(None);
        static REGISTRY_IF: wayland::Shared<wayland::Interface> =
            wayland::Shared(wayland::Interface {
                name: c"wl_registry".as_ptr(),
                version: 1,
                method_count: 0,
                methods: std::ptr::null(),
                event_count: 0,
                events: std::ptr::null(),
            });
        static DUMMY_DISPLAY: AtomicUsize = AtomicUsize::new(0xD150);
        static DUMMY_SURFACE: AtomicUsize = AtomicUsize::new(0x50F0);
        static WRAPPER_ALIVE: AtomicBool = AtomicBool::new(false);

        fn with_world<R>(f: impl FnOnce(&mut StubWorld) -> R) -> R {
            let mut guard = WORLD.lock().unwrap_or_else(|e| e.into_inner());
            f(guard.get_or_insert_with(StubWorld::default))
        }

        unsafe extern "C" fn stub_create_queue(_: *mut c_void) -> *mut wayland::Queue {
            with_world(|w| {
                if w.fail_at == Some("queue") {
                    return std::ptr::null_mut();
                }
                std::ptr::without_provenance_mut(0x2000)
            })
        }
        unsafe extern "C" fn stub_queue_destroy(queue: *mut wayland::Queue) {
            assert_eq!(queue as usize, 0x2000);
            with_world(|w| {
                w.queue_destroys += 1;
                w.destroyed_before_queue = w.destroyed_proxies.len();
            });
        }
        unsafe extern "C" fn stub_create_wrapper(_: *mut c_void) -> *mut c_void {
            with_world(|w| {
                if w.fail_at == Some("wrapper") {
                    return std::ptr::null_mut();
                }
                WRAPPER_ALIVE.store(true, Ordering::SeqCst);
                std::ptr::without_provenance_mut(0x3000)
            })
        }
        unsafe extern "C" fn stub_wrapper_destroy(_: *mut c_void) {
            WRAPPER_ALIVE.store(false, Ordering::SeqCst);
        }
        unsafe extern "C" fn stub_get_version(_: *mut wayland::Proxy) -> u32 {
            1
        }
        unsafe extern "C" fn stub_marshal(
            proxy: *mut wayland::Proxy,
            _opcode: u32,
            interface: *const wayland::Interface,
            _version: u32,
            flags: u32,
        ) -> *mut wayland::Proxy {
            if flags & wayland::MARSHAL_FLAG_DESTROY != 0 {
                with_world(|w| w.destroyed_proxies.push(proxy as usize));
                return std::ptr::null_mut();
            }
            let iface = if interface.is_null() {
                ""
            } else {
                unsafe { CStr::from_ptr((*interface).name) }
                    .to_str()
                    .unwrap_or("")
            };
            with_world(|w| {
                if (iface == "wl_registry" && w.fail_at == Some("registry"))
                    || (iface == "wl_callback" && w.fail_at == Some("sync"))
                {
                    return std::ptr::null_mut();
                }
                w.next_id += 1;
                std::ptr::without_provenance_mut(w.next_id)
            })
        }
        unsafe extern "C" fn stub_add_listener(
            proxy: *mut wayland::Proxy,
            listener: *const c_void,
            data: *mut c_void,
        ) -> c_int {
            with_world(|w| {
                w.listeners
                    .insert(proxy as usize, ListenerPtrs(listener, data));
            });
            0
        }
        unsafe extern "C" fn stub_destroy(proxy: *mut wayland::Proxy) {
            with_world(|w| w.destroyed_proxies.push(proxy as usize));
        }

        let make_api = || {
            let mut api = wayland::Feedback::test_stub_api();
            api.create_queue = stub_create_queue;
            api.queue_destroy = stub_queue_destroy;
            api.create_wrapper = stub_create_wrapper;
            api.wrapper_destroy = stub_wrapper_destroy;
            api.get_version = stub_get_version;
            api.marshal_flags = unsafe {
                std::mem::transmute::<
                    unsafe extern "C" fn(
                        *mut wayland::Proxy,
                        u32,
                        *const wayland::Interface,
                        u32,
                        u32,
                    ) -> *mut wayland::Proxy,
                    wayland::MarshalFlags,
                >(stub_marshal)
            };
            api.add_listener = stub_add_listener;
            api.destroy = stub_destroy;
            api.registry_interface = &raw const REGISTRY_IF.0;
            api
        };

        let display = (&raw const DUMMY_DISPLAY).cast_mut().cast();
        let surface = (&raw const DUMMY_SURFACE).cast_mut().cast();

        // 1. Early-return Drop safety across all fallible steps in `begin_with_api`.
        for (stage, expect_queue_destroy) in
            [("queue", 0), ("wrapper", 1), ("registry", 1), ("sync", 1)]
        {
            *WORLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(StubWorld {
                fail_at: Some(stage),
                ..Default::default()
            });
            assert!(wayland::Feedback::begin_with_api(make_api(), display, surface).is_err());
            assert_eq!(
                with_world(|w| w.queue_destroys),
                expect_queue_destroy,
                "stage {stage}"
            );
        }

        // 2. Async setup + moves + concurrent active slots + teardown order.
        *WORLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(StubWorld::default());
        let begun = wayland::Feedback::begin_with_api(make_api(), display, surface)
            .expect("begin_with_api");
        // Move `Feedback` across heap containers before any Wayland callback runs.
        let mut slot = Vec::from([begun]);
        let mut moved = slot.pop().expect("moved Feedback");

        #[repr(C)]
        struct RegFns {
            global: unsafe extern "C" fn(*mut c_void, *mut wayland::Proxy, u32, *const c_char, u32),
            _remove: usize,
        }
        #[repr(C)]
        struct FbFns {
            _sync: usize,
            presented: unsafe extern "C" fn(
                *mut c_void,
                *mut wayland::Proxy,
                u32,
                u32,
                u32,
                u32,
                u32,
                u32,
                u32,
            ),
            discarded: unsafe extern "C" fn(*mut c_void, *mut wayland::Proxy),
        }

        // Dispatch `wl_registry.global` using the pointer registered before the move.
        let reg_ptrs = with_world(|w| w.listeners[&1]);
        let global_fn = unsafe { (*reg_ptrs.0.cast::<RegFns>()).global };
        unsafe {
            global_fn(
                reg_ptrs.1,
                std::ptr::without_provenance_mut(1),
                7,
                c"wp_presentation".as_ptr(),
                1,
            );
        }

        // Move `Feedback` again through an `Option` (as `Glass` stores it) before clock/sync callbacks.
        let mut holder = Some(moved);
        moved = holder.take().expect("moved again");

        // Fire `wl_callback.done` for sync fence (#2) and `wp_presentation.clock_id` (#3).
        let sync_ptrs = with_world(|w| w.listeners[&2]);
        let sync_fn = unsafe {
            *sync_ptrs
                .0
                .cast::<unsafe extern "C" fn(*mut c_void, *mut wayland::Proxy, u32)>()
        };
        unsafe {
            sync_fn(sync_ptrs.1, std::ptr::without_provenance_mut(2), 1);
        }

        let pres_ptrs = with_world(|w| w.listeners[&3]);
        let clock_fn = unsafe {
            *pres_ptrs
                .0
                .cast::<unsafe extern "C" fn(*mut c_void, *mut wayland::Proxy, u32)>()
        };
        unsafe {
            clock_fn(
                pres_ptrs.1,
                std::ptr::without_provenance_mut(3),
                libc::CLOCK_MONOTONIC as u32,
            );
        }

        moved.pump(1_000);
        assert_eq!(moved.timed_known(), Some(true));
        assert!(moved.timed());

        // Request two frames concurrently (`slot A` and `slot B`), then move `Feedback` again.
        moved.request(10, 0, 900, 1_000);
        moved.request(11, 0, 1_900, 2_000);
        let mut moved = Vec::from([moved])
            .pop()
            .expect("moved with in-flight slots");

        // Dispatch `presented` on slot A (#4) and `discarded` on slot B (#5) AFTER both were registered.
        let fb_a_ptrs = with_world(|w| w.listeners[&4]);
        let presented_fn = unsafe { (*fb_a_ptrs.0.cast::<FbFns>()).presented };
        unsafe {
            presented_fn(
                fb_a_ptrs.1,
                std::ptr::without_provenance_mut(4),
                0,
                10,
                500,
                16_666_667,
                0,
                0,
                VSYNC | ZERO_COPY,
            );
        }

        let fb_b_ptrs = with_world(|w| w.listeners[&5]);
        let discarded_fn = unsafe { (*fb_b_ptrs.0.cast::<FbFns>()).discarded };
        unsafe {
            discarded_fn(fb_b_ptrs.1, std::ptr::without_provenance_mut(5));
        }

        let shown = moved.poll(3_000);
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].frame, 10);
        assert!(
            matches!(shown[0].outcome, Outcome::Presented { flags, .. } if flags == (VSYNC | ZERO_COPY))
        );
        assert_eq!(shown[1].frame, 11);
        assert_eq!(shown[1].outcome, Outcome::Discarded);

        // Leave one frame (#6) in flight on drop to verify `Drop` destroys pending proxies before queue teardown.
        moved.request(12, 0, 2_900, 3_000);
        drop(moved);

        with_world(|w| {
            assert_eq!(w.queue_destroys, 1);
            assert_eq!(w.destroyed_before_queue, w.destroyed_proxies.len());
            // #2 (sync), #4 (slot A), #5 (slot B), #6 (pending slot C), #3 (presentation), #1 (registry)
            for id in [1usize, 2, 3, 4, 5, 6] {
                assert!(
                    w.destroyed_proxies.contains(&id),
                    "proxy {id} was not destroyed"
                );
            }
        });
    }
}
