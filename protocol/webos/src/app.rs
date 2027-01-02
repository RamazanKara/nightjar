//! The TV app around Nightjar's own interface: the desktop app's launcher
//! (`nightjar_desktop_ui::ui::Launcher`, its Home, PCs, game pages, Settings and dialogs) drawn
//! with egui, fed with the TV's PCs and covers, and the commands it returns carried out here with
//! the engine's host code and the TV's decoder. During a stream the window is transparent over the
//! video plane and shows the desktop's statistics capsule, toasts and Control Center.
//!
//! Submodules:
//! - [`input`]: SDL remote, keyboard, mouse, gamepad, and stream on-screen keyboard handling.
//! - [`command`]: launcher commands, host power/pairing/records, and stream launching.
//! - [`session`]: active stream controls, Control Center actions, host audio/guests, and shortcuts.
//! - [`events`]: worker event pump, screensaver policy, launch curtain tracking, and stream stats.
//! - [`overlay`]: stream HUD, launch curtain, and Control Center overlay UI.
//! - [`tips`]: what a stream leaves for the stream tips, and Home's card.
//! - [`render`]: main-loop sleep scheduling, egui frame dispatch, and cover texture LRU eviction.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use nightjar_core::internet::{self, networks};
use nightjar_core::session::Interrupt;
use nightjar_core::wol::Wakes;
use nightjar_desktop_config::config::{MouseMode, Settings, Store};
use nightjar_desktop_config::stream_types::Display;
use nightjar_desktop_ui::hosts_model::{
    Apps, Host as UiHost, Hosts as UiHosts, Reach, merge_native,
};
use nightjar_desktop_ui::input_source::InputSource;
use nightjar_desktop_ui::nav_repeat::NavRepeat;
use nightjar_desktop_ui::pads_view::PadsView;
use nightjar_desktop_ui::platform_hooks::{PRIVATE_NETWORKS, PrivateNetworks};
use nightjar_desktop_ui::ui::{Command, ConnectingView, Launcher};
use nightjar_policy::hosts::HostReachState;
use nightjar_policy::http::{App as HostApp, Feature, ServerInfo};
use nightjar_policy::internet_path::InternetPath;

use crate::hosts::Hosts;
use crate::keyboard::Keyboard;
use crate::logf;
use crate::pads::Pads;
use crate::sdl::Sdl;
use crate::stream::{self, LaunchIntent, Running};

mod command;
mod events;
mod input;
mod open_play;
mod overlay;
mod render;
mod session;
#[cfg(test)]
mod tests;
mod tips;

pub(crate) use input::background_after;
use overlay::Overlay;

// Store calls its process-wide hook on reads and saves, including the save on leaving the app.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

pub(crate) fn in_background() -> bool {
    BACKGROUND.load(Ordering::Relaxed)
}

fn memberships_enabled(on: bool) -> bool {
    on && !in_background()
}

pub(crate) fn internet_play(on: bool) {
    internet::set_enabled(on);
    networks::set_enabled(memberships_enabled(on));
}

fn network_background(background: bool) {
    if background {
        nightjar_desktop_ui::platform_hooks::hide_network_login();
    }
    BACKGROUND.store(background, Ordering::Relaxed);
    networks::set_enabled(memberships_enabled(internet::enabled()));
}

fn open_networks(store: &Store) {
    // The shared loader gates SDK activation. Keep saved profiles removable on downgrade.
    if store.is_read_only() {
        return;
    }
    if let Err(error) = networks::init_with_name(store.dir(), Some(crate::DEVICE_NAME)) {
        logf!("could not open private networks: {error}");
        return;
    }
    let _ = PRIVATE_NETWORKS.set(PrivateNetworks {
        tailscale: networks::available("tailscale"),
        zerotier: networks::available("zerotier"),
        configure: networks::configure,
        remove: networks::remove,
        status: networks::status,
        // The TV shows a QR code in the settings panel.
        sign_in: |_| Err("Could not open the link".into()),
        login_again: networks::login_again,
    });
}

/// Maximum number of ready box-art GPU textures retained in VRAM on the TV before LRU eviction.
const MAX_COVER_TEXTURES: usize = 56;
/// The same for wide art, which only the game on the stage shows.
const MAX_WIDE_TEXTURES: usize = 5;
/// Wait before retrying a cover whose fetch failed transiently (offline PC or network error).
const ART_RETRY_INTERVAL: Duration = Duration::from_secs(30);
/// Keep the TV screen awake for 5 minutes after controller input or stream end (matching desktop).
const LAUNCHER_AWAKE: Duration = Duration::from_secs(5 * 60);

/// Sends a worker event to the main thread and wakes `SDL_WaitEventTimeout` if active.
pub fn send_event(tx: &Sender<Event>, event: Event) -> bool {
    let ok = tx.send(event).is_ok();
    if ok {
        crate::sdl::wake();
    }
    ok
}

/// A PC found at an address the player typed.
pub struct AddedPc {
    pub uuid: String,
    pub name: String,
}

/// What worker threads report to the main thread.
pub enum Event {
    HostsChanged,
    /// What the TV says of its panel, which "native" streams follow.
    Panel {
        display: Display,
        hdr: bool,
    },
    /// A USB mouse is now read directly (`crate::usb_mouse`): the TV's pointer can go for good.
    MouseTaken,
    /// The TV's menu language, which "System default" follows.
    SystemLanguage(String),
    #[cfg(any(feature = "root", test))]
    Rooted(crate::rooted::News),
    /// The answer to a PC added by hand, with the address as it was typed.
    Added {
        address: String,
        result: Result<AddedPc, String>,
    },
    /// The PC answers with a new certificate where it was, and the player wants to pair it again.
    PairAgain {
        uuid: String,
    },
    /// Pairing `attempt` with a PC ended (`crate::pairing::Attempts`).
    Paired {
        uuid: String,
        attempt: u64,
        result: Result<(), String>,
    },
    /// The PC's games and its server info (boxed: the info is large beside the other events).
    Apps {
        uuid: String,
        cancel: nightjar_core::hosts::poll::PollCancel,
        result: Result<(Vec<HostApp>, Box<ServerInfo>), String>,
    },
    Cover {
        uuid: String,
        app_id: i32,
        version: String,
        image: egui::ColorImage,
        prepared: nightjar_desktop_ui::ambient::PreparedCover,
    },
    CoverMissing {
        uuid: String,
        app_id: i32,
        version: String,
    },
    CoverFailed {
        uuid: String,
        app_id: i32,
        version: String,
    },
    /// A game's wide art with the soft copy a stage puts behind it; None when the PC has none.
    WideArt {
        uuid: String,
        app_id: i32,
        version: String,
        art: Option<(
            egui::ColorImage,
            nightjar_desktop_ui::ambient::PreparedCover,
        )>,
    },
    WideArtFailed {
        uuid: String,
        app_id: i32,
        version: String,
        /// It was asked for as the small copy in a card.
        card: bool,
    },
    /// The small copy of a game's wide art for a wide card; None when the PC has none.
    CardArt {
        uuid: String,
        app_id: i32,
        version: String,
        image: Option<egui::ColorImage>,
    },
    /// The 6-digit visual confirmation code for an in-flight v2 invite.
    InviteCode(String),
    /// An invite opened: the PC reached and paired, or why not.
    Invited {
        result: Result<(String, String), String>,
    },
    /// A host's native API read (Rubylight): its capabilities, library, session and more.
    Native {
        uuid: String,
        result: Result<Box<crate::hosts::NativeRead>, String>,
    },
    Quit {
        uuid: String,
        result: Result<(), String>,
    },
    /// The PC's answer to a Disconnect or Terminate tile.
    ControlAction {
        uuid: String,
        result: Result<(), String>,
    },
    /// Update now was sent for the game `title`; true when its `store` was asked.
    GameUpdate {
        uuid: String,
        store: String,
        title: String,
        result: Result<bool, String>,
    },
    /// A detached native session action completed on the PC; refresh host state and game list.
    RefreshHost {
        uuid: String,
    },
    /// The wake packets of wake `run` for the PC `host` went out, or none could.
    Woke {
        host: u64,
        run: u64,
        result: Result<(), String>,
    },
    Stage {
        session_id: u64,
        stage: String,
    },
    StreamStarted {
        session_id: u64,
        running: Box<Running>,
    },
    /// The PC asks to confirm closing the running game before starting this one.
    /// `played`: the game that would close, when another device plays it.
    ConfirmReplace {
        session_id: u64,
        played: Option<nightjar_policy::http::PlayingOn>,
        pause: Option<Box<stream::PauseStart>>,
    },
    StreamFailed {
        session_id: u64,
        message: String,
        failure: stream::StartFailure,
    },
    /// The game to resume is another device's now.
    StreamMoved {
        session_id: u64,
        device: String,
    },
    /// Another device plays on the PC: whether to ask before the start goes on.
    PlayedElsewhere {
        session_id: u64,
        read: Box<nightjar_policy::http::StreamMove>,
    },
    AccessEnded {
        session_id: u64,
    },
    /// The stream is over, with the reason when it was not ended as asked.
    StreamEnded {
        session_id: u64,
        code: i32,
        reason: Option<String>,
    },
    Rumble {
        session_id: u64,
        controller: u16,
        low: u16,
        high: u16,
    },
    /// The same for the motors in the triggers.
    TriggerRumble {
        session_id: u64,
        controller: u16,
        left: u16,
        right: u16,
    },
    /// The colour a game gives a controller's light.
    Led {
        session_id: u64,
        controller: u16,
        rgb: [u8; 3],
    },
    /// Adaptive trigger effect for a DualSense controller.
    AdaptiveTriggers {
        session_id: u64,
        controller: u16,
        event_flags: u8,
        type_left: u8,
        type_right: u8,
        left: [u8; 10],
        right: [u8; 10],
    },
    ConnectionPoor {
        session_id: u64,
        poor: bool,
    },
    /// The PC's answer to a bitrate change: the rate it now streams at.
    Bitrate {
        session_id: u64,
        result: Result<u32, String>,
    },
    HealthTrial {
        session_id: u64,
        outcome: nightjar_core::http::bitrate_trial::TrialOutcome,
    },
    LinkNotice {
        session_id: u64,
        notice: rubylight_protocol::control::LinkNotice,
    },
    /// The same over the control stream (0x553C), or the answer to the question at its start.
    RateChange {
        session_id: u64,
        result: rubylight_protocol::rate_change::RateChangeResult,
    },
    /// The host's launch curtain state (control message 0x5548).
    Curtain {
        session_id: u64,
        state: rubylight_protocol::launch_curtain::CurtainState,
    },
    /// A PC page's worker has an answer (`pages`), which the page takes in when it is drawn.
    PageAnswered,
    /// A line to show from a worker.
    Toast(String),
    /// A change to the PC list that a worker or the host manager could not save.
    SaveFailed {
        what: &'static str,
        error: std::io::Error,
    },
    /// The PC asks for a controller's motion sensor at `rate_hz` (0 stops it).
    Motion {
        session_id: u64,
        controller: u16,
        kind: u8,
        rate_hz: u16,
    },
    GuestsChanged {
        session_id: u64,
    },
    /// The PC's guests on this game, read or changed.
    Guests {
        session_id: u64,
        answer: crate::guests::GuestsAnswer,
    },
    /// What the PC knows of the stream, read for the Control Center or after a Doctor's step.
    Doctor {
        session_id: u64,
        answer: crate::doctor::DoctorAnswer,
    },
    /// The PC's night mode and headphone surround, read or changed.
    HostAudio {
        session_id: u64,
        answer: crate::extras::AudioAnswer,
    },
    /// A sleep, restart, shut down or host update worker's answer.
    Power(crate::power::Answer),
    /// The PC's answer to approving or denying a device waiting to pair.
    PairingAnswer {
        uuid: String,
        request: String,
        name: String,
        denied: bool,
        result: Result<(), String>,
    },
    /// Quick Suspend's state or refusal (0x554B).
    Suspend {
        session_id: u64,
        report: rubylight_protocol::quick_suspend::HostState,
    },
    /// A text field on the PC got or lost the focus (0x553B).
    TextField {
        session_id: u64,
        kind: rubylight_protocol::text_input::NoticeKind,
    },
    /// Instant Replay's state, and a clip the PC saved (0x554A).
    ReplayState {
        session_id: u64,
        report: rubylight_protocol::stream_dvr::HostState,
    },
    ReplayClip {
        session_id: u64,
        clip: rubylight_protocol::stream_dvr::ClipResult,
    },
}

impl Event {
    /// Session id for events belonging to an active or starting stream (excluding connect
    /// lifecycle events). Buffered while `Connecting` so early startup control events are
    /// replayed in order once `StreamStarted` transitions `running`.
    fn stream_session_id(&self) -> Option<u64> {
        match self {
            Event::AccessEnded { session_id }
            | Event::StreamEnded { session_id, .. }
            | Event::Rumble { session_id, .. }
            | Event::TriggerRumble { session_id, .. }
            | Event::Led { session_id, .. }
            | Event::AdaptiveTriggers { session_id, .. }
            | Event::Motion { session_id, .. }
            | Event::ConnectionPoor { session_id, .. }
            | Event::Bitrate { session_id, .. }
            | Event::HealthTrial { session_id, .. }
            | Event::LinkNotice { session_id, .. }
            | Event::RateChange { session_id, .. }
            | Event::Curtain { session_id, .. }
            | Event::GuestsChanged { session_id }
            | Event::Guests { session_id, .. }
            | Event::Doctor { session_id, .. }
            | Event::HostAudio { session_id, .. }
            | Event::Suspend { session_id, .. }
            | Event::TextField { session_id, .. }
            | Event::ReplayState { session_id, .. }
            | Event::ReplayClip { session_id, .. } => Some(*session_id),
            _ => None,
        }
    }
}

/// Which host, game, and launch intent a connection attempt or active stream belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LaunchSpec {
    host: u64,
    app: i32,
    intent: LaunchIntent,
}

impl LaunchSpec {
    /// Only a solo game on the same PC can return from a local decoder failure.
    /// Never reuse a previous Continue here or Quit game confirmation.
    fn video_rejoin(
        self,
        pc: Option<&str>,
        game: &HostApp,
        failed: &stream::FailedPicture,
    ) -> Option<Self> {
        use nightjar_policy::http::{AppControl, AppRole};
        (!self.intent.control_tile
            && !self.intent.join_running
            && pc == Some(failed.pc_uuid.as_str())
            && game.id == self.app
            && game.uuid == failed.game_uuid
            && game.role(false) == AppRole::Stream
            && game.control == AppControl::None)
            .then(|| self.again())
    }

    /// The way back to this stream: it resumes the game, beside another device's stream if it was
    /// so before, and never starts or replaces one. A control tile starts again beside the game.
    fn again(self) -> Self {
        if self.intent.control_tile {
            return Self {
                intent: LaunchIntent {
                    control_tile: true,
                    ..Default::default()
                },
                ..self
            };
        }
        Self {
            intent: LaunchIntent {
                resume_only: true,
                join_running: self.intent.join_running,
                ..Default::default()
            },
            ..self
        }
    }
}

/// A start in progress: what the launcher's connecting scene shows, and how to stop it.
struct Connecting {
    session_id: u64,
    view: ConnectingView,
    interrupt: Interrupt,
    launch: LaunchSpec,
    /// Brings back a stream that dropped, on its own.
    recovering: bool,
    /// A one-time Pause and play choice cannot become a normal retry.
    guarded: bool,
    /// The connecting screen says so while no controller is connected.
    wants_controller: bool,
    /// The size, rate and bitrate asked for, on the card of a start that fails.
    mode: String,
    /// Session-scoped events received while `Session::start` was finishing, replayed right after
    /// `Event::StreamStarted`.
    pending_events: Vec<Event>,
}

pub struct App<'a> {
    sdl: &'a Sdl,
    egui: egui::Context,
    hosts: Hosts,
    store: Store,
    launcher: Launcher,
    model: UiHosts,
    /// The interface's PC ids, by the PC's unique id.
    ids: HashMap<String, u64>,
    /// Each sleep or PC power offer's token time, by its `ask`, with the wall clock the
    /// interface's copy drops.
    handed: HashMap<u64, nightjar_core::hosts::power::Handed>,
    next_id: u64,
    pads_view: PadsView,
    multichannel: bool,
    legacy_panel_limits: bool,
    pads: Pads,
    /// The TV's on-screen keyboard for text fields.
    keyboard: Keyboard,
    /// The TV's keyboard is up during a stream, its text going to the PC (the Keyboard tile, or a
    /// text field on the PC).
    stream_keyboard: bool,
    /// Whether a text field on the PC opened it.
    text_follow: crate::text_follow::TextFollow,
    /// "Auto-open keyboard for text fields", snapshotted for the active stream.
    stream_follows_text: bool,
    /// This stream has said what the keyboard is for.
    keyboard_explained: bool,
    /// Mouse mode snapshotted for the active stream (honouring PC/game overrides).
    stream_mouse_mode: MouseMode,
    /// Mouse speed and the side buttons snapshotted for the active stream, as above.
    stream_mouse_speed: crate::input::MouseSpeed,
    stream_mouse_nav_buttons: bool,
    /// Controllers is Off for the stream: what the Control Center says to a connected controller.
    stream_controllers_off: Option<String>,
    /// Send system keys snapshotted for the active stream (honouring PC/game overrides).
    stream_capture_system_keys: bool,
    /// Auto-reconnect snapshotted for the active stream (honouring PC/game overrides).
    stream_auto_reconnect: bool,
    /// What the running stream shows over its picture, from its own effective settings.
    stream_shows: overlay::StreamShows,
    /// Nothing was pressed since the start, so Home may still take the place of the PC list once a
    /// PC's library is there to show ([`events::opens_home`]).
    just_started: bool,
    /// True on webOS 9 (webOS 24) and newer where SDL's hidden cursor surface freezes the TV cursor.
    avoid_sdl_cursor_hide: bool,
    /// The pointer, relative mouse, Meta key and USB mice as they are set for the stream.
    stream_input: input::StreamInput<crate::usb_mouse::UsbMouse>,
    /// Those that sent keys during the running stream.
    usb_keyboards: crate::usb_mouse::Keyboards,
    pad_grab: crate::pad_grab::PadGrab,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    /// Input for the next egui frame.
    input: Vec<egui::Event>,
    commands: Vec<Command>,
    next_session_id: u64,
    connecting: Option<Connecting>,
    failed: Option<LaunchSpec>,
    /// When Home looks for its stream tip again (`tip_step`).
    tip_due: tips::Due,
    /// The PC being woken: packets go out again until it answers, as on the desktop.
    waking: Wakes,
    open_play: Option<open_play::Start>,
    /// When the PC being woken was last asked whether it is there.
    wake_checked: Option<Instant>,
    /// A launch waiting on `Dialog::ConfirmReplace` before replacing another running game.
    pending_replace: Option<(LaunchSpec, Option<Box<stream::PauseStart>>)>,
    running: Option<Running>,
    /// The PC and game of the running stream, for Reconnect.
    running_launch: Option<LaunchSpec>,
    /// Windows virtual keys currently held down on the PC during a stream, released on menu/end.
    held_keys: BTreeSet<u16>,
    /// Mouse buttons currently held down on the PC during a stream, released on menu/end.
    overlay: Overlay,
    /// The size the pointer's positions are measured against, as the PC is told.
    window: (i32, i32),
    /// Points per pixel of the last frame, to place the pointer.
    points_per_pixel: f32,
    input_source: InputSource,
    /// The remote or a USB keyboard, whichever pressed a key of its own last (`input::key_device`).
    key_device: InputSource,
    /// OK held on something with options (Hold OK).
    held_ok: crate::input::HeldOk,
    /// Another app covers Nightjar. SDL still reads the controllers then, for the app in front.
    background: bool,
    pub quit: bool,
    /// The player was told that a change could not be saved (`save_failed`).
    save_failed_told: bool,
    dirty: bool,
    /// Next egui repaint deadline (`None` when egui reported `Duration::MAX`).
    repaint_at: Option<Instant>,
    /// Short window after Guide/Back press during streaming where `guide_tick` needs timely wakes.
    guide_check_until: Option<Instant>,
    /// The D-pad and stick directions held in the interface, which step again.
    nav_repeat: NavRepeat,
    /// Monotonic launcher frame counter and per-texture last-used frame for VRAM cover LRU eviction.
    art_frame: u64,
    art_used: HashMap<egui::TextureId, u64>,
    art_landed: bool,
    /// Keeps the TV screen awake for 5 minutes after controller input or stream end (`nightjar#295`).
    launcher_awake_until: Option<Instant>,
    /// Tracks stream active transitions so ending a stream extends the launcher awake window.
    was_streaming: bool,
    /// Last applied screensaver-inhibit state so `SDL_DisableScreenSaver`/`Enable` stays idempotent.
    screen_awake_applied: Option<bool>,
    /// Last applied host-polling pause state, reconciled in `pump` (see `sync_host_polling`).
    polling_paused: bool,
    /// Active NDL HDR10 video plane for `Screen::HdrCalibration`.
    hdr_cal: crate::hdr_calibration::Presenter,
    /// What only Nightjar Root does; nothing in the ordinary app.
    rooted: crate::rooted::Rooted,
}

impl<'a> App<'a> {
    pub fn new(sdl: &'a Sdl, multichannel: bool, egui: egui::Context) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        // The panel's size and rate arrive from a thread (`Event::Panel`); 4K60 until then,
        // or 1080p60 on a TV older than webOS 5, which its NDL tells where the version can't be
        // read.
        let path = crate::ndl::media_path();
        let webos_major = match path {
            crate::ndl::MediaPath::Legacy => Some(4),
            _ => crate::settings::webos_major(),
        };
        let avoid_sdl_cursor_hide = crate::settings::avoids_sdl_cursor_hide(webos_major);
        if avoid_sdl_cursor_hide {
            sdl.hint("SDL_MOUSE_RELATIVE_CURSOR_VISIBLE", "1");
            logf!(
                "webOS {}: skipping SDL transparent cursor surface to avoid Magic Remote pointer freezes",
                webos_major.unwrap_or_default()
            );
        }
        let probe = sdl.panel_probe();
        let panel_tx = tx.clone();
        let _ = std::thread::Builder::new().name("panel".into()).spawn(move || {
            let (panel, refresh_hz) = probe();
            let display = crate::settings::tv_display(panel, refresh_hz, webos_major);
            logf!(
                "panel {panel:?} at {refresh_hz:?} Hz: native streams {}x{}, automatic frame rate {}",
                display.width,
                display.height,
                display.refresh_hz
            );
            // Deliver the native size and rate without waiting for another Luna answer.
            let report = |support| {
                let hdr = crate::settings::recommended_hdr(path, display, support);
                send_event(&panel_tx, Event::Panel { display, hdr });
            };
            report(None);
            if path == crate::ndl::MediaPath::DirectMedia
                && let Some(supported) = crate::settings::hdr10_support()
            {
                report(Some(supported));
            }
        });
        crate::locale::ask(&tx);
        let display = crate::settings::tv_display(None, None, webos_major);
        let dir = crate::paths::data_dir();
        // The TV app's own settings before the shared catalog: cleared, not carried over.
        let _ = std::fs::remove_file(dir.join("webos_settings.json"));
        let first_start = !dir.join("settings.json").exists();
        let store = Store::at(dir).map_err(|e| e.to_string())?;
        let mut settings: Settings = store.webos_settings();
        if !settings.stream_tips
            && let Err(error) = store.disable_tips(std::iter::empty())
        {
            logf!("could not finish disabling stream tips: {error}");
        }
        // Last of what can fail: it starts polling the PCs.
        let hosts = Hosts::open(tx.clone())?;
        let rooted = crate::rooted::Rooted::start(store.dir(), &settings, &tx);
        // The recovery dialog has its own event loop. Wait until startup has
        // succeeded before allowing provider workers to follow the saved switch.
        open_networks(&store);
        networks::set_enabled(memberships_enabled(settings.internet_play));
        let mut first_save = Ok(());
        if first_start {
            settings.ui_zoom = crate::settings::tv_zoom_percent();
            first_save = store.save_settings(&settings);
        }
        let mut launcher = Launcher::new(settings, store.profiles(), store.shortcuts(), display);
        launcher.start_plugins(&store, false, None);
        // Settings leaves out what only the desktop app does with a stream.
        launcher.tv = true;
        // Interface scale's Auto, which Reset all settings goes back to, is the size of a first start.
        launcher.auto_zoom = Some(crate::settings::tv_zoom_percent());
        // Favourite and hidden games and hidden PCs, as the desktop keeps them (favourites.json,
        // hidden_games.json, hidden-devices.json).
        launcher.favourites = store.favourites();
        launcher.hidden_games = store.hidden_games();
        launcher.hidden_devices = store.hidden_devices();
        launcher.hdr_display = crate::settings::recommended_hdr(path, display, None);
        launcher.hdr_calibration_store = store.hdr_calibrations();
        launcher.current_display_id = "builtin".into();
        launcher.current_display_name = crate::hdr_calibration::display_name();
        launcher.input_source = InputSource::Remote;
        egui.options_mut(|o| o.zoom_with_keyboard = false);
        let waker: nightjar_desktop_config::hosts_types::Waker = Arc::new(|| {});
        let mut app = Self {
            sdl,
            egui,
            hosts,
            store,
            launcher,
            model: UiHosts::without_discovery(Vec::new(), waker),
            ids: HashMap::new(),
            handed: HashMap::new(),
            next_id: 0,
            pads_view: PadsView::default(),
            multichannel,
            legacy_panel_limits: crate::settings::legacy_panel_limits(webos_major),
            pads: Pads::default(),
            keyboard: Keyboard::default(),
            stream_keyboard: false,
            text_follow: Default::default(),
            stream_follows_text: true,
            keyboard_explained: false,
            stream_mouse_mode: MouseMode::Capture,
            stream_mouse_speed: crate::input::MouseSpeed::default(),
            stream_mouse_nav_buttons: true,
            stream_controllers_off: None,
            stream_capture_system_keys: true,
            stream_auto_reconnect: true,
            stream_shows: overlay::StreamShows::default(),
            just_started: true,
            avoid_sdl_cursor_hide,
            stream_input: Default::default(),
            usb_keyboards: Default::default(),
            pad_grab: Default::default(),
            tx,
            rx,
            input: Vec::new(),
            commands: Vec::new(),
            next_session_id: 0,
            connecting: None,
            failed: None,
            tip_due: tips::Due::default(),
            waking: Wakes::default(),
            open_play: None,
            wake_checked: None,
            pending_replace: None,
            running: None,
            running_launch: None,
            held_keys: BTreeSet::new(),
            overlay: Overlay::default(),
            window: (1920, 1080),
            points_per_pixel: 1.0,
            input_source: InputSource::Remote,
            key_device: InputSource::Remote,
            held_ok: crate::input::HeldOk::default(),
            background: false,
            quit: false,
            save_failed_told: false,
            dirty: true,
            repaint_at: None,
            guide_check_until: None,
            nav_repeat: NavRepeat::default(),
            art_frame: 0,
            art_used: HashMap::new(),
            art_landed: false,
            launcher_awake_until: None,
            was_streaming: false,
            screen_awake_applied: None,
            polling_paused: false,
            hdr_cal: crate::hdr_calibration::Presenter::default(),
            rooted,
        };
        app.pads.configure(&app.launcher.settings);
        app.pads.set_mappings(app.store.controller_mappings());
        app.model.discovering = app.hosts.searching();
        app.model.has_identity = true;
        app.seed_initial_hosts();
        app.sync_model();
        app.prepare_start();
        if let Err(e) = first_save {
            app.save_failed("the first settings", &e);
        }
        Ok(app)
    }

    /// The size the pointer's positions are measured against ([`Gfx::pointer_area`]).
    ///
    /// [`Gfx::pointer_area`]: crate::gfx::Gfx::pointer_area
    pub fn set_window(&mut self, size: (i32, i32)) {
        self.window = size;
    }

    fn streaming(&self) -> bool {
        self.running.is_some()
    }

    fn is_connecting_session(&self, session_id: u64) -> bool {
        self.connecting
            .as_ref()
            .is_some_and(|c| c.session_id == session_id)
    }

    fn is_running_session(&self, session_id: u64) -> bool {
        self.running
            .as_ref()
            .is_some_and(|r| r.session_id == session_id)
    }

    /// Input goes to the game: a stream with its Control Center closed and no launch curtain.
    fn streaming_input(&self) -> bool {
        self.running.is_some() && !self.overlay.open && !self.curtain_down()
    }

    fn curtain_down(&self) -> bool {
        self.overlay.curtain.as_ref().is_some_and(|c| c.down())
    }

    fn uuid_of(&self, id: u64) -> Option<String> {
        self.model.get(id).map(|h| h.record.unique_id.clone())
    }

    fn id_of(&self, uuid: &str) -> Option<u64> {
        self.ids.get(uuid).copied()
    }

    // ---------------------------------------------------------------- the interface's model

    /// Seeds `self.model` once from `hosts.json` at startup so later `HostsChanged` refreshes
    /// update shared fields in memory without re-reading flash on the UI thread.
    fn seed_initial_hosts(&mut self) {
        let records = self.store.hosts();
        for record in records.into_iter().filter(|r| !r.unique_id.is_empty()) {
            let uuid = record.unique_id.clone();
            let id = match self.ids.get(&uuid) {
                Some(id) => *id,
                None => {
                    self.next_id += 1;
                    self.ids.insert(uuid.clone(), self.next_id);
                    self.next_id
                }
            };
            if self.model.get(id).is_none() {
                let mut host = UiHost::new(id, record);
                host.set_classic_apps(self.store.classic_apps(&uuid));
                self.model.list.push(host);
            }
        }
    }

    /// Brings the interface's PCs in line with the engine's in-memory snapshots.
    fn sync_model(&mut self) {
        let snapshots = self.hosts.snapshots();
        let mut keep = Vec::new();
        for snapshot in snapshots {
            let uuid = snapshot.entry.shared.unique_id.clone();
            if uuid.is_empty() {
                continue;
            }
            let id = match self.ids.get(&uuid) {
                Some(id) => *id,
                None => {
                    self.next_id += 1;
                    self.ids.insert(uuid.clone(), self.next_id);
                    self.next_id
                }
            };
            keep.push(id);
            if self.model.get(id).is_none() {
                let record = host_record_from_entry(&snapshot.entry);
                let mut host = UiHost::new(id, record);
                // The games Home showed last time, until the PC answers.
                host.set_classic_apps(self.store.classic_apps(&uuid));
                self.model.list.push(host);
            }
            let Some(host) = self.model.get_mut(id) else {
                continue;
            };
            host.record.apply_shared_fields(&snapshot.entry.shared);
            host.record.set_slots(&snapshot.entry.slots());
            sync_reach(host, snapshot.state, snapshot.internet_path.as_deref());
            if let Some(info) = &snapshot.server_info {
                let mut info = info.clone();
                // What the native API added stays on the serverinfo the poll replaced.
                merge_native(&mut info, host.native.capabilities.as_ref());
                host.info = Some(info);
            }
            host.error = offline_reason(&snapshot);
            host.sync_classic();
        }
        let before = self.model.list.len();
        self.model.list.retain(|h| keep.contains(&h.id));
        if self.model.list.len() != before {
            self.art_landed = true;
        }
        // A final answer can arrive after the poll was cancelled. Defer follow-up reads.
        if self.background {
            return;
        }
        // A paired PC that is online lists its games for Home at once, as on the desktop.
        let due: Vec<u64> = self
            .model
            .list
            .iter()
            .filter(|h| {
                h.reach == Reach::Online
                    && h.record.server_certificate.is_some()
                    && matches!(h.apps, Apps::NotLoaded)
            })
            .map(|h| h.id)
            .collect();
        for id in due {
            self.load_apps(id);
        }
        // A host with the native API (Rubylight) is read for its library, session and the rest,
        // at most every 30 seconds while it is online.
        let native_due: Vec<(u64, String)> = self
            .model
            .list
            .iter_mut()
            .filter(|h| {
                h.reach == Reach::Online
                    && h.record.server_certificate.is_some()
                    && h.info
                        .as_ref()
                        .is_some_and(|i| i.capabilities.has(Feature::NativeApi))
                    && !h.native.loading
                    && h.native
                        .full_at
                        .is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
            })
            .map(|h| {
                h.native.loading = true;
                h.native.full_at = Some(Instant::now());
                (h.id, h.record.unique_id.clone())
            })
            .collect();
        for (_, uuid) in native_due {
            self.hosts.load_native(&uuid);
        }
        self.dirty = true;
    }

    /// The online poll may already be fetching the first list by the time pairing finishes
    /// or the player opens the library. Re-pairing still refreshes a previous pairing's list.
    fn ensure_apps(&mut self, id: u64, paired_now: bool) {
        if self
            .model
            .get(id)
            .is_some_and(|host| needs_apps(&host.apps, paired_now))
        {
            self.load_apps(id);
        }
    }

    fn load_apps(&mut self, id: u64) {
        if !self.background
            && let Some(uuid) = self.uuid_of(id)
        {
            if let Some(host) = self.model.get_mut(id)
                && !matches!(host.apps, Apps::Loaded(_))
            {
                host.apps = Apps::Loading;
            }
            self.hosts.load_apps(&uuid);
        }
    }

    pub fn shutdown(&mut self) -> bool {
        self.cancel_start();
        self.launcher.finish_plugins();
        self.save_open_page();
        self.hdr_cal.close();
        self.release_stream_inputs();
        if let Some(running) = self.running.take() {
            self.pads.stream_ended(self.sdl);
            stream::stop(running, None);
        }
        self.close_stream_keyboard();
        self.sync_stream_input_mode();
        if let Some(connecting) = self.connecting.take() {
            connecting.interrupt.interrupt();
        }
        let until = Instant::now() + Duration::from_secs(3);
        let stopped = stream::wait_for_stops(until.saturating_duration_since(Instant::now()));
        while let Ok(event) = self.rx.try_recv() {
            if let Event::StreamStarted { running, .. } = event {
                stream::stop(*running, None);
            }
        }
        let stopped =
            stopped && stream::wait_for_stops(until.saturating_duration_since(Instant::now()));
        self.rooted.finish(until);
        self.pads.stop_rumble(self.sdl);
        self.pads.close_all(self.sdl);
        if let Err(e) = self.store.save_settings(&self.launcher.settings) {
            logf!("saving settings failed: {e}");
        }
        self.hosts.shutdown();
        network_background(true);
        stopped
    }
}

fn needs_apps(apps: &Apps, paired_now: bool) -> bool {
    match apps {
        Apps::Loading => false,
        Apps::Loaded(_) => paired_now,
        Apps::NotLoaded | Apps::Failed(_) => true,
    }
}

/// Why the PC is away. Another certificate at its address comes first: its card then offers "Pair
/// again", which is the player's to choose.
fn offline_reason(pc: &nightjar_core::hosts::manager::HostSnapshot) -> Option<String> {
    if pc.another_certificate {
        return Some(nightjar_desktop_config::failure_text::ANOTHER_PC_ANSWERS.into());
    }
    pc.unreachable.clone()
}

fn sync_reach(host: &mut UiHost, state: HostReachState, path: Option<&str>) {
    host.path_override = path.and_then(InternetPath::from_key);
    let was_reach = host.reach;
    host.reach = match state {
        HostReachState::Online => Reach::Online,
        HostReachState::Offline => Reach::Offline,
        HostReachState::Unknown => Reach::Unknown,
    };
    if was_reach != Reach::Online && host.reach == Reach::Online {
        let now = Instant::now();
        host.card_art.retry_now(now);
        for retry in [&mut host.art_retry, &mut host.hero_art_retry] {
            if !retry.is_empty() {
                Arc::make_mut(retry).values_mut().for_each(|at| *at = now);
            }
        }
    }
}

fn host_record_from_entry(
    entry: &nightjar_core::hosts::HostEntry,
) -> nightjar_desktop_config::config::HostRecord {
    let mut record: nightjar_desktop_config::config::HostRecord = serde_json::to_value(entry)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    record.apply_shared_fields(&entry.shared);
    record.set_slots(&entry.slots());
    record
}
