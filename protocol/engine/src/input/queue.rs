//! The input queue: the `LiSend*` API, with moonlight-common-c's batching (relative motion
//! summed, absolute motion, controller axes and motion sensors sent as their latest state,
//! pen moves collapsed, text split per code point) and Nightjar's network grace rule
//! (input held back while the host is silent, then replaced by the current state).

mod hold;
mod poll;
#[doc(hidden)]
pub use poll::note_sent;
mod send;
mod watch;

use std::time::{Duration, Instant};

use hold::Held;
use watch::{Entries, InputWatch, Miss, entry_kind};
pub use watch::{InputKind, LATE_INPUT};

use nightjar_policy::controller::gyro_button::{GyroButton, GyroGate};
use nightjar_policy::controller::play::Play;

use super::event::{Delivery, Group, InputEvent, MAX_CONTROLLERS, touch_event};


/// Most packets waiting to be sent (`MAX_QUEUED_INPUT_PACKETS`).
pub const MAX_QUEUED: usize = 150;
/// Releases a full queue keeps room for above [`MAX_QUEUED`]: a key or button going up must reach
/// the PC, so a burst of presses cannot take the room its release needs.
const RELEASE_RESERVE: usize = 8;
/// Mouse and pen motion closer together than this waits to be batched with the next.
pub const MOTION_BATCHING_INTERVAL: Duration = Duration::from_millis(1);
/// A relative motion floor that a 1 kHz mouse's reports, jitter included, stay clear of, while
/// a 4 or 8 kHz mouse is merged ([`Queue::set_relative_motion_floor`]).
pub const FAST_MOUSE_FLOOR: Duration = Duration::from_micros(500);
/// Text waits this long after earlier input so Windows has processed key events first.
pub const TEXT_SETTLE: Duration = Duration::from_millis(10);
const WHEEL_DELTA: i32 = 120;
const MAX_MOTION_TYPES: usize = 2;

/// The target of a queue poll. The output type chooses the encoder at compile time.
pub trait InputEncoder<T> {
    fn encode(&mut self, transport: &mut T, event: &InputEvent, delivery: Delivery);
}

/// Scheduling information and optional immediate delivery supplied by the transport.
/// A transport without a direct path or input repetition says so; the other methods then keep
/// their defaults.
pub trait InputTransport {
    /// Whether continuous input can leave at once on a path of its own ([`Self::try_direct`]).
    fn has_direct(&self) -> bool;
    fn direct_ready(&self) -> bool {
        false
    }
    /// Whether what the host hasn't confirmed is sent again.
    fn repeats(&self) -> bool;
    fn trigger_bits(&self, _before: u8, _left: u8, _right: u8) -> u8 {
        0
    }
    fn pending(&self) -> bool {
        false
    }
    fn needs_wake(&self) -> bool {
        false
    }
    fn carries_events(&self) -> bool {
        false
    }
    fn unconfirmed_position(&self) -> Option<InputEvent> {
        None
    }
    /// Sends the event on the direct path; `false` leaves it to the batch.
    fn try_direct(&mut self, event: &InputEvent, mouse_pending: bool) -> bool;
    fn idle_pad(&mut self, _event: &InputEvent, _slot: usize, _now: Instant) -> bool {
        false
    }
    fn neutral(&mut self, _slot: usize) {}
    fn forget(&mut self, _slot: u8) {}
    fn max_controllers(&self) -> u8 {
        MAX_CONTROLLERS
    }
    fn controller(&self, number: u16, _mask: &mut u16, _buttons: &mut u32) -> u16 {
        number % u16::from(MAX_CONTROLLERS)
    }
    fn keyboard(&self, _key: u16, _modifiers: &mut u8, _flags: &mut u8) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputError {
    /// Input has stopped (`-2` in the C API).
    Stopped,
    /// The host does not take this event (`LI_ERR_UNSUPPORTED`).
    Unsupported,
    /// The queue is full.
    QueueFull,
    /// A parameter is out of range (`-3`).
    Invalid,
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stopped => "input has stopped",
            Self::Unsupported => "the host does not support this input",
            Self::QueueFull => "the input queue is full",
            Self::Invalid => "invalid input parameter",
        })
    }
}

impl std::error::Error for InputError {}

#[derive(Clone, Debug, PartialEq)]
struct Pending {
    event: InputEvent,
    channel: Group,
    delivery: Delivery,
}

impl Pending {
    fn new(event: InputEvent) -> Self {
        Self {
            channel: event.group(),
            delivery: event.default_delivery(),
            event,
        }
    }
}

enum Entry {
    Event(Pending),
    /// A controller state that later calls with the same buttons update in place.
    Controller {
        id: u64,
        state: Pending,
        /// The player moved or let go of something. Not the neutral state that follows an arrival.
        by_player: bool,
    },
    /// Motion gathered since the mouse event queued before it.
    RelativeMouse((i32, i32)),
    /// One queue slot for a move and the button immediately after it, even in a long drag.
    MoveAndClick((i32, i32), u8, bool),
    /// The latest x, y, width and height since the mouse event queued before it.
    AbsoluteMouse((i16, i16, i16, i16)),
    Motion {
        number: u8,
        kind: u8,
    },
    Text(Vec<u8>),
}

/// Whether `entry` is something going up: a key or button release, a neutral controller, or a
/// touch, pen or controller contact ending. A full queue keeps [`RELEASE_RESERVE`] for these.
fn is_release(entry: &Entry, touchpad_buttons: u8) -> bool {
    match entry {
        Entry::Event(Pending { event, .. }) => match event {
            InputEvent::Keyboard { down, .. } | InputEvent::MouseButton { down, .. } => !*down,
            InputEvent::Touch { event, .. }
            | InputEvent::Pen { event, .. }
            | InputEvent::ControllerTouch { event, .. }
            | InputEvent::Touchpad { event, .. } => touch_event::is_end(*event),
            InputEvent::TouchpadFrame {
                count,
                buttons,
                contacts,
                ..
            } => {
                (*buttons == 0 && touchpad_buttons != 0)
                    || *count == 0
                    || contacts[..usize::from(*count).min(contacts.len())]
                        .iter()
                        .any(|c| touch_event::is_end(c.event))
            }
            _ => false,
        },
        Entry::Controller { state, .. } => matches!(
            &state.event,
            InputEvent::Controller {
                buttons: 0,
                left_trigger: 0,
                right_trigger: 0,
                left_stick: (0, 0),
                right_stick: (0, 0),
                ..
            }
        ),
        _ => false,
    }
}

#[derive(Clone, Copy, Default)]
struct SensorState {
    xyz: [f32; 3],
    dirty: bool,
}

/// The input stream of one connection. Producers call the `send_*` methods from any thread
/// (behind a lock); the control thread calls [`Self::poll_into`] and sends what it returns.
pub struct Queue<T> {
    #[doc(hidden)]
    pub transport: T,
    extended: bool,
    feature_flags: u32,
    batched_scroll: bool,
    stopped: bool,
    unbatched: bool,
    motion_interval_override: Option<Duration>,
    relative_floor: Duration,
    entries: Entries,
    watch: InputWatch,
    next_id: u64,
    controller_batch: [Option<u64>; MAX_CONTROLLERS as usize],
    sensors: [[SensorState; MAX_MOTION_TYPES]; MAX_CONTROLLERS as usize],
    pen_buttons: u8,
    pen_tool: u8,
    touchpad_buttons: u8,
    pen_barrel_roll: bool,
    controller_identity: bool,
    /// Slots for which this host has a nonzero model on file.
    known_models: u16,
    replaces_controllers: bool,
    scroll_accumulator: i32,
    /// Fractional wheel units (1/120 of a click) not yet sent, per axis: a trackpad reports a
    /// fraction of a notch per event, and each turn carries the fraction it left.
    wheel_units: (f64, f64),
    position: (f32, f32),
    last_mouse: Option<Instant>,
    /// True once `poll_inner` armed a sub-interval wait timer for a coalesced mouse entry so
    /// subsequent high-rate mouse reports merge into the waiting entry without
    /// spuriously waking the control thread on every report.
    mouse_timer_armed: bool,
    /// This poll put a mouse event into its batch, which leaves after the poll: a datagram sent
    /// before that would overtake it.
    mouse_in_batch: bool,
    last_pen: Option<Instant>,
    text_ready_at: Option<Instant>,
    holding: bool,
    held: Held,
    /// Where speaker bindings go, when the ANNOUNCE asked for speaker PCM (0x5602).
    ps_speaker: Option<std::sync::Arc<crate::input::speaker::Owners>>,
    /// The slots the host has a controller in, as the last arrival and controller packet told
    /// it: it ignores a speaker binding for one of them.
    speaker_slots: u16,
    /// Last `(active_mask, buttons, axes_nonzero_mask)` sent per controller slot, so pure
    /// analog updates bypass ENet while button/mask transitions and any single stick or trigger
    /// returning to neutral stay on reliable ENet.
    controller_direct_state: [Option<(u16, u32, u8)>; MAX_CONTROLLERS as usize],
    /// The last state sent for each controller, to say it again when another one joins.
    last_controllers: [Option<InputEvent>; MAX_CONTROLLERS as usize],
    /// The slots whose last state had a button, stick or trigger in use.
    controllers_in_use: u16,
    /// The player's "Gyro button": which gyro samples leave.
    gyro: GyroGate,
    play: Play,
}

impl<T: InputTransport> Queue<T> {
    pub fn with_transport(
        transport: T,
        feature_flags: u32,
        extended: bool,
        batched_scroll: bool,
    ) -> Self {
        Self {
            transport,
            extended,
            feature_flags,
            batched_scroll,
            stopped: false,
            unbatched: false,
            motion_interval_override: None,
            relative_floor: Duration::ZERO,
            entries: Entries::default(),
            watch: InputWatch::default(),
            next_id: 0,
            controller_batch: [None; MAX_CONTROLLERS as usize],
            sensors: [[SensorState::default(); MAX_MOTION_TYPES]; MAX_CONTROLLERS as usize],
            pen_buttons: 0,
            pen_tool: 0,
            touchpad_buttons: 0,
            pen_barrel_roll: false,
            controller_identity: false,
            known_models: 0,
            replaces_controllers: false,
            scroll_accumulator: 0,
            wheel_units: (0.0, 0.0),
            position: (0.5, 0.5),
            last_mouse: None,
            mouse_timer_armed: false,
            mouse_in_batch: false,
            last_pen: None,
            text_ready_at: None,
            holding: false,
            held: Held::default(),
            ps_speaker: None,
            speaker_slots: 0,
            controller_direct_state: [None; MAX_CONTROLLERS as usize],
            last_controllers: Default::default(),
            controllers_in_use: 0,
            gyro: GyroGate::default(),
            play: Play::default(),
        }
    }

    /// Whether somebody is playing with a controller, so nothing may open over the game by itself.
    pub fn playing(&self, now: Instant) -> bool {
        self.play.playing(now)
    }

    /// Whether `self.entries` contains a mouse event other than `RelativeMouse` (when
    /// `allow_relative` is true) or other than `AbsoluteMouse` (when false). Used to scope
    /// Direct-UDP mouse ordering barriers to conflicting mouse events only.
    pub(super) fn has_mouse_barrier(&self, allow_relative: bool) -> bool {
        self.entries.iter().any(|entry| {
            is_mouse_entry(entry)
                && !(allow_relative && matches!(entry, Entry::RelativeMouse(_)))
                && !(!allow_relative && matches!(entry, Entry::AbsoluteMouse(_)))
        })
    }

    pub(super) fn has_controller_setup_for(&self, controller: u8) -> bool {
        self.entries
            .iter()
            .any(|entry| is_controller_setup_for(entry, controller))
    }

    pub(super) fn has_controller_touch_barrier_for(&self, controller: u8) -> bool {
        self.entries
            .iter()
            .any(|entry| is_controller_touch_barrier_for(entry, controller))
    }

    /// Whether the control thread needs to wake to process queued input. Returns `false` when
    /// the queue is empty (e.g. sent directly over UDP) or when only a mouse flush timer is
    /// pending and the control thread is already armed for that deadline.
    #[doc(hidden)]
    pub fn needs_wake(&self) -> bool {
        (!self.is_empty() && !self.mouse_timer_armed) || self.transport.needs_wake()
    }

    fn try_send_direct(&mut self, event: &InputEvent) -> bool {
        !self.holding && self.transport.try_direct(event, self.mouse_in_batch)
    }

    #[doc(hidden)]
    pub fn has_work(&self) -> bool {
        !self.is_empty() || self.transport.pending()
    }

    fn put<S: InputEncoder<T>>(
        &mut self,
        event: &InputEvent,
        group: Group,
        delivery: Delivery,
        out: &mut S,
    ) {
        self.mouse_in_batch |= group == Group::Mouse;
        out.encode(&mut self.transport, event, delivery);
    }

    /// The host's `x-ss-general.featureFlags`, for a client choosing how to send.
    pub fn feature_flags(&self) -> u32 {
        self.feature_flags
    }

    /// Refuses further input; what is queued can still be drained.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.mouse_timer_armed = false;
    }

    /// Never sends anything: drops what is queued (including the haptics enable) and refuses
    /// input, as when moonlight-common-c never starts the input stream of a remote monitor.
    pub fn disable(&mut self) {
        self.entries.clear();
        self.mouse_timer_armed = false;
        self.stopped = true;
    }

    /// Sends mouse and pen motion at once instead of waiting [`MOTION_BATCHING_INTERVAL`]
    /// to batch it (Nightjar's "Unbatched input"). Motion is still merged while it waits in
    /// the queue behind other packets.
    pub fn set_unbatched(&mut self, unbatched: bool) {
        self.unbatched = unbatched;
        self.mouse_timer_armed = false;
    }

    /// Overrides the batching interval used for mouse and pen motion when [`Self::set_unbatched`]
    /// is false. Relative mouse motion still respects [`Self::set_relative_motion_floor`].
    pub fn set_motion_batching_interval(&mut self, interval: Duration) {
        self.motion_interval_override = Some(interval);
        self.mouse_timer_armed = false;
    }

    /// Relative mouse motion leaves at most once per `floor` after the last packet, unbatched
    /// too, so a fast mouse (4 or 8 kHz) is merged instead of sending a packet per report. The
    /// floor counts from the send, which comes after the report and jitters, and Windows rounds
    /// the control thread's wait up to a whole millisecond: keep it well under the slower
    /// mice's report interval ([`FAST_MOUSE_FLOOR`]).
    pub fn set_relative_motion_floor(&mut self, floor: Duration) {
        self.relative_floor = floor;
        self.mouse_timer_armed = false;
    }

    /// Sends a pen's known barrel roll as 0x5500000B (`rubylight_protocol::pen`). Only for a
    /// host with both `PenBarrelRollVersion` and `x-ss-general.penBarrelRoll`; otherwise the
    /// roll is dropped and pens go as the stock 0x55000003.
    pub fn set_pen_barrel_roll(&mut self, offered: bool) {
        self.pen_barrel_roll = offered;
    }

    /// Sends controller identities (0x55000080): only for a host with
    /// `ControllerIdentityVersion` (`Feature::ControllerIdentity`). Otherwise
    /// identities are dropped. The C button's flag (0x40_0000) is the caller's
    /// to gate: it is also a Steam Controller's left grip touch, so
    /// [`Self::send_controller`] never clears it (an app that sends C drops it
    /// from a host without identities itself, as the desktop does).
    pub fn set_controller_identity(&mut self, offered: bool) {
        self.controller_identity = offered;
    }

    /// Whether a second arrival for a gamepad in use changes its type on the host
    /// (`Feature::ControllerPreparation`). Any other host ignores one, so there the gamepad has to
    /// leave first.
    pub fn set_replaces_controllers(&mut self, offered: bool) {
        self.replaces_controllers = offered;
    }

    pub fn replaces_controllers(&self) -> bool {
        self.replaces_controllers
    }

    /// Only hosts that take arrivals but ignore a second one need an unplug to change type.
    /// GameStream has no arrivals and every controller is always an Xbox controller.
    pub fn needs_controller_unplug(&self) -> bool {
        self.extended && !self.replaces_controllers
    }

    /// Lets a controller's gyro through only by this button ("Gyro button"). Set it before the
    /// first controller state; the button itself still reaches the PC.
    pub fn set_gyro_button(&mut self, button: GyroButton) {
        self.gyro = GyroGate::new(button);
    }

    /// Whether [`Self::send_controller_identity`] reaches the host. An app that
    /// sends the C button gates that too (the desktop does); the flag is also a
    /// Steam Controller's left grip, which [`Self::send_controller`] keeps.
    pub fn controller_identity(&self) -> bool {
        self.controller_identity
    }

    /// The number of controller slots supported by the host.
    pub fn max_controllers(&self) -> u8 {
        self.transport.max_controllers()
    }

    /// Binds PlayStation controllers whose arrival asks for speaker PCM, noting owners in
    /// `owners`; without it (the default) their arrival loses that capability.
    pub fn set_ps_speaker(
        &mut self,
        owners: Option<std::sync::Arc<crate::input::speaker::Owners>>,
    ) {
        self.ps_speaker = owners;
    }

    fn motion_interval(&self) -> Duration {
        if self.unbatched {
            Duration::ZERO
        } else {
            self.motion_interval_override
                .unwrap_or(MOTION_BATCHING_INTERVAL)
        }
    }

    fn relative_motion_interval(&self) -> Duration {
        if self.unbatched {
            self.relative_floor
        } else if let Some(interval) = self.motion_interval_override {
            interval.max(self.relative_floor)
        } else if !self.relative_floor.is_zero() {
            self.relative_floor
        } else {
            MOTION_BATCHING_INTERVAL
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && !self.holding
    }

    /// A client was handed input `age` after it was made. Past [`LATE_INPUT`] the log says so.
    pub fn note_arrival(&mut self, kind: InputKind, age: Duration) {
        if !self.stopped {
            self.watch.arrived(kind, age, Instant::now());
        }
    }

    /// The line for the log when input was late or missed since the last one.
    #[doc(hidden)]
    pub fn watch_line(&mut self, now: Instant, ending: bool) -> Option<String> {
        self.watch.line(now, ending)
    }

    /// [`Self::watch_line`] for a connection that ended by itself: what is still queued never
    /// reaches the PC, and no later line says so.
    #[doc(hidden)]
    pub fn lost_line(&mut self, now: Instant) -> Option<String> {
        for entry in self.entries.iter() {
            self.watch
                .missed(entry_kind(entry), Miss::ConnectionEnded, now);
        }
        self.watch.line(now, true)
    }

    /// Whether input is held back for a silent host.
    pub fn is_holding(&self) -> bool {
        self.holding
    }

    fn check(&self) -> Result<(), InputError> {
        if self.stopped {
            Err(InputError::Stopped)
        } else {
            Ok(())
        }
    }

    fn offer(&mut self, entry: Entry) -> Result<(), InputError> {
        if self.entries.len() >= MAX_QUEUED {
            let made_room = self.drop_unreliable();
            if !made_room
                && (!is_release(&entry, self.touchpad_buttons)
                    || self.entries.len() >= MAX_QUEUED + RELEASE_RESERVE)
            {
                self.watch
                    .missed(entry_kind(&entry), Miss::QueueFull, Instant::now());
                return Err(InputError::QueueFull);
            }
        }
        self.entries.push_back(entry, Instant::now());
        self.mouse_timer_armed = false;
        Ok(())
    }

    /// Drops the oldest event the protocol allows to be lost, to make room for one it does not
    /// (a release, a key, a click): a full queue must never cost the host a button it still holds
    /// down. Moves and hovers are the only entries that go.
    fn drop_unreliable(&mut self) -> bool {
        let Some(at) = self.entries.iter().position(|entry| {
            matches!(entry, Entry::Event(pending) if pending.delivery == Delivery::Unreliable)
        }) else {
            return false;
        };
        if let Some((dropped, _)) = self.entries.remove(at) {
            self.watch
                .missed(entry_kind(&dropped), Miss::QueueFull, Instant::now());
        }
        true
    }

    #[doc(hidden)]
    pub fn offer_event(&mut self, event: InputEvent) -> Result<(), InputError> {
        self.offer(Entry::Event(Pending::new(event)))
    }
}

fn is_mouse_entry(entry: &Entry) -> bool {
    matches!(
        entry,
        Entry::RelativeMouse(_) | Entry::MoveAndClick(..) | Entry::AbsoluteMouse(_)
    ) || matches!(
        entry,
        Entry::Event(Pending {
            event: InputEvent::MouseMove { .. }
                | InputEvent::MousePosition { .. }
                | InputEvent::MouseButton { .. }
                | InputEvent::Scroll { .. }
                | InputEvent::HScroll { .. },
            ..
        })
    )
}

fn entry_channel(entry: &Entry) -> Group {
    match entry {
        Entry::Event(pending) => pending.channel,
        Entry::Controller { state, .. } => state.channel,
        Entry::RelativeMouse(_) | Entry::MoveAndClick(..) | Entry::AbsoluteMouse(_) => Group::Mouse,
        Entry::Motion { number, .. } => Group::Sensor(*number),
        Entry::Text(_) => Group::Keyboard,
    }
}

fn is_controller_setup_for(entry: &Entry, controller: u8) -> bool {
    matches!(
        entry,
        Entry::Event(Pending {
            event: InputEvent::ControllerArrival { number, .. }
                | InputEvent::ControllerIdentity { number, .. }
                | InputEvent::SpeakerBinding { number, .. },
            ..
        }) if *number == controller
    ) || matches!(
        entry,
        Entry::Event(Pending {
            event: InputEvent::SteamAttributes(attrs),
            ..
        }) if attrs.controller == controller
    )
}

fn is_controller_touch_barrier_for(entry: &Entry, controller: u8) -> bool {
    is_controller_setup_for(entry, controller)
        || matches!(
            entry,
            Entry::Event(Pending {
                event: InputEvent::ControllerTouch { number, .. },
                ..
            }) if *number == controller
        )
}

#[cfg(feature = "test-support")]
#[doc(hidden)]
pub use poll::code_points;

#[cfg(feature = "test-support")]
#[doc(hidden)]
impl<T: InputTransport> Queue<T> {
    pub fn hold_key(&mut self, event: InputEvent) {
        self.hold(Pending::new(event), Some(InputKind::Key));
    }

    pub fn held_key(&self, index: usize) -> bool {
        self.held.keyboard[index].is_some()
    }

    pub fn queue_position(&mut self, position: (i16, i16, i16, i16), now: Instant) {
        self.entries.push_back(Entry::AbsoluteMouse(position), now);
    }
}
