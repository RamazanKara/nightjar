//! Pure, zero-allocation state machine, single-owner gate, 8-sector stick/D-pad geometry,
//! and 2-second cancelable disconnect confirmation countdown for Nightjar's "Hold Start"
//! radial quick wheel, shared by Desktop and Android.
//!
//! Inspired by Moonlight V+'s Start-hold wheel and owner gate (qiin2333/moonlight-vplus, GPL-3.0).

/// Hold duration required to open the radial quick wheel when enabled.
pub const HOLD_DELAY_MS: u64 = 400;
/// Cancelable confirmation countdown before executing Disconnect.
pub const DISCONNECT_COUNTDOWN_MS: u64 = 2_000;
/// Stick radial magnitude required to highlight a sector from neutral.
pub const STICK_ACTIVATE_RADIUS: f32 = 0.42;
/// Stick radial magnitude below which an active selection returns to neutral (cancel).
pub const STICK_CANCEL_RADIUS: f32 = 0.28;
/// Analog D-pad / hat axis threshold required to select a direction.
pub const DPAD_THRESHOLD: f32 = 0.5;
/// Total number of sectors on the radial quick wheel.
pub const SECTOR_COUNT: usize = 8;

/// Identifier of a connected controller (SDL instance ID, Android `InputDevice` ID, etc.).
pub type ControllerId = u32;

/// Which controller button is held to open the radial quick wheel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldButton {
    /// Hold Start / Options / + (default).
    #[default]
    Start,
    /// Hold Guide / PS / Home (suppresses `guide_hold_ms` Control Center hold; short press and
    /// chords still pass Guide through to the PC).
    Guide,
}

impl HoldButton {
    pub const ALL: [Self; 2] = [Self::Start, Self::Guide];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Guide => "guide",
        }
    }

    pub fn from_key(key: Option<&str>) -> Self {
        match key {
            Some("guide") => Self::Guide,
            _ => Self::Start,
        }
    }
}

/// Whether holding Guide opens the radial wheel instead of Control Center (`guide_hold_ms`).
pub const fn suppresses_guide_menu_hold(wheel_enabled: bool, button: HoldButton) -> bool {
    wheel_enabled && matches!(button, HoldButton::Guide)
}

const DPAD_UP: u8 = 1 << 0;
const DPAD_DOWN: u8 = 1 << 1;
const DPAD_LEFT: u8 = 1 << 2;
const DPAD_RIGHT: u8 = 1 << 3;

/// One of the wheel's 8 places, clockwise from North (0 deg). What sits in it is the player's choice
/// (`crate::wheel_slots`); the state machine and the geometry only know places.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Place(u8);

impl Place {
    /// All 8 places in clockwise order starting at North (index 0..8).
    pub const ALL: [Place; SECTOR_COUNT] = [
        Place(0),
        Place(1),
        Place(2),
        Place(3),
        Place(4),
        Place(5),
        Place(6),
        Place(7),
    ];

    /// 0-based clockwise index (`0..SECTOR_COUNT`).
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// Maps a 0-based index (`0..SECTOR_COUNT`) back to a [`Place`].
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < SECTOR_COUNT {
            Some(Self(index as u8))
        } else {
            None
        }
    }

    /// Center angle of this place in degrees clockwise from North (`0.0..360.0`).
    pub const fn angle_deg(self) -> f32 {
        (self.0 as f32) * 45.0
    }

    /// This place in a mask of places, as [`RadialWheelState::set_countdown_places`] takes.
    pub const fn bit(self) -> u8 {
        1 << self.0
    }
}

/// The wheel's own 8 actions, in the places they have until the player moves them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Sector {
    /// North (0 deg): open the Console Control Center / stream menu.
    ControlCenter = 0,
    /// North-East (45 deg): toggle controller mouse emulation.
    ControllerMouse = 1,
    /// East (90 deg): toggle the virtual PC keyboard.
    VirtualKeyboard = 2,
    /// South-East (135 deg): cycle or toggle the performance stats overlay.
    StatsOverlay = 3,
    /// South (180 deg): capture a local screenshot.
    Screenshot = 4,
    /// South-West (225 deg): save an instant-replay DVR clip.
    SaveClip = 5,
    /// West (270 deg): toggle microphone mute.
    MicMute = 6,
    /// North-West (315 deg): begin the cancelable 2-second disconnect countdown.
    Disconnect = 7,
}

impl Sector {
    /// All 8 sectors in clockwise order starting at North (index 0..8).
    pub const ALL: [Sector; SECTOR_COUNT] = [
        Sector::ControlCenter,
        Sector::ControllerMouse,
        Sector::VirtualKeyboard,
        Sector::StatsOverlay,
        Sector::Screenshot,
        Sector::SaveClip,
        Sector::MicMute,
        Sector::Disconnect,
    ];

    /// The place this action has on the usual wheel.
    pub const fn place(self) -> Place {
        Place(self as u8)
    }

    /// The action [`Self::key`] names.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|sector| sector.key() == key)
    }

    /// Whether choosing this action opens the cancelable 2-second confirmation countdown
    /// instead of firing immediately.
    pub const fn requires_countdown(self) -> bool {
        matches!(self, Self::Disconnect)
    }

    /// Stable snake_case identifier for labels, telemetry, and UI wiring.
    pub const fn key(self) -> &'static str {
        match self {
            Self::ControlCenter => "control_center",
            Self::ControllerMouse => "controller_mouse",
            Self::VirtualKeyboard => "virtual_keyboard",
            Self::StatsOverlay => "stats_overlay",
            Self::Screenshot => "screenshot",
            Self::SaveClip => "save_clip",
            Self::MicMute => "mic_mute",
            Self::Disconnect => "disconnect",
        }
    }
}

/// Lifecycle phase of the Hold-Start radial wheel state machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Phase {
    #[default]
    Idle,
    HoldPending,
    WheelOpen,
    DisconnectCountdown,
    SwallowUntilUp,
}

/// Action the caller must take when a Start button goes down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StartDownAction {
    /// Feature disabled or another controller owns a pending hold: forward Start normally.
    Pass,
    /// Hold timer started: withhold Start from the host and open after [`HOLD_DELAY_MS`].
    HoldStart,
    /// Already pending, open, or swallowing: do not forward Start to the host.
    Swallow,
    /// Start press canceled an active disconnect countdown: swallow until Start release and hide UI.
    CancelCountdown,
}

/// Action the caller must take when a Start button is released (or a sector is directly picked).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StartUpAction {
    /// Start was not held back by the wheel: forward release normally.
    Pass,
    /// Released before [`HOLD_DELAY_MS`]: emit a short Start tap (down + up) to the host.
    Tap,
    /// Released on a place that runs at once: hide wheel and run what sits there.
    Commit(Place),
    /// Released on a way out of the stream: transition to the 2-second cancelable countdown UI.
    StartDisconnectCountdown,
    /// Released at neutral (or canceled): close wheel cleanly without running an action.
    Cancel,
    /// Consumed silently (e.g. after dismiss or countdown cancel while Start remained held).
    Swallow,
}

/// Action produced by frame/timer polling (`RadialWheelState::poll`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PollAction {
    /// No timer transitioned.
    None,
    /// Hold timer expired while enabled: release held host inputs and show the radial wheel.
    OpenWheel,
    /// The 2-second countdown elapsed without cancellation: run the way out in this place.
    DisconnectReady(Place),
}

/// Pure, zero-allocation (`Copy`) state machine for the Hold-Start 8-sector radial quick wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RadialWheelState {
    phase: Phase,
    owner: Option<ControllerId>,
    selected_place: Option<Place>,
    hold_deadline_ms: u64,
    disconnect_deadline_ms: u64,
    dpad_mask: u8,
    /// [`Place::bit`] of each place whose choice counts down first.
    countdown_places: u8,
}

impl Default for RadialWheelState {
    fn default() -> Self {
        Self::new()
    }
}

impl RadialWheelState {
    /// Creates an idle radial quick-wheel state machine for the usual 8 actions.
    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            owner: None,
            selected_place: None,
            hold_deadline_ms: 0,
            disconnect_deadline_ms: 0,
            dpad_mask: 0,
            countdown_places: Sector::Disconnect.place().bit(),
        }
    }

    /// Which places count down before they run (`wheel_slots::Wheel::countdown_places`): the ways
    /// out of the stream, wherever the player put them. Set it before the wheel opens.
    pub fn set_countdown_places(&mut self, places: u8) {
        self.countdown_places = places;
    }

    const fn counts_down(&self, place: Place) -> bool {
        self.countdown_places & place.bit() != 0
    }

    pub const fn phase(&self) -> Phase {
        self.phase
    }

    pub const fn is_wheel_open(&self) -> bool {
        matches!(self.phase, Phase::WheelOpen)
    }

    pub const fn is_disconnect_countdown_active(&self) -> bool {
        matches!(self.phase, Phase::DisconnectCountdown)
    }

    pub const fn is_overlay_visible(&self) -> bool {
        matches!(self.phase, Phase::WheelOpen | Phase::DisconnectCountdown)
    }

    pub const fn owner(&self) -> Option<ControllerId> {
        self.owner
    }

    pub const fn is_owner(&self, candidate: ControllerId) -> bool {
        matches!(self.owner, Some(id) if id == candidate)
    }

    pub const fn selected_place(&self) -> Option<Place> {
        self.selected_place
    }

    /// Remaining milliseconds before a pending hold opens the wheel (`0` unless `HoldPending`).
    pub const fn hold_remaining_ms(&self, now_ms: u64) -> u64 {
        if !matches!(self.phase, Phase::HoldPending) {
            return 0;
        }
        let remaining = self.hold_deadline_ms.saturating_sub(now_ms);
        if remaining > HOLD_DELAY_MS {
            HOLD_DELAY_MS
        } else {
            remaining
        }
    }

    /// Handles a Start button press for `candidate` at monotonic timestamp `now_ms`.
    /// When `enabled` is `false`, Start always passes straight through with zero delay
    /// (unless `candidate` is still being swallowed after a dismiss or countdown cancel).
    pub fn on_start_down(
        &mut self,
        enabled: bool,
        candidate: ControllerId,
        repeat: bool,
        now_ms: u64,
    ) -> StartDownAction {
        if self.phase == Phase::DisconnectCountdown {
            if !repeat {
                self.cancel_disconnect_countdown();
                self.phase = Phase::SwallowUntilUp;
                self.owner = Some(candidate);
                return StartDownAction::CancelCountdown;
            }
            return StartDownAction::Swallow;
        }
        if !enabled {
            if self.phase == Phase::SwallowUntilUp && self.owner == Some(candidate) {
                return StartDownAction::Swallow;
            }
            return StartDownAction::Pass;
        }
        if self.phase == Phase::Idle {
            if repeat {
                return StartDownAction::Pass;
            }
            self.owner = Some(candidate);
            self.phase = Phase::HoldPending;
            self.selected_place = None;
            self.hold_deadline_ms = now_ms.saturating_add(HOLD_DELAY_MS);
            self.dpad_mask = 0;
            return StartDownAction::HoldStart;
        }
        if self.owner == Some(candidate) {
            return StartDownAction::Swallow;
        }
        // Another controller owns the wheel; swallow while open so no input leaks to the game.
        if self.phase == Phase::WheelOpen {
            StartDownAction::Swallow
        } else {
            StartDownAction::Pass
        }
    }

    /// Polls pending timers at monotonic timestamp `now_ms`.
    ///
    /// - During `HoldPending`: opens the wheel once `now_ms >= hold_deadline_ms` if `enabled`,
    ///   or dismisses cleanly to `SwallowUntilUp` if `enabled` turned false while holding.
    /// - During `DisconnectCountdown`: returns [`PollAction::DisconnectReady`] once
    ///   `now_ms >= disconnect_deadline_ms` and transitions back to [`Phase::Idle`].
    pub fn poll(&mut self, enabled: bool, now_ms: u64) -> PollAction {
        match self.phase {
            Phase::HoldPending => {
                if !enabled {
                    self.dismiss(true);
                    return PollAction::None;
                }
                if now_ms >= self.hold_deadline_ms {
                    self.phase = Phase::WheelOpen;
                    self.selected_place = None;
                    self.hold_deadline_ms = 0;
                    self.dpad_mask = 0;
                    return PollAction::OpenWheel;
                }
                PollAction::None
            }
            Phase::DisconnectCountdown => {
                let place = self.selected_place;
                if self.poll_disconnect_countdown(now_ms) {
                    place.map_or(PollAction::None, PollAction::DisconnectReady)
                } else {
                    PollAction::None
                }
            }
            _ => PollAction::None,
        }
    }

    /// Explicit timer callback for event-driven hosts (e.g. Android `Handler.postDelayed`)
    /// invoked when [`HOLD_DELAY_MS`] elapses for `candidate`.
    ///
    /// Returns `true` if the state transitioned from [`Phase::HoldPending`] to [`Phase::WheelOpen`].
    pub fn on_hold_expired(&mut self, candidate: ControllerId) -> bool {
        if self.phase == Phase::HoldPending && self.owner == Some(candidate) {
            self.phase = Phase::WheelOpen;
            self.selected_place = None;
            self.hold_deadline_ms = 0;
            self.dpad_mask = 0;
            return true;
        }
        false
    }

    /// Another button was pressed on `candidate` while Start was waiting for its hold timer
    /// (for example `Start + Select + LB + RB` Control Center chord). Releases ownership so
    /// the caller immediately replays Start down ahead of that button.
    pub fn on_chord(&mut self, candidate: ControllerId) -> bool {
        if self.phase == Phase::HoldPending && self.owner == Some(candidate) {
            self.phase = Phase::Idle;
            self.owner = None;
            self.selected_place = None;
            self.hold_deadline_ms = 0;
            self.dpad_mask = 0;
            return true;
        }
        false
    }

    /// Handles a Start button release for `candidate` at monotonic timestamp `now_ms`.
    pub fn on_start_up(&mut self, candidate: ControllerId, now_ms: u64) -> StartUpAction {
        if self.owner != Some(candidate) {
            return if self.phase == Phase::WheelOpen {
                StartUpAction::Swallow
            } else {
                StartUpAction::Pass
            };
        }
        self.dpad_mask = 0;
        self.hold_deadline_ms = 0;
        match self.phase {
            Phase::HoldPending => {
                self.phase = Phase::Idle;
                self.owner = None;
                self.selected_place = None;
                StartUpAction::Tap
            }
            Phase::WheelOpen => {
                let committed = self.selected_place;
                self.phase = Phase::Idle;
                self.owner = None;
                self.selected_place = None;
                match committed {
                    Some(place) if self.counts_down(place) => {
                        self.start_disconnect_countdown(place, now_ms);
                        StartUpAction::StartDisconnectCountdown
                    }
                    Some(place) => StartUpAction::Commit(place),
                    None => StartUpAction::Cancel,
                }
            }
            Phase::SwallowUntilUp => {
                self.phase = Phase::Idle;
                self.owner = None;
                self.selected_place = None;
                StartUpAction::Swallow
            }
            Phase::Idle | Phase::DisconnectCountdown => StartUpAction::Pass,
        }
    }

    /// Updates the highlighted sector from raw joystick axes (`x` right positive, `y` down
    /// positive) while the wheel is open. Ignored while a digital D-pad key is held.
    ///
    /// Returns `true` if the highlighted sector changed.
    pub fn update_stick(&mut self, x: f32, y: f32) -> bool {
        if self.phase != Phase::WheelOpen || self.dpad_mask != 0 {
            return false;
        }
        let next = place_for_stick(x, y, self.selected_place);
        if next != self.selected_place {
            self.selected_place = next;
            return true;
        }
        false
    }

    /// Updates the highlighted sector from analog hat axes (`hat_x` right positive,
    /// `hat_y` down positive) while the wheel is open.
    ///
    /// Returns `true` if the highlighted sector changed.
    pub fn update_hat(&mut self, hat_x: f32, hat_y: f32) -> bool {
        if self.phase != Phase::WheelOpen {
            return false;
        }
        let next = place_for_dpad(hat_x, hat_y);
        if next != self.selected_place {
            self.selected_place = next;
            return true;
        }
        false
    }

    /// Updates the highlighted sector from digital D-pad key presses while the wheel is open.
    /// Opposite directions held simultaneously cancel each other out.
    ///
    /// Returns `true` if the highlighted sector changed.
    pub fn update_dpad_key(
        &mut self,
        up: bool,
        down: bool,
        left: bool,
        right: bool,
        pressed: bool,
    ) -> bool {
        if self.phase != Phase::WheelOpen {
            return false;
        }
        let bit = (if up { DPAD_UP } else { 0 })
            | (if down { DPAD_DOWN } else { 0 })
            | (if left { DPAD_LEFT } else { 0 })
            | (if right { DPAD_RIGHT } else { 0 });
        if bit == 0 {
            return false;
        }
        if pressed {
            self.dpad_mask |= bit;
        } else {
            self.dpad_mask &= !bit;
        }
        let hx = if (self.dpad_mask & DPAD_RIGHT) != 0 {
            1.0
        } else {
            0.0
        } - if (self.dpad_mask & DPAD_LEFT) != 0 {
            1.0
        } else {
            0.0
        };
        let hy = if (self.dpad_mask & DPAD_DOWN) != 0 {
            1.0
        } else {
            0.0
        } - if (self.dpad_mask & DPAD_UP) != 0 {
            1.0
        } else {
            0.0
        };
        let next = place_for_dpad(hx, hy);
        if next != self.selected_place {
            self.selected_place = next;
            return true;
        }
        false
    }

    /// Sets the highlighted sector directly (e.g. from mouse/touch hover) while the wheel is open.
    pub fn set_selected_place(&mut self, place: Option<Place>) -> bool {
        if self.phase != Phase::WheelOpen {
            return false;
        }
        if place != self.selected_place {
            self.selected_place = place;
            return true;
        }
        false
    }

    /// Directly commits `place` (e.g. from touch tap or mouse click) while the wheel is open.
    /// If Start is still held by a controller, transitions to `SwallowUntilUp` for immediate
    /// places or begins the 2-second countdown for a way out.
    pub fn select_place_directly(&mut self, place: Place, now_ms: u64) -> StartUpAction {
        if self.phase != Phase::WheelOpen {
            return StartUpAction::Pass;
        }
        if self.counts_down(place) {
            self.start_disconnect_countdown(place, now_ms);
            StartUpAction::StartDisconnectCountdown
        } else {
            self.dismiss(true);
            StartUpAction::Commit(place)
        }
    }

    /// Handles a cancel button press (B / Back / Escape) while the wheel or disconnect
    /// countdown is visible. Returns `true` if the overlay consumed the press.
    pub fn on_cancel_button(&mut self) -> bool {
        match self.phase {
            Phase::DisconnectCountdown => self.cancel_disconnect_countdown(),
            Phase::WheelOpen => {
                self.dismiss(true);
                true
            }
            _ => false,
        }
    }

    /// Begins the 2-second cancelable confirmation countdown for the way out in `place`.
    pub fn start_disconnect_countdown(&mut self, place: Place, now_ms: u64) {
        self.phase = Phase::DisconnectCountdown;
        self.owner = None;
        self.selected_place = Some(place);
        self.hold_deadline_ms = 0;
        self.dpad_mask = 0;
        self.disconnect_deadline_ms = now_ms.saturating_add(DISCONNECT_COUNTDOWN_MS);
    }

    /// Remaining milliseconds in the disconnect countdown, clamped to `[0, DISCONNECT_COUNTDOWN_MS]`.
    pub const fn disconnect_remaining_ms(&self, now_ms: u64) -> u64 {
        if !matches!(self.phase, Phase::DisconnectCountdown) {
            return 0;
        }
        let remaining = self.disconnect_deadline_ms.saturating_sub(now_ms);
        if remaining > DISCONNECT_COUNTDOWN_MS {
            DISCONNECT_COUNTDOWN_MS
        } else {
            remaining
        }
    }

    /// Elapsed progress fraction in `[0.0, 1.0]` for the disconnect countdown ring.
    pub fn disconnect_progress(&self, now_ms: u64) -> f32 {
        if !matches!(self.phase, Phase::DisconnectCountdown) {
            return 0.0;
        }
        let remaining = self.disconnect_remaining_ms(now_ms);
        (1.0 - (remaining as f32 / DISCONNECT_COUNTDOWN_MS as f32)).clamp(0.0, 1.0)
    }

    /// Checks whether the disconnect countdown has elapsed and transitions back to [`Phase::Idle`].
    pub fn poll_disconnect_countdown(&mut self, now_ms: u64) -> bool {
        if self.phase == Phase::DisconnectCountdown && now_ms >= self.disconnect_deadline_ms {
            self.phase = Phase::Idle;
            self.owner = None;
            self.selected_place = None;
            self.disconnect_deadline_ms = 0;
            return true;
        }
        false
    }

    /// Cancels an active disconnect countdown cleanly.
    pub fn cancel_disconnect_countdown(&mut self) -> bool {
        if self.phase != Phase::DisconnectCountdown {
            return false;
        }
        self.phase = Phase::Idle;
        self.owner = None;
        self.selected_place = None;
        self.disconnect_deadline_ms = 0;
        true
    }

    /// Dismisses the wheel or cancels any pending hold/countdown (e.g. on pause, focus loss,
    /// disconnect, or menu open). When `keep_swallowing_if_held` is `true` and Start was
    /// currently held, transitions to [`Phase::SwallowUntilUp`] so releasing Start later never leaks.
    pub fn dismiss(&mut self, keep_swallowing_if_held: bool) -> bool {
        let was_active = self.phase != Phase::Idle;
        if keep_swallowing_if_held
            && matches!(self.phase, Phase::HoldPending | Phase::WheelOpen)
            && self.owner.is_some()
        {
            self.phase = Phase::SwallowUntilUp;
        } else {
            self.phase = Phase::Idle;
            self.owner = None;
        }
        self.selected_place = None;
        self.hold_deadline_ms = 0;
        self.dpad_mask = 0;
        self.disconnect_deadline_ms = 0;
        was_active
    }
}

/// Computes the 8-sector selection for a stick vector (`x` right positive, `y` down positive)
/// with inner hysteresis against `current`. Returns `None` inside the deadzone or on non-finite input.
pub fn place_for_stick(x: f32, y: f32, current: Option<Place>) -> Option<Place> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let mag = x.hypot(y);
    let threshold = if current.is_none() {
        STICK_ACTIVATE_RADIUS
    } else {
        STICK_CANCEL_RADIUS
    };
    if mag < threshold {
        return None;
    }
    Some(place_from_vector(x, y))
}

/// Computes the 8-sector selection for D-pad/hat axes (`hat_x` right positive, `hat_y` down
/// positive). Returns `None` when centered or non-finite.
pub fn place_for_dpad(hat_x: f32, hat_y: f32) -> Option<Place> {
    if !hat_x.is_finite() || !hat_y.is_finite() {
        return None;
    }
    if hat_x.abs() < DPAD_THRESHOLD && hat_y.abs() < DPAD_THRESHOLD {
        return None;
    }
    Some(place_from_vector(hat_x, hat_y))
}

/// Maps any non-zero vector (`x` right positive, `y` down positive) to one of the 8 clockwise
/// places starting at North (`x = 0, y = -1`, 0 deg).
pub fn place_from_vector(x: f32, y: f32) -> Place {
    // Angle clockwise from North (0, -1): atan2(x, -y) gives 0 at N, +90 at E, +/-180 at S, -90 at W.
    let mut angle_deg = f64::from(x).atan2(-f64::from(y)).to_degrees();
    if angle_deg < 0.0 {
        angle_deg += 360.0;
    }
    let idx = (((angle_deg + 22.5) / 45.0).floor() as usize) % SECTOR_COUNT;
    Place(idx as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sectors_are_complete_ordered_and_copy_zero_alloc() {
        assert_eq!(Sector::ALL.len(), SECTOR_COUNT);
        for (i, sector) in Sector::ALL.iter().copied().enumerate() {
            let place = sector.place();
            assert_eq!(place, Place::ALL[i]);
            assert_eq!(place.index(), i);
            assert_eq!(Place::from_index(i), Some(place));
            assert_eq!(place.angle_deg(), (i as f32) * 45.0);
            assert_eq!(Sector::from_key(sector.key()), Some(sector));
            assert_eq!(sector.requires_countdown(), sector == Sector::Disconnect);
        }
        assert_eq!(Place::from_index(SECTOR_COUNT), None);
        assert_eq!(Sector::from_key("alt_tab"), None);

        // Compile-time check that the full state machine is `Copy` (zero heap allocations).
        let state = RadialWheelState::new();
        let copy = state;
        assert_eq!(state, copy);
    }

    #[test]
    fn disabled_passes_start_straight_through_with_zero_delay() {
        let mut wheel = RadialWheelState::new();
        assert_eq!(
            wheel.on_start_down(false, 1, false, 100),
            StartDownAction::Pass
        );
        assert_eq!(wheel.phase(), Phase::Idle);
        assert_eq!(wheel.on_start_up(1, 150), StartUpAction::Pass);
    }

    #[test]
    fn short_tap_passes_start_through_as_tap() {
        let mut wheel = RadialWheelState::new();
        assert_eq!(
            wheel.on_start_down(true, 7, false, 1_000),
            StartDownAction::HoldStart
        );
        assert_eq!(wheel.phase(), Phase::HoldPending);
        assert!(wheel.is_owner(7));
        assert_eq!(wheel.hold_remaining_ms(1_150), 250);
        assert_eq!(wheel.poll(true, 1_399), PollAction::None);

        // Release before 400 ms emits Tap and resets cleanly.
        assert_eq!(wheel.on_start_up(7, 1_399), StartUpAction::Tap);
        assert_eq!(wheel.phase(), Phase::Idle);
        assert_eq!(wheel.owner(), None);
    }

    #[test]
    fn chord_cancels_pending_hold_so_host_receives_chord() {
        let mut wheel = RadialWheelState::new();
        assert_eq!(
            wheel.on_start_down(true, 1, false, 500),
            StartDownAction::HoldStart
        );
        // Unrelated controller cannot cancel controller 1's hold.
        assert!(!wheel.on_chord(2));
        assert_eq!(wheel.phase(), Phase::HoldPending);

        // Owner presses Select/LB/RB chord -> hold cancels immediately.
        assert!(wheel.on_chord(1));
        assert_eq!(wheel.phase(), Phase::Idle);
        assert_eq!(wheel.owner(), None);
        // Subsequent Start release passes through normally to match replayed Start down.
        assert_eq!(wheel.on_start_up(1, 550), StartUpAction::Pass);
        assert_eq!(wheel.poll(true, 1_000), PollAction::None);
    }

    #[test]
    fn hold_opens_wheel_selects_all_8_sectors_and_commits_on_release() {
        let vectors = [
            (0.0_f32, -1.0_f32, Sector::ControlCenter.place()),
            (0.8, -0.8, Sector::ControllerMouse.place()),
            (1.0, 0.0, Sector::VirtualKeyboard.place()),
            (0.8, 0.8, Sector::StatsOverlay.place()),
            (0.0, 1.0, Sector::Screenshot.place()),
            (-0.8, 0.8, Sector::SaveClip.place()),
            (-1.0, 0.0, Sector::MicMute.place()),
            (-0.8, -0.8, Sector::Disconnect.place()),
        ];

        for (x, y, expected) in vectors {
            let mut wheel = RadialWheelState::new();
            assert_eq!(
                wheel.on_start_down(true, 3, false, 100),
                StartDownAction::HoldStart
            );
            assert_eq!(wheel.poll(true, 500), PollAction::OpenWheel);
            assert!(wheel.is_wheel_open());
            assert!(wheel.is_overlay_visible());

            assert!(wheel.update_stick(x, y));
            assert_eq!(wheel.selected_place(), Some(expected));

            let up = wheel.on_start_up(3, 600);
            if expected == Sector::Disconnect.place() {
                assert_eq!(up, StartUpAction::StartDisconnectCountdown);
                assert!(wheel.is_disconnect_countdown_active());
                assert!(wheel.is_overlay_visible());
            } else {
                assert_eq!(up, StartUpAction::Commit(expected));
                assert_eq!(wheel.phase(), Phase::Idle);
                assert!(!wheel.is_overlay_visible());
            }
        }
    }

    #[test]
    fn neutral_release_cancels_without_committing() {
        let mut wheel = RadialWheelState::new();
        wheel.on_start_down(true, 1, false, 0);
        assert!(wheel.on_hold_expired(1));
        assert!(wheel.update_stick(0.9, 0.0));
        assert_eq!(
            wheel.selected_place(),
            Some(Sector::VirtualKeyboard.place())
        );
        // Return inside cancel radius -> returns to neutral.
        assert!(wheel.update_stick(0.1, 0.0));
        assert_eq!(wheel.selected_place(), None);
        assert_eq!(wheel.on_start_up(1, 500), StartUpAction::Cancel);
        assert_eq!(wheel.phase(), Phase::Idle);
    }

    #[test]
    fn hold_button_defaults_to_start_and_suppresses_guide_menu_hold_only_when_guide_and_enabled() {
        assert_eq!(HoldButton::default(), HoldButton::Start);
        assert_eq!(HoldButton::from_key(None), HoldButton::Start);
        assert_eq!(HoldButton::from_key(Some("start")), HoldButton::Start);
        assert_eq!(HoldButton::from_key(Some("guide")), HoldButton::Guide);
        assert_eq!(HoldButton::from_key(Some("other")), HoldButton::Start);
        assert_eq!(HoldButton::Start.as_str(), "start");
        assert_eq!(HoldButton::Guide.as_str(), "guide");
        assert!(!suppresses_guide_menu_hold(false, HoldButton::Start));
        assert!(!suppresses_guide_menu_hold(false, HoldButton::Guide));
        assert!(!suppresses_guide_menu_hold(true, HoldButton::Start));
        assert!(suppresses_guide_menu_hold(true, HoldButton::Guide));
    }

    #[test]
    fn stick_deadzone_hysteresis_and_non_finite_values() {
        // From neutral, must reach STICK_ACTIVATE_RADIUS (0.42).
        assert_eq!(place_for_stick(0.0, -0.41, None), None);
        assert_eq!(
            place_for_stick(0.0, -0.43, None),
            Some(Sector::ControlCenter.place())
        );

        // Once active, stays selected between STICK_CANCEL_RADIUS (0.28) and 0.42.
        assert_eq!(
            place_for_stick(0.0, -0.35, Some(Sector::ControlCenter.place())),
            Some(Sector::ControlCenter.place())
        );
        assert_eq!(
            place_for_stick(0.35, 0.0, Some(Sector::ControlCenter.place())),
            Some(Sector::VirtualKeyboard.place())
        );

        // Drops back to neutral below 0.28.
        assert_eq!(
            place_for_stick(0.0, -0.27, Some(Sector::ControlCenter.place())),
            None
        );

        // Non-finite stick/hat inputs never select a sector.
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(place_for_stick(bad, 0.0, None), None);
            assert_eq!(
                place_for_stick(0.0, bad, Some(Sector::SaveClip.place())),
                None
            );
            assert_eq!(place_for_dpad(bad, 0.0), None);
            assert_eq!(place_for_dpad(0.0, bad), None);
        }
    }

    #[test]
    fn dpad_and_hat_selection_take_priority_over_stick_drift() {
        let mut wheel = RadialWheelState::new();
        wheel.on_start_down(true, 1, false, 0);
        assert!(wheel.on_hold_expired(1));

        // Digital D-pad diagonal Down+Left -> SaveClip (SW).
        assert!(wheel.update_dpad_key(false, true, false, false, true));
        assert_eq!(wheel.selected_place(), Some(Sector::Screenshot.place()));
        assert!(wheel.update_dpad_key(false, false, true, false, true));
        assert_eq!(wheel.selected_place(), Some(Sector::SaveClip.place()));

        // Stick input while digital D-pad is held is ignored so stick drift cannot hijack selection.
        assert!(!wheel.update_stick(1.0, 0.0));
        assert_eq!(wheel.selected_place(), Some(Sector::SaveClip.place()));

        // Opposite directions cancel to neutral.
        assert!(wheel.update_dpad_key(true, false, false, true, true));
        assert_eq!(wheel.selected_place(), None);

        // Releasing all D-pad keys lets hat and stick control selection again.
        wheel.update_dpad_key(true, true, true, true, false);
        assert!(wheel.update_hat(-1.0, -1.0));
        assert_eq!(wheel.selected_place(), Some(Sector::Disconnect.place()));
        assert!(wheel.update_hat(0.0, 0.0));
        assert_eq!(wheel.selected_place(), None);
        assert!(wheel.update_stick(0.0, -0.9));
        assert_eq!(wheel.selected_place(), Some(Sector::ControlCenter.place()));
    }

    #[test]
    fn disconnect_countdown_completes_after_two_seconds_and_is_cancelable() {
        let mut wheel = RadialWheelState::new();
        wheel.on_start_down(true, 1, false, 100);
        assert_eq!(wheel.poll(true, 500), PollAction::OpenWheel);
        assert!(wheel.update_stick(-0.9, -0.9));
        assert_eq!(
            wheel.on_start_up(1, 1_000),
            StartUpAction::StartDisconnectCountdown
        );

        assert_eq!(wheel.disconnect_remaining_ms(1_000), 2_000);
        assert!((wheel.disconnect_progress(1_000) - 0.0).abs() < 1e-6);
        assert_eq!(wheel.disconnect_remaining_ms(2_000), 1_000);
        assert!((wheel.disconnect_progress(2_000) - 0.5).abs() < 1e-6);
        assert_eq!(wheel.poll(true, 2_999), PollAction::None);

        // Completes at exactly 2000 ms elapsed.
        assert_eq!(
            wheel.poll(true, 3_000),
            PollAction::DisconnectReady(Sector::Disconnect.place())
        );
        assert_eq!(wheel.phase(), Phase::Idle);
        assert_eq!(wheel.disconnect_remaining_ms(3_000), 0);

        // Cancel via Start press during countdown swallows Start until release.
        wheel.start_disconnect_countdown(Sector::Disconnect.place(), 5_000);
        assert_eq!(
            wheel.on_start_down(true, 2, false, 5_500),
            StartDownAction::CancelCountdown
        );
        assert_eq!(wheel.phase(), Phase::SwallowUntilUp);
        assert_eq!(
            wheel.on_start_down(true, 2, true, 5_600),
            StartDownAction::Swallow
        );
        assert_eq!(wheel.on_start_up(2, 5_700), StartUpAction::Swallow);
        assert_eq!(wheel.phase(), Phase::Idle);

        // Cancel via B/Back button during countdown.
        wheel.start_disconnect_countdown(Sector::Disconnect.place(), 7_000);
        assert!(wheel.on_cancel_button());
        assert_eq!(wheel.phase(), Phase::Idle);
        assert!(!wheel.on_cancel_button());
    }

    #[test]
    fn multi_controller_ownership_and_dismiss_swallow_until_up() {
        let mut wheel = RadialWheelState::new();
        assert_eq!(
            wheel.on_start_down(true, 1, false, 100),
            StartDownAction::HoldStart
        );
        // While controller 1 is HoldPending, controller 2 passes Start through.
        assert_eq!(
            wheel.on_start_down(true, 2, false, 150),
            StartDownAction::Pass
        );
        assert_eq!(wheel.on_start_up(2, 180), StartUpAction::Pass);

        // Once wheel is open, controller 2 is also swallowed so game gets zero stray Start input.
        assert_eq!(wheel.poll(true, 500), PollAction::OpenWheel);
        assert_eq!(
            wheel.on_start_down(true, 2, false, 550),
            StartDownAction::Swallow
        );
        assert_eq!(wheel.on_start_up(2, 560), StartUpAction::Swallow);

        // B/Back dismisses the wheel and swallows controller 1's eventual Start release.
        assert!(wheel.on_cancel_button());
        assert_eq!(wheel.phase(), Phase::SwallowUntilUp);
        // Even if disabled before release, controller 1's swallow completes cleanly without leaking.
        assert_eq!(
            wheel.on_start_down(false, 1, true, 600),
            StartDownAction::Swallow
        );
        assert_eq!(wheel.on_start_up(1, 650), StartUpAction::Swallow);
        assert_eq!(wheel.phase(), Phase::Idle);
    }

    #[test]
    fn direct_selection_and_saturating_timestamps() {
        let mut wheel = RadialWheelState::new();
        wheel.on_start_down(true, 1, false, 0);
        assert!(wheel.on_hold_expired(1));
        assert_eq!(
            wheel.select_place_directly(Sector::Screenshot.place(), 500),
            StartUpAction::Commit(Sector::Screenshot.place())
        );
        assert_eq!(wheel.phase(), Phase::SwallowUntilUp);
        assert_eq!(wheel.on_start_up(1, 550), StartUpAction::Swallow);

        // Direct selection of Disconnect enters 2-second countdown.
        wheel.on_start_down(true, 1, false, 1_000);
        assert!(wheel.on_hold_expired(1));
        assert_eq!(
            wheel.select_place_directly(Sector::Disconnect.place(), 1_500),
            StartUpAction::StartDisconnectCountdown
        );
        assert!(wheel.is_disconnect_countdown_active());

        // Saturating timestamp arithmetic never panics near u64::MAX.
        wheel.start_disconnect_countdown(Sector::Disconnect.place(), u64::MAX - 10);
        assert!(wheel.disconnect_remaining_ms(u64::MAX - 10) <= DISCONNECT_COUNTDOWN_MS);
        assert_eq!(
            wheel.poll(true, u64::MAX),
            PollAction::DisconnectReady(Sector::Disconnect.place())
        );
    }

    #[test]
    fn a_way_out_counts_down_in_every_place_and_only_there() {
        for way_out in Place::ALL {
            for chosen in Place::ALL {
                let mut wheel = RadialWheelState::new();
                wheel.set_countdown_places(way_out.bit());
                wheel.on_start_down(true, 1, false, 0);
                assert!(wheel.on_hold_expired(1));
                assert!(wheel.set_selected_place(Some(chosen)));
                // A finger or the mouse picks it directly: the same answer as letting go of Start.
                let mut touched = wheel;
                let direct = touched.select_place_directly(chosen, 1_000);
                let released = wheel.on_start_up(1, 1_000);
                assert_eq!(direct, released);
                if chosen != way_out {
                    assert_eq!(released, StartUpAction::Commit(chosen));
                    continue;
                }
                assert_eq!(released, StartUpAction::StartDisconnectCountdown);
                assert_eq!(wheel.selected_place(), Some(way_out));
                assert_eq!(wheel.poll(true, 2_999), PollAction::None);
                let mut canceled = wheel;
                assert!(canceled.on_cancel_button());
                assert_eq!(canceled.poll(true, 9_000), PollAction::None);
                assert_eq!(
                    wheel.poll(true, 3_000),
                    PollAction::DisconnectReady(way_out)
                );
                assert_eq!(wheel.phase(), Phase::Idle);
            }
        }
    }
}
