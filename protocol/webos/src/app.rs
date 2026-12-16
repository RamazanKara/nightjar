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
//! - [`render`]: main-loop sleep scheduling, egui frame dispatch, and cover texture LRU eviction.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use nightjar_core::session::Interrupt;
use nightjar_desktop_config::config::{MouseMode, Settings, Store};
use nightjar_desktop_config::stream_types::Display;
use nightjar_desktop_ui::hosts_model::{
    Apps, Host as UiHost, Hosts as UiHosts, Reach, merge_native,
};
use nightjar_desktop_ui::input_source::InputSource;
use nightjar_desktop_ui::pads_view::PadsView;
use nightjar_desktop_ui::ui::{Command, ConnectingView, Launcher};
use nightjar_policy::hosts::HostReachState;
use nightjar_policy::http::{App as HostApp, Feature, ServerInfo};

use crate::hosts::Hosts;
use crate::keyboard::Keyboard;
use crate::logf;
use crate::pads::Pads;
use crate::sdl::Sdl;
use crate::stream::{self, LaunchIntent, Running};

mod command;
mod events;
mod input;
mod overlay;
mod render;
mod session;
#[cfg(test)]
mod tests;

use input::StreamInputMode;
use overlay::Overlay;

/// Maximum number of ready box-art GPU textures retained in VRAM on the TV before LRU eviction.
const MAX_COVER_TEXTURES: usize = 56;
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

/// What worker threads report to the main thread.
pub enum Event {
    HostsChanged,
    /// What the TV says of its panel, which "native" streams follow.
    Panel(Display),
    Added { result: Result<String, String> },
    Paired { uuid: String, result: Result<(), String> },
    /// The PC's games and its server info (boxed: the info is large beside the other events).
    Apps { uuid: String, result: Result<(Vec<HostApp>, Box<ServerInfo>), String> },
    Cover {
        uuid: String,
        app_id: i32,
        version: String,
        image: egui::ColorImage,
        ambient: egui::ColorImage,
        prepared: nightjar_desktop_ui::ambient::PreparedCover,
    },
    CoverMissing { uuid: String, app_id: i32, version: String },
    CoverFailed { uuid: String, app_id: i32, version: String },
    /// A host's native API read (Rubylight): its capabilities, library, session and more.
    Native { uuid: String, result: Result<Box<crate::hosts::NativeRead>, String> },
    Quit { uuid: String, result: Result<(), String> },
    /// A detached native session action completed on the PC; refresh host state and game list.
    RefreshHost { uuid: String },
    Woke { result: Result<(), String> },
    Stage { session_id: u64, stage: String },
    StreamStarted { session_id: u64, running: Box<Running> },
    /// The PC asks to confirm closing the running game before starting this one.
    ConfirmReplace { session_id: u64 },
    StreamFailed { session_id: u64, message: String },
    StreamEnded { session_id: u64, message: String },
    Rumble { session_id: u64, controller: u16, low: u16, high: u16 },
    ConnectionPoor { session_id: u64, poor: bool },
    /// The PC's answer to a bitrate change: the rate it now streams at.
    Bitrate { session_id: u64, result: Result<u32, String> },
    /// The host's launch curtain state (control message 0x5548).
    Curtain { session_id: u64, state: rubylight_protocol::launch_curtain::CurtainState },
    /// A line to show from a worker.
    Toast(String),
    /// The PC asks for a controller's motion sensor at `rate_hz` (0 stops it).
    Motion { session_id: u64, controller: u16, kind: u8, rate_hz: u16 },
    /// The PC's guests on this game, read or changed.
    Guests { session_id: u64, answer: crate::guests::GuestsAnswer },
    /// The PC's night mode and headphone surround, read or changed.
    HostAudio { session_id: u64, answer: crate::extras::AudioAnswer },
    /// A sleep, restart, shut down or host update worker's answer.
    Power(crate::power::Answer),
    /// The PC's answer to approving or denying a device waiting to pair.
    PairingAnswer { uuid: String, request: String, name: String, denied: bool, result: Result<(), String> },
    /// Quick Suspend's state or refusal (0x554B).
    Suspend { session_id: u64, report: rubylight_protocol::quick_suspend::HostState },
    /// Instant Replay's state, and a clip the PC saved (0x554A).
    ReplayState { session_id: u64, report: rubylight_protocol::stream_dvr::HostState },
    ReplayClip { session_id: u64, clip: rubylight_protocol::stream_dvr::ClipResult },
}

impl Event {
    /// Session id for events belonging to an active or starting stream (excluding connect
    /// lifecycle events). Buffered while `Connecting` so early startup control events are
    /// replayed in order once `StreamStarted` transitions `running`.
    fn stream_session_id(&self) -> Option<u64> {
        match self {
            Event::StreamEnded { session_id, .. }
            | Event::Rumble { session_id, .. }
            | Event::Motion { session_id, .. }
            | Event::ConnectionPoor { session_id, .. }
            | Event::Bitrate { session_id, .. }
            | Event::Curtain { session_id, .. }
            | Event::Guests { session_id, .. }
            | Event::HostAudio { session_id, .. }
            | Event::Suspend { session_id, .. }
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

/// A start in progress: what the launcher's connecting scene shows, and how to stop it.
struct Connecting {
    session_id: u64,
    view: ConnectingView,
    interrupt: Interrupt,
    launch: LaunchSpec,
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
    pads: Pads,
    /// The TV's on-screen keyboard for text fields.
    keyboard: Keyboard,
    /// The TV's keyboard is up during a stream, its text going to the PC (the Keyboard tile).
    stream_keyboard: bool,
    /// Mouse mode snapshotted for the active stream (honouring PC/game overrides).
    stream_mouse_mode: MouseMode,
    /// Send system keys snapshotted for the active stream (honouring PC/game overrides).
    stream_capture_system_keys: bool,
    /// Currently applied SDL pointer/relative/Meta-key state so transitions stay idempotent.
    applied_input_mode: StreamInputMode,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    /// Input for the next egui frame.
    input: Vec<egui::Event>,
    commands: Vec<Command>,
    next_session_id: u64,
    connecting: Option<Connecting>,
    failed: Option<LaunchSpec>,
    /// A launch waiting on `Dialog::ConfirmReplace` before replacing another running game.
    pending_replace: Option<LaunchSpec>,
    running: Option<Running>,
    /// The PC and game of the running stream, for Reconnect.
    running_launch: Option<LaunchSpec>,
    /// Windows virtual keys currently held down on the PC during a stream, released on menu/end.
    held_keys: BTreeSet<u16>,
    /// Mouse buttons currently held down on the PC during a stream, released on menu/end.
    held_mouse_buttons: BTreeSet<u8>,
    overlay: Overlay,
    /// The size the pointer's positions are measured against, as the PC is told.
    window: (i32, i32),
    /// Points per pixel of the last frame, to place the pointer.
    points_per_pixel: f32,
    input_source: InputSource,
    pub quit: bool,
    dirty: bool,
    /// Next egui repaint deadline (`None` when egui reported `Duration::MAX`).
    repaint_at: Option<Instant>,
    /// Short window after Guide/Back press during streaming where `guide_tick` needs timely wakes.
    guide_check_until: Option<Instant>,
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
}

impl<'a> App<'a> {
    pub fn new(sdl: &'a Sdl, multichannel: bool, egui: egui::Context) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let hosts = Hosts::open(tx.clone())?;
        // The panel's size and rate arrive from a thread (`Event::Panel`); 4K60 until then,
        // or 1080p60 on a TV older than webOS 5, whose decoder stops there.
        let webos_major = crate::settings::webos_major();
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
            send_event(&panel_tx, Event::Panel(display));
        });
        let display = crate::settings::tv_display(None, None, webos_major);
        let dir = crate::paths::data_dir();
        // The TV app's own settings before the shared catalog: cleared, not carried over.
        let _ = std::fs::remove_file(dir.join("webos_settings.json"));
        let first_start = !dir.join("settings.json").exists();
        let store = Store::at(dir).map_err(|e| format!("The settings folder could not open: {e}"))?;
        let mut settings: Settings = store.settings();
        if first_start {
            settings.ui_zoom = crate::settings::tv_zoom_percent();
            let _ = store.save_settings(&settings);
        }
        let mut launcher = Launcher::new(settings, store.profiles(), store.shortcuts(), display);
        // Settings leaves out what only the desktop app does with a stream.
        launcher.tv = true;
        // Favourite and hidden games, as the desktop keeps them (favourites.json, hidden_games.json).
        launcher.favourites = store.favourites();
        launcher.hidden_games = store.hidden_games();
        // Every webOS TV that runs Nightjar shows HDR10: HDR's Auto turns it on, as on an HDR
        // monitor.
        launcher.hdr_display = true;
        launcher.hdr_display_probe = Some(|| true);
        launcher.input_source = InputSource::Keyboard;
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
            pads: Pads::default(),
            keyboard: Keyboard::default(),
            stream_keyboard: false,
            stream_mouse_mode: MouseMode::Capture,
            stream_capture_system_keys: true,
            applied_input_mode: StreamInputMode::default(),
            tx,
            rx,
            input: Vec::new(),
            commands: Vec::new(),
            next_session_id: 0,
            connecting: None,
            failed: None,
            pending_replace: None,
            running: None,
            running_launch: None,
            held_keys: BTreeSet::new(),
            held_mouse_buttons: BTreeSet::new(),
            overlay: Overlay::default(),
            window: (1920, 1080),
            points_per_pixel: 1.0,
            input_source: InputSource::Keyboard,
            quit: false,
            dirty: true,
            repaint_at: None,
            guide_check_until: None,
            art_frame: 0,
            art_used: HashMap::new(),
            art_landed: false,
            launcher_awake_until: None,
            was_streaming: false,
            screen_awake_applied: None,
        };
        app.pads.configure(&app.launcher.settings);
        app.pads.set_mappings(app.store.controller_mappings());
        app.model.discovering = true;
        app.model.has_identity = true;
        app.seed_initial_hosts();
        app.sync_model();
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
        self.connecting.as_ref().is_some_and(|c| c.session_id == session_id)
    }

    fn is_running_session(&self, session_id: u64) -> bool {
        self.running.as_ref().is_some_and(|r| r.session_id == session_id)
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
            let was_reach = host.reach;
            host.reach = match snapshot.state {
                HostReachState::Online => Reach::Online,
                HostReachState::Offline => Reach::Offline,
                HostReachState::Unknown => Reach::Unknown,
            };
            if was_reach != Reach::Online && host.reach == Reach::Online && !host.art_retry.is_empty() {
                let now = Instant::now();
                for at in Arc::make_mut(&mut host.art_retry).values_mut() {
                    *at = now;
                }
            }
            if let Some(info) = &snapshot.server_info {
                let mut info = info.clone();
                // What the native API added stays on the serverinfo the poll replaced.
                merge_native(&mut info, host.native.capabilities.as_ref());
                host.info = Some(info);
            }
            host.error = snapshot.unreachable.clone();
            host.sync_classic();
        }
        let before = self.model.list.len();
        self.model.list.retain(|h| keep.contains(&h.id));
        if self.model.list.len() != before {
            self.art_landed = true;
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
                    && h.info.as_ref().is_some_and(|i| i.capabilities.has(Feature::NativeApi))
                    && !h.native.loading
                    && h.native.full_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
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

    fn load_apps(&mut self, id: u64) {
        if let Some(uuid) = self.uuid_of(id) {
            if let Some(host) = self.model.get_mut(id)
                && !matches!(host.apps, Apps::Loaded(_))
            {
                host.apps = Apps::Loading;
            }
            self.hosts.load_apps(&uuid);
        }
    }

    pub fn shutdown(&mut self) {
        self.release_stream_inputs();
        if let Some(running) = self.running.take() {
            self.pads.stop_motion(self.sdl);
            running.session.stop();
            running.media.unload();
        }
        self.close_stream_keyboard();
        self.sync_stream_input_mode();
        if let Some(connecting) = self.connecting.take() {
            connecting.interrupt.interrupt();
        }
        if !stream::wait_for_stops(Duration::from_secs(3)) {
            logf!("shutdown: timed out waiting for stream teardown");
        }
        while let Ok(event) = self.rx.try_recv() {
            if let Event::StreamStarted { running, .. } = event {
                running.session.stop();
                running.media.unload();
            }
        }
        self.pads.stop_rumble(self.sdl);
        self.pads.close_all(self.sdl);
        let _ = self.store.save_settings(&self.launcher.settings);
        self.hosts.shutdown();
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
