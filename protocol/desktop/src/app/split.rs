//! Split screen (`docs/split-screen.md`, `nightjar_policy::split_screen`): two streams from two
//! different PCs in one window, each in its half, with the controllers, and the keyboard and
//! mouse together, placed on a side each.
//!
//! The app keeps one stream in `App::streaming`, the side the keyboard and mouse play on (or
//! whose Control Center page is open), and the other side's here. The stream in
//! `App::streaming` runs the app's whole frame (`stream_frame`) and presents; the other is pumped
//! beside it, and draws into its half of the same frame (`stream::split`). Each side has its own
//! controllers (`App::pads` and [`SplitScreen::other_pads`]), so each PC numbers its own players,
//! and its rumble reaches its own controllers. A controller moves between the sides as if it were
//! unplugged from one and plugged into the other.
//!
//! The sides start one after the other through the launcher's start, the one up first waiting
//! meanwhile; a side that reconnects does the same. When a side ends for good, the other
//! reconnects at the whole screen's size and bitrate and plays alone.
//!
//! One Control Center serves both sides: it shows `App::streaming`'s side, and its switch changes
//! which side that is without closing it. The side that opened it drives it throughout
//! ([`SplitScreen::panel`]): its controllers, and the keyboard and mouse, stay on the Control
//! Center after a switch, while the side shown plays on with its own controllers.

mod aftermath;

use super::*;
use aftermath::{End, Event, Next, Sides, Size, State};
use nightjar_policy::split_screen::{self as policy, Assignments, Input, Side};
use stream::split::Shape;

use nightjar_desktop_ui::ui::split_screen::{Answer, QuestionView};
pub(crate) use nightjar_desktop_ui::ui::split_screen::{SideSetup, SplitSetup};

/// What a starting side's PC asks before the side's game can start, while the other side plays.
struct Question {
    view: QuestionView,
    /// The app Nightjar quits first; None where the PC closes it for the launch once confirmed
    /// (`App::pending_replace`).
    quits: Option<(i32, hosts::QuitTarget)>,
}

/// Split screen while it runs.
pub(crate) struct SplitScreen {
    pub setup: SplitSetup,
    /// The whole screen's width and height: split screen's resolution, or the screen's own.
    pub full: (u32, u32),
    /// Each side's whole-screen bitrate, which its share is taken from: the one chosen, or what a
    /// stream of the whole screen starts at with that side's frame rate and codec. Kept from its
    /// start (`apply_split_side`).
    totals: std::cell::Cell<[u32; 2]>,
    /// The window's mode before two sides shared it (`stream::split::shared_window_mode`): the
    /// side left alone goes back to it.
    window_mode: std::cell::Cell<config::WindowMode>,
    pub assignments: Assignments,
    /// The side `App::streaming` streams and `App::pads` plays.
    pub current: Side,
    /// The other side's stream, once it plays.
    other: Option<(Streaming, TimerResolution)>,
    /// The other side's controllers.
    other_pads: Gamepads,
    /// The side being started (or reconnected): its start takes this side's settings, and the
    /// other side waits meanwhile.
    pub starting: Option<Side>,
    /// The screen selector is up (`ui::split_screen::selector`).
    pub selector: bool,
    /// Both sides have played: a side that reconnects does not open the selector again.
    introduced: bool,
    /// The keyboard and mouse were in the game of the side that plays on as the other's stream
    /// ended to reconnect: they stay there ([`App::split_after_end`]).
    keeps_capture: bool,
    /// Split screen began beside a stream, which plays on as it was until both sides play.
    beside: bool,
    /// What that stream had before it was cut to its half: alone again, it has that again.
    as_it_was: Option<Shape>,
    /// Split screen ends with the stream that is ending (`App::end_stream`).
    pub ends: bool,
    /// A side's stream ended while the other still connected.
    ended: Option<EndedWhileStarting>,
    /// The side whose controllers drive the open Control Center, whichever side it shows. None
    /// while it is closed.
    panel: Option<Side>,
    /// Each controller's last stick direction on the selector (-1, 0, 1), so a held stick moves
    /// it once.
    stick: std::collections::HashMap<u32, i32>,
    /// The starting side's question, until it is answered.
    question: Option<Question>,
}

/// How a side's stream ended while the other one still connected, one start at a time.
enum EndedWhileStarting {
    /// It reconnects with this plan once the other's start has ended.
    Reconnects(Box<LaunchPlan>),
    /// It is gone: the other takes the whole screen once it plays.
    Gone,
}

impl SplitScreen {
    pub(super) fn finish_client_commands(&self) {
        if let Some(other) = self.other() {
            other.plan.client_commands.end();
        }
        if let Some(EndedWhileStarting::Reconnects(plan)) = &self.ended {
            plan.client_commands.end();
        }
    }

    /// The other side's controllers, as Nightjar goes: nothing else tells them to be still.
    pub(super) fn stop_rumble(&self) {
        self.other_pads.stop_rumble();
    }

    fn side(&self, side: Side) -> &SideSetup {
        &self.setup.sides[side.index()]
    }

    /// Whether the side stepping aside for `returning` had the keyboard only while that one was
    /// away: it goes back now, with its releases.
    fn keyboard_goes_back(&self, returning: Side) -> bool {
        self.assignments.keyboard_mouse() == returning
    }

    fn park_pads(&mut self, pads: &mut Gamepads, returning: Side) {
        std::mem::swap(pads, &mut self.other_pads);
        self.current = returning;
    }

    /// A side's stream size.
    pub(crate) fn side_size(&self) -> (u32, u32) {
        policy::side_size(self.full, self.setup.layout)
    }

    /// A side's share of its whole-screen bitrate.
    pub(crate) fn side_kbps(&self, side: Side) -> u32 {
        policy::side_kbps(self.totals.get()[side.index()], self.setup.share)[side.index()]
    }

    /// How the sides stand, for [`aftermath::after`]. `presents`: `App::streaming` plays.
    fn sides(&self, presents: bool) -> Sides {
        let state = |side: Side| {
            if self.starting == Some(side) {
                State::Connects
            } else if (side == self.current && presents)
                || (side != self.current && self.other.is_some())
            {
                State::Plays
            } else {
                match self.ended {
                    Some(EndedWhileStarting::Reconnects(_)) => State::Waits,
                    Some(EndedWhileStarting::Gone) => State::Gone,
                    None => State::NotYet,
                }
            }
        };
        Sides {
            states: Side::BOTH.map(state),
            first_as_it_was: self.beside,
            first_uncut: self.as_it_was.is_none(),
        }
    }

    /// What a side's stream starts with at `size`. None: with what it has.
    fn shape(&self, side: Side, size: Size) -> Option<Shape> {
        let mode = self.window_mode.get();
        match size {
            Size::Half => Some(Shape::new(
                self.side_size(),
                self.side_kbps(side),
                stream::split::shared_window_mode(mode),
            )),
            Size::Whole => {
                let whole = policy::survivor(self.full, 0, self.totals.get()[side.index()]);
                let size = (whole.width, whole.height);
                Some(Shape::new(size, whole.bitrate_kbps, mode))
            }
            Size::AsItWas => self.as_it_was,
        }
    }

    /// The half a side has to reconnect for, if it streams with another size than that (`now`): the
    /// stream split screen began beside, or a side from before the layout changed.
    fn cut_to_half(&mut self, side: Side, now: Shape) -> Option<Shape> {
        if self.beside && side == Side::First {
            self.as_it_was.get_or_insert(now);
        }
        if now.size == self.side_size() {
            return None;
        }
        self.shape(side, Size::Half)
    }

    /// The plan of `side`, which waited for the other's start, to reconnect with at `size`.
    fn take_waiting(&mut self, side: Side, size: Size) -> Option<LaunchPlan> {
        let Some(EndedWhileStarting::Reconnects(mut plan)) = self.ended.take() else {
            return None;
        };
        let shape = match size {
            Size::Half => self.cut_to_half(side, Shape::of_plan(&plan)),
            alone => self.shape(side, alone),
        };
        if let Some(shape) = shape {
            plan.take_shape(shape);
        }
        Some(*plan)
    }

    /// The plan of the side that waits for the other's start to reconnect.
    #[cfg(target_os = "linux")]
    pub(super) fn waiting(&self) -> Option<&LaunchPlan> {
        match &self.ended {
            Some(EndedWhileStarting::Reconnects(plan)) => Some(plan),
            None | Some(EndedWhileStarting::Gone) => None,
        }
    }

    /// The other side's stream, while it plays.
    pub(crate) fn other(&self) -> Option<&Streaming> {
        self.other.as_ref().map(|(s, _)| s)
    }

    pub(crate) fn other_mut(&mut self) -> Option<&mut Streaming> {
        self.other.as_mut().map(|(s, _)| s)
    }

    /// Both sides play.
    pub(crate) fn both_play(&self) -> bool {
        self.other.is_some() && self.starting.is_none()
    }

    pub(super) fn other_with_sdl_pads(&self) -> Option<&Streaming> {
        self.other()
            .filter(|_| self.both_play() && !self.other_pads.pads.is_empty())
    }

    /// The other side's stream and its controllers, once it plays.
    pub(crate) fn other_with_pads(&mut self) -> Option<(&mut Streaming, &mut Gamepads)> {
        let (other, _) = self.other.as_mut()?;
        Some((other, &mut self.other_pads))
    }

    /// A side's game is being started, for the first time or beside the other.
    pub(crate) fn is_starting(&self) -> bool {
        self.starting.is_some()
    }

    /// The other side's controllers, while they drive the Control Center that shows this side.
    fn driving_pads(&self) -> Option<&Gamepads> {
        (self.both_play() && self.panel == Some(self.current.other())).then_some(&self.other_pads)
    }

    pub(super) fn other_controllers(&self) -> &Gamepads {
        &self.other_pads
    }

    /// Whether the other side's player holds a controller as it is.
    pub(crate) fn others_in_hand(&self) -> bool {
        self.other_pads.in_hand()
    }

    /// Whether the other side's controllers hold this one.
    fn other_has_pad(&self, id: SDL_JoystickID) -> bool {
        self.other_pads.pads.iter().any(|p| p.id == id)
    }

    /// The controller an event is about, where that is the other side's: whether both sides play
    /// or one is away, one that comes is the side's with fewer, and one that leaves is no side's
    /// any more, whichever had it. Until both have played, every controller is in the one set.
    fn pad_of_other(&mut self, event: &SDL_Event) -> Option<SDL_JoystickID> {
        let pad = pad_of(event)?;
        let id = u64::from(pad.0);
        // SAFETY: reading the event type.
        match SDL_EventType(unsafe { event.r#type }) {
            SDL_EVENT_GAMEPAD_ADDED => {
                (self.introduced && self.assignments.add_pad(id) != self.current).then_some(pad)
            }
            kind => {
                if kind == SDL_EVENT_GAMEPAD_REMOVED {
                    self.assignments.remove_pad(id);
                }
                self.other_has_pad(pad).then_some(pad)
            }
        }
    }

    /// Where each side draws this frame, for a window of `output` pixels.
    pub(crate) fn rects(&self, output: (i32, i32)) -> [policy::Rect; 2] {
        policy::side_rects(output, self.setup.layout)
    }
}

/// The other side's plan while a split screen side starts (or waits to reconnect): its commands
/// are shared when the starting side's settings resolve to the same layer and text.
pub(super) fn other_side_plan<'a>(
    split: Option<&'a SplitScreen>,
    current: Option<&'a LaunchPlan>,
    other: Option<&'a LaunchPlan>,
) -> Option<&'a LaunchPlan> {
    let split = split?;
    let starting = split.starting?;
    let target = starting.other();
    if split.current == target {
        if let Some(plan) = current {
            return Some(plan);
        }
    } else if let Some(plan) = other {
        return Some(plan);
    }
    match &split.ended {
        Some(EndedWhileStarting::Reconnects(plan)) => Some(plan),
        None | Some(EndedWhileStarting::Gone) => None,
    }
}

#[cfg(target_os = "macos")]
/// A queued event can belong to either side, regardless of which side opened the menu.
pub(super) fn suppresses_puck_event(
    split: Option<&SplitScreen>,
    pads: &Gamepads,
    event: &SDL_Event,
) -> bool {
    pads.suppresses_puck_event(event)
        || split.is_some_and(|s| s.other_pads.suppresses_puck_event(event))
}

/// The controllers that drive the Control Center: the presenting side's (`pads`), or the other
/// side's where that side opened it.
pub(crate) fn menu_pads<'a>(split: Option<&'a SplitScreen>, pads: &'a Gamepads) -> &'a Gamepads {
    split.and_then(SplitScreen::driving_pads).unwrap_or(pads)
}

/// A side can name its own profile in place of the screen and network selection.
pub(crate) fn launch_profile<'a>(
    split: Option<&SplitScreen>,
    host_id: u64,
    profiles: &'a config::Profiles,
    game: Option<&config::GameProfile>,
    network: crate::network::Kind,
) -> Option<&'a config::Profile> {
    let own = split
        .and_then(|split| split.starting.map(|side| split.side(side)))
        .filter(|side| side.host == host_id)
        .and_then(|side| side.profile);
    profiles.for_game(game, own, network)
}

/// Keep the split preview and the stream on the same profile, underneath PC and game settings.
fn side_settings(
    main: &config::Settings,
    profiles: &config::Profiles,
    pc: &config::HostRecord,
    app: Option<(&str, i32, &str)>,
    own: Option<u64>,
    network: crate::network::Kind,
) -> config::Settings {
    let game = app.and_then(|(uuid, id, title)| pc.app_profile(uuid, id, title));
    let base = profiles.for_game(game, own, network).map(|p| p.apply(main));
    let settings = pc.settings(base.as_ref().unwrap_or(main));
    match app.and_then(|(uuid, id, _)| pc.app_settings(uuid, id)) {
        Some(overrides) => overrides.apply(&settings),
        None => settings,
    }
}

/// The controllers a reconnect tells its PC of: `pads`, or the other side's set where that is the
/// side that connects.
pub(crate) fn connecting_pads<'a>(
    split: Option<&'a mut SplitScreen>,
    pads: &'a mut Gamepads,
) -> &'a mut Gamepads {
    split
        .filter(|s| s.introduced && s.starting == Some(s.current.other()))
        .map_or(pads, |s| &mut s.other_pads)
}

/// A gamepad event's controller, for the events that name one.
fn pad_of(event: &SDL_Event) -> Option<SDL_JoystickID> {
    // SAFETY: reading the type, then the device member every joystick and gamepad event begins with.
    unsafe {
        let kind = event.r#type;
        (SDL_EVENT_JOYSTICK_AXIS_MOTION.0..=SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED.0)
            .contains(&kind)
            .then_some(event.gdevice.which)
    }
}

/// The way a stick was just pushed along an axis (-1 or 1): once for each push, however long it is
/// held. `last` keeps the axis' last way.
fn stick_pushed(
    last: &mut std::collections::HashMap<u32, i32>,
    axis: u32,
    value: i16,
) -> Option<i32> {
    let dir = if value < -20_000 {
        -1
    } else if value > 20_000 {
        1
    } else if value.unsigned_abs() < 8_000 {
        0
    } else {
        return None;
    };
    let was = last.insert(axis, dir).unwrap_or(0);
    (dir != 0 && dir != was).then_some(dir)
}

/// Guide explicitly asks to switch sides. A join alone leaves an open panel or selector in place.
fn other_takes_panel(guide: bool, join: bool, taken: bool) -> bool {
    guide || (join && !taken)
}

/// The button that says yes: A, or B's place with "Swap A/B and X/Y" on, as in the launcher.
fn confirm_button(swap: bool) -> SDL_GamepadButton {
    if swap {
        SDL_GAMEPAD_BUTTON_EAST
    } else {
        SDL_GAMEPAD_BUTTON_SOUTH
    }
}

fn device_event(kind: SDL_EventType, which: SDL_JoystickID) -> SDL_Event {
    SDL_Event {
        gdevice: SDL_GamepadDeviceEvent {
            r#type: kind,
            which,
            ..Default::default()
        },
    }
}

/// The events both sides see: the window's and the displays', and the audio devices'. Focus is
/// not among them: the other side follows it each frame (`split_step`) without taking the pointer.
fn for_both(kind: SDL_EventType) -> bool {
    matches!(
        kind,
        SDL_EVENT_WINDOW_RESIZED
            | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
            | SDL_EVENT_WINDOW_EXPOSED
            | SDL_EVENT_WINDOW_MINIMIZED
            | SDL_EVENT_WINDOW_RESTORED
            | SDL_EVENT_WINDOW_HDR_STATE_CHANGED
            | SDL_EVENT_WINDOW_DISPLAY_CHANGED
            | SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED
            | SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED
            | SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED
            | SDL_EVENT_DISPLAY_CONTENT_SCALE_CHANGED
            | SDL_EVENT_DISPLAY_USABLE_BOUNDS_CHANGED
            | SDL_EVENT_DISPLAY_MOVED
            | SDL_EVENT_DISPLAY_ADDED
            | SDL_EVENT_DISPLAY_REMOVED
            | SDL_EVENT_AUDIO_DEVICE_ADDED
            | SDL_EVENT_AUDIO_DEVICE_REMOVED
            | SDL_EVENT_AUDIO_DEVICE_FORMAT_CHANGED
    )
}

/// The PCs the Control Center can add beside the one streamed (`current`), with their games once
/// read.
fn add_hosts(list: &[hosts::Host], current: u64) -> Vec<ui::split_screen::AddHost> {
    list.iter()
        .filter(|h| h.id != current && h.paired())
        .map(|h| ui::split_screen::AddHost {
            id: h.id,
            name: h.record.name.clone(),
            games: match &h.apps {
                Apps::Loaded(apps) => Some(
                    apps.iter()
                        .filter(|a| !a.is_control_action())
                        .map(|a| (a.id, a.name.clone()))
                        .collect(),
                ),
                _ => None,
            },
        })
        .collect()
}

impl App {
    /// Whether a stream holds the renderer: the one playing, or a split screen side waiting while
    /// the other starts, whose pictures are on it too.
    pub(crate) fn stream_holds_renderer(&self) -> bool {
        self.streaming.is_some() || self.split.as_ref().is_some_and(|s| s.other.is_some())
    }

    /// On a stream that is not split: the Control Center's form for adding a second PC, its
    /// PCs' games read while it is open, and its start.
    fn split_add_step(&mut self) {
        let Some((s, _)) = self.streaming.as_ref() else {
            self.overlay.split_add = None;
            return;
        };
        let offered = ui::split_screen::OFFERED
            && s.menu_visible
            && s.facts.role == nightjar_core::http::AppRole::Stream
            && !s.audio_only()
            && !second_screen::this_process();
        if !offered {
            self.overlay.split_add = None;
            return;
        }
        let current = s.host_id;
        // The PCs' answers arrive while the form is open: their games show as they are read. What
        // the launcher asked for before (a quit, a pairing, an invitation) still reaches it.
        let (_, news) = self.hosts.drain_behind_stream(&self.gui.ctx, |_| false);
        let open = self.overlay.split_add.take();
        let stale = news || open.is_none();
        let mut view = open.unwrap_or_default();
        // Nothing was read of the other PCs while this stream played: what the picked one runs now
        // decides whether its game starts, resumes or asks first.
        if let Some(host) = view.host
            && view.asked != Some(host)
        {
            view.asked = Some(host);
            self.hosts.poll_one(host);
        }
        if stale {
            view.hosts = add_hosts(&self.hosts.list, current);
        }
        if let Some(host) = view.host
            && matches!(self.hosts.get(host).map(|h| &h.apps), Some(Apps::NotLoaded))
        {
            self.hosts.load_apps(host);
        }
        // Nothing to add without another paired PC: the Control Center has no page for it then.
        self.overlay.split_add = (!view.hosts.is_empty()).then_some(view);
        if let Some(ui::split_screen::CardAction::Add { host, app, layout }) =
            self.overlay.split_action.take()
            && let Err(why) = self.start_split_beside(host, app, layout)
            && let Some((s, _)) = self.streaming.as_mut()
        {
            s.show_toast(tr(why));
        }
    }

    /// Turns the stream into split screen's first side: the second side starts beside it, and
    /// once both play the first reconnects in its half.
    fn start_split_beside(
        &mut self,
        host: u64,
        app: i32,
        layout: policy::Layout,
    ) -> Result<(), &'static str> {
        let window = self.window;
        let Some((s, _)) = self.streaming.as_mut() else {
            return Err("No stream is playing.");
        };
        policy::check_pair(Some(&s.host_id), Some(&host)).map_err(policy::PairRefusal::en)?;
        // The PIN's screen is the launcher's, which this stream covers.
        if self.launcher.pin.as_ref().is_some_and(|pin| {
            let uuid = self.hosts.get(host).map(|h| h.record.unique_id.as_str());
            pin.locks_stream(&pin_lock::stream_key(uuid.unwrap_or_default(), host))
        }) {
            return Err(strings::en(
                "This PC asks for the PIN first. Start split screen from Home.",
            ));
        }
        if s.menu_visible {
            s.toggle_menu(window, &mut self.pads);
        }
        let first = SideSetup {
            host: s.host_id,
            app: s.app().id,
            profile: None,
            audio_output: s.settings.audio_output_device.clone(),
            microphone: s.settings.mic_input_device.clone(),
        };
        let bitrate_kbps = s.settings.bitrate_kbps;
        let window_mode = s.settings.window_mode;
        let display = stream_display_of(window, s.settings.stream_orientation);
        let full = (display.width, display.height);
        let mut whole = s.settings.clone();
        (whole.width, whole.height) = full;
        whole.native_scale = 100;
        let (_, _, _, total) = stream::stream_mode(&whole, display);
        let setup = SplitSetup {
            layout,
            share: policy::SHARE_EVEN,
            resolution: None,
            bitrate_kbps,
            sides: [
                first,
                SideSetup {
                    host,
                    app,
                    profile: None,
                    audio_output: String::new(),
                    microphone: String::new(),
                },
            ],
        };
        eprintln!(
            "nightjar: split screen {} beside the stream, at {}x{}",
            layout.key(),
            full.0,
            full.1
        );
        let mut assignments = Assignments::new();
        assignments.follow_pads(
            &self
                .pads
                .pads
                .iter()
                .map(|p| u64::from(p.id.0))
                .collect::<Vec<_>>(),
        );
        self.overlay.split_add = None;
        self.split = Some(SplitScreen {
            setup,
            full,
            totals: std::cell::Cell::new([total, 0]),
            window_mode: std::cell::Cell::new(window_mode),
            assignments,
            current: Side::First,
            other: None,
            other_pads: Gamepads::default(),
            starting: None,
            selector: false,
            introduced: false,
            keeps_capture: false,
            beside: true,
            as_it_was: None,
            ends: false,
            ended: None,
            panel: None,
            stick: Default::default(),
            question: None,
        });
        self.start_split_side(Side::Second);
        Ok(())
    }

    /// [`Self::start_split_from`], with a refusal said in the launcher.
    pub(crate) fn start_split_or_say(&mut self, setup: SplitSetup, side: usize) {
        if let Err(why) = self.start_split_from(setup, side) {
            self.launcher
                .message(tr("Split screen could not start"), tr(why).to_owned());
        }
    }

    /// Starts split screen from its setup page: the first side now, the second once the first
    /// plays. Refuses two sides on the same PC.
    pub(crate) fn start_split(&mut self, setup: SplitSetup) -> Result<(), &'static str> {
        self.start_split_from(setup, 0)
    }

    /// [`Self::start_split`] with the PIN given for the PCs of the sides before `asks`. It is asked
    /// for both before either starts: the first side's stream covers the PIN's screen.
    fn start_split_from(&mut self, mut setup: SplitSetup, asks: usize) -> Result<(), &'static str> {
        policy::check_pair(Some(&setup.sides[0].host), Some(&setup.sides[1].host))
            .map_err(policy::PairRefusal::en)?;
        if self.launch_pending() || self.streaming.is_some() {
            return Err("A stream is already starting.");
        }
        for side in asks..setup.sides.len() {
            let pending = PinPending::Split {
                setup: Box::new(setup.clone()),
                side,
            };
            if self.pin_holds(setup.sides[side].host, pending) {
                return Ok(());
            }
        }
        setup.share = policy::normalize_share(setup.share);
        let full = setup.resolution.unwrap_or_else(|| {
            let display = stream_display_of(self.window, self.launcher.settings.stream_orientation);
            (display.width, display.height)
        });
        eprintln!(
            "nightjar: split screen {} at {}x{} and {}, {}% to the first side",
            setup.layout.key(),
            full.0,
            full.1,
            match setup.bitrate_kbps {
                0 => "an automatic bitrate".to_owned(),
                kbps => format!("{kbps} kbps"),
            },
            setup.share
        );
        let mut assignments = Assignments::new();
        assignments.follow_pads(
            &self
                .pads
                .pads
                .iter()
                .map(|p| u64::from(p.id.0))
                .collect::<Vec<_>>(),
        );
        self.split = Some(SplitScreen {
            setup,
            full,
            totals: Default::default(),
            window_mode: std::cell::Cell::new(self.launcher.settings.window_mode),
            assignments,
            current: Side::First,
            other: None,
            other_pads: Gamepads::default(),
            starting: Some(Side::First),
            selector: false,
            introduced: false,
            keeps_capture: false,
            beside: false,
            as_it_was: None,
            ends: false,
            ended: None,
            panel: None,
            stick: Default::default(),
            question: None,
        });
        self.start_split_side(Side::First);
        Ok(())
    }

    fn start_split_side(&mut self, side: Side) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        split.starting = Some(side);
        if self.streaming.is_none() {
            split.current = side;
        }
        let (host, app) = (split.side(side).host, split.side(side).app);
        let resume = self
            .hosts
            .get(host)
            .is_some_and(|h| h.running_app() == Some(app));
        eprintln!(
            "nightjar: split screen: starting the {} side",
            side.label(split.setup.layout).to_lowercase()
        );
        // A PC that does not ask about the game it runs refuses another one: it is quit first.
        if !resume && let Some(dialog) = self.split_quit_question(host, app) {
            match dialog {
                Dialog::ConfirmQuit {
                    start: Some((_, name)),
                    running,
                    named,
                    ..
                } if self.split_starts_beside() => self.split_ask(&name, &running, None, named),
                dialog => self.launcher.ask(dialog),
            }
            return;
        }
        self.launch(host, app, resume, LaunchKind::Stream, LaunchFrom::Launcher);
    }

    fn split_quit_question(&self, host: u64, app: i32) -> Option<Dialog> {
        let host = self.hosts.get(host)?;
        let Apps::Loaded(apps) = &host.apps else {
            return None;
        };
        let app = apps.iter().find(|a| a.id == app)?;
        ui::quit_question(&host.ui_view(), app)
    }

    /// A side starts on this PC now.
    pub(crate) fn split_starts_on(&self, host: u64) -> bool {
        let split = self.split.as_ref();
        split.is_some_and(|s| s.starting.is_some_and(|side| s.side(side).host == host))
    }

    /// A side starts beside the one playing: the launcher and its questions are out of sight.
    pub(crate) fn split_starts_beside(&self) -> bool {
        self.streaming.is_some()
            && self
                .split
                .as_ref()
                .is_some_and(|s| s.starting.is_some() && s.other.is_none())
    }

    /// Asks in the starting side's empty half what the launcher would ask: whether to close what
    /// its PC runs. The question takes every controller, the keys and the pointer until it is
    /// answered; the side that plays runs on. `quits`: the app Nightjar quits itself.
    pub(crate) fn split_ask(
        &mut self,
        app: &str,
        running: &str,
        played_on: Option<&str>,
        quits: Option<i32>,
    ) {
        let window = self.window;
        let Some(host) = self
            .split
            .as_ref()
            .and_then(|s| self.hosts.get(s.side(s.starting?).host))
        else {
            return;
        };
        let can_pause = quits.is_none()
            && self
                .pending_replace
                .as_ref()
                .is_some_and(|p| p.pause_and_play.is_some());
        let (title, body) = ui::replacement_text(app, running, played_on, can_pause);
        let (mut answers, mut chosen) =
            ui::split_screen::answers(&host.ui_view(), running, strings::en("Quit game"));
        if can_pause {
            answers.insert(0, (Answer::PauseAndPlay, tr("Pause and play").to_owned()));
        }
        if played_on.is_some() {
            // Resuming it here would take it from the other device, which this does not ask.
            answers.retain(|(answer, _)| !matches!(answer, Answer::Resume(_)));
            chosen = Answer::Cancel;
        }
        eprintln!("nightjar: split screen: the starting side's PC runs another app; asking first");
        if let Some((s, _)) = self.streaming.as_mut()
            && s.menu_visible
        {
            s.toggle_menu(window, &mut self.pads);
        }
        self.overlay.split_answer = None;
        if let Some(split) = self.split.as_mut() {
            split.stick.clear();
            split.question = Some(Question {
                view: QuestionView {
                    title,
                    body,
                    answers,
                    chosen,
                },
                quits: quits.map(|app| (app, host.quit_target())),
            });
        }
        self.split_hold_inputs(true);
    }

    /// The question's answer: the side's start goes on, or the other side plays on alone.
    fn split_answered(&mut self, answer: Answer) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let (Some(question), Some(side)) = (split.question.take(), split.starting) else {
            return;
        };
        self.split_hold_inputs(false);
        let Some(split) = self.split.as_mut() else {
            return;
        };
        match (answer, question.quits) {
            (Answer::Cancel, _) | (Answer::PauseAndPlay, Some(_)) => {
                eprintln!("nightjar: split screen: the side's start was cancelled");
                self.pending_replace = None;
                self.split_side_gone(None);
            }
            (Answer::Resume(app), _) => {
                self.pending_replace = None;
                split.setup.sides[side.index()].app = app;
                self.start_split_side(side);
            }
            (Answer::PauseAndPlay, None) => self.command(Command::PauseAndPlay),
            (Answer::Replace, None) => self.command(Command::ConfirmReplace),
            (Answer::Replace, Some((named, target))) => {
                self.pending_replace = None;
                let (host, app) = (split.side(side).host, split.side(side).app);
                if self.hosts.get(host).and_then(|h| h.running_app()) == Some(named) {
                    self.pending_launch = Some((host, app));
                    self.hosts.quit_app(host, target);
                } else {
                    // It runs another one by now, or none: start over with what it runs.
                    self.start_split_side(side);
                }
            }
        }
    }

    /// An event while a starting side's question is up: directions move between its answers, A,
    /// Start or Enter gives the chosen one, B or Escape cancels, and the pointer clicks. Returns
    /// whether the question took it.
    pub(crate) fn split_question_event(&mut self, event: &SDL_Event) -> bool {
        let swap = self.pads.swap_face_buttons;
        let Some(split) = self.split.as_mut() else {
            return false;
        };
        let Some(question) = split.question.as_mut() else {
            return false;
        };
        // SAFETY: reading the type, then the member that type names.
        let kind = SDL_EventType(unsafe { event.r#type });
        if matches!(
            kind,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_AXIS_MOTION
        ) && handheld::overlay::has_controllers()
        {
            // A Steam overlay over the window has the controllers.
            return true;
        }
        let mut by = 0;
        let mut answer = overlay::menu_back(event, swap).then_some(Answer::Cancel);
        match kind {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN => {
                // SAFETY: a gamepad button event.
                let button = SDL_GamepadButton(i32::from(unsafe { event.gbutton }.button));
                let go = confirm_button(swap);
                match button {
                    SDL_GAMEPAD_BUTTON_DPAD_LEFT | SDL_GAMEPAD_BUTTON_DPAD_UP => by = -1,
                    SDL_GAMEPAD_BUTTON_DPAD_RIGHT | SDL_GAMEPAD_BUTTON_DPAD_DOWN => by = 1,
                    _ if button == go || button == SDL_GAMEPAD_BUTTON_START => {
                        answer = Some(question.view.chosen);
                    }
                    _ => {}
                }
            }
            SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                // SAFETY: a gamepad axis event.
                let a = unsafe { event.gaxis };
                if matches!(
                    SDL_GamepadAxis(i32::from(a.axis)),
                    SDL_GAMEPAD_AXIS_LEFTX | SDL_GAMEPAD_AXIS_LEFTY
                ) {
                    let axis = (a.which.0 << 1) | u32::from(a.axis & 1);
                    by = stick_pushed(&mut split.stick, axis, a.value).unwrap_or(0);
                }
            }
            SDL_EVENT_GAMEPAD_BUTTON_UP
            | SDL_EVENT_JOYSTICK_AXIS_MOTION
            | SDL_EVENT_JOYSTICK_BUTTON_DOWN
            | SDL_EVENT_JOYSTICK_BUTTON_UP
            | SDL_EVENT_JOYSTICK_HAT_MOTION
            | SDL_EVENT_KEY_UP
            | SDL_EVENT_TEXT_INPUT => {}
            SDL_EVENT_KEY_DOWN => {
                // SAFETY: a key event.
                let k = unsafe { event.key };
                match k.scancode {
                    SDL_SCANCODE_LEFT | SDL_SCANCODE_UP => by = -1,
                    SDL_SCANCODE_RIGHT | SDL_SCANCODE_DOWN | SDL_SCANCODE_TAB => by = 1,
                    SDL_SCANCODE_RETURN | SDL_SCANCODE_KP_ENTER | SDL_SCANCODE_SPACE
                        if !k.repeat =>
                    {
                        answer = Some(question.view.chosen);
                    }
                    _ => {}
                }
            }
            SDL_EVENT_MOUSE_MOTION
            | SDL_EVENT_MOUSE_BUTTON_DOWN
            | SDL_EVENT_MOUSE_BUTTON_UP
            | SDL_EVENT_MOUSE_WHEEL => {
                self.gui.handle(event, Scale::of(self.window));
            }
            _ => return false,
        }
        if by != 0 {
            question.view.chosen = question.view.step(by);
        }
        if let Some(answer) = answer {
            self.split_answered(answer);
        }
        if let Some((s, _)) = self.streaming.as_mut() {
            s.needs_redraw = true;
        }
        true
    }

    /// The question for this frame, and the half it is asked in.
    fn split_question_view(&self) -> Option<(SDL_FRect, QuestionView)> {
        let question = self.split.as_ref()?.question.as_ref()?;
        Some((self.split_starting_half()?, question.view.clone()))
    }

    /// The launcher's part of a start: split screen ends with a side whose start was cancelled
    /// while nothing played, or it would take over the next stream from that PC. The other side,
    /// if it dropped meanwhile, reconnects alone.
    pub(crate) fn split_home_step(&mut self) {
        let starts = self
            .split
            .as_ref()
            .is_some_and(|s| s.starting.is_some() && s.other.is_none());
        if starts
            && self.streaming.is_none()
            && !self.stream_comes()
            && matches!(self.launcher.dialog, Dialog::None)
        {
            eprintln!("nightjar: split screen: a side's start was given up");
            self.split_side_gone(None);
        }
    }

    /// The settings a side's stream would start with, before its split screen size and
    /// bitrate: the side's profile (or the one a stream would use), then its PC's and its game's.
    fn split_side_settings(&self, side: Side) -> Option<config::Settings> {
        let split = self.split.as_ref()?;
        let setup = split.side(side);
        let host = self.hosts.get(setup.host)?;
        let app = match &host.apps {
            Apps::Loaded(apps) => apps.iter().find(|a| a.id == setup.app),
            _ => None,
        };
        let profiles = &self.launcher.profiles;
        Some(side_settings(
            &self.launcher.settings,
            profiles,
            &host.record,
            app.map(|a| (a.uuid.as_str(), a.id, a.name.as_str())),
            setup.profile,
            self.launcher.network.kind(&profiles.home_wifi),
        ))
    }

    /// The settings the renderer is made for at a split screen side's start: the first side's,
    /// with what the second side needs of the renderer too (HDR, 10-bit, full chroma, PyroWave,
    /// an upscaler, a hardware decoder), so nothing remakes it while one side plays. Outside a
    /// split screen's first start, the stream's own settings.
    pub(crate) fn split_renderer_settings(&self, settings: &config::Settings) -> config::Settings {
        let mut merged = settings.clone();
        let Some(split) = self.split.as_ref() else {
            return merged;
        };
        if split.starting != Some(Side::First) || split.other.is_some() {
            return merged;
        }
        let Some(other) = self.split_side_settings(Side::Second) else {
            return merged;
        };
        merged.hdr |= other.hdr;
        merged.sdr_10bit |= other.sdr_10bit;
        merged.prefer_yuv444 |= other.prefer_yuv444;
        if other.codec.is_pyrowave() && !merged.codec.is_pyrowave() {
            merged.codec = other.codec;
        }
        let shader = |u: config::Upscaling| u.is_shader() || u == config::Upscaling::Ai;
        if shader(other.upscaling) && !shader(merged.upscaling) {
            merged.upscaling = other.upscaling;
        }
        if merged.decoder == DecoderPreference::Software {
            merged.decoder = other.decoder;
        }
        merged
    }

    /// A split screen side's start: its half of the screen, its share of the bitrate, and its own
    /// sound output and microphone. Its frame rate and every other setting stay its own.
    pub(crate) fn apply_split_side(&self, host_id: u64, settings: &mut config::Settings) {
        let Some(split) = self.split.as_ref() else {
            return;
        };
        let Some(side) = split.starting else {
            return;
        };
        let setup = split.side(side);
        if setup.host != host_id {
            return;
        }
        // The whole screen at this side's frame rate and codec gives the bitrate it takes a share of.
        let mut whole = settings.clone();
        (whole.width, whole.height) = split.full;
        whole.native_scale = 100;
        whole.bitrate_kbps = split.setup.bitrate_kbps;
        let (_, _, fps, total) = stream::stream_mode(
            &whole,
            stream_display_of(self.window, settings.stream_orientation),
        );
        let mut totals = split.totals.get();
        totals[side.index()] = total;
        split.totals.set(totals);
        let (width, height) = split.side_size();
        let kbps = split.side_kbps(side);
        settings.width = width;
        settings.height = height;
        settings.native_scale = 100;
        settings.bitrate_kbps = kbps;
        settings.audio_output_device.clone_from(&setup.audio_output);
        settings.mic_input_device.clone_from(&setup.microphone);
        // Exactly half: the PC renders the side on a display of its own at the side's size. Without
        // one it would fit its own screen (16:9, say) into the half, with bars in the picture.
        settings.virtual_display = true;
        if settings.host_display == config::HostDisplay::Physical {
            settings.host_display = config::HostDisplay::HostDefault;
        }
        // Both sides share the window: neither takes it to another mode or monitor of its own, and
        // the second goes into the first's.
        settings.dual_screen = false;
        if self.streaming.is_none() {
            split.window_mode.set(settings.window_mode);
        }
        settings.window_mode = stream::split::shared_window_mode(split.window_mode.get());
        eprintln!(
            "nightjar: split screen: the {} side streams {}x{}@{} at {} kbps",
            side.label(split.setup.layout).to_lowercase(),
            width,
            height,
            fps,
            kbps
        );
    }

    /// A stream began (`begin_stream`): the first side waits while the second starts, and once
    /// both play the controllers go to their sides and the selector opens.
    pub(crate) fn split_began(&mut self) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let Some(started) = split.starting else {
            return;
        };
        split.current = started;
        let after = aftermath::after(split.sides(true), Event::Began);
        split.starting = None;
        // What it plays, where that is not what was picked: the game its PC ran already.
        if let Some((s, _)) = self.streaming.as_ref() {
            split.setup.sides[started.index()].app = s.app().id;
        }
        let other_side = started.other();
        if let Next::Connects(size) = after.of(started) {
            // The other side's stream ended for good while this one connected.
            self.split_survivor(size);
            return;
        }
        if let Next::Connects(size) = after.of(other_side) {
            let Some(plan) = split.take_waiting(other_side, size) else {
                // The first side up plays in its half, with every controller, while the other
                // starts beside it (`split_connect_step`).
                self.start_split_side(other_side);
                return;
            };
            // It dropped while this one connected, and comes back in its half.
            split.starting = Some(other_side);
            self.split_reconnect(plan);
            return;
        }
        let first_start = !split.introduced;
        split.introduced = true;
        // A side still at another size (the stream split screen began beside) reconnects in its
        // half while the other plays.
        let now = split.other().map(|other| Shape::of_plan(&other.plan));
        if let Some(shape) = now.and_then(|now| split.cut_to_half(other_side, now)) {
            eprintln!(
                "nightjar: split screen: the {} side reconnects at {}x{}",
                other_side.label(split.setup.layout).to_lowercase(),
                shape.size.0,
                shape.size.1
            );
            if let Some(other) = split.other_mut() {
                other.take_split_size(shape);
            }
        }
        self.split_follow_keyboard();
        // The first time both play, the selector asks who plays where, and the controllers go
        // there as it closes.
        if first_start {
            self.split_follow_pads();
            self.set_split_selector(true);
        } else if self.split.as_ref().is_some_and(|s| s.selector) {
            // The side that just came back knows nothing of the selector, which has every key and
            // controller while it is up: told nothing, it would send them to its PC. The other
            // one played on meanwhile (`split_after_end`), maybe in its Control Center.
            let window = self.window;
            if let Some((other, pads)) = self.split.as_mut().and_then(|s| s.other_with_pads())
                && other.menu_visible
            {
                other.toggle_menu(window, pads);
            }
            self.split_follow_pads();
            self.split_hold_inputs(true);
        } else {
            self.split_place_inputs();
        }
    }

    /// A split side's start failed or was cancelled: the side that plays takes the whole
    /// screen, or split screen ends when none does. Returns whether the other side, whose stream
    /// ended meanwhile, reconnects now in place of what the launcher would say.
    pub(crate) fn split_launch_failed(&mut self) -> bool {
        self.split_side_gone(Some(tr("The other side could not start.")))
    }

    /// The side being started stays out, and the one that plays, if any, hears `why`. Returns
    /// whether the other side, which waited, reconnects now, alone.
    fn split_side_gone(&mut self, why: Option<&str>) -> bool {
        let Some(split) = self.split.as_mut() else {
            return false;
        };
        let Some(side) = split.starting else {
            return false;
        };
        // A side waiting aside (from before the start ran beside the stream) plays again.
        if let Some(other) = split.other.take() {
            std::mem::swap(&mut self.pads, &mut split.other_pads);
            self.pads.set_split_parked(false, &other.0.settings);
            other.0.direct_motion.set_primary(true);
            self.streaming = Some(other);
            split.current = side.other();
        }
        let after = aftermath::after(split.sides(self.streaming.is_some()), Event::NotStarted);
        let next = after.of(side.other());
        if let Some((s, _)) = self.streaming.as_mut() {
            eprintln!("nightjar: split screen: a side did not start; the other plays on alone");
            if let Some(why) = why {
                s.show_toast(why);
            }
            if let Next::Connects(size) = next {
                self.split_survivor(size);
                return false;
            }
            // It never left its own size for its half: it goes on without a reconnect.
            s.set_split_planes(self.renderer, None);
            s.set_split_view(None);
            self.split_over();
            return false;
        }
        let plan = match next {
            Next::Connects(size) => split.take_waiting(side.other(), size),
            _ => None,
        };
        self.split_over();
        let Some(plan) = plan else {
            eprintln!("nightjar: split screen: neither side plays; split screen ends");
            return false;
        };
        eprintln!("nightjar: split screen: a side did not start; the other reconnects alone");
        if let Some(why) = why {
            self.launcher.toast(why.to_owned());
        }
        self.split_reconnect(plan);
        true
    }

    /// A side whose stream dropped while the other one still connects, or waits for the graphics
    /// device both lost, waits for that start to end: one start connects at a time, and a second
    /// would end the first. Err once it waits.
    pub(crate) fn split_waits_to_reconnect(
        &mut self,
        mut plan: LaunchPlan,
    ) -> Result<LaunchPlan, ()> {
        match self.split.as_mut().map(|split| &mut split.ended) {
            Some(ended @ Some(EndedWhileStarting::Gone)) => {
                // A lost device goes once nothing holds it. The reconnect takes the one there is
                // then (`split_reconnect`).
                plan.device = media::DeviceRef::default();
                eprintln!(
                    "nightjar: split screen: both sides dropped; this one reconnects after the other"
                );
                *ended = Some(EndedWhileStarting::Reconnects(Box::new(plan)));
                Err(())
            }
            _ => Ok(plan),
        }
    }

    /// Starts the reconnect of a side that waited for the other's start.
    fn split_reconnect(&mut self, mut plan: LaunchPlan) {
        self.refresh_plan(&mut plan);
        let stopping = self.take_stopping();
        self.begin_attempt(plan, stopping);
    }

    /// Before a split screen side's stream begins (`begin_stream`): the side playing beside its
    /// start steps aside into the other slot with its controllers, and the new stream takes
    /// `App::streaming`. A side starting for the first time gets a set of controllers of its own.
    pub(crate) fn split_park_for(&mut self, settings: &config::Settings) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let Some(side) = split.starting else {
            return;
        };
        if self.streaming.is_none() && split.introduced && split.current != side {
            // The other side's stream ended meanwhile, and its controllers are still here.
            split.park_pads(&mut self.pads, side);
            self.pads.set_split_parked(false, settings);
            return;
        }
        if split.other.is_some() || self.streaming.is_none() {
            return;
        }
        self.split_finish_wheel();
        let split = self.split.as_mut().expect("parking the presenting side");
        if !split.introduced {
            split.other_pads = self.pads.for_second_side(settings);
        }
        split.park_pads(&mut self.pads, side);
        self.pads.set_split_parked(false, settings);
        let goes_back = split.keyboard_goes_back(side);
        split.other = self.streaming.take();
        if let Some((s, _)) = split.other.as_mut() {
            debug_assert!(!s.is_radial_wheel_open());
            s.steps_aside();
            // Key releases follow the keyboard: nothing stays down on the PC it leaves.
            if goes_back {
                s.split_let_go(None);
            }
            s.set_capture(self.window, false);
        }
    }

    /// After a split screen side's stream ended to reconnect (`finish_stream_exit`): the side
    /// still playing takes the window back while the other reconnects beside it.
    pub(crate) fn split_after_end(&mut self) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        if split.starting.is_none() || self.streaming.is_some() || split.other.is_none() {
            return;
        }
        self.streaming = split.other.take();
        std::mem::swap(&mut self.pads, &mut split.other_pads);
        if let Some((s, _)) = &self.streaming {
            self.pads.set_split_parked(false, &s.settings);
            s.direct_motion.set_primary(true);
        }
        split.current = split.current.other();
        // The selector had every input. It is away with the side, and this one plays on.
        let captured = std::mem::take(&mut split.keeps_capture)
            || (split.selector && split.assignments.keyboard_mouse() == split.current);
        // What the stream's end let go of, the stream still playing holds again.
        self.ui_feedback.suspend_for_stream();
        self.work.set_stream_audio_suppressed(true);
        ui::feedback_hook::set_stream_active(&self.gui.ctx, true);
        if let Some(pacing) = self.streaming.as_ref().map(|(s, _)| s.plan.pacing) {
            self.set_render_vsync(stream::present::sync_interval(
                pacing,
                stream::present::VrrSync::Off,
            ));
        }
        if let Some((s, _)) = self.streaming.as_mut() {
            // Neither the selector nor a Control Center on the other side holds its input now.
            s.set_split_input_held(false);
            s.set_split_pads_play(false);
            s.keep_window(self.window, captured);
        }
        self.gui.set_over_video(true);
        self.launcher.finish_plugins();
    }

    /// While a side starts beside the one playing: the start's network read, its decoder checks
    /// and its connection go on from the stream's frame, as the launcher's frame would run them.
    /// A start that waits for nothing any more has ended: the empty half never stays without one.
    fn split_connect_step(&mut self) {
        // The PCs' answers: a game list read again, and the end of a game quit for this start.
        let (events, _) = self
            .hosts
            .drain_behind_stream(&self.gui.ctx, |e| matches!(e, HostEvent::Quit { .. }));
        for event in events {
            if let HostEvent::Quit { id, result } = event {
                self.quit_answered(id, result);
            }
        }
        if let Some(answer) = self.overlay.split_answer.take() {
            self.split_answered(answer);
        }
        self.probe_step();
        if let Some(receiver) = &self.network_query
            && let Ok(network) = receiver.try_recv()
        {
            self.launcher.network = network;
            self.network_query = None;
            if let Some((host, app, resume, kind)) = self.network_launch.take() {
                self.launch_ready(host, app, resume, kind);
            }
        }
        if self.network_query.is_none()
            && let Some((host, app, resume, kind)) = self.network_launch
            && !matches!(self.hosts.get(host).map(|h| &h.apps), Some(Apps::Loading))
        {
            self.network_launch = None;
            self.launch_ready(host, app, resume, kind);
        }
        self.poll_attempt();
        let asks = self
            .split
            .as_ref()
            .and_then(|s| s.question.as_ref())
            .is_some_and(|q| q.quits.is_some() || self.pending_replace.is_some());
        if self.split_starts_beside()
            && !asks
            && !self.launch_pending()
            && self.pending_launch.is_none()
            && !self.has_pending_device_reconnect()
        {
            eprintln!("nightjar: split screen: the side's start ended without a stream");
            self.split_launch_failed();
        }
    }

    /// The half of the side that starts beside the one playing.
    fn split_starting_half(&self) -> Option<SDL_FRect> {
        if !self.split_starts_beside() {
            return None;
        }
        let split = self.split.as_ref()?;
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live renderer.
        unsafe { SDL_GetCurrentRenderOutputSize(self.renderer, &mut w, &mut h) };
        let rect = split.rects((w, h))[split.starting?.index()];
        Some(stream::split::view_rect(rect))
    }

    /// What the empty half says while its side starts: the game and the PC, and the start's
    /// stage when it reports one. Nothing while it asks something.
    fn split_connecting_view(&self) -> Option<(SDL_FRect, String)> {
        let half = self.split_starting_half()?;
        let split = self.split.as_ref()?;
        if split.question.is_some() {
            return None;
        }
        let setup = split.side(split.starting?);
        let host = self.hosts.get(setup.host)?;
        let game = match &host.apps {
            Apps::Loaded(apps) => apps
                .iter()
                .find(|a| a.id == setup.app)
                .map(|a| a.name.clone()),
            _ => None,
        }
        .unwrap_or_default();
        Some((half, trf("Starting {} on {}…", &[&game, &host.record.name])))
    }

    /// Before the frame: the other side's stream runs on (its notices, its pictures, its end),
    /// the keyboard's side is the one that presents, and a side's request for the Control Center
    /// brings its page up.
    pub(crate) fn split_step(&mut self) {
        let window = self.window;
        self.overlay.split_question = self.split_question_view();
        // The selector goes with a side that drops: nothing of it answers until both play again.
        self.overlay.split_selector = self.split_selector_view();
        let Some(split) = self.split.as_mut() else {
            self.split_add_step();
            return;
        };
        if split.starting.is_some() && split.other.is_none() && self.streaming.is_some() {
            // A side starts beside the one playing.
            self.split_connect_step();
            self.overlay.split_connecting = self.split_connecting_view();
            self.overlay.split_question = self.split_question_view();
            // The Control Center's section has nothing to change until both play again.
            self.overlay.split_card = None;
            self.overlay.split_action = None;
            return;
        }
        self.overlay.split_connecting = None;
        if !split.both_play() {
            return;
        }
        // Coordinate Windows USB forwarding SDL_INIT_GAMEPAD suspend/resume across both
        // Split Screen Gamepads instances before either side runs `drain_notices`, so one side
        // never quits SDL_INIT_GAMEPAD while the other still holds open `SDL_Gamepad*` handles.
        let mut resumed_split_pads = false;
        if let Some((current, _)) = self.streaming.as_mut()
            && let Some((other, _)) = split.other.as_mut()
        {
            let primary_audio = current.controller_audio_available();
            let primary_input = current
                .sends_controllers()
                .then(|| current.session.input_handle());
            let other_audio = other.controller_audio_available();
            let other_input = other
                .sends_controllers()
                .then(|| other.session.input_handle());
            let (primary_failed, other_failed, resumed) = Gamepads::arbitrate_split_handle(
                &mut self.pads,
                primary_input.as_ref(),
                primary_audio,
                &mut split.other_pads,
                other_input.as_ref(),
                other_audio,
            );
            for why in primary_failed {
                current.show_toast(why.message());
            }
            for why in other_failed {
                other.show_toast(why.message());
            }
            resumed_split_pads = resumed;
        }
        if resumed_split_pads {
            self.split_sync_filter();
        }
        let Some(split) = self.split.as_mut() else {
            return;
        };
        // SAFETY: a live window.
        let flags = unsafe { SDL_GetWindowFlags(window) };
        let away = flags & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN) != 0;
        let focused = flags & SDL_WINDOW_INPUT_FOCUS != 0;
        let SplitScreen {
            other, other_pads, ..
        } = split;
        let Some((other, _)) = other.as_mut() else {
            return;
        };
        other.split_follow_focus(focused, other_pads);
        other.drain_notices(other_pads, away, false);
        let other_guide_waiting = other_pads.guide_waiting();
        let sc26_events = other_pads.take_sc26_events();
        let sc26_pointer = other_pads.take_sc26_pointer_events();
        other.pump();
        other.tick_controller_mouse(other_pads);
        // As `stream_frame` does for its own: a held button or stick keeps them in use.
        if handheld::overlay::has_controllers() || controllers_allowed_for(other, window) {
            other.direct_motion.keep_pads_in_use(|| other_pads.held());
        }
        // Its statistics, drawn in its half by the side that presents.
        if other.update_overlay() && other.overlay_visible {
            other.note_overlay_updated();
        }
        if let Some((text, at)) = &other.toast
            && at.elapsed() > strings::notice_shown(text)
            && !other.network_lost
        {
            other.toast = None;
            other.needs_redraw = true;
        }
        // Drain deferred Guide presses and join requests on both halves, just as stream_frame does.
        let join = other.open_guide_menu(window, other_pads);
        if let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.note_peer_guide_waiting(other_guide_waiting);
        }
        let taken = self.streaming.as_ref().is_some_and(|(s, _)| s.menu_visible) || split.selector;
        if other_takes_panel(other.menu_visible, join.is_some(), taken) {
            self.split_open_panel_for_other();
            if let Some(name) = join {
                self.show_join_request(&name);
            }
            return;
        }
        if let Some(name) = join {
            other.show_toast(trf("{} wants to join your game", &[&name]));
        }
        if other.exit.is_some() {
            // It ends as the side that presents does (`finish_stream_exit`).
            self.split_swap();
            if let Some(exit) = self.streaming.as_mut().and_then(|(s, _)| s.exit.take()) {
                self.finish_stream_exit(exit);
            }
            return;
        }
        self.split_sync_panel();
        // A Steam Controller on the side that drives the Control Center moves in it.
        if self
            .split
            .as_ref()
            .and_then(SplitScreen::driving_pads)
            .is_some()
        {
            let local = focused && !away;
            if !sc26_events.is_empty() {
                self.dispatch_sc26_stream_events(&sc26_events, local, false);
            }
            self.handle_sc26_stream_pointer(&sc26_pointer, local, away);
        }
        // The keyboard and mouse play on the side that presents, unless its Control Center or
        // the selector is up.
        let menu_open = self.streaming.as_ref().is_some_and(|(s, _)| s.menu_visible);
        let selector = self.split.as_ref().is_some_and(|s| s.selector);
        if !menu_open && !selector {
            self.split_follow_keyboard();
        }
        let view = self.split_selector_view();
        self.overlay.split_selector = view;
        self.overlay.split_card = self.split_card_view();
        if let Some(action) = self.overlay.split_action.take() {
            self.split_card_action(action);
        }
        self.split_sync_filter();
        if std::mem::take(&mut self.overlay.split_selector_done) {
            self.set_split_selector(false);
            self.split_follow_keyboard();
        }
    }

    /// Who the open Control Center takes its input from, kept with what is open: the side that
    /// opened it drives it, and while it shows the other side, that side plays on with its own
    /// controllers and nothing of the driving side's reaches its PC.
    fn split_sync_panel(&mut self) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let Some((current, _)) = self.streaming.as_mut() else {
            return;
        };
        split.panel = policy::panel_driver(split.panel, split.current, current.menu_visible);
        let away = split.both_play() && split.panel == Some(split.current.other());
        current.set_split_pads_play(away);
        let held = split.selector || away;
        if let Some(other) = split.other_mut() {
            other.set_split_pads_play(false);
            other.set_split_input_held(held);
        }
        self.overlay.split_driver = split.driving_pads().map(overlay::MenuHands::of);
    }

    /// The other side's controller asked for the Control Center while this side presents: the one
    /// Control Center shows that side, driven by it. Open already on this side, it moves there; it
    /// never opens on both, which would swap the sides every frame.
    fn split_open_panel_for_other(&mut self) {
        let window = self.window;
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let asking = split.current.other();
        let SplitScreen {
            other, other_pads, ..
        } = split;
        let Some((other, _)) = other.as_mut() else {
            return;
        };
        if other.menu_visible {
            other.toggle_menu(window, other_pads);
        }
        let open = self.streaming.as_ref().is_some_and(|(s, _)| s.menu_visible);
        if open {
            if self.split_show_side(asking)
                && let Some(split) = self.split.as_mut()
            {
                split.panel = Some(asking);
            }
        } else {
            if let Some((current, _)) = self.streaming.as_mut() {
                current.split_let_go(None);
            }
            self.split_swap();
            if let Some((current, _)) = self.streaming.as_mut() {
                current.toggle_menu(window, &mut self.pads);
            }
            self.split_follow_host();
        }
        self.split_sync_panel();
    }

    /// Shows a side in the open Control Center, which stays open and keeps its tab: the sides swap
    /// under it. Returns whether it shows that side; a page waiting for its PC keeps it.
    fn split_show_side(&mut self, side: Side) -> bool {
        let window = self.window;
        let Some(split) = self.split.as_mut().filter(|s| s.both_play()) else {
            return false;
        };
        if split.current == side {
            return true;
        }
        let (Some((current, _)), Some(other)) = (self.streaming.as_mut(), split.other_mut()) else {
            return false;
        };
        // A slider let go of just now is still this side's.
        current.settle_bitrate_slider(
            nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(&self.gui.ctx),
        );
        if !current.hand_menu_to(other, window) {
            return false;
        }
        // The pages open on this side are its own; the Control Center itself carries on.
        let center = self.overlay.menu.center.clone();
        self.overlay.sync_to_stream(current);
        self.overlay.menu.center = center;
        self.split_swap();
        self.split_follow_host();
        self.overlay.split_card = self.split_card_view();
        self.split_sync_panel();
        true
    }

    /// What the Control Center keeps about the PC it shows starts over for the side shown now.
    fn split_follow_host(&mut self) {
        self.overlay.forget_pc();
        let Some((s, _)) = self.streaming.as_ref() else {
            return;
        };
        let leaving = self.leaving(s);
        let update = self.host_update_offer(s);
        self.overlay.leaving = leaving;
        self.overlay.host_update_version = update;
    }

    /// While the Control Center shows one side and the other drives it: the driving side's
    /// controllers go to the Control Center, and the shown side's to its game. Returns whether
    /// the event was one of those.
    pub(crate) fn split_panel_event(&mut self, event: &SDL_Event) -> bool {
        let Some(split) = self.split.as_ref() else {
            return false;
        };
        if split.driving_pads().is_none()
            || !self.streaming.as_ref().is_some_and(|(s, _)| s.menu_visible)
        {
            return false;
        }
        let Some(pad) = pad_of(event) else {
            return false;
        };
        // SAFETY: reading the event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        let drives = split.other_has_pad(pad);
        if kind == SDL_EVENT_GAMEPAD_ADDED {
            return false;
        }
        if kind == SDL_EVENT_GAMEPAD_REMOVED {
            // Nothing it held keeps moving the selection; its side lets it go as ever.
            if drives {
                self.stick_nav.remove_pad(pad.0);
                self.trigger_nav.remove_pad(pad.0);
                self.nav_repeat.remove_pad(pad.0);
                self.overlay.menu_gate = Default::default();
                self.overlay.menu_hold = Default::default();
            }
            return false;
        }
        if drives {
            if self.stream_controllers_allowed() {
                self.note_gamepad_activity(event);
            }
            self.dispatch_stream_menu(event, kind, None, false);
            return true;
        }
        if !self.pads.pads.iter().any(|p| p.id == pad) {
            return false;
        }
        let (window, renderer) = (self.window, self.renderer);
        if let Some((s, _)) = self.streaming.as_mut() {
            s.handle(event, window, renderer, &mut self.pads);
            // Its own menu button closes the Control Center over its game.
            if !s.menu_visible {
                self.overlay.sync_to_stream(s);
            }
        }
        true
    }

    /// The input filter's split: the side that presents takes the keyboard and mouse, and each
    /// side its own controllers.
    fn split_sync_filter(&mut self) {
        let Some(split) = self.split.as_ref() else {
            return;
        };
        let ids = |pads: &Gamepads| pads.pads.iter().map(|p| p.id.0).collect::<Vec<_>>();
        if let Some((s, _)) = self.streaming.as_ref() {
            s.direct_motion.set_primary(true);
            s.direct_motion.set_pads(ids(&self.pads));
            // The other side may have set it as it started or ended.
            crate::sdl::alt_f4_to_host(s.facts.keeps_alt_f4());
        }
        if let Some(other) = split.other() {
            other.direct_motion.set_primary(false);
            other.direct_motion.set_pads(ids(&split.other_pads));
        }
    }

    /// An event the split screen took (the selector's, or the other side's controller's) no
    /// longer holds later input back in the filter of the side whose controller sent it.
    pub(crate) fn split_release(&self, event: &SDL_Event) {
        let owner = pad_of(event)
            .zip(self.split.as_ref())
            .filter(|(pad, split)| split.other_has_pad(*pad))
            .and_then(|(_, split)| split.other());
        match owner {
            Some(other) => other.direct_motion.dispatched(event),
            None => {
                if let Some((s, _)) = self.streaming.as_ref() {
                    s.direct_motion.dispatched(event);
                }
            }
        }
    }

    /// Release the tap and restore controller forwarding while the outgoing side still
    /// owns its pads. A parked stream keeps playing without another overlay update.
    fn split_finish_wheel(&mut self) {
        self.flush_pending_radial_start_tap();
        if split_swap_wheel(&mut self.overlay) {
            self.sync_radial_overlay_isolation();
        }
        if let Some((s, _)) = &self.streaming {
            s.direct_motion.set_primary(false);
            self.pads.set_split_parked(true, &s.settings);
        }
    }

    /// Swaps the sides: the other side's stream and controllers become `App::streaming` and
    /// `App::pads`, so the app's frame and the Control Center act on it.
    pub(crate) fn split_swap(&mut self) {
        let Some(other) = self.split.as_mut().and_then(|split| split.other.take()) else {
            return;
        };
        self.split_finish_wheel();
        self.overlay.menu_hold = Default::default();
        let split = self.split.as_mut().expect("swapping two sides");
        let Some(current) = self.streaming.replace(other) else {
            return;
        };
        let in_game = current.0.is_in_game();
        split.other = Some(current);
        std::mem::swap(&mut self.pads, &mut split.other_pads);
        split.current = split.current.other();
        // The side that no longer presents gives the pointer back and stops reading the keys.
        let window = self.window;
        if let Some((s, _)) = split.other.as_mut() {
            s.steps_aside();
            s.set_capture(window, false);
            // The magnifier follows the side that presents (`StreamMagnifier::follow`).
            s.set_lens(None);
            s.needs_redraw = true;
        }
        // The keyboard and mouse stay in the game where they were in one.
        if let Some((s, _)) = self.streaming.as_mut() {
            self.pads.set_split_parked(false, &s.settings);
            if in_game {
                s.set_capture(window, true);
            }
            s.needs_redraw = true;
        }
        self.split_sync_filter();
    }

    /// The keyboard and mouse's side presents.
    fn split_follow_keyboard(&mut self) {
        let Some(split) = self.split.as_ref() else {
            return;
        };
        if split.both_play() && split.assignments.keyboard_mouse() != split.current {
            self.split_swap();
        }
    }

    /// Gives every connected controller a side in the assignments, without moving it there.
    /// Returns the controllers there are.
    fn split_follow_pads(&mut self) -> Vec<u64> {
        let Some(split) = self.split.as_mut() else {
            return Vec::new();
        };
        let present: Vec<u64> = self
            .pads
            .pads
            .iter()
            .chain(split.other_pads.pads.iter())
            .map(|p| u64::from(p.id.0))
            .collect();
        split.assignments.follow_pads(&present);
        present
    }

    /// Moves every controller to the side the assignments give it.
    fn split_place_inputs(&mut self) {
        let present = self.split_follow_pads();
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let moves: Vec<(SDL_JoystickID, Side)> = present
            .iter()
            .filter_map(|id| {
                let side = split.assignments.side_of(Input::Pad(*id))?;
                let pad = SDL_JoystickID(*id as u32);
                let on_other = split.other_has_pad(pad);
                let wanted_other = side != split.current;
                (on_other != wanted_other).then_some((pad, side))
            })
            .collect();
        for (pad, side) in moves {
            self.split_move_pad(pad, side);
        }
    }

    /// Moves a controller to a side: unplugged from the side that has it, plugged into the other.
    fn split_move_pad(&mut self, pad: SDL_JoystickID, to: Side) {
        let (window, renderer) = (self.window, self.renderer);
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let to_current = to == split.current;
        let SplitScreen {
            other, other_pads, ..
        } = split;
        let (Some((current, _)), Some((other, _))) = (self.streaming.as_mut(), other.as_mut())
        else {
            return;
        };
        let (from, from_pads, into, into_pads) = if to_current {
            (other, other_pads, current, &mut self.pads)
        } else {
            (current, &mut self.pads, other, other_pads)
        };
        if !from_pads.pads.iter().any(|p| p.id == pad) {
            return;
        }
        from.handle(
            &device_event(SDL_EVENT_GAMEPAD_REMOVED, pad),
            window,
            renderer,
            from_pads,
        );
        into.handle(
            &device_event(SDL_EVENT_GAMEPAD_ADDED, pad),
            window,
            renderer,
            into_pads,
        );
        into_pads.rumble_hello(pad);
    }

    /// The screen selector moved an input to a side.
    pub(crate) fn split_place(&mut self, input: Input, side: Side) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        if !split.assignments.place(input, side) {
            return;
        }
        let Input::Pad(id) = input else {
            return;
        };
        let pad = SDL_JoystickID(id as u32);
        if split.selector {
            // Only the choice moves while the selector is up, so it answers every press at once:
            // handing a controller over closes and opens it again, which takes some a good part of
            // a second. They go to their sides as it closes (`set_split_selector`).
            self.pads.rumble_hello(pad);
            split.other_pads.rumble_hello(pad);
            return;
        }
        self.split_move_pad(pad, side);
    }

    /// Cuts the screen the other way while both sides play. This side reconnects in its new half as
    /// the other plays on, and the other after it (`split_began`), whose picture fits its new half
    /// until then.
    fn set_split_layout(&mut self, layout: policy::Layout) {
        let Some(split) = self.split.as_mut().filter(|s| s.both_play()) else {
            return;
        };
        if split.setup.layout == layout {
            return;
        }
        eprintln!("nightjar: split screen: the layout is {} now", layout.key());
        split.setup.layout = layout;
        let half = split.shape(split.current, Size::Half);
        if let Some(other) = split.other_mut() {
            other.needs_redraw = true;
        }
        if let (Some((s, _)), Some(half)) = (self.streaming.as_mut(), half) {
            s.take_split_size(half);
        }
    }

    /// The bitrate share slider moved: each side asks its PC for its new share.
    pub(crate) fn set_split_share(&mut self, share: u8) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let share = policy::normalize_share(share);
        if split.setup.share == share {
            return;
        }
        split.setup.share = share;
        let (current, other) = (split.current, split.current.other());
        let (current_kbps, other_kbps) = (split.side_kbps(current), split.side_kbps(other));
        if let Some(s) = split.other_mut() {
            s.set_split_bitrate(other_kbps);
        }
        if let Some((s, _)) = self.streaming.as_mut() {
            s.set_split_bitrate(current_kbps);
        }
    }

    /// Routes an event during split screen: a controller's to the side that has it, a new
    /// controller's to the side the assignments give it, and the window's to both. Returns
    /// whether the event was the other side's alone.
    pub(crate) fn split_route_event(&mut self, event: &SDL_Event) -> bool {
        let (window, renderer) = (self.window, self.renderer);
        let Some(split) = self.split.as_mut() else {
            return false;
        };
        // SAFETY: reading the event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        let pad = split.pad_of_other(event);
        if !split.both_play() {
            // A controller of the side that is away: one that came waits there for its reconnect,
            // and one that left does not come back with it.
            let pads = &mut split.other_pads;
            match (kind, pad) {
                (SDL_EVENT_GAMEPAD_ADDED, Some(pad)) => match pads.added(pad) {
                    Ok(()) => pads.rumble_hello(pad),
                    Err(why) => eprintln!("nightjar: split screen: {}", why.message()),
                },
                (SDL_EVENT_GAMEPAD_REMOVED, Some(pad)) => {
                    pads.removed(pad);
                }
                _ => return false,
            }
            return true;
        }
        let SplitScreen {
            other, other_pads, ..
        } = split;
        let Some((other, _)) = other.as_mut() else {
            return false;
        };
        if for_both(kind) {
            other.handle(event, window, renderer, other_pads);
            other.needs_redraw = true;
            return false;
        }
        let Some(pad) = pad else {
            return false;
        };
        other.handle(event, window, renderer, other_pads);
        if kind == SDL_EVENT_GAMEPAD_ADDED {
            other_pads.rumble_hello(pad);
        }
        true
    }

    /// The screen selector's view for this frame, or None while it is down.
    pub(crate) fn split_selector_view(&self) -> Option<ui::split_screen::SelectorView> {
        let split = self
            .split
            .as_ref()
            .filter(|s| s.selector && s.both_play())?;
        let (current, _) = self.streaming.as_ref()?;
        let other = split.other()?;
        let name_of = |s: &Streaming| trf("{} on {}", &[&s.facts.app_name, &s.facts.host_name]);
        let mut sides = [String::new(), String::new()];
        sides[split.current.index()] = name_of(current);
        sides[split.current.other().index()] = name_of(other);
        let pad_name = |id: u64| {
            self.pads
                .pads
                .iter()
                .chain(split.other_pads.pads.iter())
                .find(|p| u64::from(p.id.0) == id)
                .map(|p| p.name.clone())
        };
        let inputs = split
            .assignments
            .all()
            .iter()
            .filter_map(|(input, side)| {
                let name = match input {
                    Input::KeyboardMouse => tr("Keyboard and mouse").to_owned(),
                    Input::Pad(id) => pad_name(*id)?,
                };
                Some(ui::split_screen::SelectorInput {
                    input: *input,
                    name,
                    side: *side,
                })
            })
            .collect();
        Some(ui::split_screen::SelectorView {
            layout: split.setup.layout,
            sides,
            inputs,
        })
    }

    /// The selector takes every key and controller: nothing reaches either PC while it is up.
    fn split_hold_inputs(&mut self, held: bool) {
        let window = self.window;
        if let Some((other, pads)) = self.split.as_mut().and_then(|s| s.other_with_pads()) {
            other.set_split_input_held(held);
            if held {
                other.split_let_go(Some(pads));
            }
        }
        if let Some((s, _)) = self.streaming.as_mut() {
            s.set_split_input_held(held);
            if held {
                s.split_let_go(Some(&mut self.pads));
            }
            // The pointer is free to click Done while the selector is up.
            s.set_capture(window, !held);
            s.needs_redraw = true;
        }
    }

    /// Opens or closes the screen selector; the streams run on either way.
    pub(crate) fn set_split_selector(&mut self, open: bool) {
        let Some(split) = self.split.as_mut() else {
            return;
        };
        if split.selector == open {
            return;
        }
        split.selector = open;
        split.stick.clear();
        eprintln!(
            "nightjar: split screen: the screen selector {}",
            if open { "opens" } else { "closes" }
        );
        self.split_hold_inputs(open);
        if !open {
            self.split_place_inputs();
        }
    }

    /// Split screen's row in the Control Center, while both sides play.
    fn split_card_view(&self) -> Option<ui::split_screen::CardView> {
        let split = self.split.as_ref().filter(|s| s.both_play())?;
        let (current, _) = self.streaming.as_ref()?;
        let other = split.other()?;
        let mut sides = [String::new(), String::new()];
        sides[split.current.index()].clone_from(&current.facts.app_name);
        sides[split.current.other().index()].clone_from(&other.facts.app_name);
        Some(ui::split_screen::CardView {
            layout: split.setup.layout,
            current: split.current,
            sides,
            share: split.setup.share,
            audio_output: current
                .local_audio_available()
                .then(|| current.settings.audio_output_device.clone()),
            microphone: current
                .settings
                .microphone
                .then(|| current.settings.mic_input_device.clone()),
        })
    }

    /// The shown side's sound output or microphone, picked in the Control Center: it changes at
    /// once, and is the side's when it reconnects.
    fn split_pick_sound(&mut self, output: Option<String>, microphone: Option<String>) {
        let (Some(split), Some((s, _))) = (self.split.as_mut(), self.streaming.as_mut()) else {
            return;
        };
        let setup = &mut split.setup.sides[split.current.index()];
        if let Some(name) = output {
            s.set_audio_output(&name);
            setup.audio_output = name;
        }
        if let Some(name) = microphone {
            s.set_microphone_device(&name, &mut self.pads);
            setup.microphone = name;
        }
        s.needs_redraw = true;
    }

    /// Does what split screen's Control Center row asked for.
    fn split_card_action(&mut self, action: ui::split_screen::CardAction) {
        use ui::split_screen::CardAction;
        let window = self.window;
        match action {
            CardAction::ShowSide(side) => {
                self.split_show_side(side);
            }
            CardAction::Selector => {
                if let Some((s, _)) = self.streaming.as_mut()
                    && s.menu_visible
                {
                    s.toggle_menu(window, &mut self.pads);
                }
                self.set_split_selector(true);
            }
            CardAction::Share(share) => self.set_split_share(share),
            CardAction::AudioOutput(name) => self.split_pick_sound(Some(name), None),
            CardAction::Microphone(name) => self.split_pick_sound(None, Some(name)),
            CardAction::Layout(layout) => {
                if let Some((s, _)) = self.streaming.as_mut()
                    && s.menu_visible
                {
                    s.toggle_menu(window, &mut self.pads);
                }
                self.set_split_layout(layout);
            }
            // Only offered on a stream that is not split (`split_add_step`).
            CardAction::Add { .. } => {}
            CardAction::EndSide(side) => {
                if self.split.as_ref().map(|s| s.current) != Some(side) {
                    self.split_swap();
                }
                if let Some((s, _)) = self.streaming.as_mut() {
                    if s.menu_visible {
                        s.toggle_menu(window, &mut self.pads);
                    }
                    s.exit = Some(Exit::User);
                }
            }
        }
    }

    /// An event while the screen selector is up: a controller's direction moves that
    /// controller, the arrow keys move the keyboard and mouse, A, Start, Enter or Escape close
    /// it, and the pointer goes to its Done button. Returns whether the selector took it.
    pub(crate) fn split_selector_event(&mut self, event: &SDL_Event) -> bool {
        let swap = self.pads.swap_face_buttons;
        let Some(split) = self.split.as_mut().filter(|s| s.selector && s.both_play()) else {
            return false;
        };
        let layout = split.setup.layout;
        // SAFETY: reading the type, then the member that type names.
        let kind = SDL_EventType(unsafe { event.r#type });
        if matches!(
            kind,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_AXIS_MOTION
        ) && handheld::overlay::has_controllers()
        {
            // A Steam overlay over the window has the controllers.
            return true;
        }
        let mut moved: Option<(Input, policy::SelectorPress)> = None;
        let mut close = false;
        match kind {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN => {
                // SAFETY: a gamepad button event.
                let b = unsafe { event.gbutton };
                let pad = Input::Pad(u64::from(b.which.0));
                let button = SDL_GamepadButton(i32::from(b.button));
                let (dx, dy) = match button {
                    SDL_GAMEPAD_BUTTON_DPAD_LEFT => (-1, 0),
                    SDL_GAMEPAD_BUTTON_DPAD_RIGHT => (1, 0),
                    SDL_GAMEPAD_BUTTON_DPAD_UP => (0, -1),
                    SDL_GAMEPAD_BUTTON_DPAD_DOWN => (0, 1),
                    _ => (0, 0),
                };
                if let Some(press) = policy::direction_press(layout, dx, dy) {
                    moved = Some((pad, press));
                }
                close = button == confirm_button(swap) || button == SDL_GAMEPAD_BUTTON_START;
            }
            SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                // SAFETY: a gamepad axis event.
                let a = unsafe { event.gaxis };
                let along = match layout {
                    policy::Layout::SideBySide => SDL_GAMEPAD_AXIS_LEFTX,
                    policy::Layout::TopBottom => SDL_GAMEPAD_AXIS_LEFTY,
                };
                if SDL_GamepadAxis(i32::from(a.axis)) == along
                    && let Some(dir) = stick_pushed(&mut split.stick, a.which.0, a.value)
                {
                    let (dx, dy) = match layout {
                        policy::Layout::SideBySide => (dir, 0),
                        policy::Layout::TopBottom => (0, dir),
                    };
                    moved = policy::direction_press(layout, dx, dy)
                        .map(|press| (Input::Pad(u64::from(a.which.0)), press));
                }
            }
            SDL_EVENT_GAMEPAD_BUTTON_UP
            | SDL_EVENT_JOYSTICK_AXIS_MOTION
            | SDL_EVENT_JOYSTICK_BUTTON_DOWN
            | SDL_EVENT_JOYSTICK_BUTTON_UP
            | SDL_EVENT_JOYSTICK_HAT_MOTION => {}
            SDL_EVENT_KEY_DOWN => {
                // SAFETY: a key event.
                let k = unsafe { event.key };
                let (dx, dy) = match k.scancode {
                    SDL_SCANCODE_LEFT => (-1, 0),
                    SDL_SCANCODE_RIGHT => (1, 0),
                    SDL_SCANCODE_UP => (0, -1),
                    SDL_SCANCODE_DOWN => (0, 1),
                    _ => (0, 0),
                };
                if let Some(press) = policy::direction_press(layout, dx, dy) {
                    moved = Some((Input::KeyboardMouse, press));
                }
                close = matches!(
                    k.scancode,
                    SDL_SCANCODE_RETURN | SDL_SCANCODE_KP_ENTER | SDL_SCANCODE_ESCAPE
                );
            }
            SDL_EVENT_KEY_UP | SDL_EVENT_TEXT_INPUT => {}
            SDL_EVENT_MOUSE_MOTION
            | SDL_EVENT_MOUSE_BUTTON_DOWN
            | SDL_EVENT_MOUSE_BUTTON_UP
            | SDL_EVENT_MOUSE_WHEEL => {
                self.gui.handle(event, Scale::of(self.window));
                if let Some((s, _)) = self.streaming.as_mut() {
                    s.needs_redraw = true;
                }
            }
            _ => return false,
        }
        if let Some((input, press)) = moved {
            let side = match press {
                policy::SelectorPress::TowardFirst => Side::First,
                _ => Side::Second,
            };
            // The keyboard's side presents once the selector closes.
            self.split_place(input, side);
        }
        if close {
            self.set_split_selector(false);
            self.split_follow_keyboard();
        }
        if let Some((s, _)) = self.streaming.as_mut() {
            s.needs_redraw = true;
        }
        true
    }

    /// A stream's end during split screen. A side that reconnects does so in its half while the
    /// other waits; a side that ended for good leaves the other to take the whole screen.
    /// Returns whether split screen dealt with the end.
    pub(crate) fn split_stream_exit(&mut self, exit: &Exit) -> bool {
        let starts = self.start_waits();
        let waits_for_device = self.has_pending_device_reconnect();
        let Some(split) = self.split.as_mut() else {
            return false;
        };
        let Some((current, _)) = self.streaming.as_mut() else {
            return false;
        };
        let side = split.current;
        let end = if matches!(exit, Exit::CloseWindow) {
            End::Window
        } else if matches!(exit, Exit::Reconnect)
            || exit.retryable(current.video_started() || current.audio_only())
        {
            End::Drops
        } else {
            End::ForGood
        };
        let ended = Event::Ended {
            side,
            end,
            start_goes_on: start_goes_on(starts, split.question.is_some(), waits_for_device, exit),
        };
        let after = aftermath::after(split.sides(true), ended);
        if let Next::Connects(size) = after.of(side.other())
            && !after.split
        {
            // This side ended for good: end it here, and the other plays on alone.
            eprintln!(
                "nightjar: split screen: the {} side ended; the other takes the whole screen",
                side.label(split.setup.layout).to_lowercase()
            );
            self.split_swap();
            self.split_end_other(exit);
            self.split_survivor(size);
            return true;
        }
        if !after.split {
            // Split screen ends with this stream, whose controllers come back once it let go of
            // them (`end_stream`). One that reconnects has the screen alone.
            split.ends = true;
            if let Next::Connects(size) = after.of(side)
                && let Some(shape) = split.shape(side, size)
            {
                current.take_shape(shape);
            }
            if end == End::Window {
                // Closing the window ends both, and a start on its way.
                self.split_end_other(exit);
                if starts {
                    self.command(Command::CancelConnect);
                }
                #[cfg(any(windows, target_os = "linux"))]
                let reconnect = &mut self.recovery.pending_reconnect;
                #[cfg(not(any(windows, target_os = "linux")))]
                let reconnect = &mut None;
                give_up_waiting(&mut self.pending_launch, reconnect);
            }
        } else if split.other.is_none() {
            // The other side's start goes on. A plan to reconnect replaces this
            // (`split_waits_to_reconnect`).
            split.ended = Some(EndedWhileStarting::Gone);
        } else {
            // The capture went to the side that ends as it took the window (`split_swap`).
            split.keeps_capture =
                current.is_in_game() && split.assignments.keyboard_mouse() != side;
            split.starting = Some(side);
        }
        false
    }

    /// Takes split screen down, however it ended: every controller comes back to the one set
    /// there is. A stream still playing tells its PC of the ones it gets; without one the
    /// launcher has them.
    pub(crate) fn split_over(&mut self) -> Option<SplitScreen> {
        let (window, renderer) = (self.window, self.renderer);
        let mut split = self.split.take()?;
        if split.question.is_some() {
            // What its starting side asked is asked no more.
            self.pending_replace = None;
        }
        let others = std::mem::take(&mut split.other_pads);
        if let Some((s, _)) = self.streaming.as_mut() {
            s.direct_motion.set_primary(true);
            // No panel holds its input, or lets it past one, any more.
            s.set_split_input_held(false);
            s.set_split_pads_play(false);
            self.pads.take_back(others, |pads, id| {
                let added = device_event(SDL_EVENT_GAMEPAD_ADDED, id);
                s.handle(&added, window, renderer, pads);
            });
            // The Steam Controllers (2026) are this set's again, also for the launcher where the
            // reconnect that follows fails.
            self.pads.configure(&s.settings);
        } else {
            self.pads.take_back(others, |pads, id| {
                if let Err(why) = pads.added(id) {
                    eprintln!("nightjar: split screen: {}", why.message());
                }
            });
            self.pads.configure(&self.launcher.settings);
        }
        Some(split)
    }

    /// Ends the other side's stream, which ended with `exit`, and asks of its PC what the player
    /// left it for.
    fn split_end_other(&mut self, exit: &Exit) {
        let window = self.window;
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let Some((ended, _)) = split.other.take() else {
            return;
        };
        let host = ended.host_id;
        let quits = self.disconnect_quits(&ended);
        let left_for = left_for(
            exit,
            &mut self.overlay.install_host_update,
            ended.settings_after.is_some(),
            quits,
        );
        if left_for == Some(LeftFor::Quit) {
            self.quitting_on_leave = Some((host, ended.app().name.clone()));
            self.hosts.quit_app(host, ended.quit_target());
        }
        let split = self.split.as_mut().expect("split screen");
        let (stop, teardown) = ended.finish(window, &mut split.other_pads);
        self.abr_stops.extend(stop.map(|stop| (host, stop)));
        self.push_teardown(teardown);
        self.hosts.refresh_after_exit(host);
        if left_for == Some(LeftFor::Update) {
            self.hosts.install_update(host);
        }
    }

    /// The side left plays alone: every controller back on it, and a reconnect at the whole
    /// screen's size and bitrate, or at what it had before split screen.
    fn split_survivor(&mut self, size: Size) {
        let renderer = self.renderer;
        let Some(split) = self.split_over() else {
            return;
        };
        let Some((survivor, _)) = self.streaming.as_mut() else {
            return;
        };
        match split.shape(split.current, size) {
            Some(shape) => survivor.take_whole_screen(shape),
            // It has that already.
            None => {
                survivor.set_split_planes(renderer, None);
                survivor.set_split_view(None);
            }
        }
        // The input that ended the other side (still held, or queued) must not end this one, nor
        // cancel its reconnect: it is dropped, and for a moment a leave or a cancel is ignored.
        self.split_takeover = Some(Instant::now());
        self.overlay.radial_wheel.cancel_disconnect_countdown();
        self.overlay.radial_wheel.dismiss(true);
        // SAFETY: SDL's own event queue, on the main thread.
        unsafe {
            SDL_FlushEvents(SDL_EVENT_KEY_DOWN.0, SDL_EVENT_TEXT_INPUT.0);
            SDL_FlushEvents(SDL_EVENT_MOUSE_BUTTON_DOWN.0, SDL_EVENT_MOUSE_BUTTON_UP.0);
            SDL_FlushEvents(
                SDL_EVENT_JOYSTICK_AXIS_MOTION.0,
                SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED.0,
            );
        }
    }

    /// Whether a side took the whole screen a moment ago ([`App::split_takeover`]).
    pub(crate) fn split_taking_over(&mut self) -> bool {
        match self.split_takeover {
            Some(at) if at.elapsed() < SPLIT_TAKEOVER_SETTLE => true,
            Some(_) => {
                self.split_takeover = None;
                false
            }
            None => false,
        }
    }

    /// A stream's exit right after its side took the whole screen: a leave there is the input
    /// that ended the other side, so the side left goes on with its reconnect instead.
    pub(crate) fn split_takeover_exit(&mut self, exit: Exit) -> Exit {
        let taking_over = matches!(exit, Exit::User) && self.split_taking_over();
        let exit = takeover_exit(exit, taking_over);
        if taking_over {
            eprintln!(
                "nightjar: split screen: a leave right after the other side ended is ignored; the side left takes the whole screen"
            );
        }
        exit
    }
}

/// What a side's PC does once the player left its stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LeftFor {
    Quit,
    Update,
}

/// What a player who left a side wants of its PC. A stream that ended by itself, or with the
/// window, wasn't left, and its game keeps running, as it does for the controller settings. The
/// `update` is taken here: the other side's stream ends next, and it isn't for that one's PC.
fn left_for(exit: &Exit, update: &mut bool, settings: bool, quits: bool) -> Option<LeftFor> {
    if !matches!(exit, Exit::User) {
        return None;
    }
    if std::mem::take(update) {
        return Some(LeftFor::Update);
    }
    (quits && !settings).then_some(LeftFor::Quit)
}

/// Whether the other side's start (`starts`) lives through a stream's `exit`: not while it `asks`
/// the player something, nor on a graphics device that was lost, unless it waits for the new
/// device itself.
fn start_goes_on(starts: bool, asks: bool, waits_for_device: bool, exit: &Exit) -> bool {
    waits_for_device || (starts && !asks && !matches!(exit, Exit::RenderDeviceLost(_)))
}

/// The window was closed: a start that waits for a game to close on its PC (`launch`), or for a
/// new graphics device (`reconnect`), would begin in the hidden window once it has what it waits
/// for.
fn give_up_waiting(launch: &mut Option<(u64, i32)>, reconnect: &mut Option<LaunchPlan>) {
    *launch = None;
    *reconnect = None;
}

/// The exit a stream ends with while its side may be taking the whole screen: a leave then is
/// the input that ended the other side, and the side left reconnects across the screen instead.
fn takeover_exit(exit: Exit, taking_over: bool) -> Exit {
    if taking_over && matches!(exit, Exit::User) {
        Exit::Reconnect
    } else {
        exit
    }
}

/// How long after a side took the whole screen the input that ended the other side is ignored.
const SPLIT_TAKEOVER_SETTLE: Duration = Duration::from_millis(1500);

/// Where both sides draw, before the side that presents does: its own half, and the other's half
/// in the same frame. Returns the other side's stream, for it to draw into that frame, and its
/// controllers, which its input filter holds while the frame is presented.
pub(crate) fn split_views<'a>(
    split: Option<&'a mut SplitScreen>,
    presenting: &mut Streaming,
    renderer: *mut SDL_Renderer,
) -> Option<(&'a mut Streaming, &'a mut Gamepads)> {
    let split = split?;
    let (mut w, mut h) = (0, 0);
    // SAFETY: a live renderer.
    unsafe { SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h) };
    let rects = split.rects((w, h));
    // Display planes (KMS): the side that presents holds them, for both sides.
    presenting.set_split_planes(renderer, Some((split.setup.layout, split.current)));
    if split.starting.is_some() && split.other.is_none() {
        // The side playing keeps its half while the other starts.
        presenting.set_split_view(Some(stream::split::SplitView {
            area: stream::split::view_rect(rects[split.current.index()]),
            pq_target: false,
            other_draws_planes_direct: false,
            presents: true,
            clock: None,
        }));
        return None;
    }
    if !split.both_play() {
        return None;
    }
    let (current, other_side) = (split.current, split.current.other());
    let SplitScreen {
        other, other_pads, ..
    } = split;
    let (other, _) = other.as_mut()?;
    // The side that does not present lets go of any planes it held before the other takes them.
    other.set_split_planes(renderer, None);
    presenting.set_split_view(Some(stream::split::SplitView {
        area: stream::split::view_rect(rects[current.index()]),
        pq_target: false,
        other_draws_planes_direct: other.split_draws_planes_direct(),
        presents: true,
        clock: None,
    }));
    other.set_split_view(Some(stream::split::SplitView {
        area: stream::split::view_rect(rects[other_side.index()]),
        pq_target: false,
        other_draws_planes_direct: false,
        presents: false,
        clock: presenting.split_clock(),
    }));
    // On display planes the other side's picture goes on its own plane in the presenting side's
    // commit; else a picture due on either side makes the frame the renderer draws both into.
    if presenting.split_rests(renderer, other) {
        return Some((other, other_pads));
    }
    if !presenting.split_planes_peer(other) && other.split_due(nightjar_core::session::now_us()) {
        presenting.needs_redraw = true;
    }
    Some((other, other_pads))
}

/// The other side draws into the frame the presenting side is making, after its picture and
/// before the overlay, writing PQ where that frame does.
pub(crate) fn split_draw_other(
    other: &mut Streaming,
    presenting: &Streaming,
    renderer: *mut SDL_Renderer,
) {
    if let Some(mut view) = other.split_view() {
        view.pq_target = presenting.split_pq_target();
        other.set_split_view(Some(view));
    }
    other.draw_split_side(renderer);
}

/// How long the frame may wait for events: until either side's next picture.
pub(crate) fn split_wait(wait: stream::Wait, other: stream::Wait) -> stream::Wait {
    match (wait, other) {
        (stream::Wait::For(a), stream::Wait::For(b)) => stream::Wait::For(a.min(b)),
        _ => stream::Wait::Now,
    }
}

fn split_swap_wheel(overlay: &mut super::overlay::StreamOverlay) -> bool {
    overlay.pending_radial_action = None;
    overlay.radial_wheel_pad_style = None;
    overlay.radial_wheel.dismiss(false)
}

#[cfg(test)]
mod tests {
    use super::super::tests::launch_plan;
    use super::*;
    use config::WindowMode;

    #[test]
    fn split_swap_clears_the_first_pads_wheel_before_the_second_can_hold() {
        use nightjar_policy::radial_wheel::{
            HOLD_DELAY_MS, PollAction, StartDownAction, StartUpAction,
        };
        for open in [false, true] {
            let mut overlay = super::super::overlay::StreamOverlay::default();
            let wheel = &mut overlay.radial_wheel;
            assert_eq!(
                wheel.on_start_down(true, 1, false, 0),
                StartDownAction::HoldStart
            );
            if open {
                assert_eq!(wheel.poll(true, HOLD_DELAY_MS), PollAction::OpenWheel);
            }
            assert!(split_swap_wheel(&mut overlay));
            let wheel = &mut overlay.radial_wheel;
            assert_eq!(wheel.poll(true, 500), PollAction::None);
            assert_eq!(
                wheel.on_start_down(true, 2, false, 501),
                StartDownAction::HoldStart
            );
            assert_eq!(wheel.on_start_up(1, 502), StartUpAction::Pass);
            assert_eq!(wheel.on_start_up(2, 503), StartUpAction::Tap);
        }
    }

    #[test]
    fn split_park_releases_the_wheel_when_the_keyboard_side_reconnects() {
        use nightjar_policy::radial_wheel::{HOLD_DELAY_MS, PollAction, Sector};

        for countdown in [false, true] {
            let mut split = split(false, true);
            split.assignments.place(Input::KeyboardMouse, Side::Second);
            split.starting = Some(Side::Second);
            let returning = split.starting.unwrap();
            assert!(split.keyboard_goes_back(returning));
            let mut overlay = super::super::overlay::StreamOverlay::default();
            let wheel = &mut overlay.radial_wheel;
            wheel.on_start_down(true, 1, false, 0);
            assert_eq!(wheel.poll(true, HOLD_DELAY_MS), PollAction::OpenWheel);
            if countdown {
                wheel.start_disconnect_countdown(Sector::Disconnect.place(), 500);
            }
            let mut capture = stream::OverlayCaptureState::default();
            capture.set_radial_wheel(wheel.is_overlay_visible(), true, false);
            assert!(capture.any_open());

            // The parked side has no more overlay frames to restore its capture.
            assert!(split_swap_wheel(&mut overlay));
            let visible = overlay.radial_wheel.is_overlay_visible();
            assert_eq!(capture.set_radial_wheel(visible, false, false), Some(true));
            split.park_pads(&mut Gamepads::default(), returning);
            assert_eq!(split.current, Side::Second);
            assert!(!capture.any_open());
            assert_eq!(overlay.radial_wheel.owner(), None);
        }
    }

    const DISPLAY: (u32, u32) = (3840, 2160);

    /// Split screen on a 4K display, the first side's whole bitrate 80 Mbps and the second's 60.
    fn split(beside: bool, introduced: bool) -> SplitScreen {
        let side = |host| SideSetup {
            host,
            app: 1,
            profile: None,
            audio_output: String::new(),
            microphone: String::new(),
        };
        SplitScreen {
            setup: SplitSetup {
                layout: policy::Layout::SideBySide,
                share: policy::SHARE_EVEN,
                resolution: None,
                bitrate_kbps: 0,
                sides: [side(1), side(2)],
            },
            full: DISPLAY,
            totals: std::cell::Cell::new([80_000, 60_000]),
            window_mode: std::cell::Cell::new(WindowMode::Fullscreen),
            assignments: Assignments::new(),
            current: Side::First,
            other: None,
            other_pads: Gamepads::default(),
            starting: None,
            selector: false,
            introduced,
            keeps_capture: false,
            beside,
            as_it_was: None,
            ends: false,
            ended: None,
            panel: None,
            stick: Default::default(),
            question: None,
        }
    }

    /// A 1080p stream on that display, as it was before split screen.
    fn alone() -> config::Settings {
        config::Settings {
            width: 1920,
            height: 1080,
            native_scale: 75,
            bitrate_kbps: 25_000,
            window_mode: WindowMode::Fullscreen,
            ..Default::default()
        }
    }

    /// As Nightjar goes, the controllers of the side that isn't in `App::pads` are still too.
    #[test]
    fn the_other_sides_controllers_stop_as_nightjar_goes() {
        use sdl3_sys::everything::*;
        use std::sync::atomic::{AtomicU32, Ordering};
        static RUMBLE: AtomicU32 = AtomicU32::new(0);
        unsafe extern "C" fn rumble(_: *mut std::ffi::c_void, low: u16, high: u16) -> bool {
            RUMBLE.store(u32::from(low) << 16 | u32::from(high), Ordering::SeqCst);
            true
        }
        let _sdl = nightjar_desktop_media::sdl::TEST_LOCK.lock().unwrap();
        // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
        unsafe {
            assert!(SDL_Init(SDL_INIT_GAMEPAD));
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.Rumble = Some(rumble);
            let id = SDL_AttachVirtualJoystick(&desc);
            assert!(id.0 != 0, "{}", nightjar_desktop_media::sdl::error());
            let mut split = split(false, true);
            split.other_pads.added(id).unwrap();
            split.other_pads.rumble(0, 7, 8);
            assert_eq!(RUMBLE.load(Ordering::SeqCst), 7 << 16 | 8);
            split.stop_rumble();
            assert_eq!(RUMBLE.load(Ordering::SeqCst), 0);
            split.other_pads.close_all();
            SDL_DetachVirtualJoystick(id);
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }

    /// The keyboard's side drops and the other one is typed into meanwhile: as it returns, what is
    /// held down on the other PC has to come up, since the releases go to the returning one.
    #[test]
    fn the_keyboard_goes_back_to_its_side_as_that_one_returns() {
        let mut split = split(false, true);
        assert!(split.keyboard_goes_back(Side::First));
        assert!(
            !split.keyboard_goes_back(Side::Second),
            "it stays where it is"
        );
        split.assignments.place(Input::KeyboardMouse, Side::Second);
        assert!(split.keyboard_goes_back(Side::Second));
        assert!(!split.keyboard_goes_back(Side::First));
    }

    #[test]
    fn a_stream_that_drops_as_a_second_pc_joins_comes_back_in_its_half() {
        let mut split = split(true, false);
        assert_eq!(split.shape(Side::First, Size::AsItWas), None, "never cut");
        let half = split.side_size();
        let mut settings = alone();
        let shape = split
            .cut_to_half(Side::First, Shape::of(&settings))
            .expect("cut");
        assert_eq!(shape, Shape::new(half, 40_000, WindowMode::Borderless));
        // Alone again before both played, it is what it was, and not the display's size.
        shape.give(&mut settings);
        let was = split.shape(Side::First, Size::AsItWas).expect("kept");
        was.give(&mut settings);
        assert_eq!(Shape::of(&settings), Shape::of(&alone()));
    }

    /// A stream a second PC joined goes back to its own settings once it is alone, after both have
    /// played too: 1080p and the bitrate where the player had set those, and the display's size
    /// where the settings leave it to the display.
    #[test]
    fn a_stream_a_second_pc_joined_goes_back_to_the_size_its_own_settings_say() {
        let display = stream::Display {
            width: DISPLAY.0,
            height: DISPLAY.1,
            refresh_hz: 60.0,
            refresh_reported: true,
        };
        let native = config::Settings {
            width: 0,
            height: 0,
            native_scale: 100,
            ..alone()
        };
        for (settings, (width, height)) in [(alone(), (1920, 1080)), (native, DISPLAY)] {
            let mut split = split(true, false);
            let mut plan = launch_plan(settings);
            plan.bitrate_before_manual = Some(40_000);
            split.starting = Some(Side::Second);
            let now = Shape::of_plan(&plan);
            plan.take_shape(split.cut_to_half(Side::First, now).expect("cut"));
            assert_eq!(plan.bitrate_before_manual, None, "its share of another");
            split.introduced = true;
            // The layout changes, and the stream drops and comes back in its half.
            split.setup.layout = policy::Layout::TopBottom;
            let now = Shape::of_plan(&plan);
            plan.take_shape(split.cut_to_half(Side::First, now).expect("cut again"));
            assert_eq!(split.cut_to_half(Side::First, Shape::of_plan(&plan)), None);
            // The second PC's reconnect fails: this one has the screen alone.
            let after = aftermath::after(split.sides(true), Event::NotStarted);
            let Next::Connects(size) = after.of(Side::First) else {
                panic!("in its half: {after:?}");
            };
            plan.take_shape(split.shape(Side::First, size).expect("its own"));
            let mode = stream::stream_mode(&plan.settings, display);
            assert_eq!((mode.0, mode.1, mode.3), (width, height, 25_000));
            assert_eq!(plan.settings.window_mode, WindowMode::Fullscreen);
            assert_eq!(plan.bitrate_before_manual, Some(40_000), "still set");
        }
    }

    #[test]
    fn launch_profile_uses_game_unless_the_side_explicitly_selects_another() {
        use crate::network::Kind;
        let profiles = config::Profiles {
            active: Some(11),
            entries: [11, 22, 33]
                .map(|id| {
                    let settings =
                        serde_json::from_value(serde_json::json!({"fps": id * 3})).unwrap();
                    config::Profile::new(id, "Test", settings)
                })
                .to_vec(),
            ..Default::default()
        };
        let mut pc = config::HostRecord::default();
        pc.save_app_profile("game", 7, "Game", Some(&profiles.entries[1]));
        let choose = |side: Option<&SplitScreen>| {
            launch_profile(
                side,
                2,
                &profiles,
                pc.app_profile("game", 7, "Game"),
                Kind::Other,
            )
            .map(|p| p.id)
        };
        let preview = |split: &SplitScreen| {
            side_settings(
                &alone(),
                &profiles,
                &pc,
                Some(("game", 7, "Game")),
                split.side(Side::Second).profile,
                Kind::Other,
            )
            .fps
        };
        assert_eq!(choose(None), Some(22));
        let mut split = split(false, true);
        split.starting = Some(Side::Second);
        assert_eq!(choose(Some(&split)), Some(22));
        assert_eq!(preview(&split), 66);
        split.setup.sides[1].profile = Some(33);
        assert_eq!(choose(Some(&split)), Some(33));
        assert_eq!(preview(&split), 99);
    }

    #[test]
    fn turn_off_after_a_full_screen_reconnect_keeps_the_split_sides_profile() {
        use crate::network::Kind;
        use config::NativeDecoding::{Automatic, Off, On};

        let mut main = config::Settings {
            native_decoding: Automatic,
            ..alone()
        };
        let profile = |id, name, choice| {
            let mut own = config::Overrides::default();
            own.capture(
                &config::Settings {
                    native_decoding: choice,
                    ..main.clone()
                },
                &["native_decoding"],
            );
            config::Profile::new(id, name, own)
        };
        let mut profiles = config::Profiles {
            active: Some(11),
            entries: vec![profile(11, "A", On), profile(22, "B", Automatic)],
            ..Default::default()
        };
        let mut split = split(false, true);
        split.starting = Some(Side::Second);
        split.setup.sides[1].profile = Some(22);
        let mut pc = config::HostRecord::default();
        pc.save_app_profile("game", 7, "Game", Some(&profiles.entries[0]));
        let selected = launch_profile(
            Some(&split),
            2,
            &profiles,
            pc.app_profile("game", 7, "Game"),
            Kind::Other,
        )
        .unwrap();
        assert_eq!(selected.id, 22);
        let mut plan = launch_plan(selected.apply(&main));
        plan.host_id = 2;
        plan.profile_id = Some(selected.id);
        assert_eq!(plan.settings.native_decoding, Automatic);
        plan.take_shape(split.shape(Side::Second, Size::Half).unwrap());
        plan.take_shape(split.shape(Side::Second, Size::Whole).unwrap());
        assert_eq!(Shape::of(&plan.settings).size, DISPLAY);
        assert_eq!(profiles.selected(Kind::Other), Some(11));

        let mut live = plan.settings.clone();
        let file = plan.turn_off_native(&mut live, None, &mut profiles, &mut main);
        assert_eq!(file, Some(config::DecoderOverrideFile::Profiles));
        assert_eq!(profiles.entries[0].apply(&main).native_decoding, On);
        assert_eq!(profiles.entries[1].apply(&main).native_decoding, Off);
        assert_eq!(
            (live.native_decoding, plan.settings.native_decoding),
            (Off, Off)
        );

        // A missing side profile must never redirect Turn off to the active one.
        profiles.entries.truncate(1);
        assert!(
            launch_profile(
                Some(&split),
                2,
                &profiles,
                pc.app_profile("game", 7, "Game"),
                Kind::Other
            )
            .is_none()
        );
        assert_eq!(
            launch_profile(
                None,
                2,
                &profiles,
                pc.app_profile("game", 7, "Game"),
                Kind::Other
            )
            .unwrap()
            .id,
            11
        );
        assert_eq!(
            plan.turn_off_native(&mut live, None, &mut profiles, &mut main),
            None
        );
        assert_eq!(profiles.entries[0].apply(&main).native_decoding, On);
    }

    /// The stream a second PC joined drops while that one connects, and waits: beside it, it comes
    /// back in its half, and alone, as the second did not start, as it was.
    #[test]
    fn a_side_that_waited_reconnects_with_the_place_it_has_now() {
        let waits = || {
            let mut split = split(true, false);
            let mut plan = launch_plan(alone());
            plan.resume_bitrate_kbps = Some(9_000);
            split.ended = Some(EndedWhileStarting::Reconnects(Box::new(plan)));
            split
        };
        let mut both = waits();
        let half = both.side_size();
        let plan = both.take_waiting(Side::First, Size::Half).expect("waited");
        assert_eq!(
            Shape::of(&plan.settings),
            Shape::new(half, 40_000, WindowMode::Borderless)
        );
        assert_eq!(plan.resume_bitrate_kbps, None, "of the whole screen");
        assert!(both.take_waiting(Side::First, Size::Half).is_none(), "once");

        let plan = waits().take_waiting(Side::First, Size::AsItWas).unwrap();
        assert_eq!(Shape::of(&plan.settings), Shape::of(&alone()));
        assert_eq!(plan.resume_bitrate_kbps, Some(9_000), "nothing changed");
        let plan = waits().take_waiting(Side::First, Size::Whole).unwrap();
        assert_eq!(Shape::of(&plan.settings).size, DISPLAY);
    }

    #[test]
    fn a_side_in_its_half_keeps_its_bitrate_and_one_from_another_layout_is_cut_again() {
        let mut split = split(false, true);
        let mut settings = alone();
        split
            .shape(Side::Second, Size::Half)
            .unwrap()
            .give(&mut settings);
        settings.bitrate_kbps = 12_345;
        let now = Shape::of(&settings);
        assert_eq!(split.cut_to_half(Side::Second, now), None);
        split.setup.layout = policy::Layout::TopBottom;
        let half = split.side_size();
        assert_eq!(
            split.cut_to_half(Side::Second, now),
            Some(Shape::new(half, 30_000, WindowMode::Borderless))
        );
        assert_eq!(split.as_it_was, None, "no size of its own: alone is whole");
    }

    #[test]
    fn a_side_left_alone_has_the_whole_screen_and_the_windows_own_mode() {
        let split = split(false, true);
        for (side, kbps) in [(Side::First, 80_000), (Side::Second, 60_000)] {
            assert_eq!(
                split.shape(side, Size::Whole),
                Some(Shape::new(DISPLAY, kbps, WindowMode::Fullscreen))
            );
        }
    }

    #[test]
    fn the_sides_stand_where_their_streams_and_starts_do() {
        use State::*;
        let mut split = split(true, false);
        let states = |split: &SplitScreen, presents| split.sides(presents).states;
        split.starting = Some(Side::Second);
        assert_eq!(states(&split, true), [Plays, Connects]);
        // The first side drops: gone for good until there is a plan to reconnect.
        split.ended = Some(EndedWhileStarting::Gone);
        assert_eq!(states(&split, false), [Gone, Connects]);
        // The second plays now.
        split.current = Side::Second;
        assert_eq!(states(&split, true), [Gone, Connects]);
        split.starting = Some(Side::First);
        assert_eq!(states(&split, true), [Connects, Plays]);
        // The very first start.
        split.starting = Some(Side::First);
        split.current = Side::First;
        split.ended = None;
        assert_eq!(states(&split, false), [Connects, NotYet]);
        assert!(split.sides(false).first_as_it_was);
        assert!(split.sides(false).first_uncut);
        split.cut_to_half(Side::First, Shape::of(&alone()));
        assert!(split.sides(false).first_as_it_was);
        assert!(!split.sides(false).first_uncut);
    }

    /// Two controllers, one on each side, and one of them is unplugged and plugged in again: it
    /// plays on its side again, whichever side has the screen, and also while its side reconnects.
    #[test]
    fn a_controller_plugged_in_again_is_back_on_its_side() {
        let event = |kind, id| device_event(kind, SDL_JoystickID(id));
        for current in Side::BOTH {
            for its_side in Side::BOTH {
                let mut split = split(false, true);
                split.current = current;
                // The other side is away: it reconnects.
                split.starting = Some(current.other());
                split.assignments.place(Input::Pad(1), its_side);
                split.assignments.place(Input::Pad(2), its_side.other());
                split.pad_of_other(&event(SDL_EVENT_GAMEPAD_REMOVED, 1));
                assert_eq!(split.assignments.side_of(Input::Pad(1)), None);
                // SDL gives it another number.
                let came = split.pad_of_other(&event(SDL_EVENT_GAMEPAD_ADDED, 3));
                assert_eq!(split.assignments.side_of(Input::Pad(3)), Some(its_side));
                assert_eq!(came.map(|pad| pad.0), (its_side != current).then_some(3));
            }
        }
        // Until both have played, the one set there is has every controller.
        let mut split = split(true, false);
        split.assignments.place(Input::Pad(1), Side::First);
        let came = split.pad_of_other(&event(SDL_EVENT_GAMEPAD_ADDED, 2));
        assert!(came.is_none());
    }

    /// Both sides lost the graphics device: the first waits for the new one, and the other for it.
    #[test]
    fn a_start_goes_on_unless_it_asks_or_its_graphics_device_is_gone() {
        let lost = || Exit::RenderDeviceLost("the driver was reset".to_owned());
        assert!(start_goes_on(true, false, false, &Exit::Terminated(-1)));
        assert!(!start_goes_on(true, true, false, &Exit::Terminated(-1)));
        assert!(!start_goes_on(true, false, false, &lost()));
        assert!(!start_goes_on(false, false, false, &Exit::Terminated(-1)));
        assert!(start_goes_on(false, false, true, &lost()));
    }

    #[test]
    fn nothing_that_waited_starts_in_a_window_that_was_closed() {
        let mut launch = Some((2, 7));
        let mut reconnect = Some(launch_plan(alone()));
        give_up_waiting(&mut launch, &mut reconnect);
        assert_eq!(launch, None, "its PC's answer to the quit would start it");
        assert!(reconnect.is_none());
    }

    /// The PC of a side that waited for the other's start hears of its own controllers, not of
    /// those of the side that has just begun.
    #[test]
    fn a_reconnect_tells_its_pc_of_the_controllers_of_its_own_side() {
        let mut pads = Gamepads::default();
        let mut own = |split: Option<&mut SplitScreen>| {
            let addr = std::ptr::from_ref(&pads);
            std::ptr::eq(connecting_pads(split, &mut pads), addr)
        };
        let mut split = split(false, true);
        split.current = Side::Second;
        for (starting, presenting_side_connects) in [
            (Some(Side::Second), true),
            (Some(Side::First), false),
            (None, true),
        ] {
            split.starting = starting;
            assert_eq!(
                own(Some(&mut split)),
                presenting_side_connects,
                "{starting:?}"
            );
        }
        assert!(own(None));
        // Before both have played, every controller is in the one set.
        split.introduced = false;
        split.starting = Some(Side::First);
        assert!(own(Some(&mut split)));
    }

    /// Whoever takes split screen down elsewhere forgets the other side's controllers, which then
    /// do nothing until they are plugged in again.
    #[test]
    fn split_screen_is_taken_down_in_one_place() {
        let sources = [
            include_str!("split.rs"),
            include_str!("session.rs"),
            include_str!("launch.rs"),
            include_str!("launcher.rs"),
            include_str!("renderer.rs"),
            include_str!("command.rs"),
            include_str!("../app.rs"),
        ];
        let count = |what: [&str; 2]| -> usize {
            let what = what.concat();
            sources.iter().map(|s| s.matches(&what).count()).sum()
        };
        assert_eq!(count(["self.split", ".take()"]), 1, "App::split_over");
        assert_eq!(count(["self.split", " = None"]), 0);
    }

    /// The stream that no longer presents gets no answer for its last present to wait for.
    #[test]
    fn a_side_that_steps_aside_is_told() {
        let source = include_str!("split.rs").replace("\r\n", "\n");
        let hand_over = ["split.other", " = "].concat();
        let told = ["s.steps", "_aside();"].concat();
        let mut count = 0;
        for after in source.split(&hand_over).skip(1) {
            let end = after.find("\n    }\n").expect("the function's end");
            assert!(after[..end].contains(&told), "{}", &after[..80]);
            count += 1;
        }
        assert_eq!(count, 2, "it left, and the sides were swapped");
    }

    #[test]
    fn a_push_of_a_stick_counts_once_until_it_is_let_go() {
        let mut last = Default::default();
        assert_eq!(stick_pushed(&mut last, 0, 30_000), Some(1));
        assert_eq!(stick_pushed(&mut last, 0, 32_000), None, "still held");
        assert_eq!(stick_pushed(&mut last, 0, 15_000), None, "on its way back");
        assert_eq!(stick_pushed(&mut last, 0, 25_000), None, "never let go");
        assert_eq!(stick_pushed(&mut last, 0, 0), None);
        assert_eq!(stick_pushed(&mut last, 0, 25_000), Some(1), "pushed again");
        assert_eq!(stick_pushed(&mut last, 0, -25_000), Some(-1));
        assert_eq!(
            stick_pushed(&mut last, 1, -25_000),
            Some(-1),
            "another axis"
        );
    }

    #[test]
    fn the_other_sides_guide_takes_the_panel_but_a_join_waits_while_it_is_taken() {
        for taken in [true, false] {
            assert!(other_takes_panel(true, false, taken));
            assert!(other_takes_panel(true, true, taken));
            assert_eq!(other_takes_panel(false, true, taken), !taken);
            assert!(!other_takes_panel(false, false, taken));
        }
    }

    #[test]
    fn with_a_and_b_swapped_the_other_button_confirms() {
        assert!(confirm_button(false) == SDL_GAMEPAD_BUTTON_SOUTH);
        assert!(confirm_button(true) == SDL_GAMEPAD_BUTTON_EAST);
    }

    #[test]
    fn only_a_side_the_player_left_quits_its_game() {
        let quits = |exit| left_for(&exit, &mut false, false, true);
        assert_eq!(quits(Exit::User), Some(LeftFor::Quit));
        for ended in [
            Exit::Ended(None),
            Exit::Ended(Some("The PC ended the stream.".to_owned())),
            Exit::Terminated(-1),
            Exit::CloseWindow,
        ] {
            assert_eq!(quits(ended), None);
        }
        assert_eq!(left_for(&Exit::User, &mut false, false, false), None);
    }

    #[test]
    fn an_update_goes_to_the_pc_of_the_side_left_for_it_and_not_to_the_other() {
        let mut update = true;
        let left = left_for(&Exit::User, &mut update, false, true);
        assert_eq!(left, Some(LeftFor::Update));
        assert!(!update, "the end of the other side's stream would take it");
    }

    #[test]
    fn a_side_left_for_the_controller_settings_keeps_its_game_running() {
        assert_eq!(left_for(&Exit::User, &mut false, true, true), None);
    }

    #[test]
    fn a_leave_right_after_the_other_side_ended_is_the_side_left_taking_the_screen() {
        assert!(matches!(takeover_exit(Exit::User, true), Exit::Reconnect));
        // Afterwards a leave is a leave, and other ends are what they are.
        assert!(matches!(takeover_exit(Exit::User, false), Exit::User));
        assert!(matches!(
            takeover_exit(Exit::CloseWindow, true),
            Exit::CloseWindow
        ));
        assert!(matches!(
            takeover_exit(Exit::Reconnect, true),
            Exit::Reconnect
        ));
    }

    #[test]
    fn the_other_split_sides_plan_is_found_for_sharing_commands() {
        let mut first = launch_plan(alone());
        first.host_id = 11;
        let mut second = launch_plan(alone());
        second.host_id = 22;
        let mut split = split(false, false);
        split.current = Side::First;
        split.starting = Some(Side::First);
        assert!(other_side_plan(Some(&split), None, None).is_none());
        // The second side starts beside the first, which is streaming.
        split.starting = Some(Side::Second);
        assert!(std::ptr::eq(
            other_side_plan(Some(&split), Some(&first), None).unwrap(),
            &first
        ));
        // The first side starts again beside the second, which is streaming.
        split.current = Side::Second;
        split.starting = Some(Side::First);
        assert!(std::ptr::eq(
            other_side_plan(Some(&split), Some(&second), None).unwrap(),
            &second
        ));
        // The first side dropped while the second starts and waits to reconnect.
        split.current = Side::First;
        split.starting = Some(Side::Second);
        split.ended = Some(EndedWhileStarting::Reconnects(Box::new(first.clone())));
        assert_eq!(
            other_side_plan(Some(&split), None, None).unwrap().host_id,
            11
        );
        split.ended = None;
        assert!(other_side_plan(Some(&split), None, None).is_none());
        // The starting side presents and its other side is beside it.
        split.current = Side::Second;
        split.starting = Some(Side::Second);
        assert!(std::ptr::eq(
            other_side_plan(Some(&split), None, Some(&first)).unwrap(),
            &first
        ));
    }
}
