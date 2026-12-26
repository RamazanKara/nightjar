//! Which input left late or never reached the PC, for the log a problem report carries
//! (nightjar#346): the kind, how late, why and when. Never which key, button, text or position.

use std::collections::VecDeque;
use std::ops::Deref;
use std::time::{Duration, Instant};

use super::{Entry, Pending};
use crate::input::packets::InputEvent;

/// Input this old when it leaves is late: a player feels it, and no batching waits as long.
pub const LATE_INPUT: Duration = Duration::from_millis(50);
/// Lines stay this far apart; what happens in between is counted in the next.
const LINE_SPACING: Duration = Duration::from_secs(10);
/// Past this many lines they space out, as the logs are short.
const CLOSE_LINES: u32 = 12;
const LATE_LINE_SPACING: Duration = Duration::from_secs(60);

/// What a player did, without what it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Key,
    Text,
    MouseMove,
    MouseButton,
    Wheel,
    Controller,
    ControllerMotion,
    Touch,
    Pen,
    Touchpad,
}

impl std::fmt::Display for InputKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Key => "key",
            Self::Text => "text",
            Self::MouseMove => "mouse move",
            Self::MouseButton => "mouse button",
            Self::Wheel => "wheel",
            Self::Controller => "controller",
            Self::ControllerMotion => "controller motion",
            Self::Touch => "touch",
            Self::Pen => "pen",
            Self::Touchpad => "touchpad",
        })
    }
}

/// None for what no player did, such as a controller's arrival, which waits for the connection.
fn event_kind(event: &InputEvent) -> Option<InputKind> {
    Some(match event {
        InputEvent::Keyboard { .. } => InputKind::Key,
        InputEvent::Text(_) => InputKind::Text,
        InputEvent::MouseMove { .. } | InputEvent::MousePosition { .. } => InputKind::MouseMove,
        InputEvent::MouseButton { .. } => InputKind::MouseButton,
        InputEvent::Scroll { .. } | InputEvent::HScroll { .. } => InputKind::Wheel,
        InputEvent::Controller { .. } | InputEvent::ControllerTouch { .. } => InputKind::Controller,
        InputEvent::ControllerMotion { .. } => InputKind::ControllerMotion,
        InputEvent::Touch { .. } => InputKind::Touch,
        InputEvent::Pen { .. } => InputKind::Pen,
        InputEvent::Touchpad { .. } | InputEvent::TouchpadFrame { .. } => InputKind::Touchpad,
        InputEvent::EnableHaptics
        | InputEvent::ControllerArrival { .. }
        | InputEvent::ControllerIdentity { .. }
        | InputEvent::SpeakerBinding { .. }
        | InputEvent::SteamAttributes(_)
        | InputEvent::ControllerBattery { .. } => return None,
    })
}

pub(super) fn entry_kind(entry: &Entry) -> Option<InputKind> {
    match entry {
        Entry::Event(Pending { event, .. }) => event_kind(event),
        Entry::Controller { by_player, .. } => by_player.then_some(InputKind::Controller),
        Entry::RelativeMouse(_) | Entry::AbsoluteMouse(_) => Some(InputKind::MouseMove),
        Entry::MoveAndClick(..) => Some(InputKind::MouseMove),
        Entry::Motion { .. } => Some(InputKind::ControllerMotion),
        Entry::Text(_) => Some(InputKind::Text),
    }
}

/// The queued entries, each with the time it was queued. A newer state merged into a queued
/// entry keeps the entry's time.
#[derive(Default)]
pub(super) struct Entries {
    list: VecDeque<Entry>,
    since: VecDeque<Instant>,
}

impl Deref for Entries {
    type Target = VecDeque<Entry>;

    fn deref(&self) -> &Self::Target {
        &self.list
    }
}

impl Entries {
    pub(super) fn push_back(&mut self, entry: Entry, since: Instant) {
        self.list.push_back(entry);
        self.since.push_back(since);
    }

    pub(super) fn insert(&mut self, index: usize, entry: Entry, since: Instant) {
        self.list.insert(index, entry);
        self.since.insert(index, since);
    }

    pub(super) fn remove(&mut self, index: usize) -> Option<(Entry, Instant)> {
        self.list.remove(index).zip(self.since.remove(index))
    }

    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut Entry> {
        self.list.get_mut(index)
    }

    /// Counts the entry's wait from `since` instead of when it was queued.
    pub(super) fn restart(&mut self, index: usize, since: Instant) {
        self.since[index] = since;
    }

    pub(super) fn clear(&mut self) {
        self.list.clear();
        self.since.clear();
    }
}

/// Where late input lost its time.
#[derive(Clone, Copy)]
enum Delay {
    /// Before Nightjar: the system handed it over late, or Nightjar's window was busy.
    Arrival,
    /// ENet still waited for the PC to confirm earlier packets.
    Unconfirmed,
    /// The thread that sends input ran late.
    SendThread,
}

/// Why input never reached the PC as it was made.
#[derive(Clone, Copy)]
pub(super) enum Miss {
    QueueFull,
    /// The PC was silent: it gets the state of now once it answers, not what happened meanwhile.
    PcSilent,
    /// The connection ended with the input still queued.
    ConnectionEnded,
}

#[derive(Default)]
pub(super) struct InputWatch {
    late: u32,
    last_late: Option<(InputKind, Duration, Delay, Instant)>,
    missed: u32,
    last_missed: Option<(InputKind, Miss, Instant)>,
    /// When reliable input last waited for the PC's confirmation.
    unconfirmed_at: Option<Instant>,
    lines: u32,
    line_at: Option<Instant>,
}

impl InputWatch {
    pub(super) fn waited_for_window(&mut self, now: Instant) {
        self.unconfirmed_at = Some(now);
    }

    /// Input queued at `since` leaves at `now`.
    pub(super) fn left(&mut self, kind: Option<InputKind>, since: Instant, now: Instant) {
        let age = now.saturating_duration_since(since);
        if age < LATE_INPUT {
            return;
        }
        let delay = if self.unconfirmed_at.is_some_and(|at| at >= since) {
            Delay::Unconfirmed
        } else {
            Delay::SendThread
        };
        if let Some(kind) = kind {
            self.note_late(kind, age, delay, now);
        }
    }

    pub(super) fn arrived(&mut self, kind: InputKind, age: Duration, now: Instant) {
        if age >= LATE_INPUT {
            self.note_late(kind, age, Delay::Arrival, now);
        }
    }

    fn note_late(&mut self, kind: InputKind, age: Duration, delay: Delay, now: Instant) {
        self.late = self.late.saturating_add(1);
        self.last_late = Some((kind, age, delay, now));
    }

    pub(super) fn missed(&mut self, kind: Option<InputKind>, why: Miss, now: Instant) {
        if let Some(kind) = kind {
            self.missed = self.missed.saturating_add(1);
            self.last_missed = Some((kind, why, now));
        }
    }

    /// The line due at `now`, if input was late or missed since the last one. `ending` does not
    /// wait for the spacing: the stream has no later line.
    pub(super) fn line(&mut self, now: Instant, ending: bool) -> Option<String> {
        if self.late == 0 && self.missed == 0 {
            return None;
        }
        let spacing = if self.lines < CLOSE_LINES {
            LINE_SPACING
        } else {
            LATE_LINE_SPACING
        };
        if !ending
            && self
                .line_at
                .is_some_and(|at| now.saturating_duration_since(at) < spacing)
        {
            return None;
        }
        let ago = |at: Instant| now.saturating_duration_since(at).as_secs_f32();
        let mut line = format!("Input: {} late, {} missed", self.late, self.missed);
        if let Some((kind, age, delay, at)) = self.last_late.take() {
            let place = match delay {
                Delay::Arrival => "before it reached Nightjar's stream",
                Delay::Unconfirmed => "behind input the PC had not confirmed",
                Delay::SendThread => "in the thread that sends input",
            };
            line.push_str(&format!(
                "; last late: {kind}, {} ms {place}, {:.1} s ago",
                age.as_millis(),
                ago(at)
            ));
        }
        if let Some((kind, why, at)) = self.last_missed.take() {
            let why = match why {
                Miss::QueueFull => "the send queue was full",
                Miss::PcSilent => "the PC did not answer",
                Miss::ConnectionEnded => "the connection had ended",
            };
            line.push_str(&format!(
                "; last missed: {kind}, {why}, {:.1} s ago",
                ago(at)
            ));
        }
        (self.late, self.missed) = (0, 0);
        self.lines = self.lines.saturating_add(1);
        self.line_at = Some(now);
        Some(line)
    }
}
