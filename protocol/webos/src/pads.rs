//! The game controllers plugged into the TV, kept as the desktop app keeps them
//! (`desktop-media/src/gamepad.rs`, which drives SDL3; this is SDL2's controller API): each
//! controller's state goes through its saved mapping and the Controller settings
//! (`nightjar_desktop_config::gamepad_types`) on its way to the PC. Holding Guide or pressing Back
//! (as the settings choose) opens the Control Center, its button combo opens it too, the quit combo
//! leaves the stream, holding Start switches the controller mouse, and the PC's rumble is shaped by
//! the Vibration setting. Motion and the touchpad reach the PC where SDL reports them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::{button, capability, motion_type, mouse_button, touch_event};
use nightjar_desktop_config::config::{AnalogScrolling, GamepadMenuCombo, Settings};
use nightjar_desktop_config::controller_layers::MappingLayers;
use nightjar_desktop_config::gamepad_types::{
    CTYPE_NINTENDO, CTYPE_PS, CTYPE_UNKNOWN, CTYPE_XBOX, MAX_PADS, Mapping, PadSettings, Report,
    arrival_capabilities_for, clickpad, drops_motion_and_touchpad_for, host_buttons,
    menu_also_mask, menu_combo_mask, quit_mask,
};
use nightjar_desktop_config::pads_view::{PadBrand, PadEntry, PadsView};
use nightjar_desktop_config::strings::{tr, trf};
use nightjar_desktop_ui::nav_repeat;
use nightjar_policy::controller::gyro_button::GyroButton;
use nightjar_policy::controller::pad_combo::{PadCombos, Rule as ComboRule, SdlGate as ComboGate};
use nightjar_policy::controller::pad_shortcut::trigger_pulled;
use nightjar_policy::controller::player_order::{PlayerOrder, Who};
use nightjar_policy::controller::resolve_emulated_controller;
use nightjar_policy::controller::state_machine::{
    MOUSE_EMULATION_REPORT_PERIOD_MS, ScrollStick, clamp_mouse_sensitivity_percent, mouse_tick_step,
};
use nightjar_policy::controllers::Controllers;
use nightjar_policy::rumble::{self, RumbleFeel};

use crate::input::Nav;
use crate::sdl::{self, Controller, Sdl, pad};

mod players;

/// What a controller asked the app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The quit combo: leave the stream.
    Quit,
    /// Open the Control Center.
    Menu,
    /// The controller mouse went on or off.
    Mouse(bool),
}

/// How long a short Guide press stays down for the PC.
const GUIDE_TAP: Duration = Duration::from_millis(50);
/// How long Start is held to switch the controller mouse.
const MOUSE_HOLD: Duration = Duration::from_millis(750);
/// Nominal period of [`mouse_tick_step`] deltas in `nightjar-policy` (10 ms).
const MOUSE_POLICY_PERIOD: Duration =
    Duration::from_millis(MOUSE_EMULATION_REPORT_PERIOD_MS as u64);
/// Target period between controller mouse-emulation ticks (4 ms / 250 Hz), matching desktop so
/// 120 Hz TV streams receive fresh cursor motion on every refresh without beat-frequency judder.
const MOUSE_TICK_PERIOD: Duration = Duration::from_millis(4);

/// Scales fractional mouse or scroll deltas into whole integer counts while carrying over the
/// sub-pixel remainder between ticks (matching desktop's `DeltaAccumulator`).
#[derive(Default)]
struct DeltaAccumulator {
    remainder: f32,
}

impl DeltaAccumulator {
    fn scale(&mut self, delta: f32, factor: f32) -> i16 {
        let scaled = delta * factor + self.remainder;
        // Match Java's Math.round (floor(x + 0.5), ties toward +infinity) so a -0.5 remainder
        // followed by zero input on a stationary axis stays at 0 instead of oscillating -1/+1.
        let whole = (scaled + 0.5).floor();
        self.remainder = scaled - whole;
        whole.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
    }

    fn reset(&mut self) {
        self.remainder = 0.0;
    }
}

/// Scales one [`mouse_tick_step`] delta (defined per [`MOUSE_POLICY_PERIOD`]) by actual elapsed
/// time since the previous tick, clamped to `[0.1, 5.0]` so travel speed stays constant across
/// 250 Hz ticks and occasional wake jitter.
fn dt_compensation(last_tick: Option<Instant>, now: Instant) -> f32 {
    let nominal_ratio = MOUSE_TICK_PERIOD.as_nanos() as f32 / MOUSE_POLICY_PERIOD.as_nanos() as f32;
    let Some(last) = last_tick else {
        return nominal_ratio;
    };
    let elapsed_ns = now.saturating_duration_since(last).as_nanos() as f32;
    if elapsed_ns <= 0.0 {
        return nominal_ratio;
    }
    (elapsed_ns / MOUSE_POLICY_PERIOD.as_nanos() as f32).clamp(0.1, 5.0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Guide {
    Up,
    /// Held since then, not sent yet: it opens the Control Center once held long enough.
    Held(Instant),
    /// It opened the Control Center; its release is Nightjar's.
    Opened,
    /// A short press, sent down at this time; it goes up after [`GUIDE_TAP`].
    Tapped(Instant),
    /// Pressed with other buttons: a chord the PC gets.
    Passed,
}

/// The controller mouse of one controller (the desktop's `controller_mouse::Mouse`).
#[derive(Default)]
struct Mouse {
    active: bool,
    /// Switched on from the Control Center, which works with holding Start off in the settings.
    from_menu: bool,
    start: Option<Instant>,
    last_tick: Option<Instant>,
    move_accum_x: DeltaAccumulator,
    move_accum_y: DeltaAccumulator,
    scroll_accum_v: DeltaAccumulator,
    scroll_accum_h: DeltaAccumulator,
    buttons: u32,
    step: u8,
}

impl Mouse {
    fn release(&mut self) {
        self.buttons = 0;
        self.start = None;
        self.last_tick = None;
        self.move_accum_x.reset();
        self.move_accum_y.reset();
        self.scroll_accum_v.reset();
        self.scroll_accum_h.reset();
    }

    fn set(&mut self, on: bool) {
        self.release();
        self.active = on;
        self.from_menu = on;
    }

    fn update(
        &mut self,
        report: Report,
        enabled: bool,
        precision: bool,
        now: Instant,
        queue: &mut InputQueue,
    ) -> Option<bool> {
        let mut changed = None;
        if enabled {
            if report.buttons & button::PLAY != 0 {
                self.start.get_or_insert(now);
            } else if self
                .start
                .take()
                .is_some_and(|at| now.saturating_duration_since(at) >= MOUSE_HOLD)
            {
                self.release();
                self.active = !self.active;
                self.from_menu = false;
                changed = Some(self.active);
            }
        } else if self.active && !self.from_menu {
            self.release();
            self.active = false;
            changed = Some(false);
        }
        if !self.active {
            return changed;
        }
        let pressed = report.buttons & !self.buttons;
        if precision && pressed & button::Y != 0 {
            self.step = if self.step >= 128 {
                1
            } else {
                self.step.max(1) * 2
            };
        }
        if pressed & button::UP != 0 {
            let _ = queue.send_scroll(1);
        }
        if pressed & button::DOWN != 0 {
            let _ = queue.send_scroll(-1);
        }
        if pressed & button::LEFT != 0 {
            let _ = queue.send_hscroll(-1);
        }
        if pressed & button::RIGHT != 0 {
            let _ = queue.send_hscroll(1);
        }
        self.buttons = report.buttons;
        changed
    }

    /// Remaining time until the next 250 Hz controller-mouse tick, or `None` when inactive.
    fn next_tick_in(&self, now: Instant) -> Option<Duration> {
        if !self.active {
            return None;
        }
        Some(match self.last_tick {
            Some(at) => MOUSE_TICK_PERIOD.saturating_sub(now.saturating_duration_since(at)),
            None => Duration::ZERO,
        })
    }

    fn tick(
        &mut self,
        report: Report,
        scrolling: AnalogScrolling,
        precision: bool,
        sensitivity: i32,
        now: Instant,
        queue: &mut InputQueue,
    ) {
        if !self.active
            || self
                .last_tick
                .is_some_and(|at| now.saturating_duration_since(at) < MOUSE_TICK_PERIOD)
        {
            return;
        }
        let dt_scale = dt_compensation(self.last_tick, now);
        self.last_tick = Some(now);
        let scroll_stick = match scrolling {
            AnalogScrolling::Right => ScrollStick::Right,
            AnalogScrolling::Left => ScrollStick::Left,
            AnalogScrolling::Off => ScrollStick::None,
        };
        let fixed_step = if precision && self.buttons & button::X != 0 {
            i32::from(self.step.max(1))
        } else {
            0
        };
        let sensitivity = if sensitivity == 0 { 100 } else { sensitivity };
        let plan = mouse_tick_step(
            report.ls.0,
            report.ls.1,
            report.rs.0,
            report.rs.1,
            scroll_stick,
            fixed_step,
            sensitivity,
            0,
        );
        for (x, y) in [
            plan.has_move1.then_some((plan.move1_x, plan.move1_y)),
            plan.has_move2.then_some((plan.move2_x, plan.move2_y)),
        ]
        .into_iter()
        .flatten()
        {
            let dx = self.move_accum_x.scale(x, dt_scale);
            let dy = self.move_accum_y.scale(y, dt_scale);
            if dx != 0 || dy != 0 {
                let _ = queue.send_mouse_move(dx, dy);
            }
        }
        if plan.has_scroll {
            let sv = self.scroll_accum_v.scale(plan.scroll_v, dt_scale);
            let sh = self.scroll_accum_h.scale(plan.scroll_h, dt_scale);
            if sh != 0 {
                let _ = queue.send_high_res_hscroll(sh);
            }
            if sv != 0 {
                let _ = queue.send_high_res_scroll(sv);
            }
        }
    }
}

/// The touchpad as the PC's mouse (the desktop's `controller_mouse::Touchpad`).
#[derive(Default)]
struct Touchpad {
    contacts: BTreeMap<(i32, i32), (f32, f32)>,
    remainder: (f32, f32),
    button: Option<u8>,
}

impl Touchpad {
    fn release(&mut self) {
        self.button = None;
        self.contacts.clear();
        self.remainder = (0.0, 0.0);
    }

    fn button(&mut self, down: bool) {
        if down && self.button.is_none() {
            self.button = Some(if self.contacts.len() > 1 {
                mouse_button::RIGHT
            } else {
                mouse_button::LEFT
            });
        } else if !down {
            self.button = None;
        }
    }

    fn touch(&mut self, kind: u32, key: (i32, i32), x: f32, y: f32, queue: &mut InputQueue) {
        if kind == sdl::CONTROLLERTOUCHPADUP {
            self.contacts.remove(&key);
            self.remainder = (0.0, 0.0);
        } else if kind == sdl::CONTROLLERTOUCHPADDOWN {
            self.contacts.insert(key, (x, y));
            self.remainder = (0.0, 0.0);
        } else if let Some(previous) = self.contacts.get_mut(&key) {
            let delta = (x - previous.0, y - previous.1);
            *previous = (x, y);
            if self
                .contacts
                .first_key_value()
                .is_some_and(|(first, _)| *first == key)
            {
                let scrolling = self.contacts.len() > 1;
                let (dx, dy) = if scrolling {
                    (delta.0 * 720.0, -delta.1 * 720.0)
                } else {
                    (delta.0 * 1920.0, delta.1 * 1080.0)
                };
                let (dx, dy) = (dx + self.remainder.0, dy + self.remainder.1);
                self.remainder = (dx.fract(), dy.fract());
                if scrolling {
                    if dx.abs() >= 1.0 {
                        let _ = queue.send_high_res_hscroll(dx as i16);
                    }
                    if dy.abs() >= 1.0 {
                        let _ = queue.send_high_res_scroll(dy as i16);
                    }
                } else if dx.abs() >= 1.0 || dy.abs() >= 1.0 {
                    let _ = queue.send_mouse_move(dx as i16, dy as i16);
                }
            }
        }
    }
}

/// The physical state the Controller test page reads.
type Raw = Arc<Mutex<(u32, [i16; 6])>>;

struct Pad {
    controller: Controller,
    /// The player slot it holds here.
    index: u8,
    /// The gamepad number the PC knows it as: its slot, or 0 for every controller with One player.
    sent_as: u8,
    key: String,
    mapping: Mapping,
    /// The controller it plays as on the PC (`CTYPE_*`, unknown: its own kind): Emulated controller,
    /// else its mapping's Connect as.
    connect_as: u8,
    raw: Raw,
    raw_buttons: u32,
    raw_axes: [i16; 6],
    report: Report,
    clickpad_swallowed: u32,
    back_waiting: bool,
    guide: Guide,
    guide_bit: u32,
    combo_gate: Option<ComboGate>,
    mouse: Mouse,
    touchpad: Touchpad,
    contacts: Vec<(u8, u32)>,
    /// For menu navigation with the stick: independent X/Y latched directions (-1, 0, +1)
    /// with engage/release hysteresis so diagonal tilts do not oscillate between axes.
    stick_nav: [i8; 2],
    motors: Motors,
    trigger_motors: Motors,
    /// A game chose the light's colour ([`Pads::set_led`]).
    game_light: bool,
    /// Direct DualSense HID/Luna output worker (triggers, lightbar; `None` for other controllers).
    dualsense: Option<crate::dualsense::DualSensePad>,
}

/// What the PC wants of a controller's motors, and what they were last told. The PC says once that
/// they run and once that they stop, while SDL lets them run only for [`crate::sdl::RUMBLE_MS`]
/// after each request.
#[derive(Clone, Copy, Debug, Default)]
struct Motors {
    wanted: (u16, u16),
    running: Option<(u16, u16, Instant)>,
}

impl Motors {
    /// Well inside `RUMBLE_MS`, so a slow frame leaves no gap.
    const AGAIN: Duration = Duration::from_secs(2);

    /// What to tell the motors now, if anything: what the PC wants as `feel` has it, or to be
    /// `still`, and that again once the last request is [`Self::AGAIN`] old.
    fn due(&mut self, now: Instant, feel: RumbleFeel, still: bool) -> Option<(u16, u16)> {
        let (low, high) = if still {
            (0, 0)
        } else {
            (
                rumble::shape(self.wanted.0, feel),
                rumble::shape(self.wanted.1, feel),
            )
        };
        match self.running {
            None if (low, high) == (0, 0) => return None,
            Some((l, h, at))
                if (l, h) == (low, high) && now.saturating_duration_since(at) < Self::AGAIN =>
            {
                return None;
            }
            _ => {}
        }
        self.running = (low != 0 || high != 0).then_some((low, high, now));
        Some((low, high))
    }
}

impl Pad {
    fn brand(&self) -> PadBrand {
        match self.controller.kind {
            pad::TYPE_PS3 | pad::TYPE_PS4 | pad::TYPE_PS5 => PadBrand::PlayStation,
            pad::TYPE_NINTENDO_SWITCH_PRO => PadBrand::Nintendo,
            // The Joy-Con types of SDL 2.24+.
            8..=10 => PadBrand::Nintendo,
            _ => PadBrand::Xbox,
        }
    }

    fn detected_kind(&self) -> u8 {
        match self.controller.kind {
            pad::TYPE_XBOX360 | pad::TYPE_XBOXONE => CTYPE_XBOX,
            pad::TYPE_PS3 | pad::TYPE_PS4 | pad::TYPE_PS5 => CTYPE_PS,
            pad::TYPE_NINTENDO_SWITCH_PRO | 8..=10 => CTYPE_NINTENDO,
            _ => CTYPE_UNKNOWN,
        }
    }

    /// The kind the PC is told.
    fn arrival_kind(&self) -> u8 {
        if self.connect_as == CTYPE_UNKNOWN {
            self.detected_kind()
        } else {
            self.connect_as
        }
    }

    fn has_touchpad_click(&self) -> bool {
        matches!(
            self.controller.kind,
            pad::TYPE_PS3 | pad::TYPE_PS4 | pad::TYPE_PS5
        ) || self.controller.buttons & (1 << pad::TOUCHPAD) != 0
    }

    fn update(&mut self, settings: PadSettings) {
        let (visible, injected) = match &self.combo_gate {
            Some(gate) => gate.visible_sdl(self.raw_buttons),
            None => (self.raw_buttons, 0),
        };
        self.update_from_injected(visible, injected, settings);
    }

    fn update_from_injected(&mut self, visible_sdl: u32, injected: u32, settings: PadSettings) {
        if let Ok(mut raw) = self.raw.lock() {
            *raw = (self.raw_buttons, self.raw_axes);
        }
        let state = self.mapping.apply(visible_sdl, self.raw_axes, settings);
        let buttons = if self
            .mapping
            .emulates_clickpad_for(self.has_touchpad_click(), self.connect_as)
        {
            clickpad(state.buttons, &mut self.clickpad_swallowed)
        } else {
            state.buttons
        } | injected;
        self.report = Report { buttons, ..state };
        if self.mouse.active && !self.sticks_moving() {
            // The first movement after a pause starts with one tick, never the idle time.
            self.mouse.last_tick = None;
        }
    }

    fn sticks_moving(&self) -> bool {
        self.report.ls != (0, 0) || self.report.rs != (0, 0)
    }

    /// What it holds down for the PC as a controller: nothing while it is the mouse.
    fn sent(&self) -> Report {
        if self.mouse.active {
            Report::default()
        } else {
            self.report
        }
    }

    fn mouse_off(&mut self) {
        self.mouse.release();
        self.mouse.active = false;
        self.mouse.from_menu = false;
    }

    fn release_mouse_and_touch(&mut self, queue: &mut InputQueue) {
        self.mouse.release();
        self.touchpad.release();
        for &(touchpad, finger) in &self.contacts {
            let _ = queue.send_controller_touch(
                self.sent_as,
                touch_event::CANCEL,
                touchpad,
                finger,
                0.0,
                0.0,
                0.0,
            );
        }
        self.contacts.clear();
    }

    /// Nothing is held any more.
    fn let_go(&mut self, queue: &mut InputQueue) {
        self.release_mouse_and_touch(queue);
        self.raw_buttons = 0;
        self.raw_axes = [0; 6];
        self.combo_gate = None;
        self.clickpad_swallowed = 0;
        self.back_waiting = false;
        self.guide = Guide::Up;
        self.report = Report::default();
    }
}

/// The game controllers plugged into the TV, each in a player slot.
pub struct Pads {
    pub held_mouse_buttons: crate::input::MouseButtons,
    pads: BTreeMap<i32, Pad>,
    /// The Controller buttons page's mappings, by controller model.
    pub mappings: BTreeMap<String, Mapping>,
    /// The PC's and the game's remaps of the stream, over `mappings` ([`Self::set_layers`]).
    layers: MappingLayers,
    settings: PadSettings,
    controllers: Controllers,
    quit: u32,
    /// Start+Back+LB+RB, which open the Control Center like Start+Back unless they leave.
    menu_also: u32,
    /// The buttons that open the Control Center together; 0 for none.
    menu: u32,
    menu_combo: GamepadMenuCombo,
    back_opens_menu: bool,
    guide_hold: Option<Duration>,
    button_combos: Vec<ComboRule>,
    mouse_emulation: bool,
    analog_scrolling: AnalogScrolling,
    precision: bool,
    /// "Controller mouse sensitivity" in percent.
    mouse_sensitivity: i32,
    touchpad_as_mouse: bool,
    motion: bool,
    /// The button that lets the gyro through ("Gyro button").
    gyro_button: GyroButton,
    rumble_feel: RumbleFeel,
    /// The Control Center is open, or the app is in the background: the motors rest meanwhile.
    still: bool,
    /// Emulated controller's kind (`CTYPE_*`), unknown with Automatic.
    forced_ctype: u8,
    /// Who is Player 1, as the player chose it while Nightjar runs.
    order: PlayerOrder,
    /// What the game asked of each controller number.
    asked: [players::Asked; MAX_PADS],
    /// Direct control-thread audio/haptics router for connected DualSense pads.
    dualsense_hub: Arc<crate::dualsense::audio::DualSenseHub>,
}

impl Default for Pads {
    fn default() -> Self {
        Self {
            held_mouse_buttons: Default::default(),
            pads: BTreeMap::new(),
            mappings: BTreeMap::new(),
            layers: MappingLayers::default(),
            settings: PadSettings::default(),
            controllers: Controllers::PlayerEach,
            quit: 0,
            menu_also: 0,
            menu: menu_combo_mask(GamepadMenuCombo::default(), Default::default()),
            menu_combo: GamepadMenuCombo::default(),
            back_opens_menu: false,
            guide_hold: None,
            button_combos: Vec::new(),
            mouse_emulation: true,
            analog_scrolling: AnalogScrolling::default(),
            precision: false,
            mouse_sensitivity: 100,
            touchpad_as_mouse: false,
            motion: false,
            gyro_button: GyroButton::Always,
            rumble_feel: RumbleFeel::default(),
            still: false,
            forced_ctype: CTYPE_UNKNOWN,
            order: PlayerOrder::new(),
            asked: Default::default(),
            dualsense_hub: Arc::new(crate::dualsense::audio::DualSenseHub::new()),
        }
    }
}

impl Pads {
    /// Takes the Controller settings; the next state each controller sends follows them.
    pub fn configure(&mut self, settings: &Settings) {
        self.settings = PadSettings::from(settings);
        self.controllers = Controllers::from_saved(settings.controllers, settings.multi_controller);
        self.quit = quit_mask(settings.gamepad_quit_combo);
        self.menu_also = menu_also_mask(settings.gamepad_menu_combo, settings.gamepad_quit_combo);
        self.menu = menu_combo_mask(settings.gamepad_menu_combo, settings.gamepad_quit_combo);
        self.menu_combo = settings.gamepad_menu_combo;
        self.back_opens_menu = settings.back_opens_menu;
        self.guide_hold = (settings.guide_hold_ms > 0)
            .then(|| Duration::from_millis(u64::from(settings.guide_hold_ms)));
        self.button_combos = PadCombos::parse_lenient(&settings.controller_button_combos).rules();
        self.mouse_emulation = settings.controller_mouse;
        self.analog_scrolling = settings.analog_scrolling;
        self.precision = settings.mouse_fixed_step;
        self.mouse_sensitivity = if settings.mouse_emulation_sensitivity == 0 {
            100
        } else {
            clamp_mouse_sensitivity_percent(settings.mouse_emulation_sensitivity as i32)
        };
        self.touchpad_as_mouse = settings.gamepad_touchpad_as_mouse;
        self.motion = settings.controller_motion;
        self.gyro_button = settings.gyro_button;
        self.rumble_feel = settings.rumble_feel;
        self.forced_ctype = resolve_emulated_controller(&settings.emulated_controller, false).1;
        let one_player = self.controllers == Controllers::OnePlayer;
        for pad in self.pads.values_mut() {
            pad.sent_as = if one_player { 0 } else { pad.index };
            pad.connect_as = pad.mapping.effective_connect_as(self.forced_ctype);
            if self.guide_hold.is_none() && matches!(pad.guide, Guide::Held(_) | Guide::Opened) {
                pad.guide = Guide::Up;
            }
            if self.button_combos.is_empty() {
                pad.combo_gate = None;
            }
        }
        self.sync_dualsense_hub();
    }

    /// Returns the shared DualSense audio/haptics hub so the stream control thread can deliver
    /// `0x5601` waveform haptics without touching the UI thread.
    pub fn dualsense_hub(&self) -> Arc<crate::dualsense::audio::DualSenseHub> {
        Arc::clone(&self.dualsense_hub)
    }

    pub(super) fn sync_dualsense_hub(&self) {
        let allowed = self.sends() && !self.rumble_feel.is_off() && !self.still;
        self.dualsense_hub.set_haptics_allowed(allowed);
        self.dualsense_hub
            .set_speaker_allowed(self.sends() && !self.still);
        let assignments: Vec<(u8, Arc<crate::dualsense::audio::AudioLane>)> = self
            .pads
            .values()
            .filter_map(|pad| {
                let ds = pad.dualsense.as_ref()?;
                Some((pad.sent_as, ds.audio_lane()))
            })
            .collect();
        self.dualsense_hub.sync_slots(&assignments);
    }

    /// Rubylight `ControllerAudioStatus` flags per controller slot: `1` (`PLAYBACK` only — never
    /// headphones `4` or microphone `2`, so the TV's own sound output is never silenced or moved).
    /// Only advertised when the controller arrives as PlayStation (`CTYPE_PS`), matching
    /// [`Self::capabilities`].
    pub fn controller_audio_status(&self) -> [u8; MAX_PADS] {
        let mut status = [0u8; MAX_PADS];
        if !self.sends() {
            return status;
        }
        for pad in self.pads.values() {
            if pad.arrival_kind() == CTYPE_PS
                && pad.dualsense.as_ref().is_some_and(|ds| ds.has_speaker())
                && let Some(slot) = status.get_mut(usize::from(pad.sent_as))
            {
                *slot = 1;
            }
        }
        status
    }

    fn known_dualsense_count(&self) -> usize {
        self.pads
            .values()
            .filter(|pad| {
                pad.controller.vendor == nightjar_desktop_config::dualsense_reports::SONY_VENDOR_ID
                    && nightjar_desktop_config::dualsense_reports::is_dualsense_pid(
                        pad.controller.product,
                    )
            })
            .count()
    }

    /// Takes the saved mappings; each controller streams with its model's.
    pub fn set_mappings(&mut self, mappings: BTreeMap<String, Mapping>) {
        self.mappings = mappings;
        self.map_pads();
    }

    /// The PC's and the game's remaps, over the saved mappings from here on, for the controllers
    /// connected and those that come. Set as a stream starts, empty when it is over.
    pub fn set_layers(&mut self, layers: MappingLayers) {
        self.layers = layers;
        self.map_pads();
    }

    fn map_pads(&mut self) {
        for pad in self.pads.values_mut() {
            pad.mapping = self.layers.resolve(&pad.key, self.mappings.get(&pad.key));
            pad.connect_as = pad.mapping.effective_connect_as(self.forced_ctype);
        }
    }

    /// The controllers for the launcher's Controller pages.
    pub fn view(&self) -> PadsView {
        let feedback_routes = self
            .pads
            .values()
            .filter_map(|pad| {
                let route = pad
                    .dualsense
                    .as_ref()
                    .and_then(|ds| ds.route().controller_test_label())?;
                Some((pad.controller.instance_id as u32, route))
            })
            .collect();
        PadsView {
            stream_players: None,
            pads: self
                .pads
                .values()
                .map(|pad| {
                    let raw = pad.raw.clone();
                    PadEntry {
                        id: pad.controller.instance_id as u32,
                        index: pad.index,
                        key: pad.key.clone(),
                        name: pad.controller.name.clone(),
                        brand: pad.brand(),
                        read_raw: Some(Arc::new(move || {
                            raw.lock().map(|r| *r).unwrap_or_default()
                        })),
                    }
                })
                .collect(),
            mappings: self.mappings.clone(),
            swap_face_buttons: self.settings.swap,
            feedback_routes,
        }
    }

    /// Opens a plugged-in controller; returns its name and instance id.
    pub fn added(&mut self, sdl: &Sdl, device_index: i32) -> Option<(String, i32)> {
        let controller = Controller::open(sdl, device_index)?;
        if self.pads.contains_key(&controller.instance_id) {
            controller.close(sdl);
            return None;
        }
        let key = if controller.vendor != 0 || controller.product != 0 {
            format!("usb:{:04x}:{:04x}", controller.vendor, controller.product)
        } else {
            format!("name:{}", controller.name)
        };
        let who = Who::new(key.clone(), controller.serial.clone());
        let Some(index) = self.number_for(&who) else {
            controller.close(sdl);
            return None;
        };
        crate::logf!(
            "controller {index}: {} ({key}, type {}, sensors {}/{}, touchpads {})",
            controller.name,
            controller.kind,
            controller.accel,
            controller.gyro,
            controller.touchpads
        );
        let name = controller.name.clone();
        let instance_id = controller.instance_id;
        let mapping = self.layers.resolve(&key, self.mappings.get(&key));
        let connect_as = mapping.effective_connect_as(self.forced_ctype);
        let sent_as = if self.controllers == Controllers::OnePlayer {
            0
        } else {
            index
        };
        let is_sony_ds = controller.vendor
            == nightjar_desktop_config::dualsense_reports::SONY_VENDOR_ID
            && nightjar_desktop_config::dualsense_reports::is_dualsense_pid(controller.product);
        let known_dualsense_pads = self.known_dualsense_count() + usize::from(is_sony_ds);
        let dualsense = crate::dualsense::DualSensePad::spawn(crate::dualsense::PadSpec {
            slot: index,
            vendor: controller.vendor,
            product: controller.product,
            path: controller.path.clone(),
            serial: controller.serial.clone(),
            known_dualsense_pads,
        });
        self.pads.insert(
            instance_id,
            Pad {
                controller,
                index,
                sent_as,
                key,
                mapping,
                connect_as,
                raw: Raw::default(),
                raw_buttons: 0,
                raw_axes: [0; 6],
                report: Report::default(),
                clickpad_swallowed: 0,
                back_waiting: false,
                guide: Guide::Up,
                guide_bit: 1 << pad::GUIDE,
                combo_gate: None,
                mouse: Mouse::default(),
                touchpad: Touchpad::default(),
                contacts: Vec::new(),
                stick_nav: [0, 0],
                motors: Motors::default(),
                trigger_motors: Motors::default(),
                game_light: false,
                dualsense,
            },
        );
        self.sync_dualsense_hub();
        Some((name, instance_id))
    }

    /// One PC button can be held by any number of controllers and touchpads at once.
    /// Keep each pad's existing state as the authority, including on removal or mode changes.
    fn sync_mouse_buttons(&mut self, queue: &mut InputQueue) {
        for (flag, button) in [
            (button::A, mouse_button::LEFT),
            (button::B, mouse_button::RIGHT),
        ] {
            let down = self
                .pads
                .values()
                .any(|pad| pad.mouse.buttons & flag != 0 || pad.touchpad.button == Some(button));
            if crate::input::ButtonSource::Controllers.changed(
                &mut self.held_mouse_buttons,
                button,
                down,
            ) {
                let _ = queue.send_mouse_button(button, down);
            }
        }
    }

    /// Releases held controller-mouse buttons, touchpad-as-mouse buttons, and active controller
    /// touchpad contacts for `instance_id` before removing the controller.
    pub fn release_mouse(&mut self, queue: &mut InputQueue, instance_id: i32) {
        if let Some(pad) = self.pads.get_mut(&instance_id) {
            pad.release_mouse_and_touch(queue);
            self.sync_mouse_buttons(queue);
        }
    }

    /// Forgets a removed controller; returns the gamepad number the PC knew it as.
    pub fn removed(&mut self, sdl: &Sdl, instance_id: i32) -> Option<u8> {
        let mut pad = self.pads.remove(&instance_id)?;
        if let Some(ds) = pad.dualsense.take() {
            ds.close(false);
        }
        pad.controller.close(sdl);
        if !self.pads.values().any(|p| p.sent_as == pad.sent_as) {
            self.asked[usize::from(pad.sent_as)] = Default::default();
        }
        self.sync_dualsense_hub();
        Some(pad.sent_as)
    }

    pub fn close_all(&mut self, sdl: &Sdl) {
        for (_, mut pad) in std::mem::take(&mut self.pads) {
            if let Some(ds) = pad.dualsense.take() {
                ds.close(true);
            }
            pad.controller.close(sdl);
        }
        self.sync_dualsense_hub();
        crate::dualsense::settle(Duration::from_millis(200));
    }

    /// The gamepads the PC sees: none with Controllers off, player 1 alone with One player.
    fn mask(&self) -> u16 {
        match self.controllers {
            Controllers::Off => 0,
            Controllers::OnePlayer => u16::from(!self.pads.is_empty()),
            Controllers::PlayerEach => self.pads.values().fold(0, |m, p| m | (1 << p.index)),
        }
    }

    /// The gamepads a stream starts with: player 1 at least, unless controllers are off.
    pub fn launch_mask(&self) -> u16 {
        match self.controllers {
            Controllers::Off => 0,
            _ => self.mask().max(1),
        }
    }

    /// Whether controllers play on the PC: not with Controllers Off.
    pub fn sends(&self) -> bool {
        self.controllers != Controllers::Off
    }

    /// Whether the player has only the remote, and most games need more ([`Controllers::misses_one`]).
    pub fn misses_one(&self) -> bool {
        self.controllers.misses_one(self.pads.len())
    }

    /// The controllers the TV would also act on ([`crate::pad_grab`]), by instance id.
    pub fn doubled_by_tv(&self) -> Vec<i32> {
        self.pads
            .iter()
            .filter(|(_, pad)| {
                crate::pad_grab::doubled_by_tv(pad.controller.vendor, pad.controller.product)
            })
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn count(&self) -> usize {
        self.pads.len()
    }

    /// The controllers whose Start and Back open the Control Center, for the hints that say so:
    /// none where another combo or no combo is chosen.
    pub fn start_back_count(&self) -> usize {
        if self.menu_combo == GamepadMenuCombo::StartSelect {
            self.count()
        } else {
            0
        }
    }

    /// Whether the currently configured controller settings swap the south/east face buttons.
    pub fn swap_face_buttons(&self) -> bool {
        self.settings.swap
    }

    /// The glyph brand (`Xbox`, `PlayStation`, `Nintendo`) for `instance_id`, if connected.
    pub fn brand(&self, instance_id: i32) -> Option<PadBrand> {
        self.pads.get(&instance_id).map(Pad::brand)
    }

    /// Whether LT / RT are currently pulled past the release threshold on any connected controller.
    pub fn triggers_held(&self) -> [bool; 2] {
        let mut held = [false; 2];
        for pad in self.pads.values() {
            held[0] |=
                pad.raw_axes[usize::from(pad::AXIS_TRIGGERLEFT)] > crate::input::Triggers::RELEASED;
            held[1] |= pad.raw_axes[usize::from(pad::AXIS_TRIGGERRIGHT)]
                > crate::input::Triggers::RELEASED;
        }
        held
    }

    /// Releases every held button, stick, trigger, mouse button and touchpad contact on
    /// the PC, and ends a turn of the gyro (when opening the Control Center or ending a stream).
    pub fn release(&mut self, queue: &mut InputQueue) {
        for pad in self.pads.values_mut() {
            pad.let_go(queue);
        }
        // Cancel all sources together so each held button goes up exactly once.
        for button in std::mem::take(&mut self.held_mouse_buttons).into_keys() {
            let _ = queue.send_mouse_button(button, false);
        }
        for &id in self.pads.keys() {
            self.send_let_go(queue, id);
        }
    }

    /// [`Self::release`] for one controller.
    fn let_go_of(&mut self, queue: &mut InputQueue, instance_id: i32) {
        if let Some(pad) = self.pads.get_mut(&instance_id) {
            pad.let_go(queue);
            self.sync_mouse_buttons(queue);
            self.send_let_go(queue, instance_id);
        }
    }

    fn send_let_go(&self, queue: &mut InputQueue, instance_id: i32) {
        self.send(queue, instance_id);
        if let Some(pad) = self.pads.get(&instance_id)
            && self.sends()
            && self.motion
            && pad.controller.gyro
            && !drops_motion_and_touchpad_for(pad.connect_as)
        {
            // The sensor's events stop reaching the PC as well: the game would go on turning
            // with the last one.
            let _ = queue.send_controller_motion(pad.sent_as, motion_type::GYRO, 0.0, 0.0, 0.0);
        }
    }

    /// Forgets the buttons held in the Control Center as it closes: the press that closed it, still
    /// down when a stick moves next, is not one for the game.
    pub fn forget_buttons(&mut self) {
        for pad in self.pads.values_mut() {
            pad.raw_buttons = 0;
            pad.clickpad_swallowed = 0;
            pad.update(self.settings);
        }
    }

    /// Ends rumble on every connected controller (when a stream ends).
    pub fn stop_rumble(&mut self, sdl: &Sdl) {
        for pad in self.pads.values_mut() {
            pad.motors = Motors::default();
            pad.trigger_motors = Motors::default();
            if pad.controller.rumble {
                pad.controller.rumble(sdl, 0, 0);
            }
            if pad.controller.trigger_rumble {
                pad.controller.rumble_triggers(sdl, 0, 0);
            }
        }
    }

    /// Announces every controller to a stream that just started.
    pub fn announce_all(&mut self, queue: &mut InputQueue) {
        queue.set_gyro_button(self.gyro_button);
        for pad in self.pads.values_mut() {
            pad.raw_buttons = 0;
            pad.raw_axes = [0; 6];
            pad.update(self.settings);
        }
        for id in self.pads.keys().copied() {
            self.announce(queue, id);
        }
    }

    /// What the PC is told that `pad` can do.
    fn capabilities(&self, pad: &Pad) -> u16 {
        let (c, motion) = (&pad.controller, self.motion);
        let mut caps = 0u16;
        if c.triggers {
            caps |= capability::ANALOG_TRIGGERS;
        }
        if c.rumble {
            caps |= capability::RUMBLE;
        }
        if !self.rumble_feel.is_off() && pad.dualsense.as_ref().is_some_and(|ds| ds.has_haptics()) {
            caps |= nightjar_core::control::haptics::CAPABILITY;
        }
        if c.trigger_rumble {
            caps |= capability::TRIGGER_RUMBLE;
        }
        if c.led || pad.dualsense.as_ref().is_some_and(|ds| ds.has_direct_hid()) {
            caps |= capability::RGB_LED;
        }
        if c.touchpads > 0 {
            caps |= capability::TOUCHPAD;
        }
        if c.touchpads > 1 {
            caps |= capability::DUAL_TOUCHPAD;
        }
        if motion && c.accel {
            caps |= capability::ACCEL;
        }
        if motion && c.gyro {
            caps |= capability::GYRO;
        }
        let mut caps = arrival_capabilities_for(caps, pad.connect_as);
        if pad.arrival_kind() == CTYPE_PS
            && pad.dualsense.as_ref().is_some_and(|ds| ds.has_speaker())
        {
            caps |= rubylight_protocol::ps_speaker_pcm::PS_SPEAKER_CAPABILITY;
        }
        caps
    }

    pub fn announce(&self, queue: &mut InputQueue, instance_id: i32) {
        if !self.sends() {
            return;
        }
        let mask = self.mask();
        let Some(pad) = self.pads.get(&instance_id) else {
            return;
        };
        let c = &pad.controller;
        let kind = pad.arrival_kind();
        let supported = pad.mapping.map_buttons(c.buttons, self.settings.swap);
        let caps = self.capabilities(pad);
        let (vendor, product) = if c.vendor != 0 {
            (c.vendor, c.product)
        } else if let Some((v, p)) = pad.dualsense.as_ref().and_then(|ds| ds.route().identity) {
            (v, p)
        } else {
            (0, 0)
        };
        if vendor != 0 || queue.replaces_controllers() {
            let _ = queue.send_controller_identity(pad.sent_as, vendor, product);
        }
        if self.controllers == Controllers::OnePlayer && self.pads.len() > 1 {
            let _ = queue.send_controller_capabilities(pad.sent_as, kind, supported, caps);
            self.send(queue, instance_id);
        } else {
            let _ = queue.send_controller_arrival(pad.sent_as, mask, kind, supported, caps);
        }
    }

    pub fn send_removed(&self, queue: &mut InputQueue, number: u8) {
        if !self.sends() {
            return;
        }
        if self.controllers == Controllers::OnePlayer
            && let Some(&id) = self.pads.keys().next()
        {
            // The others stay player 1: what they hold stays, what the gone one held goes up.
            self.send(queue, id);
            return;
        }
        let _ = queue.send_controller(u16::from(number), self.mask(), 0, 0, 0, (0, 0), (0, 0));
    }

    /// The state of controller `instance_id`: with One player that of all of them together, or a
    /// stick moving on one would let go of what another holds.
    fn send(&self, queue: &mut InputQueue, instance_id: i32) {
        let Some(pad) = self.pads.get(&instance_id).filter(|_| self.sends()) else {
            return;
        };
        let report = if self.controllers == Controllers::OnePlayer {
            self.pads
                .values()
                .map(Pad::sent)
                .fold(Report::default(), Report::with)
        } else {
            pad.sent()
        };
        let number = u16::from(pad.sent_as);
        let mask = self.mask();
        let buttons = host_buttons(report.buttons, queue.controller_identity());
        let _ = queue.send_controller(
            number, mask, buttons, report.lt, report.rt, report.ls, report.rs,
        );
    }

    /// Outside a stream: keeps the physical state for the Controller test page.
    pub fn observe_button(&mut self, instance_id: i32, b: u8, down: bool) {
        if let Some(pad) = self.pads.get_mut(&instance_id)
            && b < 21
        {
            if down {
                pad.raw_buttons |= 1 << b;
            } else {
                pad.raw_buttons &= !(1 << b);
            }
            pad.update(self.settings);
        }
    }

    pub fn observe_axis(&mut self, instance_id: i32, axis: u8, value: i16) {
        if let Some(pad) = self.pads.get_mut(&instance_id)
            && let Some(slot) = pad.raw_axes.get_mut(usize::from(axis))
        {
            *slot = value;
            pad.update(self.settings);
        }
    }

    /// A button press or release in a stream; what it asks the app to do, if anything.
    pub fn button(
        &mut self,
        queue: &mut InputQueue,
        instance_id: i32,
        b: u8,
        down: bool,
    ) -> Option<Action> {
        let (settings, sends) = (self.settings, self.sends());
        let (guide_hold, quit, back_opens_menu) =
            (self.guide_hold, self.quit, self.back_opens_menu);
        let (mouse_emulation, precision, menu) = (self.mouse_emulation, self.precision, self.menu);
        let menu_also = self.menu_also;
        let mut pad = self.pads.get_mut(&instance_id)?;
        if b >= 21 {
            return None;
        }
        if self.touchpad_as_mouse && b == pad::TOUCHPAD {
            pad.touchpad.button(down && sends);
            self.sync_mouse_buttons(queue);
            return None;
        }
        let flag = 1u32 << b;
        // With "Back button as Guide" Back is the PC's Guide, held for the Control Center like
        // Guide; its bit stays Back's for the local chords below.
        let guide = b == pad::GUIDE || (settings.back_as_guide && b == pad::BACK);
        if guide_hold.is_some() && guide {
            let now = Instant::now();
            match (down, pad.guide) {
                (true, held) => {
                    if matches!(held, Guide::Tapped(_)) {
                        pad.raw_buttons &= !pad.guide_bit;
                        pad.update(settings);
                        self.send(queue, instance_id);
                        pad = self.pads.get_mut(&instance_id)?;
                    }
                    if pad.raw_buttons != 0 {
                        pad.guide = Guide::Passed;
                    } else {
                        pad.guide = Guide::Held(now);
                        pad.guide_bit = flag;
                        return None;
                    }
                }
                (false, Guide::Held(_)) => {
                    // Let go before the Control Center: the PC gets the whole press.
                    pad.raw_buttons |= flag;
                    pad.guide_bit = flag;
                    pad.guide = Guide::Tapped(now);
                    pad.update(settings);
                    self.send(queue, instance_id);
                    return None;
                }
                (false, Guide::Opened | Guide::Tapped(_)) => {
                    if pad.guide == Guide::Opened {
                        pad.guide = Guide::Up;
                    }
                    return None;
                }
                (false, Guide::Up | Guide::Passed) => pad.guide = Guide::Up,
            }
        } else if down && matches!(pad.guide, Guide::Held(_)) {
            // Another button while Guide is held: a chord for the PC, Guide first.
            pad.raw_buttons |= pad.guide_bit;
            pad.guide = Guide::Passed;
        }
        if back_opens_menu && b == pad::BACK {
            // Back is Nightjar's and never reaches the PC. Pressed while only buttons of a quit
            // combo with Back are held, it waits for the combo's last button.
            if !down {
                return std::mem::take(&mut pad.back_waiting).then_some(Action::Menu);
            }
            let held = pad.raw_buttons | flag;
            if held != quit && held != menu && held != menu_also {
                pad.back_waiting =
                    pad.raw_buttons != 0 && (held & !quit == 0 || held & !menu_also == 0);
                return (!pad.back_waiting).then_some(Action::Menu);
            }
            pad.back_waiting = true;
        } else if down {
            pad.raw_buttons |= flag;
        } else {
            pad.raw_buttons &= !flag;
        }
        let held = pad.raw_buttons | if pad.back_waiting { 1 << pad::BACK } else { 0 };
        if down && (held == quit || held == menu || held == menu_also) {
            let action = if held == quit {
                Action::Quit
            } else {
                Action::Menu
            };
            pad.raw_buttons = 0;
            pad.back_waiting = false;
            pad.combo_gate = None;
            pad.raw_axes = [0; 6];
            pad.mouse.release();
            pad.touchpad.release();
            pad.update(settings);
            self.sync_mouse_buttons(queue);
            self.send(queue, instance_id);
            return Some(action);
        }
        let mut combo_injected = 0u32;
        if !self.button_combos.is_empty() || pad.combo_gate.is_some() {
            ComboGate::watch(
                &mut pad.combo_gate,
                !self.button_combos.is_empty(),
                pad.raw_buttons & !if down { flag } else { 0 },
            );
            let now_combo = Instant::now();
            let leading = pad.combo_gate.as_mut().and_then(|gate| {
                gate.step_sdl(
                    pad.raw_buttons,
                    &self.button_combos,
                    sends && !pad.mouse.active,
                    now_combo,
                )
            });
            if let Some((before_sdl, before_inj)) = leading {
                pad.update_from_injected(before_sdl, before_inj, settings);
                self.send(queue, instance_id);
                pad = self.pads.get_mut(&instance_id)?;
            }
            if let Some(gate) = &pad.combo_gate {
                combo_injected = gate.visible_sdl(pad.raw_buttons).1;
            }
        }
        pad.update(settings);
        if !sends {
            // Controllers Off keeps the controller mouse here too; the buttons above stay Nightjar's.
            pad.mouse_off();
            self.sync_mouse_buttons(queue);
            return None;
        }
        let mut mouse_report = pad.report;
        if !pad.mouse.active && combo_injected != 0 {
            mouse_report.buttons &= !combo_injected;
        }
        let action = pad.mouse.update(
            mouse_report,
            mouse_emulation,
            precision,
            Instant::now(),
            queue,
        );
        if action == Some(true)
            && let Some(gate) = &mut pad.combo_gate
        {
            gate.off_sdl(pad.raw_buttons);
            pad.update(settings);
        }
        self.sync_mouse_buttons(queue);
        self.send(queue, instance_id);
        action.map(Action::Mouse)
    }

    pub fn axis(&mut self, queue: &mut InputQueue, instance_id: i32, axis: u8, value: i16) {
        let (settings, sends) = (self.settings, self.sends());
        let Some(pad) = self.pads.get_mut(&instance_id) else {
            return;
        };
        let Some(&before) = pad.raw_axes.get(usize::from(axis)) else {
            return;
        };
        let is_trigger = matches!(axis, pad::AXIS_TRIGGERLEFT | pad::AXIS_TRIGGERRIGHT);
        if is_trigger
            && trigger_pulled(
                (before.max(0) as u32 * 255 / 32767) as u8,
                (value.max(0) as u32 * 255 / 32767) as u8,
            )
            && pad.combo_gate.as_mut().is_some_and(|g| {
                g.pass_on(
                    &self.button_combos,
                    sends && !pad.mouse.active,
                    Instant::now(),
                )
            })
        {
            pad.update(settings);
            self.send(queue, instance_id);
            if let Some(pad) = self.pads.get_mut(&instance_id) {
                pad.raw_axes[usize::from(axis)] = value;
                pad.update(settings);
                self.send(queue, instance_id);
            }
            return;
        }
        pad.raw_axes[usize::from(axis)] = value;
        pad.update(settings);
        self.send(queue, instance_id);
    }

    /// A finger on a controller's touchpad: the PC's touchpad, or its mouse with the setting.
    pub fn touchpad(&mut self, queue: &mut InputQueue, event: &sdl::Event) {
        let (as_mouse, sends) = (self.touchpad_as_mouse, self.sends());
        let Some(pad) = self.pads.get_mut(&event.controller_which()) else {
            return;
        };
        if !sends {
            pad.touchpad.release();
            self.sync_mouse_buttons(queue);
            return;
        }
        let kind = event.kind();
        let (touchpad, finger, x, y, pressure) = event.controller_touchpad();
        if as_mouse {
            pad.touchpad.touch(kind, (touchpad, finger), x, y, queue);
            return;
        }
        if drops_motion_and_touchpad_for(pad.connect_as) {
            return;
        }
        let contact = (touchpad as u8, finger as u32);
        let phase = match kind {
            sdl::CONTROLLERTOUCHPADDOWN => {
                if !pad.contacts.contains(&contact) && pad.contacts.len() < 8 {
                    pad.contacts.push(contact);
                }
                touch_event::DOWN
            }
            sdl::CONTROLLERTOUCHPADUP => {
                pad.contacts.retain(|&c| c != contact);
                touch_event::UP
            }
            _ => touch_event::MOVE,
        };
        let _ =
            queue.send_controller_touch(pad.sent_as, phase, contact.0, contact.1, x, y, pressure);
    }

    /// A motion sensor's reading, which the PC asked for.
    pub fn sensor(&mut self, queue: &mut InputQueue, event: &sdl::Event) {
        if !self.motion || !self.sends() {
            return;
        }
        let Some(pad) = self.pads.get(&event.controller_which()) else {
            return;
        };
        if drops_motion_and_touchpad_for(pad.connect_as) {
            return;
        }
        let (sensor, [x, y, z]) = event.controller_sensor();
        match sensor {
            sdl::SENSOR_ACCEL => {
                let _ = queue.send_controller_motion(pad.sent_as, motion_type::ACCEL, x, y, z);
            }
            sdl::SENSOR_GYRO => {
                let deg = 57.295_78;
                let [x, y, z] = pad.mapping.map_gyro([x * deg, y * deg, z * deg]);
                let _ = queue.send_controller_motion(pad.sent_as, motion_type::GYRO, x, y, z);
            }
            _ => {}
        }
    }

    /// The PC asks for a controller's motion sensor at `rate_hz` (0 stops it).
    pub fn set_motion(&mut self, sdl: &Sdl, number: u16, kind: u8, rate_hz: u16) {
        if !self.motion {
            return;
        }
        let sensor = match kind {
            motion_type::ACCEL => sdl::SENSOR_ACCEL,
            motion_type::GYRO => sdl::SENSOR_GYRO,
            _ => return,
        };
        if let Some(asked) = self.asked.get_mut(usize::from(number)) {
            asked.motion[usize::from(kind == motion_type::GYRO)] = rate_hz;
        }
        for pad in self
            .pads
            .values()
            .filter(|p| u16::from(p.sent_as) == number)
        {
            let on = rate_hz != 0 && !drops_motion_and_touchpad_for(pad.connect_as);
            if !pad.controller.set_sensor(sdl, sensor, on) && on {
                crate::logf!(
                    "controller {}: motion sensor {sensor} did not start",
                    pad.index
                );
            }
        }
    }

    /// The stream ended: stops every motion sensor, relaxes adaptive triggers and gives the
    /// lights back.
    pub fn stream_ended(&mut self, sdl: &Sdl) {
        self.asked = Default::default();
        self.dualsense_hub.clear_all();
        for pad in self.pads.values_mut() {
            if pad.controller.accel {
                pad.controller.set_sensor(sdl, sdl::SENSOR_ACCEL, false);
            }
            if pad.controller.gyro {
                pad.controller.set_sensor(sdl, sdl::SENSOR_GYRO, false);
            }
            if let Some(ds) = &mut pad.dualsense {
                ds.set_paused(false);
                ds.release_triggers();
            }
            if std::mem::take(&mut pad.game_light) {
                let player = pad.controller.player(sdl);
                let resting = pad.brand().resting_light(player);
                if let Some(ds) = pad.dualsense.as_mut().filter(|ds| ds.has_direct_hid()) {
                    ds.set_lightbar(resting);
                } else {
                    pad.controller.set_led(sdl, resting);
                }
            }
        }
    }

    /// Holding Guide, on the app's tick: true when a Guide held for the setting's time opens the
    /// Control Center. A short press's release goes out here once the PC has seen it down.
    pub fn guide_tick(&mut self, queue: &mut InputQueue, now: Instant) -> bool {
        let settings = self.settings;
        let mut open = false;
        let mut let_go = Vec::new();
        for (&id, pad) in &mut self.pads {
            let mut changed = false;
            match pad.guide {
                Guide::Held(at)
                    if self
                        .guide_hold
                        .is_some_and(|hold| now.duration_since(at) >= hold) =>
                {
                    pad.guide = Guide::Opened;
                    open = true;
                }
                Guide::Tapped(at) if now.duration_since(at) >= GUIDE_TAP => {
                    pad.raw_buttons &= !pad.guide_bit;
                    pad.guide = Guide::Up;
                    changed = true;
                }
                _ => {}
            }
            if pad
                .combo_gate
                .as_mut()
                .is_some_and(|gate| gate.tick(&self.button_combos, now))
            {
                changed = true;
            }
            if changed {
                pad.update(settings);
                let_go.push(id);
            }
        }
        for id in let_go {
            self.send(queue, id);
        }
        open
    }

    /// Remaining time until a pending button-combination window or tap expires, or `None`.
    pub fn combo_due_in(&self, now: Instant) -> Option<Duration> {
        if !self.sends() {
            return None;
        }
        self.pads
            .values()
            .filter_map(|pad| pad.combo_gate.as_ref()?.due_in(now))
            .min()
    }

    pub fn mouse_active(&self) -> bool {
        self.pads.values().any(|p| p.mouse.active)
    }

    /// Remaining time until the next 250 Hz controller-mouse tick, or `None` when inactive.
    pub fn mouse_next_tick_in(&self, now: Instant) -> Option<Duration> {
        if !self.sends() {
            return None;
        }
        self.pads
            .values()
            .filter(|pad| pad.mouse.active && pad.sticks_moving())
            .filter_map(|pad| pad.mouse.next_tick_in(now))
            .min()
    }

    /// The Control Center's switch: the controller mouse off for all, or on for the first
    /// controller. The PC sees the controller let go first. Never on with Controllers Off.
    pub fn toggle_mouse(&mut self, queue: &mut InputQueue) -> bool {
        let sends = self.sends();
        if self.mouse_active() {
            for pad in self.pads.values_mut().filter(|p| p.mouse.active) {
                pad.mouse.set(false);
            }
            self.sync_mouse_buttons(queue);
            for &id in self.pads.keys() {
                self.send(queue, id);
            }
            return false;
        }
        let Some((&id, pad)) = self.pads.iter_mut().next().filter(|_| sends) else {
            return false;
        };
        pad.mouse.set(true);
        if let Some(gate) = &mut pad.combo_gate {
            gate.off_sdl(pad.raw_buttons);
        }
        self.sync_mouse_buttons(queue);
        self.send(queue, id);
        true
    }

    /// Every stream starts with the controllers playing, not as a mouse.
    pub fn mouse_off(&mut self, queue: &mut InputQueue) {
        for pad in self.pads.values_mut() {
            pad.mouse_off();
            pad.touchpad.release();
        }
        self.sync_mouse_buttons(queue);
    }

    /// Every 4 ms (250 Hz) while the controller mouse is on: the sticks move and scroll.
    pub fn mouse_tick(&mut self, queue: &mut InputQueue, now: Instant) {
        if !self.sends() {
            return;
        }
        let (scrolling, precision, sensitivity) = (
            self.analog_scrolling,
            self.precision,
            self.mouse_sensitivity,
        );
        for pad in self.pads.values_mut() {
            if pad.sticks_moving() {
                pad.mouse
                    .tick(pad.report, scrolling, precision, sensitivity, now, queue);
            }
        }
    }

    /// What switching the controller mouse says, in the controller's own button names.
    pub fn mouse_toast(&self, active: bool) -> String {
        let (left, right, start) =
            PadBrand::mouse_toast_labels(self.pads.values().map(Pad::brand), self.settings.swap);
        match (active, self.mouse_emulation) {
            (true, true) => trf(
                "Controller mouse enabled. {}/{} click; D-pad scrolls. Hold {} to return to gamepad.",
                &[&left, &right, &start],
            ),
            (true, false) => trf(
                "Controller mouse enabled. {}/{} click; D-pad scrolls.",
                &[&left, &right],
            ),
            (false, _) => tr("Controller mouse disabled.").to_owned(),
        }
    }

    /// The left stick as menu navigation: independent X/Y latching with hysteresis so slight
    /// diagonal tilts never bounce between directions.
    pub fn stick_nav(&mut self, instance_id: i32, axis: u8, value: i16) -> Option<Nav> {
        const ENGAGE: i32 = 24_000;
        const RELEASE: i32 = 12_000;
        let pad = self.pads.get_mut(&instance_id)?;
        let (slot, neg, pos) = match axis {
            pad::AXIS_LEFTX => (0, Nav::Left, Nav::Right),
            pad::AXIS_LEFTY => (1, Nav::Up, Nav::Down),
            _ => return None,
        };
        let v = i32::from(value);
        let prev = pad.stick_nav[slot];
        let next = if v <= -ENGAGE {
            -1
        } else if v >= ENGAGE {
            1
        } else if v.abs() < RELEASE {
            0
        } else {
            prev
        };
        if next == prev {
            return None;
        }
        pad.stick_nav[slot] = next;
        match next {
            -1 => Some(neg),
            1 => Some(pos),
            _ => None,
        }
    }

    /// Whether a D-pad button or the stick direction `stick_nav` last gave is still held.
    pub fn nav_held(&self, instance_id: i32, input: nav_repeat::Input) -> bool {
        self.pads.get(&instance_id).is_some_and(|pad| match input {
            nav_repeat::Input::Button(b) => b < 21 && pad.raw_buttons & (1 << b) != 0,
            nav_repeat::Input::Axis(axis, positive) => {
                let slot = usize::from(axis == pad::AXIS_LEFTY);
                pad.stick_nav[slot] == if positive { 1 } else { -1 }
            }
        })
    }

    /// Rumble the host asked for on gamepad `number`, shaped by the Vibration setting.
    pub fn rumble(&mut self, sdl: &Sdl, number: u16, low: u16, high: u16) {
        let (feel, still) = (self.rumble_feel, self.still);
        for pad in self
            .pads
            .values_mut()
            .filter(|p| u16::from(p.sent_as) == number && p.controller.rumble)
        {
            pad.motors.wanted = (low, high);
            let waveform_owns = pad.dualsense.as_ref().is_some_and(|ds| ds.haptics_active());
            if let Some((low, high)) = pad.motors.due(Instant::now(), feel, still || waveform_owns)
            {
                pad.controller.rumble(sdl, low, high);
            }
        }
    }

    /// [`Self::rumble`] for the motors in the triggers, where the controller has them.
    pub fn rumble_triggers(&mut self, sdl: &Sdl, number: u16, left: u16, right: u16) {
        let (feel, still) = (self.rumble_feel, self.still);
        for pad in self
            .pads
            .values_mut()
            .filter(|p| u16::from(p.sent_as) == number && p.controller.trigger_rumble)
        {
            pad.trigger_motors.wanted = (left, right);
            if let Some((left, right)) = pad.trigger_motors.due(Instant::now(), feel, still) {
                pad.controller.rumble_triggers(sdl, left, right);
            }
        }
    }

    /// The colour a game gives gamepad `number`'s light.
    pub fn set_led(&mut self, sdl: &Sdl, number: u16, rgb: [u8; 3]) {
        if let Some(asked) = self.asked.get_mut(usize::from(number)) {
            asked.light = Some(rgb);
        }
        for pad in self
            .pads
            .values_mut()
            .filter(|p| u16::from(p.sent_as) == number)
        {
            if let Some(ds) = pad.dualsense.as_mut().filter(|ds| ds.has_direct_hid()) {
                ds.set_lightbar(rgb);
                pad.game_light = true;
            } else if pad.controller.led {
                pad.controller.set_led(sdl, rgb);
                pad.game_light = true;
            }
        }
    }

    /// Adaptive trigger effect sent by the host for gamepad `number` (DualSense / DualSense Edge).
    pub fn adaptive_triggers(
        &mut self,
        number: u16,
        flags: u8,
        type_left: u8,
        type_right: u8,
        left: &[u8; 10],
        right: &[u8; 10],
    ) {
        if let Some(asked) = self.asked.get_mut(usize::from(number)) {
            asked
                .triggers
                .record(flags, type_left, type_right, left, right);
        }
        for pad in self
            .pads
            .values_mut()
            .filter(|p| u16::from(p.sent_as) == number)
        {
            if let Some(ds) = &mut pad.dualsense {
                ds.set_adaptive_triggers(flags, type_left, type_right, left, right);
            }
        }
    }

    /// Polls background DualSense workers for route changes (probe completion or runtime fallback).
    /// Returns the SDL instance IDs whose route changed since the previous poll.
    pub fn poll_dualsense_routes(&mut self) -> Vec<i32> {
        let mut changed = Vec::new();
        for (&id, pad) in &mut self.pads {
            if pad
                .dualsense
                .as_mut()
                .is_some_and(crate::dualsense::DualSensePad::take_route_changed)
            {
                changed.push(id);
            }
        }
        changed
    }

    /// Re-probes DualSense pads whose direct worker stopped (for example after the TV or pad woke
    /// from sleep while remaining paired in SDL), replaying remembered triggers, light, and pause
    /// state onto each freshly spawned worker.
    pub fn reprobe_inactive_dualsense(&mut self) {
        let known_dualsense_pads = self.known_dualsense_count().max(1);
        let still = self.still;
        for pad in self.pads.values_mut() {
            if let Some(ds) = &pad.dualsense
                && !ds.has_direct_hid()
                && ds.route().transport == crate::dualsense::Transport::StandardSdl
            {
                let spec = crate::dualsense::PadSpec {
                    slot: pad.index,
                    vendor: pad.controller.vendor,
                    product: pad.controller.product,
                    path: pad.controller.path.clone(),
                    serial: pad.controller.serial.clone(),
                    known_dualsense_pads,
                };
                if let Some(mut fresh) = crate::dualsense::DualSensePad::spawn(spec) {
                    let asked = self.asked[usize::from(pad.sent_as)];
                    fresh.replay_memory(asked.triggers, asked.light, still);
                    if let Some(old) = pad.dualsense.replace(fresh) {
                        old.close(false);
                    }
                }
            }
        }
        self.sync_dualsense_hub();
    }

    /// The controller test's pulse, as strong as on the desktop, on the controller with `key` or the
    /// first one; false when it has no motors to run.
    pub fn test_rumble(&self, sdl: &Sdl, key: Option<&str>, feel: RumbleFeel) -> bool {
        const PULSE_MS: u32 = 220;
        let (low, high) = (rumble::shape(0x7000, feel), rumble::shape(0xB000, feel));
        self.pads
            .values()
            .find(|p| key.is_none_or(|key| p.key == key))
            .is_some_and(|p| {
                p.controller.rumble && p.controller.rumble_for(sdl, low, high, PULSE_MS)
            })
    }

    /// Keeps a rumble going that the PC has not ended yet; while `still` the motors rest, and
    /// then go on with what the PC wants by that time.
    pub fn keep_rumbling(&mut self, sdl: &Sdl, now: Instant, still: bool) {
        self.still = still;
        self.dualsense_hub
            .set_haptics_allowed(self.sends() && !self.rumble_feel.is_off() && !still);
        self.dualsense_hub
            .set_speaker_allowed(self.sends() && !still);
        let feel = self.rumble_feel;
        for pad in self.pads.values_mut() {
            if let Some(ds) = &mut pad.dualsense {
                ds.set_paused(still);
            }
            let waveform_owns = pad.dualsense.as_ref().is_some_and(|ds| ds.haptics_active());
            if let Some((low, high)) = pad.motors.due(now, feel, still || waveform_owns) {
                pad.controller.rumble(sdl, low, high);
            }
            if let Some((left, right)) = pad.trigger_motors.due(now, feel, still) {
                pad.controller.rumble_triggers(sdl, left, right);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::packets::InputWire;

    pub(super) fn test_pad(instance_id: i32, index: u8, buttons: u32) -> Pad {
        Pad {
            controller: Controller {
                handle: std::ptr::NonNull::dangling(),
                instance_id,
                name: format!("Test Pad {instance_id}"),
                serial: String::new(),
                path: None,
                vendor: 0,
                product: 0,
                kind: 0,
                rumble: false,
                trigger_rumble: false,
                led: false,
                buttons: 0,
                triggers: false,
                accel: false,
                gyro: false,
                touchpads: 0,
            },
            index,
            sent_as: 0,
            key: format!("test:{instance_id}"),
            mapping: Mapping::default(),
            connect_as: CTYPE_UNKNOWN,
            raw: Raw::default(),
            raw_buttons: 0,
            raw_axes: [0; 6],
            report: Report {
                buttons,
                ..Report::default()
            },
            clickpad_swallowed: 0,
            back_waiting: false,
            guide: Guide::Up,
            guide_bit: 1 << pad::GUIDE,
            combo_gate: None,
            mouse: Mouse::default(),
            touchpad: Touchpad::default(),
            contacts: Vec::new(),
            stick_nav: [0, 0],
            motors: Motors::default(),
            trigger_motors: Motors::default(),
            game_light: false,
            dualsense: None,
        }
    }

    pub(super) fn drain_controller_reports(queue: &mut InputQueue) -> Vec<(u16, u16, u16)> {
        let mut out = Vec::new();
        queue.drain(Instant::now(), false, &mut out);
        out.into_iter()
            .filter(|pkt| pkt.data.len() >= 18)
            .map(|pkt| {
                let number = u16::from_le_bytes([pkt.data[10], pkt.data[11]]);
                let mask = u16::from_le_bytes([pkt.data[12], pkt.data[13]]);
                let buttons = u16::from_le_bytes([pkt.data[16], pkt.data[17]]);
                (number, mask, buttons)
            })
            .collect()
    }

    #[test]
    fn the_emulated_controller_decides_over_the_mapping_until_the_stream_ends() {
        let mut pads = Pads::default();
        let mut pad = test_pad(1, 0, 0);
        pad.controller.kind = pad::TYPE_XBOXONE;
        pads.pads.insert(1, pad);
        let mapping = Mapping {
            connect_as: CTYPE_NINTENDO,
            ..Mapping::default()
        };
        pads.set_mappings(BTreeMap::from([("test:1".to_owned(), mapping)]));
        let kind = |pads: &Pads| pads.pads[&1].arrival_kind();
        assert_eq!(kind(&pads), CTYPE_NINTENDO, "the mapping's Connect as");

        let game = Settings {
            emulated_controller: "playstation".into(),
            ..Settings::default()
        };
        pads.configure(&game);
        assert_eq!(kind(&pads), CTYPE_PS);
        assert!(!drops_motion_and_touchpad_for(pads.pads[&1].connect_as));

        pads.configure(&Settings {
            emulated_controller: "xbox".into(),
            ..Settings::default()
        });
        assert_eq!(kind(&pads), CTYPE_XBOX);
        assert!(drops_motion_and_touchpad_for(pads.pads[&1].connect_as));

        pads.configure(&Settings::default());
        assert_eq!(kind(&pads), CTYPE_NINTENDO);
        pads.set_mappings(BTreeMap::new());
        assert_eq!(kind(&pads), CTYPE_XBOX, "its own kind");
    }

    #[test]
    fn a_games_remaps_last_until_the_stream_ends() {
        use nightjar_desktop_config::controller_layers::ControlLayer;
        use nightjar_policy::controller::map_layers::Target;
        const PADDLE1: usize = 16;
        let mut pads = Pads::default();
        pads.pads.insert(1, test_pad(1, 0, 0));
        let mut main = Mapping::default();
        main.buttons[PADDLE1] = Some(button::A);
        main.connect_as = CTYPE_NINTENDO;
        pads.set_mappings(BTreeMap::from([("test:1".to_owned(), main.clone())]));
        let mut layer = ControlLayer::default();
        layer.set_button(PADDLE1, Some(Target::Own));
        let game = BTreeMap::from([("test:1".to_owned(), layer)]);
        pads.set_layers(MappingLayers {
            game,
            ..Default::default()
        });
        assert_eq!(pads.pads[&1].mapping.buttons[PADDLE1], None);
        assert_eq!(
            pads.pads[&1].arrival_kind(),
            CTYPE_NINTENDO,
            "Connect as is the main one's"
        );
        assert_eq!(pads.mappings["test:1"], main);
        pads.set_layers(MappingLayers::default());
        assert_eq!(pads.pads[&1].mapping, main);
    }

    /// From the TV's saved PC to the button the game gets, through the layers a launch sets.
    #[test]
    fn a_saved_games_remaps_decide_the_button_the_pc_gets() {
        let mut pads = Pads::default();
        pads.pads.insert(1, test_pad(1, 0, 0));
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        let record: nightjar_desktop_config::config::HostRecord =
            serde_json::from_value(serde_json::json!({
                "unique_id": "uid", "name": "PC", "address": "192.0.2.1",
                "controller_maps": {
                    "pc": { "test:1": { "b0": button::X, "b1": button::X } },
                    "uuid:game": { "test:1": { "b1": button::Y } },
                },
            }))
            .unwrap();
        let app = |uuid: &str| nightjar_core::http::App {
            name: "Game".into(),
            id: 7,
            hdr_supported: false,
            uuid: uuid.into(),
            host_index: None,
            art_version: String::new(),
            desktop: false,
            control: nightjar_core::http::AppControl::None,
            monitor_resume: false,
        };
        for (uuid, sent) in [
            ("game", [button::X, button::Y]),
            ("other", [button::X, button::X]),
        ] {
            pads.set_layers(record.stream_layers(&app(uuid), None));
            for (physical, to) in [pad::A, pad::B].into_iter().zip(sent) {
                pads.button(&mut queue, 1, physical, true);
                let down = drain_controller_reports(&mut queue);
                assert_eq!(down.last().map(|r| u32::from(r.2)), Some(to), "{uuid}");
                pads.button(&mut queue, 1, physical, false);
                drain_controller_reports(&mut queue);
            }
        }
    }

    #[test]
    fn a_rumble_runs_until_the_pc_ends_it() {
        let limit = Duration::from_millis(u64::from(crate::sdl::RUMBLE_MS));
        let feel = RumbleFeel::Standard;
        let mut motors = Motors::default();
        let mut now = Instant::now();
        assert_eq!(motors.due(now, feel, false), None);
        motors.wanted = (9_000, 0);
        assert_eq!(motors.due(now, feel, false), Some((9_000, 0)));
        // The main loop looks at least every 200 ms; the motors never run out in 20 seconds.
        let mut asked = now;
        for _ in 0..100 {
            now += Duration::from_millis(200);
            if let Some(levels) = motors.due(now, feel, false) {
                assert_eq!(levels, (9_000, 0));
                asked = now;
            }
            assert!(now - asked < limit / 2);
        }
        motors.wanted = (0, 0);
        assert_eq!(motors.due(now, feel, false), Some((0, 0)));
        assert_eq!(motors.due(now + limit, feel, false), None);
    }

    /// What the PC sends while the Control Center is open starts nothing, and back in the game
    /// the motors do what it wants by then.
    #[test]
    fn the_motors_rest_in_the_control_center_and_then_go_on() {
        let feel = RumbleFeel::Standard;
        let now = Instant::now();
        let mut motors = Motors {
            wanted: (9_000, 0),
            ..Default::default()
        };
        assert_eq!(motors.due(now, feel, false), Some((9_000, 0)));
        assert_eq!(motors.due(now, feel, true), Some((0, 0)));
        for at in [now, now + Motors::AGAIN] {
            assert_eq!(motors.due(at, feel, true), None);
        }
        assert_eq!(
            motors.due(now, feel, false),
            Some((9_000, 0)),
            "it still goes on"
        );
        assert_eq!(motors.due(now, feel, true), Some((0, 0)));
        motors.wanted = (0, 4_000);
        assert_eq!(motors.due(now, feel, true), None);
        assert_eq!(
            motors.due(now, feel, false),
            Some((0, 4_000)),
            "the newest one"
        );
        assert_eq!(motors.due(now, feel, true), Some((0, 0)));
        motors.wanted = (0, 0);
        assert_eq!(motors.due(now, feel, false), None, "it ended meanwhile");
        // Vibration was turned off there.
        motors.wanted = (9_000, 0);
        assert_eq!(motors.due(now, feel, false), Some((9_000, 0)));
        assert_eq!(motors.due(now, RumbleFeel::Off, false), Some((0, 0)));
        assert_eq!(motors.due(now, RumbleFeel::Off, false), None);
    }

    #[test]
    fn the_button_that_closed_the_control_center_never_reaches_the_game() {
        let mut pads = Pads::default();
        pads.pads.insert(2, test_pad(2, 0, 0));
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        // B closes the menu on its press; the stick moves before B comes up.
        pads.observe_button(2, pad::B, true);
        pads.forget_buttons();
        pads.axis(&mut queue, 2, pad::AXIS_LEFTX, 20_000);
        pads.button(&mut queue, 2, pad::B, false);
        let reports = drain_controller_reports(&mut queue);
        assert!(!reports.is_empty());
        assert!(
            reports.iter().all(|&(_, _, buttons)| buttons == 0),
            "{reports:?}"
        );

        // The next press is the game's again.
        pads.button(&mut queue, 2, pad::B, true);
        let reports = drain_controller_reports(&mut queue);
        assert_eq!(reports.last().map(|r| r.2), Some(button::B as u16));
    }

    #[test]
    fn start_back_and_both_shoulders_open_the_control_center_unless_they_leave() {
        use nightjar_desktop_config::config::GamepadQuitCombo;
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        let four = [pad::LEFTSHOULDER, pad::RIGHTSHOULDER, pad::START, pad::BACK];
        let mut hold = |quit: GamepadQuitCombo, back_opens_menu: bool, buttons: [u8; 4]| {
            let mut pads = Pads::default();
            pads.configure(&Settings {
                gamepad_quit_combo: quit,
                back_opens_menu,
                ..Settings::default()
            });
            pads.pads.insert(1, test_pad(1, 0, 0));
            buttons.map(|b| pads.button(&mut queue, 1, b, true))
        };
        let last = [four[0], four[1], four[3], four[2]];
        assert_eq!(
            Settings::default().gamepad_quit_combo,
            GamepadQuitCombo::Off
        );
        for back_opens in [false, true] {
            for order in [four, last] {
                let by_default = hold(GamepadQuitCombo::Off, back_opens, order);
                assert!(
                    matches!(by_default, [None, None, None, Some(Action::Menu)]),
                    "{order:?}, Back opens it: {back_opens}"
                );
                let chosen = hold(GamepadQuitCombo::StartSelectLbRb, back_opens, order);
                assert!(
                    matches!(chosen, [None, None, None, Some(Action::Quit)]),
                    "{order:?}, Back opens it: {back_opens}"
                );
            }
        }
    }

    /// The Control Center opens in the middle of a turn: the sensor's events stop there, and the
    /// game would go on turning with the last one. The zero that ends it must not be lost.
    #[test]
    fn the_control_center_ends_a_turn_of_the_gyro() {
        let mut pads = Pads {
            motion: true,
            ..Default::default()
        };
        let mut turning = test_pad(1, 0, 0);
        turning.controller.gyro = true;
        pads.pads.insert(1, turning);
        let mut without = test_pad(2, 1, 0);
        without.sent_as = 1;
        pads.pads.insert(2, without);
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        let _ = queue.send_controller_motion(0, motion_type::GYRO, 0.0, 90.0, 0.0);
        let mut out = Vec::new();
        queue.drain(Instant::now(), false, &mut out);
        out.clear();

        pads.release(&mut queue);
        queue.drain(Instant::now(), false, &mut out);
        let zero = queue_zero_gyro(0);
        let turns: Vec<_> = out
            .iter()
            .filter(|packet| packet.data[4..8] == zero[4..8])
            .collect();
        assert_eq!(turns.len(), 1, "only the controller with a gyro");
        assert_eq!(turns[0].data, zero);
        assert_eq!(
            turns[0].delivery,
            nightjar_core::control::Delivery::Reliable
        );
    }

    /// The packet of a gyro at rest.
    fn queue_zero_gyro(number: u8) -> Vec<u8> {
        nightjar_core::input::packets::InputEvent::ControllerMotion {
            number,
            motion_type: motion_type::GYRO,
            x: 0.0,
            y: 0.0,
            z: 0.0,
        }
        .encode(true)
    }

    #[test]
    fn a_stream_starts_with_the_chosen_gyro_button() {
        let motion_sent = |gyro_button| {
            let mut pads = Pads::default();
            pads.configure(&Settings {
                gyro_button,
                ..Settings::default()
            });
            let mut queue = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                feature_flags: 0x03,
                ..Default::default()
            });
            pads.announce_all(&mut queue);
            // What every stream starts with.
            let mut out = Vec::new();
            queue.drain(Instant::now(), false, &mut out);
            out.clear();
            let _ = queue.send_controller_motion(0, motion_type::GYRO, 1.0, 2.0, 3.0);
            queue.drain(Instant::now(), false, &mut out);
            !out.is_empty()
        };
        assert!(motion_sent(GyroButton::Always));
        assert!(!motion_sent(GyroButton::HoldL2));
    }

    #[test]
    fn the_chosen_buttons_open_the_control_center_and_only_those() {
        let press = |settings: &Settings, buttons: &[u8]| {
            let mut pads = Pads::default();
            pads.pads.insert(2, test_pad(2, 0, 0));
            pads.configure(settings);
            let mut queue = InputQueue::new(&HostCapabilities::default());
            let mut last = None;
            for &b in buttons {
                last = pads.button(&mut queue, 2, b, true);
            }
            (last, pads.start_back_count())
        };
        let start_back = [pad::START, pad::BACK];
        let shoulders = [pad::LEFTSHOULDER, pad::RIGHTSHOULDER, pad::A, pad::B];
        let chosen = Settings {
            gamepad_menu_combo: GamepadMenuCombo::LbRbAB,
            ..Settings::default()
        };
        assert_eq!(
            press(&Settings::default(), &start_back),
            (Some(Action::Menu), 1)
        );
        assert_eq!(press(&chosen, &start_back), (None, 0));
        assert_eq!(press(&chosen, &shoulders), (Some(Action::Menu), 0));
        let unset = Settings {
            gamepad_menu_combo: GamepadMenuCombo::Unset,
            ..Settings::default()
        };
        assert_eq!(press(&unset, &start_back), (None, 0));
    }

    fn decode_mouse_moves(queue: &mut InputQueue, now: Instant) -> Vec<(i16, i16)> {
        use nightjar_core::input::packets::magic;
        let mut packets = Vec::new();
        queue.drain(now, false, &mut packets);
        packets
            .into_iter()
            .filter_map(|p| {
                let data = p.data;
                let magic = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?);
                if matches!(magic, magic::MOUSE_MOVE_REL | magic::MOUSE_MOVE_REL_LEGACY) {
                    Some((
                        i16::from_be_bytes(data.get(8..10)?.try_into().ok()?),
                        i16::from_be_bytes(data.get(10..12)?.try_into().ok()?),
                    ))
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn controller_mouse_cadence_sensitivity_subpixel_and_dt_match_desktop() {
        let mut pads = Pads::default();
        pads.configure(&Settings {
            mouse_emulation_sensitivity: 150,
            ..Settings::default()
        });
        assert_eq!(pads.mouse_sensitivity, 150);
        pads.configure(&Settings {
            mouse_emulation_sensitivity: 0,
            ..Settings::default()
        });
        assert_eq!(pads.mouse_sensitivity, 100);

        // 250 Hz (4 ms) ticks over 100 ms (25 ticks) preserve desktop/Android's exact total
        // travel across sensitivities (2x the 50 ms base curve).
        for (stick, sensitivity, expected_100ms) in [
            ((0, 0), 100, (0, 0)),
            ((16_383, 0), 100, (16, 0)),
            ((32_766, -32_766), 100, (256, 256)),
            ((32_766, -32_766), 50, (128, 128)),
            ((32_766, -32_766), 200, (512, 512)),
            ((32_766, -32_766), 0, (256, 256)),
        ] {
            let mut mouse = Mouse {
                active: true,
                ..Default::default()
            };
            let mut queue = InputQueue::new(&HostCapabilities::default());
            let base = Instant::now();
            let mut sum = (0i32, 0i32);
            for i in 0..25u64 {
                let t = base + Duration::from_millis(i * 4);
                mouse.tick(
                    Report {
                        ls: stick,
                        ..Default::default()
                    },
                    AnalogScrolling::Right,
                    false,
                    sensitivity,
                    t,
                    &mut queue,
                );
                for (dx, dy) in decode_mouse_moves(&mut queue, t + Duration::from_millis(2)) {
                    sum.0 += i32::from(dx);
                    sum.1 += i32::from(dy);
                }
            }
            assert_eq!(
                sum, expected_100ms,
                "stick={stick:?} sensitivity={sensitivity}"
            );
        }

        // Gentle stick deflection accumulates sub-pixel remainders instead of stalling at 0.
        let mut slow = Mouse {
            active: true,
            ..Default::default()
        };
        let mut slow_q = InputQueue::new(&HostCapabilities::default());
        let base = Instant::now();
        let mut slow_total = 0i32;
        for i in 0..50u64 {
            let t = base + Duration::from_millis(i * 4);
            slow.tick(
                Report {
                    ls: (7_000, 0),
                    ..Default::default()
                },
                AnalogScrolling::Right,
                false,
                100,
                t,
                &mut slow_q,
            );
            for (dx, _) in decode_mouse_moves(&mut slow_q, t + Duration::from_millis(2)) {
                slow_total += i32::from(dx);
            }
        }
        assert!(
            slow_total > 0,
            "sub-pixel accumulation must emit movement on gentle deflection"
        );

        // 250 Hz cadence skips 3 ms, fires at 4 ms, and reports exact `next_tick_in`.
        let mut mouse = Mouse {
            active: true,
            ..Default::default()
        };
        let mut queue = InputQueue::new(&HostCapabilities::default());
        let now = Instant::now();
        assert_eq!(mouse.next_tick_in(now), Some(Duration::ZERO));
        mouse.tick(
            Report {
                ls: (32_766, 0),
                ..Default::default()
            },
            AnalogScrolling::Right,
            false,
            100,
            now,
            &mut queue,
        );
        assert_eq!(
            mouse.next_tick_in(now + Duration::from_millis(1)),
            Some(Duration::from_millis(3))
        );
        assert_eq!(
            mouse.next_tick_in(now + Duration::from_millis(4)),
            Some(Duration::ZERO)
        );
        let first = decode_mouse_moves(&mut queue, now + Duration::from_millis(2));
        assert_eq!(first.len(), 1);
        mouse.tick(
            Report {
                ls: (32_766, 0),
                ..Default::default()
            },
            AnalogScrolling::Right,
            false,
            100,
            now + Duration::from_millis(3),
            &mut queue,
        );
        assert!(
            decode_mouse_moves(&mut queue, now + Duration::from_millis(3)).is_empty(),
            "must not fire before 4 ms period"
        );
        let after_4 = now + Duration::from_millis(4);
        mouse.tick(
            Report {
                ls: (32_766, 0),
                ..Default::default()
            },
            AnalogScrolling::Right,
            false,
            100,
            after_4,
            &mut queue,
        );
        assert!(
            !decode_mouse_moves(&mut queue, after_4 + Duration::from_millis(2)).is_empty(),
            "must fire once 4 ms period elapses"
        );

        // Late ticks (e.g. 8 ms) apply dt compensation so travel speed stays constant.
        let mut dt_mouse = Mouse {
            active: true,
            ..Default::default()
        };
        let mut dt_q = InputQueue::new(&HostCapabilities::default());
        dt_mouse.tick(
            Report {
                ls: (32_766, 0),
                ..Default::default()
            },
            AnalogScrolling::Right,
            false,
            100,
            now,
            &mut dt_q,
        );
        let initial = decode_mouse_moves(&mut dt_q, now + Duration::from_millis(2));
        dt_mouse.tick(
            Report {
                ls: (32_766, 0),
                ..Default::default()
            },
            AnalogScrolling::Right,
            false,
            100,
            now + Duration::from_millis(8),
            &mut dt_q,
        );
        let doubled = decode_mouse_moves(&mut dt_q, now + Duration::from_millis(10));
        assert!((i32::from(doubled[0].0) - i32::from(initial[0].0) * 2).abs() <= 1);

        // A -0.5 remainder on a stationary axis must not oscillate -1/+1 on subsequent zero deltas.
        let mut accum = DeltaAccumulator { remainder: -0.5 };
        for _ in 0..8 {
            assert_eq!(accum.scale(0.0, 1.0), 0);
        }
        assert_eq!(accum.scale(0.5, 1.0), 0);

        // Release resets `last_tick` and accumulators so re-entering starts cleanly.
        mouse.move_accum_x.remainder = 0.4;
        mouse.release();
        assert_eq!(
            mouse.next_tick_in(now + Duration::from_secs(1)),
            Some(Duration::ZERO)
        );
        assert_eq!(mouse.move_accum_x.remainder, 0.0);
    }

    #[test]
    fn centered_sticks_sleep_and_resume_without_catching_up_idle_time() {
        let mut pads = Pads::default();
        let mut pad = test_pad(1, 0, 0);
        pad.mouse.active = true;
        pads.pads.insert(1, pad);
        let mut queue = InputQueue::new(&HostCapabilities::default());
        let now = Instant::now();
        for t in [now, now + Duration::from_secs(2)] {
            assert_eq!(pads.mouse_next_tick_in(t), None);
            pads.pads.get_mut(&1).unwrap().report.ls = (32_766, 0);
            assert_eq!(pads.mouse_next_tick_in(t), Some(Duration::ZERO));
            pads.mouse_tick(&mut queue, t);
            assert_eq!(
                decode_mouse_moves(&mut queue, t + Duration::from_millis(2)),
                [(5, 0)]
            );
            pads.axis(&mut queue, 1, pad::AXIS_LEFTX, 0);
        }
    }

    #[test]
    fn pads_mouse_next_tick_in_tracks_earliest_active_pad_and_respects_controllers_off() {
        let mut pads = Pads::default();
        let now = Instant::now();
        assert_eq!(pads.mouse_next_tick_in(now), None);

        let mut p1 = test_pad(1, 0, 0);
        p1.mouse.active = true;
        p1.report.ls = (16_383, 0);
        p1.mouse.last_tick = Some(now - Duration::from_millis(1)); // 3 ms left
        let mut p2 = test_pad(2, 1, 0);
        p2.mouse.active = true;
        p2.report.rs = (0, 16_383);
        p2.mouse.last_tick = Some(now - Duration::from_millis(3)); // 1 ms left
        pads.pads.insert(1, p1);
        pads.pads.insert(2, p2);
        assert_eq!(pads.mouse_next_tick_in(now), Some(Duration::from_millis(1)));

        pads.configure(&Settings {
            controllers: false,
            ..Settings::default()
        });
        assert_eq!(pads.mouse_next_tick_in(now), None);
    }

    #[test]
    fn controller_mouse_precision_steps_and_analog_scrolling_modes() {
        use nightjar_core::input::packets::magic;

        fn drain_scrolls(queue: &mut InputQueue, now: Instant) -> (Vec<i16>, Vec<i16>) {
            let mut packets = Vec::new();
            queue.drain(now, false, &mut packets);
            let mut v = Vec::new();
            let mut h = Vec::new();
            for p in packets {
                let Some(m) = p.data.get(4..8).and_then(|b| b.try_into().ok()) else {
                    continue;
                };
                let Some(delta) = p.data.get(8..10).and_then(|b| b.try_into().ok()) else {
                    continue;
                };
                match u32::from_le_bytes(m) {
                    magic::SCROLL => v.push(i16::from_be_bytes(delta)),
                    magic::HSCROLL => h.push(i16::from_be_bytes(delta)),
                    _ => {}
                }
            }
            (v, h)
        }

        // Precision mode cycles 2..128..1 on Y and applies fixed-step movement while X is held.
        let mut mouse = Mouse {
            active: true,
            ..Default::default()
        };
        let mut queue = InputQueue::new(&HostCapabilities::default());
        let base = Instant::now();
        for expected in [2, 4, 8, 16, 32, 64, 128, 1, 2] {
            mouse.update(
                Report {
                    buttons: button::Y,
                    ..Default::default()
                },
                true,
                true,
                base,
                &mut queue,
            );
            assert_eq!(mouse.step, expected);
            mouse.update(Report::default(), true, true, base, &mut queue);
        }
        // Step is now 2; press Y twice to reach step = 8, then hold X for 25 ticks (100 ms = 2 * 8 = 16 px).
        for _ in 0..2 {
            mouse.update(
                Report {
                    buttons: button::Y,
                    ..Default::default()
                },
                true,
                true,
                base,
                &mut queue,
            );
            mouse.update(Report::default(), true, true, base, &mut queue);
        }
        assert_eq!(mouse.step, 8);
        mouse.update(
            Report {
                buttons: button::X,
                ..Default::default()
            },
            true,
            true,
            base,
            &mut queue,
        );
        let mut fixed_sum = (0i32, 0i32);
        for i in 0..25u64 {
            let t = base + Duration::from_millis(i * 4);
            mouse.tick(
                Report {
                    buttons: button::X,
                    ls: (32_766, -32_766),
                    ..Default::default()
                },
                AnalogScrolling::Right,
                true,
                100,
                t,
                &mut queue,
            );
            for (dx, dy) in decode_mouse_moves(&mut queue, t + Duration::from_millis(2)) {
                fixed_sum.0 += i32::from(dx);
                fixed_sum.1 += i32::from(dy);
            }
        }
        assert_eq!(fixed_sum, (16, 16));

        // AnalogScrolling::Right scrolls with right stick; Left scrolls with left stick;
        // Off moves the pointer with both sticks and emits no scroll.
        for (mode, ls, rs, expect_move, expect_scroll) in [
            (
                AnalogScrolling::Right,
                (0, 0),
                (32_766, 32_766),
                false,
                true,
            ),
            (AnalogScrolling::Left, (32_766, 32_766), (0, 0), false, true),
            (AnalogScrolling::Off, (0, 0), (32_766, 0), true, false),
        ] {
            let mut m = Mouse {
                active: true,
                ..Default::default()
            };
            let mut q = InputQueue::new(&HostCapabilities {
                feature_flags: 1,
                app_version: [7, 1, 431, -1],
                ..Default::default()
            });
            let mut moved = false;
            let mut scrolled_v = false;
            let mut scrolled_h = false;
            for i in 0..10u64 {
                let t = base + Duration::from_millis(i * 4);
                m.tick(
                    Report {
                        ls,
                        rs,
                        ..Default::default()
                    },
                    mode,
                    false,
                    100,
                    t,
                    &mut q,
                );
                let mut packets = Vec::new();
                q.drain(t + Duration::from_millis(2), false, &mut packets);
                for p in packets {
                    let Some(mg) = p.data.get(4..8).and_then(|b| b.try_into().ok()) else {
                        continue;
                    };
                    match u32::from_le_bytes(mg) {
                        magic::MOUSE_MOVE_REL | magic::MOUSE_MOVE_REL_LEGACY => moved = true,
                        magic::SCROLL => scrolled_v = true,
                        magic::HSCROLL => scrolled_h = true,
                        _ => {}
                    }
                }
            }
            assert_eq!(moved, expect_move, "mode={mode:?}");
            assert_eq!(scrolled_v && scrolled_h, expect_scroll, "mode={mode:?}");
            let (v, h) = drain_scrolls(&mut q, base + Duration::from_secs(1));
            assert!(v.is_empty() && h.is_empty());
        }
    }

    fn right_clicks(queue: &mut InputQueue) -> Vec<bool> {
        use nightjar_core::input::packets::magic;
        let mut packets = Vec::new();
        queue.drain(Instant::now(), false, &mut packets);
        packets
            .into_iter()
            .filter(|p| p.data.len() == 9 && p.data[8] == mouse_button::RIGHT)
            .map(
                |p| match u32::from_le_bytes(p.data[4..8].try_into().unwrap()) {
                    magic::MOUSE_BUTTON_DOWN => true,
                    magic::MOUSE_BUTTON_UP => false,
                    other => panic!("unexpected button packet {other}"),
                },
            )
            .collect()
    }

    #[test]
    fn unplugging_a_controller_keeps_another_controllers_drag() {
        let mut pads = Pads::default();
        let mut queue = InputQueue::new(&HostCapabilities::default());
        for id in [1, 2] {
            let mut pad = test_pad(id, (id - 1) as u8, 0);
            pad.mouse.active = true;
            pads.pads.insert(id, pad);
            pads.button(&mut queue, id, pad::B, true);
        }
        assert_eq!(right_clicks(&mut queue), [true]);
        pads.release_mouse(&mut queue, 1);
        assert!(right_clicks(&mut queue).is_empty());
        pads.mouse_off(&mut queue);
        assert_eq!(right_clicks(&mut queue), [false]);
        pads.release(&mut queue);
        assert!(right_clicks(&mut queue).is_empty());
    }

    #[test]
    fn cancelling_all_mouse_sources_releases_once_and_ignores_late_releases() {
        use crate::input::ButtonSource::{Mouse, Remote};
        let mut pads = Pads::default();
        pads.pads.insert(1, test_pad(1, 0, 0));
        pads.touchpad_as_mouse = true;
        let mut queue = InputQueue::new(&HostCapabilities::default());
        assert!(pads.toggle_mouse(&mut queue));
        let touch = &mut pads.pads.get_mut(&1).unwrap().touchpad;
        for finger in 0..2 {
            touch.touch(
                sdl::CONTROLLERTOUCHPADDOWN,
                (0, finger),
                0.5,
                0.5,
                &mut queue,
            );
        }
        for source in [Mouse, Remote] {
            if source.changed(&mut pads.held_mouse_buttons, mouse_button::RIGHT, true) {
                queue.send_mouse_button(mouse_button::RIGHT, true).unwrap();
            }
        }
        for click in [pad::B, pad::TOUCHPAD] {
            pads.button(&mut queue, 1, click, true);
        }
        assert_eq!(right_clicks(&mut queue), [true]);
        pads.release(&mut queue);
        assert!(pads.held_mouse_buttons.is_empty());
        assert_eq!(right_clicks(&mut queue), [false]);

        for click in [pad::TOUCHPAD, pad::B] {
            pads.button(&mut queue, 1, click, false);
        }
        for source in [Remote, Mouse] {
            assert!(!source.changed(&mut pads.held_mouse_buttons, mouse_button::RIGHT, false));
        }
        pads.release(&mut queue);
        assert!(right_clicks(&mut queue).is_empty());
    }

    #[test]
    fn a_remote_drag_and_a_controller_click_share_one_right_button() {
        use crate::input::ButtonSource;
        let right = mouse_button::RIGHT;
        for click in [pad::B, pad::TOUCHPAD] {
            for remote_first in [false, true] {
                let mut pads = Pads::default();
                pads.pads.insert(1, test_pad(1, 0, 0));
                pads.touchpad_as_mouse = true;
                let mut queue = InputQueue::new(&HostCapabilities::default());
                assert!(pads.toggle_mouse(&mut queue));
                let touch = &mut pads.pads.get_mut(&1).unwrap().touchpad;
                for finger in 0..2 {
                    touch.touch(
                        sdl::CONTROLLERTOUCHPADDOWN,
                        (0, finger),
                        0.5,
                        0.5,
                        &mut queue,
                    );
                }
                let remote = |pads: &mut Pads, queue: &mut InputQueue, down| {
                    if ButtonSource::Remote.changed(&mut pads.held_mouse_buttons, right, down) {
                        queue.send_mouse_button(right, down).unwrap();
                    }
                };
                remote(&mut pads, &mut queue, true);
                pads.button(&mut queue, 1, click, true);
                assert_eq!(right_clicks(&mut queue), [true]);
                if remote_first {
                    remote(&mut pads, &mut queue, false);
                } else {
                    pads.button(&mut queue, 1, click, false);
                }
                assert!(right_clicks(&mut queue).is_empty());
                if remote_first {
                    pads.button(&mut queue, 1, click, false);
                } else {
                    remote(&mut pads, &mut queue, false);
                }
                assert_eq!(right_clicks(&mut queue), [false]);
            }
        }
    }

    #[test]
    fn controllers_off_keeps_the_controller_mouse_and_the_touchpad_here() {
        let play = |controllers: bool| {
            let mut pads = Pads::default();
            pads.pads.insert(1, test_pad(1, 0, 0));
            pads.configure(&Settings {
                controllers,
                controller_mouse: true,
                gamepad_touchpad_as_mouse: true,
                ..Settings::default()
            });
            let mut queue = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                feature_flags: 0x03,
                ..Default::default()
            });
            pads.announce_all(&mut queue);
            let mut out = Vec::new();
            queue.drain(Instant::now(), false, &mut out);
            out.clear();
            // Start held for the controller mouse, then its buttons, a stick and the touchpad.
            pads.button(&mut queue, 1, pad::START, true);
            let held = Instant::now() - MOUSE_HOLD;
            pads.pads.get_mut(&1).unwrap().mouse.start = Some(held);
            let action = pads.button(&mut queue, 1, pad::START, false);
            pads.button(&mut queue, 1, pad::A, true);
            pads.axis(&mut queue, 1, pad::AXIS_LEFTX, 32_000);
            pads.mouse_tick(&mut queue, Instant::now());
            pads.button(&mut queue, 1, pad::A, false);
            for kind in [sdl::CONTROLLERTOUCHPADDOWN, sdl::CONTROLLERTOUCHPADMOTION] {
                let x = if kind == sdl::CONTROLLERTOUCHPADDOWN {
                    0.2
                } else {
                    0.8
                };
                pads.touchpad(&mut queue, &sdl::Event::of_touchpad(kind, 1, x, 0.5));
            }
            pads.button(&mut queue, 1, pad::TOUCHPAD, true);
            pads.button(&mut queue, 1, pad::TOUCHPAD, false);
            let switched = action.is_some() || pads.mouse_active();
            let toggled = pads.toggle_mouse(&mut queue) || pads.mouse_active();
            queue.drain(Instant::now(), false, &mut out);
            (switched, toggled, out.len())
        };
        assert_eq!(play(false), (false, false, 0), "nothing reaches the PC");
        let (switched, _, packets) = play(true);
        assert!(
            switched && packets > 0,
            "the same hands on a controller that plays"
        );

        // The Control Center is Nightjar's own and opens all the same.
        let mut pads = Pads::default();
        pads.pads.insert(1, test_pad(1, 0, 0));
        pads.configure(&Settings {
            controllers: false,
            ..Settings::default()
        });
        let mut queue = InputQueue::new(&HostCapabilities::default());
        assert_eq!(pads.button(&mut queue, 1, pad::START, true), None);
        assert_eq!(
            pads.button(&mut queue, 1, pad::BACK, true),
            Some(Action::Menu)
        );
    }

    #[test]
    fn a_menu_direction_counts_as_held_until_it_is_let_go() {
        use nav_repeat::Input;
        let mut pads = Pads::default();
        pads.pads.insert(1, test_pad(1, 0, 0));
        assert!(!pads.nav_held(1, Input::Button(pad::DPAD_DOWN)));
        pads.observe_button(1, pad::DPAD_DOWN, true);
        assert!(pads.nav_held(1, Input::Button(pad::DPAD_DOWN)));
        pads.observe_button(1, pad::DPAD_DOWN, false);
        assert!(!pads.nav_held(1, Input::Button(pad::DPAD_DOWN)));

        assert!(pads.stick_nav(1, pad::AXIS_LEFTY, 30_000).is_some());
        assert!(pads.nav_held(1, Input::Axis(pad::AXIS_LEFTY, true)));
        assert!(!pads.nav_held(1, Input::Axis(pad::AXIS_LEFTY, false)));
        assert!(!pads.nav_held(1, Input::Axis(pad::AXIS_LEFTX, true)));
        pads.stick_nav(1, pad::AXIS_LEFTY, 0);
        assert!(!pads.nav_held(1, Input::Axis(pad::AXIS_LEFTY, true)));
        assert!(!pads.nav_held(2, Input::Button(pad::DPAD_DOWN)));
    }

    #[test]
    fn one_player_holds_what_every_controller_holds() {
        // The last state the PC got: buttons, left trigger, left and right stick to the side.
        let state = |queue: &mut InputQueue| {
            let mut out = Vec::new();
            queue.drain(Instant::now(), false, &mut out);
            let data = out
                .into_iter()
                .rfind(|packet| packet.data.len() >= 28)?
                .data;
            let short = |at: usize| i16::from_le_bytes([data[at], data[at + 1]]);
            Some((u32::from(short(16) as u16), data[18], short(20), short(24)))
        };
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        let mut pads = Pads::default();
        pads.configure(&Settings {
            controllers: true,
            multi_controller: false,
            ..Settings::default()
        });
        pads.pads.insert(1, test_pad(1, 0, 0));
        pads.pads.insert(2, test_pad(2, 1, 0));

        pads.button(&mut queue, 1, pad::A, true);
        pads.axis(&mut queue, 1, pad::AXIS_LEFTX, 32_000);
        let (_, _, left, _) = state(&mut queue).unwrap();
        assert!(left > 20_000);
        pads.axis(&mut queue, 2, pad::AXIS_RIGHTX, 32_000);
        pads.axis(&mut queue, 2, pad::AXIS_TRIGGERLEFT, 32_767);
        let (buttons, trigger, still_left, right) = state(&mut queue).unwrap();
        assert_eq!(
            (buttons, trigger, still_left),
            (button::A, 255, left),
            "the other's stick moves"
        );
        assert!(right > 20_000);
        pads.button(&mut queue, 2, pad::B, true);
        assert_eq!(state(&mut queue).unwrap().0, button::A | button::B);
        pads.button(&mut queue, 1, pad::A, false);
        assert_eq!(state(&mut queue).unwrap().0, button::B);

        // A third one comes, then the one with the stick goes.
        pads.pads.insert(3, test_pad(3, 2, 0));
        pads.announce(&mut queue, 3);
        assert_eq!(state(&mut queue), Some((button::B, 255, left, right)));
        pads.pads.remove(&1);
        pads.send_removed(&mut queue, 0);
        assert_eq!(state(&mut queue), Some((button::B, 255, 0, right)));

        // One that turns into the mouse lets go of its own alone.
        pads.button(&mut queue, 3, pad::X, true);
        pads.toggle_mouse(&mut queue);
        assert_eq!(state(&mut queue), Some((button::X, 0, 0, 0)));

        // With a player each, each has only its own.
        pads.mouse_off(&mut queue);
        pads.configure(&Settings {
            controllers: true,
            multi_controller: true,
            ..Settings::default()
        });
        pads.button(&mut queue, 3, pad::Y, true);
        assert_eq!(state(&mut queue), Some((button::X | button::Y, 0, 0, 0)));
    }

    #[test]
    fn one_player_send_removed_clears_stuck_input_and_preserves_remaining_active_pad() {
        let mut pads = Pads {
            controllers: Controllers::OnePlayer,
            ..Default::default()
        };
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });

        // Disconnecting an active pad while another neutral pad remains sends a neutral report on Slot 0.
        pads.pads.insert(2, test_pad(2, 1, 0));
        pads.send_removed(&mut queue, 0);
        assert_eq!(drain_controller_reports(&mut queue), vec![(0, 1, 0)]);

        // If a remaining pad has live buttons held, its report is sent instead of zeroing active input.
        pads.pads.insert(3, test_pad(3, 2, button::B));
        pads.send_removed(&mut queue, 0);
        assert_eq!(
            drain_controller_reports(&mut queue),
            vec![(0, 1, button::B as u16)]
        );

        // Once the last pad is removed, Slot 0 clears with active mask 0.
        pads.pads.clear();
        pads.send_removed(&mut queue, 0);
        assert_eq!(drain_controller_reports(&mut queue), vec![(0, 0, 0)]);
    }

    #[test]
    fn dualsense_speaker_sets_ps_capability_and_playback_only_audio_status() {
        use crate::dualsense::{Backend, DualSensePad, audio::SpeakerEncoder, ls2::SendOutcome};
        use nightjar_desktop_config::dualsense_reports::{
            DUALSENSE_PRODUCT_ID, OPUS_BYTES, OPUS_FRAMES, SONY_VENDOR_ID,
        };
        use rubylight_protocol::ps_speaker_pcm::PS_SPEAKER_CAPABILITY;

        struct StubSvc;
        impl crate::dualsense::BtServiceSend for StubSvc {
            fn send(&mut self, _slot: u8, _address: &str, _report: &[u8]) -> SendOutcome {
                SendOutcome::Sent
            }
        }
        struct StubEnc;
        impl SpeakerEncoder for StubEnc {
            fn encode_480(&mut self, _pcm: &[i16; OPUS_FRAMES * 2]) -> Option<[u8; OPUS_BYTES]> {
                Some([0u8; OPUS_BYTES])
            }
        }

        let ds = DualSensePad::spawn_with_backend(
            0,
            Backend::Bluetooth {
                address: Some("aa:bb:cc:dd:ee:ff".into()),
                service: Some(Box::new(StubSvc)),
                hid: None,
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
                haptics: true,
                encoder: Some(Box::new(StubEnc)),
            },
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ds.has_speaker() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ds.has_speaker());

        let mut pad = test_pad(1, 0, 0);
        pad.controller.kind = pad::TYPE_PS5;
        pad.dualsense = Some(ds);

        let mut pads = Pads::default();
        pads.pads.insert(1, pad);

        // PS5 arrival includes PS_SPEAKER_CAPABILITY, haptics::CAPABILITY, and PLAYBACK (1)
        // only — never headphones (4) or mic (2).
        let caps_ps = pads.capabilities(pads.pads.get(&1).unwrap());
        assert_ne!(caps_ps & PS_SPEAKER_CAPABILITY, 0);
        assert_ne!(caps_ps & nightjar_core::control::haptics::CAPABILITY, 0);
        let status_ps = pads.controller_audio_status();
        assert_eq!(status_ps[0], 1);
        assert!(status_ps[1..].iter().all(|&f| f == 0));

        // Emulating Xbox must advertise neither PS_SPEAKER_CAPABILITY nor ControllerAudioStatus.
        pads.pads.get_mut(&1).unwrap().connect_as = CTYPE_XBOX;
        assert_eq!(
            pads.capabilities(pads.pads.get(&1).unwrap()) & PS_SPEAKER_CAPABILITY,
            0
        );
        assert_eq!(pads.controller_audio_status()[0], 0);

        // Restoring PlayStation arrival restores PLAYBACK (1), and Controllers Off clears it.
        pads.pads.get_mut(&1).unwrap().connect_as = CTYPE_PS;
        assert_eq!(pads.controller_audio_status()[0], 1);
        pads.controllers = Controllers::Off;
        assert_eq!(pads.controller_audio_status()[0], 0);

        if let Some(ds) = pads.pads.remove(&1).and_then(|mut p| p.dualsense.take()) {
            ds.close_and_join(false);
        }
    }

    #[test]
    fn button_combos_empty_creates_no_gate_and_nonempty_holds_guide_and_wakes_loop() {
        use nightjar_policy::controller::pad_combo::{PadCombos, Reserved, Target};
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });

        let last_btn =
            |q: &mut InputQueue| drain_controller_reports(q).last().map(|r| u32::from(r.2));

        // Empty list: zero gate, no timer deadline.
        let mut pads = Pads::default();
        pads.configure(&Settings::default());
        pads.pads.insert(1, test_pad(1, 0, 0));
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, true);
        assert!(pads.pads[&1].combo_gate.is_none());
        assert_eq!(pads.combo_due_in(Instant::now()), None);
        assert_eq!(last_btn(&mut queue), Some(button::LB));

        // Configure LB + RB -> Guide: first button arms combo_due_in (<= 80 ms), second injects Guide.
        let mut saved = PadCombos::default();
        saved
            .add(button::LB | button::RB, Target::GUIDE, Reserved::default())
            .unwrap();
        let cfg = Settings {
            controller_button_combos: saved.encode(),
            ..Settings::default()
        };
        pads.configure(&cfg);
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, false);
        last_btn(&mut queue);

        pads.button(&mut queue, 1, pad::LEFTSHOULDER, true);
        assert_eq!(last_btn(&mut queue), Some(0));
        let due = pads
            .combo_due_in(Instant::now())
            .expect("combo timer armed");
        assert!(due <= Duration::from_millis(80));

        // Solo hold expires on guide_tick after 80 ms, passing LB through.
        let after = Instant::now() + Duration::from_millis(90);
        pads.guide_tick(&mut queue, after);
        assert_eq!(last_btn(&mut queue), Some(button::LB));
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, false);
        last_btn(&mut queue);

        // LB + RB held together injects Guide without leaking LB or RB.
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, true);
        pads.button(&mut queue, 1, pad::RIGHTSHOULDER, true);
        assert_eq!(last_btn(&mut queue), Some(button::SPECIAL));
        // Lifting first button lifts Guide while keeping the second hidden.
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, false);
        assert_eq!(last_btn(&mut queue), Some(0));
        pads.button(&mut queue, 1, pad::RIGHTSHOULDER, false);
        last_btn(&mut queue);

        // Trigger pull flushes pending LB before trigger report.
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, true);
        last_btn(&mut queue);
        pads.axis(&mut queue, 1, pad::AXIS_TRIGGERRIGHT, 24_000);
        assert_eq!(last_btn(&mut queue), Some(button::LB));
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, false);
        pads.axis(&mut queue, 1, pad::AXIS_TRIGGERRIGHT, 0);
        last_btn(&mut queue);

        // S3: Start-hold mouse toggle while LB+RB->A is active releases target without stray click.
        let mut saved_a = PadCombos::default();
        saved_a
            .add(
                button::LB | button::RB,
                Target::Button(nightjar_policy::controller::pad_combo::ComboButton::A),
                Reserved::default(),
            )
            .unwrap();
        let cfg_m = Settings {
            controller_mouse: true,
            controller_button_combos: saved_a.encode(),
            ..Default::default()
        };
        pads.configure(&cfg_m);
        pads.button(&mut queue, 1, pad::LEFTSHOULDER, true);
        pads.button(&mut queue, 1, pad::RIGHTSHOULDER, true);
        assert_eq!(last_btn(&mut queue), Some(button::A));
        pads.button(&mut queue, 1, pad::START, true);
        pads.pads.get_mut(&1).unwrap().mouse.start =
            Some(Instant::now() - Duration::from_millis(800));
        drain_controller_reports(&mut queue);
        let toggled = pads.button(&mut queue, 1, pad::START, false);
        assert_eq!(toggled, Some(Action::Mouse(true)));
        let mut pkts = Vec::new();
        queue.drain(Instant::now(), false, &mut pkts);
        let left_clicks = pkts
            .iter()
            .filter(|p| {
                p.data.len() >= 8
                    && u32::from_le_bytes(p.data[4..8].try_into().unwrap()) == 0x0000_0008
            })
            .count();
        assert_eq!(
            left_clicks, 0,
            "webOS mouse toggle must not send stray A click"
        );
    }

    #[test]
    fn button_combos_empty_sends_exact_same_bytes_as_unconfigured() {
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        };
        let run = |cfg: Settings| {
            let mut q = InputQueue::new(&caps);
            let mut pads = Pads::default();
            pads.configure(&cfg);
            pads.pads.insert(1, test_pad(1, 0, 0));
            for (btn, down) in [
                (pad::LEFTSHOULDER, true),
                (pad::RIGHTSHOULDER, true),
                (pad::LEFTSHOULDER, false),
                (pad::A, true),
                (pad::A, false),
                (pad::RIGHTSHOULDER, false),
            ] {
                pads.button(&mut q, 1, btn, down);
            }
            assert!(pads.pads[&1].combo_gate.is_none());
            let mut pkts = Vec::new();
            q.drain(Instant::now(), false, &mut pkts);
            pkts.into_iter().map(|p| p.data).collect::<Vec<_>>()
        };
        let baseline = run(Settings::default());
        let explicit_empty = Settings {
            controller_button_combos: String::new(),
            ..Settings::default()
        };
        assert_eq!(run(explicit_empty), baseline);
    }
}
