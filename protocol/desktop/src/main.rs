//! Nightjar desktop: a Moonlight-protocol game-streaming client on
//! nightjar-core. Copyright (C) 2026 RamazanKara, GPL-3.0-only.
//!
//! One SDL3 window and renderer serve the launcher (egui) and the stream (the decoded
//! video, with the overlay drawn by egui on top). The UI thread owns SDL; host requests,
//! the session, decoding and audio run on their own threads and wake the UI with an SDL
//! user event.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod a11y;
mod app;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
mod apple_page_link;
mod assist;
mod autostart;
mod autostream;
mod cli;
mod conn_test;
mod control_channel;
#[cfg(windows)]
mod crash_dump;
#[cfg(feature = "demo-library")]
mod demo_driver;
mod font_loader;
mod from_moonlight;
mod game_info;
mod game_shortcut;
mod games_outside;
mod gui;
mod hdr_calibration_render;
mod hosts;
mod hotkey_sdl;
mod input_source;
#[cfg(any(target_os = "ios", test))]
mod iphone;
mod link_channel;
mod live_glass;
mod logfile;
mod logpipe;
mod mcp_bridge;
mod metered_notice;
mod move_watch;
mod network_test;
#[cfg(any(target_os = "ios", target_os = "tvos", test))]
mod one_pass;
mod open_play;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
mod outline_font;
mod page_hosts;
mod pictures;
mod pin_clock;
mod play_link;
mod power;
mod private_networks;
#[cfg(any(target_os = "ios", target_os = "tvos", test))]
mod queued_event;
mod self_update;
mod startup;
mod steam_layout;
mod top_shelf;
mod tray;
#[cfg(any(target_os = "tvos", test))]
mod tv_pin;
mod ui_feedback;
mod update_check;
mod update_net;
mod window_place;
mod wol;
mod workstation;

mod crates;
pub use crates::*;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use nightjar_core::console::pictures::ChosenPictures;
use nightjar_core::http::ClientIdentity;
use nightjar_core::http::native_api::session::ActionId;
use sdl3_sys::everything::*;

use app::*;
use config::{DecoderPreference, Store, WindowMode};
use gamepad::Gamepads;
use gui::{Gui, Scale};
use hosts::{Apps, Event as HostEvent, Hosts};
use media::Hardware;
use shortcuts::{Action, Scope};
pub(crate) use startup::blend_title_bar;
use startup::*;
use stream::{ConnectFailed, Connecting, Display, Exit, LaunchPlan, Streaming};
use strings::{tr, trf};
use ui::{Combo, Command, ConnectingView, Dialog, Launcher, Screen, View};

struct App {
    window: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
    /// Windows/Linux: render device-loss recovery, remake guard, and deferred reconnect.
    #[cfg(any(windows, target_os = "linux"))]
    recovery: render_device::Recovery,
    gui: Gui,
    /// The software renderer of a stream's overlay plane (`kms_scanout`) the gui's textures are
    /// on; null while they are on `renderer`.
    gui_overlay: *mut SDL_Renderer,
    store: Store,
    identity_store: nightjar_core::hosts::IdentityStore,
    hosts: Hosts,
    launcher: Launcher,
    work: workstation::WorkCoordinator,
    latency_bench: latency_bench::Bench,
    hdr_cal_painter: hdr_calibration_render::Painter,
    pads: Gamepads,
    pad_poll: PadPoll,
    pad_activity: stream::direct_motion::PadActivity,
    /// The starts connecting and those just cancelled or timed out, whose workers may still run.
    attempts: stream::Attempts,
    /// At most one decoder worker. A click can claim an unfinished library check.
    probe: Option<LaunchProbe>,
    /// At most one unsolicited decoder check per renderer and display.
    library_probe: LibraryProbe,
    /// The packed full-chroma check's answer per decoder and renderer device, as `color_probed`
    /// keeps its own; None until the first launch that needs it.
    packed_probed: Option<(Hardware, Result<u8, String>)>,
    /// Decoder checks let go of (cancelled, timed out, or their device was lost) whose workers run on.
    ending_probes: Vec<LaunchProbe>,
    /// The PC being woken and the clock of its resends ("Waking <PC>…").
    waking: wol::Wakes,
    away_wake: app::AwayWakeUi,
    wake_relay_worker: hosts::wake_relay_worker::WakeRelayController,
    wake_relay_synced: Option<(bool, bool, Option<usize>)>,
    wake_relay_dirty: bool,
    streaming: Option<(Streaming, TimerResolution)>,
    loop_times: LoopTimes,
    /// Whether the computer is locked, watched from a stream's start (`begin_attempt`) until none
    /// plays or comes back: meanwhile the streams' microphones and playback are muted.
    lock_watch: stream::session_lock::LockWatch,
    steam_layout: steam_layout::SteamLayout,
    overlay: StreamOverlay,
    pending_power_handed: std::collections::HashMap<u64, hosts::Handed>,
    /// The request that turns the PC's automatic bitrate off after the last stream, while it may
    /// still be in flight, each with the PC it went to: the next stream to that PC (a reconnect
    /// too) turns it on only after it, and the app's end waits for them all.
    abr_stops: Vec<(u64, stream::host_abr::AbrStop)>,
    /// Sessions stopping on their own threads. Joined before the renderer they decoded on goes
    /// (exit) or before the next connection's launch request (a reconnect carries its own).
    teardowns: Vec<stream::Teardown>,
    pending_launch: Option<(u64, i32)>,
    /// The launch the PC refused until the user confirms closing the app it runs, while the
    /// launcher asks (`Dialog::ConfirmReplace`).
    pending_replace: Option<Box<LaunchPlan>>,
    /// The client command run of a start restarted automatically after a full-chroma refusal: its
    /// start command already ran and its end command stays with the retried stream.
    pending_client_commands:
        Option<Arc<nightjar_desktop_media::client_commands::ClientCommandSide>>,
    /// The PC and game being quit because the player chose quit on leave for it.
    quitting_on_leave: Option<(u64, String)>,
    /// How many PCs had answered when the start's stream tip was last looked for (`tip_step`).
    tip_pcs: usize,
    /// The message for a stream the PC failed, until the PC said why (`show_pending_end`).
    pending_end: Option<PendingEnd>,
    /// A PC just added by its address, the page it was added on, and until when its first answer
    /// starts the pairing (`pair_added_step`).
    added: Option<(u64, Screen, Instant)>,
    /// The card that asked for "Pair again" last, and the one its PC was met on (`paired_again`).
    pair_again: Option<(u64, u64)>,
    /// That card and the PC that has paired since, and until when it may say which network adapters
    /// it has (`take_over_step`).
    taking_over: Option<(u64, u64, Instant)>,
    identity: Option<Receiver<Result<ClientIdentity, String>>>,
    shortcut_file: Option<(bool, sdl::FileChoice)>,
    /// Moonlight's settings file being chosen, and Moonlight's settings being read.
    moonlight_file: Option<sdl::FileChoice>,
    moonlight_read: Option<
        Receiver<
            Result<nightjar_core::hosts::moonlight::MoonlightSettings, from_moonlight::Problem>,
        >,
    >,
    /// A backup being saved or restored (`app::backup`).
    backup: app::backup::BackupStep,
    /// Where Export latency CSV saves the last stream's measurements, being chosen.
    latency_csv_file: Option<sdl::FileChoice>,
    /// Active `.cube` file picker request for importing a 3D LUT into `(kind, display_id, display_name)`.
    color_lut_file: Option<(
        nightjar_policy::color_lut::LutKind,
        String,
        String,
        sdl::FileChoice,
    )>,
    /// A folder to download into, or a file to upload, being chosen for the shared folder browser.
    folder_pick: Option<(FolderPick, sdl::FileChoice)>,
    /// A picture being chosen for a game, or loading.
    choosing: pictures::Choosing,
    /// The network read for a start, which waits for it.
    network_query: Option<Receiver<network::Network>>,
    /// The network as the launcher shows and uses it between starts.
    network_watch: network::Watch,
    /// The USB devices plugged in here.
    usb: app::usb_plugged::Usb,
    /// What this PC's power allows, being asked once at start.
    power_probe: Option<Receiver<Vec<power::Offer>>>,
    /// A shut down, restart or sleep under way, and the system's answer to it.
    power_request: Option<(power::Offer, Receiver<Result<(), String>>)>,
    network_test: Option<network_test::Test>,
    rate_page: app::auto_rate::Page,
    /// Host, app, resume, and Input-only through a small stream.
    network_launch: Option<(u64, i32, bool, LaunchKind)>,
    /// Until when the start in `network_launch` waits for the window's HDR report.
    hdr_wait: Option<Instant>,
    /// "Play in SDR" on the card of a start refused for want of HDR: this start, and its next
    /// tries from that card, leave HDR out.
    sdr_once: bool,
    /// The screen's own HDR over an HDR stream.
    #[cfg(windows)]
    hdr_switch: nightjar_desktop_media::hdr_switch::HdrSwitch,
    /// The start a failed start's card offers to make again (`Command::RetryLaunch`).
    failed_launch: Option<(u64, i32, bool, LaunchKind)>,
    /// What the player chose in the stream `failed_launch` goes back to.
    kept: StreamKept,
    /// A pairing link from the system, until the launcher can ask about it.
    links: Arc<link_channel::Inbox>,
    /// The page a link to a game opened, while that still means something (`play_link`).
    link_page: Option<play_link::LinkPage>,
    /// What the device's own search was told of the games (iPhone and iPad).
    spotlight: games_outside::Spotlight,
    /// What the Apple TV's Top Shelf was told.
    top_shelf: top_shelf::TopShelf,
    /// What `nightjar json` asks this window.
    control: control_channel::Desk,
    #[cfg(feature = "demo-library")]
    demo: demo_driver::Driver,
    waker: hosts::Waker,
    wake_event: u32,
    screenshot_dir: PathBuf,
    screenshot_requested: bool,
    stick_nav: app::StickNav,
    trigger_nav: app::TriggerNav,
    nav_repeat: nav_repeat::NavRepeat,
    /// CLI `--disable-ui-gamepad` override for this run (never mutates saved settings).
    cli_disable_ui_gamepad: bool,
    /// Optional OS system tray icon when Minimize to system tray is enabled.
    tray: tray::SystemTray,
    /// Launcher tactile UI soundscape & gamepad menu micro-rumble (strictly suspended during streams).
    ui_feedback: ui_feedback::LauncherFeedback,
    /// True once an explicit quit (`SDL_EVENT_QUIT` or tray Quit) was requested, bypassing hide-to-tray.
    quit_requested: bool,
    /// Under gamescope, hidden while a controller is in use outside streams.
    pointer: handheld::Pointer,
    /// Why the stream being started plays in SDR although HDR was asked for (gamescope without HDR,
    /// or HDR at Auto straight to the display): its start says so.
    hdr_note: Option<String>,
    /// The launcher keeps the screen awake for a while after controller input or a stream.
    screen_awake: sdl::LauncherAwake,
    /// A stream lets go of the screen after a time without input ("Screen during a stream").
    stream_screen: nightjar_desktop_media::screen_rest::StreamScreen,
    /// What the stream being started plays without, straight to the display without the GPU renderer
    /// (`kms::without_gpu`): its start says so.
    kms_notes: Vec<String>,
    /// Full chroma was asked for and the stream being started runs without it: its start says so.
    packed_note: Option<String>,
    /// macOS: why PyroWave decodes on the processor for the stream starting, for its start notices.
    pyrowave_note: Option<String>,
    /// SteamOS Gamescope: non-blocking VRR warning when Steam's Performance Overlay is off.
    steamos_vrr_overlay_note: Option<String>,
    /// Why the pending launch is resuming without full chroma.
    full_chroma_off: Option<app::ChromaRetry>,
    running: bool,
    autostream: Option<autostream::Autostream>,
    cli: Option<cli::CliLaunch>,
    /// The shortcut to a game being made (`game_shortcut`).
    game_shortcut: Option<game_shortcut::Pending>,
    /// Dual screen mode: the second screen's process, for as long as this stream runs.
    second_screen: Option<second_screen::Companion>,
    /// Split screen: two PCs' streams sharing the window (`app::split`), from its start until
    /// one side is left.
    split: Option<app::SplitScreen>,
    /// When a split screen side ended for good and the other took the whole screen: for a moment,
    /// input left from ending the side (a held Start, Escape, B) acts on neither the side left nor
    /// its reconnect (`App::split_takeover_exit`).
    split_takeover: Option<std::time::Instant>,
    /// The 4:4:4 and 10-bit decoder check for a decoder and the formats it checked, done at the
    /// first launch that asks: the decoder stays the same while Nightjar runs, and a renderer
    /// switch drops it.
    color_probed: Option<(ProbeKey, (u32, String))>,
    /// The plain HEVC and AV1 decoder check (`color_probe::probe_base`), kept the same way for
    /// the decoder and the formats it checked (one-shot when V4L2 M2M had a transient failure).
    base_probed: Option<app::CachedBaseProbe>,
    /// Keys whose transient V4L2 base probe already retried once so a second failure stays cached.
    base_probe_retried: Option<ProbeKey>,
    /// Linux's renderer as it was made ([`RendererState`]).
    #[cfg(target_os = "linux")]
    renderer_state: RendererState,
    /// Unix (macOS / Linux / SteamOS) HDR calibration swapchain transition state.
    // Linux & macOS (Unix): Windows manages calibration swapchain switching in `win_renderer.rs`.
    #[cfg(unix)]
    hdr_calibration_swapchain: UnixHdrCalibrationSwapchain,
    /// Windows: the window's display shows HDR (`sdl::window_monitor_hdr`), kept for the calibration
    /// page, which asks each frame. Settings, the way to it, and display events refresh it.
    #[cfg(windows)]
    calibration_display_hdr: bool,
    /// Active Linux tty/KMS HDR10 calibration planes (`nightjar#313`).
    #[cfg(target_os = "linux")]
    kms_hdr_cal: Option<stream::kms_hdr_calibration::KmsHdrCalibration>,
    /// Prevents retrying failed KMS HDR calibration open on every frame while calibrating.
    #[cfg(target_os = "linux")]
    kms_hdr_cal_attempted: bool,
    /// Why this stream's switch to the GPU renderer failed, for the check that refuses it.
    gpu_failure: Option<String>,
    /// The Graphics card setting last applied: a change is applied once, with nothing streaming.
    #[cfg(windows)]
    graphics_card: config::GraphicsCard,
    /// A Graphics card change a start that is still ending blocks, said once.
    #[cfg(windows)]
    graphics_card_blocked: Option<config::GraphicsCard>,
    /// A Renderer change a start that is still ending blocks, said once.
    #[cfg(target_os = "linux")]
    renderer_choice_blocked: Option<config::Renderer>,
    /// When a Renderer change that found a decoder still dropping asks again.
    #[cfg(target_os = "linux")]
    renderer_choice_retry: Option<Instant>,
    /// When the SDR renderer after an HDR stream (`leave_hdr_after_stream`) that found the device
    /// still in use asks again.
    #[cfg(any(target_os = "linux", target_os = "tvos"))]
    hdr_leave_retry: Option<Instant>,
    /// The stream start that waits for the PIN screen.
    pin_pending: Option<PinPending>,
    /// Selecting a game waits for the PC to say who plays it.
    select_read: SelectRead,
    /// The reads for the open "Now playing on ...".
    move_watch: move_watch::MoveWatch,
    /// This launch's update check (Windows); command-line and test streams make none.
    updates: update_check::Updates,
    open_play: open_play::OpenPlay,
    /// The background the title bar was last given (High contrast turns it black).
    title_bar: egui::Color32,
    /// The launcher window's mode last applied from the Window setting: a changed setting moves the
    /// window once, and the Fullscreen hotkey keeps its own toggle in between
    /// (`apply_launcher_window_mode`).
    launcher_window_mode: WindowMode,
    /// The window changed since the last launcher frame: it needs one, whatever egui paints.
    window_changed: bool,
    /// `launcher.hdr_display` was refreshed for the current visit to `Screen::Settings`.
    hdr_probed_for_settings: bool,
    /// A save failed this run and the player was told: the one notice a run gives for it.
    save_failed_told: bool,
    /// Optional localhost MCP IPC bridge (enabled by settings or `--enable-mcp-bridge`).
    mcp_bridge: Option<mcp_bridge::McpBridge>,
    /// CLI flags controlling MCP bridge auto-start and opt-in override without mutating settings.
    mcp_bridge_cli: cli::McpBridgeCli,
    /// Last synced MCP settings tuple for zero-allocation hot-path change detection.
    mcp_settings_sig: (bool, u32, u32),
    /// When `launcher.assist` was last read from the bridge.
    assist_viewed: Option<Instant>,
    assist_title: Option<&'static str>,
    /// Events queued by iOS's `SDL_AppEvent` callback for the next `SDL_AppIterate` pass.
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    pending_ios_events: Vec<queued_event::QueuedEvent>,
    #[cfg(target_os = "ios")]
    iphone: iphone::Phone,
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
mod ios_main {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::{c_char, c_int, c_void};
    #[cfg(target_os = "ios")]
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

    use crate::one_pass::OnePass;

    /// The passes a picture or a controller starts, beside those of SDL's display link.
    static PASS: OnePass = OnePass::new();
    /// The app's state for them, null before `app_init` and from `app_quit` on.
    static STATE: AtomicPtr<IosState> = AtomicPtr::new(std::ptr::null_mut());
    /// A controller's input changed since the last pass read the controllers.
    static PAD_MOVED: AtomicBool = AtomicBool::new(false);

    /// Starts a pass soon, from any thread: a decoded picture or a notice waits for one.
    pub(crate) fn wake() {
        if PASS.request() {
            ios_bridge::on_main(run_pass);
        }
    }

    /// Whether to read the controllers in this pass, however short ago the last one did.
    pub(crate) fn take_pad_moved() -> bool {
        PAD_MOVED.swap(false, Ordering::AcqRel)
    }

    extern "C" fn pad_moved() {
        PAD_MOVED.store(true, Ordering::Release);
        wake();
    }

    /// The pass `wake` queued, on the main queue.
    extern "C" fn run_pass() {
        if !PASS.begin() {
            return;
        }
        let state = STATE.load(Ordering::Acquire);
        if !state.is_null() {
            // SAFETY: the live state, on the main thread, which also runs `app_quit`. SDL learns of an
            // app that ends from its own next pass: `App::running` stays false.
            let _ = unsafe { app_iterate(state.cast()) };
        }
    }

    struct IosState {
        app: RefCell<App>,
        backgrounded: AtomicBool,
        need_suspend: AtomicBool,
        need_resume: AtomicBool,
        need_low_mem: AtomicBool,
        #[cfg(target_os = "ios")]
        pending_activity_leave: AtomicU64,
        events: queued_event::Inbox,
    }

    #[cfg(target_os = "ios")]
    extern "C" fn run_pending_activity_leave() {
        let state = STATE.load(Ordering::Acquire);
        if state.is_null() {
            return;
        }
        // SAFETY: `state` is the live `IosState` on the UIKit main thread.
        let state = unsafe { &*state };
        let token = state.pending_activity_leave.swap(0, Ordering::AcqRel);
        if token == 0 {
            return;
        }
        if let Ok(mut app) = state.app.try_borrow_mut() {
            app.leave_from_activity(token, state.backgrounded.load(Ordering::SeqCst));
        } else {
            state.pending_activity_leave.store(token, Ordering::Release);
            ios_bridge::on_main(run_pending_activity_leave);
        }
    }

    /// Invoked on the UIKit main thread by `LeaveStreamIntent.perform()` in Activity.swift.
    /// Returns true if a stream or reconnect attempt was ended (or queued to end) for `token`.
    #[cfg(target_os = "ios")]
    unsafe extern "C" fn activity_leave(token: u64) -> bool {
        if token == 0 {
            return false;
        }
        let state = STATE.load(Ordering::Acquire);
        if state.is_null() {
            return false;
        }
        // SAFETY: `state` is the live `IosState` on the UIKit main thread.
        let state = unsafe { &*state };
        if let Ok(mut app) = state.app.try_borrow_mut() {
            app.leave_from_activity(token, state.backgrounded.load(Ordering::SeqCst))
        } else {
            state.pending_activity_leave.store(token, Ordering::Release);
            ios_bridge::on_main(run_pending_activity_leave);
            true
        }
    }

    /// Whether a stream teardown triggered by `activity_leave` is still finishing its disconnect.
    #[cfg(target_os = "ios")]
    unsafe extern "C" fn activity_teardown_busy() -> bool {
        let state = STATE.load(Ordering::Acquire);
        if state.is_null() {
            return false;
        }
        // SAFETY: `state` is the live `IosState` on the UIKit main thread.
        let state = unsafe { &*state };
        if state.pending_activity_leave.load(Ordering::Acquire) != 0 {
            return true;
        }
        let Ok(mut app) = state.app.try_borrow_mut() else {
            return false;
        };
        app.teardowns_busy() || app.abr_stops.iter().any(|(_, stop)| !stop.finished())
    }

    impl IosState {
        /// Input the event filter counted and nobody will handle holds no later input back. A pass
        /// that has the app now leaves it to the next one.
        fn release_dropped(&self) {
            if let Ok(app) = self.app.try_borrow() {
                self.events
                    .release_dropped(|event| app.split_release(event));
            }
        }

        fn suspend_if_pending(&self) {
            crate::one_pass::suspend_if_pending(&self.app, &self.need_suspend, |app| {
                let window = app.window;
                #[cfg(target_os = "ios")]
                app.phone_away(false);
                app.rate_page.interrupt();
                private_networks::background(app.streaming.is_some() || app.attempts.is_busy());
                app.launcher.plugin_background(true);
                app.ui_feedback.suspend_for_stream();
                if let Some((streaming, _)) = app.streaming.as_mut() {
                    streaming.suspend_for_background(window, &mut app.pads);
                }
                app.save_for_next_run();
            });
        }
    }

    pub(super) fn enter() {
        LAUNCH.get_or_init(std::time::Instant::now);
        nightjar_core::http::set_app_version(VERSION);
        // SAFETY: SDL_RunApp hands control to UIKit's UIApplicationMain and invokes `sdl_main`.
        let code = unsafe {
            SDL_RunApp(
                0,
                std::ptr::null_mut(),
                Some(sdl_main),
                std::ptr::null_mut(),
            )
        };
        if code != 0 {
            std::process::exit(code);
        }
    }

    unsafe extern "C" fn sdl_main(argc: c_int, argv: *mut *mut c_char) -> c_int {
        // SAFETY: enters SDL3's non-blocking main-callbacks loop on UIKit's main runloop.
        unsafe {
            SDL_EnterAppMainCallbacks(
                argc,
                argv,
                Some(app_init),
                Some(app_iterate),
                Some(app_event),
                Some(app_quit),
            )
        }
    }

    unsafe extern "C" fn app_init(
        appstate: *mut *mut c_void,
        _argc: c_int,
        _argv: *mut *mut c_char,
    ) -> SDL_AppResult {
        let env_notes = startup::prepare_process_env();
        logpipe::start(false);
        for line in env_notes {
            eprintln!("{line}");
        }
        match init_app(
            None,
            open_play::Started {
                at_sign_in: false,
                after_setup: false,
            },
            None,
            false,
            cli::McpBridgeCli::default(),
            None,
        ) {
            Ok(app) => {
                let state = Box::new(IosState {
                    app: RefCell::new(*app),
                    backgrounded: AtomicBool::new(false),
                    need_suspend: AtomicBool::new(false),
                    need_resume: AtomicBool::new(false),
                    need_low_mem: AtomicBool::new(false),
                    #[cfg(target_os = "ios")]
                    pending_activity_leave: AtomicU64::new(0),
                    events: queued_event::Inbox::new(cfg!(target_os = "tvos")),
                });
                let state = Box::into_raw(state);
                STATE.store(state, Ordering::Release);
                ios_bridge::watch_pads(pad_moved);
                #[cfg(target_os = "ios")]
                ios_bridge::launcher::set_stream_leave_handler(
                    Some(activity_leave),
                    Some(activity_teardown_busy),
                );
                // SAFETY: `appstate` is owned by SDL until `app_quit` reclaims it.
                unsafe {
                    *appstate = state.cast();
                    #[cfg(target_os = "ios")]
                    {
                        SDL_AddEventWatch(Some(ios_bridge::watch_events), std::ptr::null_mut());
                        // A connected monitor with the picture has refreshes of its own.
                        ios_bridge::monitor::set_tick(Some(monitor_tick), *appstate);
                    }
                }
                SDL_APP_CONTINUE
            }
            Err(e) => {
                eprintln!("nightjar: iOS init failed: {e}");
                message_box(SDL_MESSAGEBOX_ERROR, &e);
                logpipe::shutdown();
                SDL_APP_FAILURE
            }
        }
    }

    unsafe extern "C" fn app_event(appstate: *mut c_void, event: *mut SDL_Event) -> SDL_AppResult {
        if appstate.is_null() || event.is_null() {
            return SDL_APP_CONTINUE;
        }
        // SAFETY: `appstate` points to the live `IosState` created in `app_init`; `event` is SDL's.
        let state = unsafe { &*(appstate as *const IosState) };
        let ev = unsafe { *event };
        let kind = SDL_EventType(unsafe { ev.r#type });
        match kind {
            SDL_EVENT_WILL_ENTER_BACKGROUND => {
                // Apple TV keeps 120 Hz here: Siri and the Control Center come and go, and each switch
                // costs a black screen. Home gives the mode back below, a killed app at its next start.
                PASS.close();
                if !state.backgrounded.swap(true, Ordering::SeqCst) {
                    #[cfg(target_os = "tvos")]
                    ios_bridge::cover_login(true);
                    platform_hooks::hide_network_login();
                    ios_bridge::stop_haptics();
                    state.need_suspend.store(true, Ordering::SeqCst);
                    state.suspend_if_pending();
                }
                SDL_APP_CONTINUE
            }
            SDL_EVENT_DID_ENTER_BACKGROUND => {
                if !state.backgrounded.swap(true, Ordering::SeqCst) {
                    state.need_suspend.store(true, Ordering::SeqCst);
                    state.suspend_if_pending();
                }
                #[cfg(target_os = "tvos")]
                {
                    sdl::forget_tv_hdr();
                    sdl::leave_tv_mode();
                }
                SDL_APP_CONTINUE
            }
            SDL_EVENT_WILL_ENTER_FOREGROUND => {
                // Before tvOS applies the window's own criteria again.
                #[cfg(target_os = "tvos")]
                sdl::return_to_tv_mode();
                SDL_APP_CONTINUE
            }
            SDL_EVENT_DID_ENTER_FOREGROUND => {
                state.events.foreground();
                state.release_dropped();
                state.backgrounded.store(false, Ordering::SeqCst);
                state.need_resume.store(true, Ordering::SeqCst);
                SDL_APP_CONTINUE
            }
            SDL_EVENT_LOW_MEMORY => {
                state.need_low_mem.store(true, Ordering::SeqCst);
                SDL_APP_CONTINUE
            }
            SDL_EVENT_TERMINATING => {
                #[cfg(target_os = "tvos")]
                sdl::leave_tv_mode();
                if let Ok(mut app) = state.app.try_borrow_mut() {
                    app.save_for_next_run();
                    app.running = false;
                }
                SDL_APP_SUCCESS
            }
            SDL_EVENT_QUIT => {
                if let Ok(mut app) = state.app.try_borrow_mut() {
                    app.quit_requested = true;
                    app.running = false;
                }
                SDL_APP_SUCCESS
            }
            _ => {
                let background = state.backgrounded.load(Ordering::SeqCst);
                // SAFETY: SDL delivers it now; nothing has pumped since.
                unsafe { state.events.deliver(&ev, background) };
                if background {
                    state.release_dropped();
                }
                SDL_APP_CONTINUE
            }
        }
    }

    unsafe extern "C" fn app_iterate(appstate: *mut c_void) -> SDL_AppResult {
        if appstate.is_null() {
            return SDL_APP_FAILURE;
        }
        // SAFETY: `appstate` points to the live `IosState` on the UIKit main thread.
        let state = unsafe { &*(appstate as *const IosState) };
        state.suspend_if_pending();
        if state.backgrounded.load(Ordering::SeqCst) {
            // Never submit Metal / GPU commands while iOS has backgrounded the app.
            return SDL_APP_CONTINUE;
        }
        state.release_dropped();
        let Ok(mut app) = state.app.try_borrow_mut() else {
            // Something in a pass ran the main run loop, a system dialog for instance, and that
            // started this one inside it.
            PASS.missed();
            return SDL_APP_CONTINUE;
        };
        let resuming = state.need_resume.swap(false, Ordering::SeqCst);
        if resuming {
            app.launcher.plugin_background(false);
            private_networks::foreground();
            app.window_changed = true;
            let window = app.window;
            if let Some((streaming, _)) = app.streaming.as_mut() {
                streaming.resume_from_foreground(window);
            } else {
                app.ui_feedback.resume_after_stream();
                app.resume_launcher_from_foreground();
            }
        }
        if state.need_low_mem.swap(false, Ordering::SeqCst) {
            app.hosts.renderer_changed();
            #[cfg(target_os = "tvos")]
            {
                app.gui.release_unused_textures();
                app.pending_ios_events.shrink_to_fit();
            }
        }
        state.events.take(&mut app.pending_ios_events);
        // A stream can end before its event poll, and a reconnect can fail in this pass.
        // Discard their page links before either transition can make the launcher ready.
        if app.apple_page_link_blocked() {
            app.pending_ios_events
                .retain(|event| !event.is_apple_page_link());
        }
        #[cfg(target_os = "ios")]
        {
            let token = state.pending_activity_leave.swap(0, Ordering::AcqRel);
            if token != 0 {
                app.leave_from_activity(token, false);
            }
            app.take_shortcut();
        }
        app.step();
        #[cfg(target_os = "tvos")]
        if resuming && !state.backgrounded.load(Ordering::SeqCst) {
            ios_bridge::cover_login(false);
        }
        #[cfg(target_os = "tvos")]
        app.follow_tv_output();
        #[cfg(target_os = "tvos")]
        ios_bridge::back_leaves(
            app.window,
            app.launcher.back_leaves && app.streaming.is_none() && !app.start_waits(),
        );
        #[cfg(target_os = "ios")]
        {
            app.phone_step();
            app.pace_display();
            app.hold_edge_swipes();
            app.follow_monitor_want();
            let window = app.window;
            app.gui.follow_screen_reader(window);
        }
        let keep_running = app.running;
        let streaming = keep_running && app.streaming.is_some();
        drop(app);
        if PASS.ended(streaming && !state.backgrounded.load(Ordering::SeqCst)) {
            ios_bridge::on_main(run_pass);
        }
        // Drain any background suspend deferred while `app.step()` held the `RefCell` borrow,
        // since UIKit pauses `app_iterate` immediately upon entering the background.
        state.suspend_if_pending();
        if keep_running {
            SDL_APP_CONTINUE
        } else {
            SDL_APP_SUCCESS
        }
    }

    /// A refresh of the connected monitor: one more turn of the loop, unless one is under way.
    #[cfg(target_os = "ios")]
    unsafe extern "C" fn monitor_tick(appstate: *mut c_void) {
        // SAFETY: the state `app_init` made; `app_quit` stops these calls before it frees it. SDL's
        // next own turn reads whether the app goes on running.
        unsafe { app_iterate(appstate) };
    }

    unsafe extern "C" fn app_quit(appstate: *mut c_void, _result: SDL_AppResult) {
        PASS.close();
        STATE.store(std::ptr::null_mut(), Ordering::Release);
        if !appstate.is_null() {
            #[cfg(target_os = "ios")]
            // SAFETY: on the main thread, before the state goes.
            unsafe {
                ios_bridge::monitor::set_tick(None, std::ptr::null_mut());
                ios_bridge::monitor::hide();
            }
            // SAFETY: `appstate` was created with `Box::into_raw` in `app_init` and is freed once here.
            let state = unsafe { Box::from_raw(appstate as *mut IosState) };
            let mut app = state.app.into_inner();
            #[cfg(target_os = "ios")]
            {
                ios_bridge::launcher::set_stream_leave_handler(None, None);
                // SAFETY: unregister the same callback and userdata installed by app_init.
                unsafe {
                    SDL_RemoveEventWatch(Some(ios_bridge::watch_events), std::ptr::null_mut())
                };
                app.phone_away(true);
            }
            ios_bridge::hold_full_rate(false);
            eprintln!("nightjar: leaving");
            #[cfg(target_os = "tvos")]
            sdl::leave_tv_mode();
            app.shutdown();
        }
        logpipe::shutdown();
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn main() {
    if private_networks::check_requested() {
        return;
    }
    ios_main::enter();
}

/// `screenshots` beside the settings, or on iPhone and iPad, where nobody can open that folder,
/// `Screenshots` in Nightjar's folder of the Files app.
fn default_screenshot_dir(store: &Store) -> PathBuf {
    config::downloads_dir()
        .filter(|_| cfg!(target_os = "ios"))
        .map_or_else(
            || store.dir().join("screenshots"),
            |folder| folder.join("Screenshots"),
        )
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn main() {
    if private_networks::check_requested() || steam_layout::guard_requested() {
        return;
    }
    // Before any thread starts and anything loads Vulkan: the loader sees the bundled driver only.
    #[cfg(target_os = "macos")]
    stream::pyrowave_sdk::own_vulkan::prepare_environment();
    #[cfg(all(target_os = "macos", feature = "demo-library"))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-metal")) {
        stream::check_metal();
        return;
    }
    LAUNCH.get_or_init(std::time::Instant::now);
    // Every request to a host says which Nightjar asks: `User-Agent: Nightjar/<version>`.
    nightjar_core::http::set_app_version(VERSION);
    // Checks of a package and of a device run without a window: `nightjar --check-pyrowave <report
    // file>`, and on Linux `--check-decoders`.
    let mut args = std::env::args_os().skip(1);
    let check: Option<fn(&std::path::Path) -> i32> =
        match args.next().as_deref().and_then(|flag| flag.to_str()) {
            Some("--check-pyrowave") => Some(stream::pyrowave_mode::package_check),
            #[cfg(target_os = "linux")]
            Some("--check-decoders") => Some(|report| {
                use std::io::Write;
                use std::os::fd::{AsFd, AsRawFd};

                // Driver and codec libraries can print device names and paths to either file
                // descriptor. This one-shot command exits immediately after writing the report.
                let output = std::io::stderr().as_fd().try_clone_to_owned();
                let Ok(null) = std::fs::File::options().write(true).open("/dev/null") else {
                    return 1;
                };
                for fd in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
                    // SAFETY: null stays open, before spawning workers or loading Mesa.
                    if unsafe { libc::dup2(null.as_raw_fd(), fd) } < 0 {
                        return 1;
                    }
                }
                amd_decode::request_with(
                    startup::saved_amd_low_latency_decode(),
                    amd_decode::system_has_battery(),
                );
                let (code, text) = stream::pipeline::check_decoders(report);
                if let Ok(output) = output {
                    let _ = std::fs::File::from(output).write_all(text.as_bytes());
                }
                code
            }),
            _ => None,
        };
    if let Some(check) = check {
        let Some(report) = args.next() else {
            eprintln!("nightjar: a check needs a report file");
            std::process::exit(64);
        };
        std::process::exit(check(std::path::Path::new(&report)));
    }
    // Frontends start a stream directly (see `cli`); a release build has no console to print to.
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // A start Nightjar made itself to move to another GPU goes on in the same log.
    #[cfg(windows)]
    let (raw, graphics_restarted) = gpu_adapters::split_restarted(raw);
    #[cfg(not(windows))]
    let graphics_restarted = false;
    let (args, after_setup) = self_update::split_after_setup(raw.clone());
    if self_update::install_running(after_setup) {
        // Its progress window is up, and it starts Nightjar when it ends.
        eprintln!("nightjar: the update is installing");
        std::process::exit(75);
    }
    let (args, at_sign_in) = autostart::split_sign_in(args);
    let (args, second_screen) = second_screen::split_flag(args);
    let (args, kms_flag) = kms::split_flag(args);
    kms::set_flag(kms_flag);
    let (args, disable_ui_gamepad) = cli::split_disable_ui_gamepad(args);
    let (args, mcp_bridge_cli) = match cli::split_mcp_bridge(args) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("nightjar: {e}");
            std::process::exit(64);
        }
    };
    let (args, second_screen_join) = second_screen::split_join(args);
    let args = cli::appearance_args(args).unwrap_or_else(|e| {
        eprintln!("nightjar: {e}");
        std::process::exit(64);
    });
    let usage_box = cli::shows_usage_box(cli::HAS_CONSOLE, &args);
    let (mut launch, link) = match cli::parse(args) {
        Ok(cli::Parsed::Gui) => (None, None),
        Ok(cli::Parsed::Launch(launch)) => (Some(launch), None),
        // moonlight-qt's `list`: the app names on stdout, then out, without a window or the log.
        Ok(cli::Parsed::List(list)) => {
            cli::use_parent_console();
            let code = match Store::open() {
                Ok(store) => cli::run_list(&list, &store),
                Err(e) => {
                    eprintln!("nightjar: no config directory: {e}");
                    cli::LIST_NO_PC
                }
            };
            std::process::exit(code);
        }
        // `json`: one object on stdout, then out, without a window or the log.
        Ok(cli::Parsed::Json(request)) => {
            cli::use_parent_console();
            std::process::exit(cli::run_json(&request));
        }
        // `wake-relay`: status lines on stdout until stopped, without a window or the log.
        Ok(cli::Parsed::WakeRelay(relay)) => {
            cli::use_parent_console();
            let code = match Store::open() {
                Ok(store) => cli::run_wake_relay(&relay, &store),
                Err(e) => {
                    eprintln!("nightjar: no config directory: {e}");
                    1
                }
            };
            std::process::exit(code);
        }
        // An open window takes the link; this start ends here, before it touches the log.
        Ok(cli::Parsed::Link(link)) => {
            if link_channel::send(&link) {
                return;
            }
            (None, Some(link))
        }
        Ok(cli::Parsed::Help) => {
            println!("{}", cli::USAGE);
            if usage_box {
                message_box(SDL_MESSAGEBOX_INFORMATION, cli::USAGE);
            }
            return;
        }
        // No box: install checks run it without a console and must not wait on a click.
        Ok(cli::Parsed::Version) => {
            cli::use_parent_console();
            // Not println!: a reader that is gone already (PowerShell does not wait for a window
            // program behind `>`) is no reason to panic.
            let _ = std::io::Write::write_all(
                &mut std::io::stdout(),
                format!("Nightjar {VERSION}\n").as_bytes(),
            );
            return;
        }
        Err(e) => {
            let text = format!("{e}\n{}", cli::USAGE);
            eprintln!("nightjar: {text}");
            if usage_box {
                message_box(SDL_MESSAGEBOX_ERROR, &text);
            }
            std::process::exit(64);
        }
    };
    // The second screen's stream is a frontend start of the first's game; it ends with its stream.
    let second_screen = second_screen_join.and_then(|join| match (second_screen, join) {
        (Ok(None), Some(_)) => Err("--second-screen-join needs --second-screen".to_owned()),
        (point, join) => point.map(|p| p.map(|p| (p, join))),
    });
    match (second_screen, launch.as_mut()) {
        (Ok(None), _) => {}
        (Ok(Some((point, join))), Some(launch)) if launch.app.is_some() => {
            second_screen::mark(point);
            launch.quit_on_exit = true;
            launch.join = join;
        }
        (Ok(Some(_)), _) => {
            eprintln!("nightjar: --second-screen needs --host and --app");
            std::process::exit(64);
        }
        (Err(e), _) => {
            eprintln!("nightjar: {e}");
            std::process::exit(64);
        }
    }
    // Before `logpipe::start` spawns threads: `std::env::set_var` is only sound while
    // single-threaded on POSIX.
    let env_notes = startup::prepare_process_env();
    // After the package check, which must not write to the user's log.
    logpipe::start(graphics_restarted);
    let _log = logpipe::Guard;
    for line in env_notes {
        eprintln!("{line}");
    }
    #[cfg(windows)]
    match logfile::logs_dir() {
        Ok(dir) => crash_dump::install(&dir),
        Err(e) => eprintln!("nightjar: crash dumps off: no logs folder: {e}"),
    }
    // A restore waits for a start with nothing open yet. A second screen reads the first's files.
    let mut restore_failed = None;
    if !second_screen::this_process()
        && let Ok(dir) = config::config_dir()
    {
        match config::backup::apply_pending(&dir) {
            Ok(true) => eprintln!("nightjar: the backup is restored"),
            Ok(false) => {}
            Err(e) => {
                eprintln!("nightjar: restoring the backup failed: {}", e.why);
                restore_failed = Some(e);
            }
        }
    }
    let error_box = cli::shows_error_box(launch.as_ref());
    if let Err(e) = run(
        launch,
        open_play::Started {
            at_sign_in,
            after_setup,
        },
        link,
        disable_ui_gamepad,
        mcp_bridge_cli,
        restore_failed,
    ) {
        eprintln!("nightjar: {e}");
        if error_box {
            message_box(SDL_MESSAGEBOX_ERROR, &e);
        }
        logpipe::shutdown();
        std::process::exit(1);
    }
    // The Graphics card setting moved Nightjar to another GPU, which Windows applies at a start.
    #[cfg(windows)]
    if let Some(replay) = gpu_adapters::restart_requested() {
        logpipe::shutdown();
        if let Err(e) = gpu_adapters::restart(if replay { &raw } else { &[] }) {
            message_box(
                SDL_MESSAGEBOX_ERROR,
                &format!("Nightjar could not start again: {e}"),
            );
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn run(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
    mcp_bridge_cli: cli::McpBridgeCli,
    restore_failed: Option<config::backup::RestoreError>,
) -> Result<(), String> {
    let Some(mut app) = init_app_or_restart(
        launch,
        started,
        link,
        cli_disable_ui_gamepad,
        mcp_bridge_cli,
        restore_failed,
    )?
    else {
        return Ok(());
    };
    while app.running {
        app.step();
    }
    finish_app(*app)
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn init_app_or_restart(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
    mcp_bridge_cli: cli::McpBridgeCli,
    restore_failed: Option<config::backup::RestoreError>,
) -> Result<Option<Box<App>>, String> {
    init_app_inner(
        launch,
        started,
        link,
        cli_disable_ui_gamepad,
        mcp_bridge_cli,
        restore_failed,
    )
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn init_app(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
    mcp_bridge_cli: cli::McpBridgeCli,
    restore_failed: Option<config::backup::RestoreError>,
) -> Result<Box<App>, String> {
    init_app_inner(
        launch,
        started,
        link,
        cli_disable_ui_gamepad,
        mcp_bridge_cli,
        restore_failed,
    )?
    .ok_or_else(|| "unexpected restart request on iOS".to_owned())
}

fn init_app_inner(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
    mcp_bridge_cli: cli::McpBridgeCli,
    restore_failed: Option<config::backup::RestoreError>,
) -> Result<Option<Box<App>>, String> {
    startup::register_hooks();
    startup::init_sdl()?;
    #[cfg(feature = "demo-library")]
    demo_driver::require_sandbox()?;
    let store = Store::open().map_err(|e| format!("No config directory: {e}"))?;
    // The first screen's process owns the files; the second only reads them.
    let store = if second_screen::this_process() {
        store.read_only()
    } else {
        store
    };
    if !second_screen::this_process() && !store.is_read_only() && !cfg!(feature = "demo-library") {
        nightjar_desktop_media::client_commands::run_pending_notes(&store);
        steam_layout::mend(store.dir());
    }
    let identity_store =
        nightjar_core::hosts::IdentityStore::open(store.dir()).with_read_only(store.is_read_only());
    // Asked before anything here saves them.
    let nothing_saved = store.is_new();
    let new_install = cfg!(target_os = "ios") && nothing_saved;
    let settings = store.settings();
    private_networks::open(&store, settings.internet_play);
    if !settings.stream_tips
        && let Err(error) = store.disable_tips(std::iter::empty())
    {
        eprintln!("nightjar: could not finish disabling stream tips: {error}");
    }
    // Whole frames under VRR Automatic starts on Windows V-Sync for a monitor an earlier run found
    // not refreshing on present, and this run keeps the monitors it finds (`stream::scan_sync`).
    // The folder comes first: the restore drops the output names older versions kept.
    if !second_screen::this_process() {
        stream::scan_sync::keep_in(store.dir());
    }
    // Devices Nightjar shared through usbipd-win and could not unshare before it stopped (a
    // crash, a cancelled prompt): found without a prompt, and the launcher asks about them once.
    #[cfg(windows)]
    if !second_screen::this_process() && !store.is_read_only() {
        nightjar_desktop_media::usb_windows::check_in_background();
    }
    // A device a killed or crashed Nightjar had taken: Linux leaves it without a driver.
    #[cfg(target_os = "linux")]
    if !second_screen::this_process() && !store.is_read_only() {
        nightjar_desktop_media::usb_linux::give_back_in_background();
    }
    stream::scan_sync::restore(&store.scan_untrusted().displays);
    let profiles = store.profiles();
    let mappings = store.controller_mappings();
    let hosts = store.hosts();
    let (gpu, vulkan_video) = startup::choose_renderer_gpu(&settings, &hosts, &profiles);

    // The GPU before the renderer: Windows applies Nightjar's graphics preference at a start, so
    // a preference that changed now ends this start for a new one (once).
    #[cfg(windows)]
    if !second_screen::this_process()
        && gpu_adapters::choose_at_start(
            settings.graphics_card,
            any_yuv444_asked(&settings, &hosts, &profiles),
            store.dir(),
        )
    {
        return Ok(None);
    }
    let hdr_asked = any_hdr_asked(
        &settings,
        hosts
            .iter()
            .flat_map(|host| host.settings.iter().chain(host.app_settings.values()))
            .chain(profiles.entries.iter().map(|profile| &profile.settings)),
    );
    sdl::set_hdr_asked(hdr_asked);
    let OpenedWindow {
        window,
        renderer,
        wake_event,
        launcher_mode,
        defer_fullscreen,
    } = startup::open_window_and_renderer(&store, &settings, gpu, vulkan_video)?;
    // usbipd-win's administrator prompts open over this window, never behind a fullscreen stream.
    #[cfg(windows)]
    // SAFETY: a live window, on the main thread; the property is SDL's HWND for it.
    nightjar_desktop_media::usb_windows::set_prompt_window(unsafe {
        SDL_GetPointerProperty(
            SDL_GetWindowProperties(window),
            SDL_PROP_WINDOW_WIN32_HWND_POINTER,
            std::ptr::null_mut(),
        )
    } as isize);

    let waker: hosts::Waker = Arc::new(move || {
        // SAFETY: SDL_PushEvent is thread-safe; the event is plain data.
        unsafe {
            let mut event: SDL_Event = std::mem::zeroed();
            event.r#type = wake_event;
            SDL_PushEvent(&mut event);
        }
        #[cfg(target_os = "linux")]
        stream::wl_presentation::wake();
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        ios_main::wake();
    });

    store.on_late_failure({
        let waker = waker.clone();
        move || waker()
    });

    let mut gui = Gui::new();
    startup::prime_gui_touch(&mut gui);
    // Before the window shows: UI Automation's adapter has to be on it from the start.
    if let Err(e) = gui.attach_accessibility(window, waker.clone()) {
        eprintln!("nightjar: screen readers cannot read this window: {e}");
    }
    startup::show_window(window, defer_fullscreen);
    theme::apply(&gui.ctx);
    let display = stream_display_of(window, settings.stream_orientation);
    gui.set_refresh(display.refresh_hz);
    shortcuts::set_hotkeys(store.hotkeys());
    let mut launcher = Launcher::new(settings.clone(), profiles, store.shortcuts(), display);
    launcher.pad_shortcuts = Some(store.pad_shortcuts());
    launcher.ios = cfg!(target_os = "ios");
    // The Apple TV app draws the webOS app's TV interface: a remote or a controller, no touch.
    launcher.tv = cfg!(target_os = "tvos");
    launcher.hdr_display = sdl::display_hdr_capable(window, renderer);
    #[cfg(windows)]
    {
        launcher.hdr_switchable = sdl::screen_hdr_switchable(window);
    }
    launcher.profiles.screen = screen_of(window);
    external_display::refresh(&mut launcher.profiles, true);
    launcher.hdr_calibration_store = store.hdr_calibrations();
    launcher.color_lut_store = store.color_luts();
    if let Some(screen) = &launcher.profiles.screen {
        launcher.current_display_id = screen.id.clone();
        launcher.current_display_name = screen.name.clone();
    } else {
        // Leave unknown displays unassigned rather than synthesizing a resolution-only ID that
        // could accidentally share calibration across distinct monitors of the same resolution.
        launcher.current_display_id.clear();
        launcher.current_display_name.clear();
    }
    // SAFETY: a live window.
    launcher.fullscreen_modes = fullscreen_modes(unsafe { SDL_GetDisplayForWindow(window) });
    // The System theme's light or dark; SDL tells of a change (SDL_EVENT_SYSTEM_THEME_CHANGED).
    launcher.system_light = sdl::system_light();
    // SAFETY: a query without arguments, on the main thread after SDL_Init.
    launcher.screen_keyboard = unsafe { SDL_HasScreenKeyboardSupport() };
    launcher.touch_screen = stream::finger_taps::OFFERED && startup::has_touch_screen();
    launcher.taps_kept = stream::finger_taps::system_keeps_taps();
    #[cfg(target_os = "linux")]
    {
        launcher.wayland = sdl::video_driver() == "wayland";
    }
    launcher.recents = store.recents();
    launcher.pin = Some(if second_screen::this_process() {
        let hand_over = second_screen::follow_first(|| {
            // SAFETY: SDL_PushEvent is thread-safe; the event is plain data.
            unsafe {
                let mut event: SDL_Event = std::mem::zeroed();
                event.r#type = SDL_EVENT_QUIT.into();
                SDL_PushEvent(&mut event);
            }
        });
        let token = hand_over.recv_timeout(second_screen::HAND_OVER_WAIT).ok();
        pin_ui::PinLock::open_second_screen(store.dir(), token.as_deref())
    } else {
        pin_ui::PinLock::open(store.dir())
    });
    launcher.game_shortcuts = game_shortcut::offered();
    launcher.play_links = play_link::offered();
    launcher.launch_monitors = true;
    launcher.client_commands = nightjar_desktop_media::client_commands::offered();
    launcher.favourites = store.favourites();
    launcher.hidden_games = store.hidden_games();
    launcher.hidden_devices = store.hidden_devices();
    launcher.system_languages = sdl::preferred_languages();
    startup::configure_display_tearing(window, renderer, &mut launcher, display);

    let opened_by_link = link.is_some();
    let links = Arc::new(link_channel::Inbox::default());
    if let Some(link) = link {
        links.put(link);
    }
    // A frontend's start ends with its stream, and a link waiting behind it would be lost: the
    // link starts its own window then.
    if launch.as_ref().is_none_or(|launch| launch.keep_open)
        && !cfg!(feature = "demo-library")
        && let Err(e) = link_channel::listen(links.clone(), waker.clone())
    {
        eprintln!("nightjar: pairing links do not come to this window: {e}");
    }
    // Every window that can stream, a frontend's start too: Steam starts those.
    let control = if cfg!(feature = "demo-library") || second_screen::this_process() {
        control_channel::Desk::default()
    } else {
        control_channel::listen(waker.clone()).unwrap_or_else(|e| {
            eprintln!("nightjar: `nightjar json` does not reach this window: {e}");
            control_channel::Desk::default()
        })
    };
    #[cfg(not(feature = "demo-library"))]
    let records = store.hosts();
    #[cfg(feature = "demo-library")]
    let records = ui::demo::records();
    // An install from before Home's setup card that has a PC paired made its first pairing long ago.
    if records
        .iter()
        .any(|record| record.server_certificate.is_some())
        && launcher.paired_before_setup_card(nothing_saved)
        && let Err(e) = store.save_settings(&launcher.settings)
    {
        eprintln!("nightjar: saving settings failed: {e}");
    }
    if new_install && ios_bridge::known_foldable() {
        launcher.settings.start_on_duo();
        if let Err(e) = store.save_settings(&launcher.settings) {
            eprintln!("nightjar: saving settings failed: {e}");
        }
    }
    // The demo library looks for nobody, and the second screen streams from the first's PC.
    let mut hosts = if cfg!(feature = "demo-library") || second_screen::this_process() {
        Hosts::without_discovery(records, waker.clone())
    } else {
        Hosts::new(records, waker.clone())
    };
    hosts.set_wake_on_lan(launcher.wake_enabled_for(None));
    hosts.pair_with_key_of(identity_store.clone());
    let mut by_command_line = false;
    let cli = match launch {
        Some(_) if std::env::var_os("NIGHTJAR_AUTOSTREAM").is_some() => {
            return Err("--host and NIGHTJAR_AUTOSTREAM both ask for a stream; give one".into());
        }
        Some(launch) => {
            by_command_line = true;
            let keep_open = launch.keep_open;
            match cli::CliLaunch::new(launch, &hosts) {
                Ok(start) => Some(start),
                // A shortcut to a PC that was removed or unpaired since.
                Err(why) if keep_open => {
                    eprintln!("nightjar: the shortcut cannot start: {why}");
                    launcher.message(
                        tr("The stream could not start"),
                        tr("This PC is no longer in your list, or it is not paired."),
                    );
                    None
                }
                Err(why) => return Err(why),
            }
        }
        None => None,
    };
    hosts.load_cached_libraries(&store);
    if !cfg!(feature = "demo-library") && !second_screen::this_process() {
        hosts.load_wake_relay_keys(store.dir());
    }
    hosts.load_cached_hubs(&store);
    hosts.set_chosen(ChosenPictures::open(store.dir()).list());
    let choosing = pictures::Choosing::new();
    // SteamGridDB and IGDB with the player's keys; the demo and the second screen stay offline.
    if !cfg!(feature = "demo-library") && !second_screen::this_process() {
        let agent = "Nightjar".to_string();
        let keys = game_info::load_keys(store.dir());
        let info = Arc::new(game_info::GameInfo::new(
            store.dir(),
            keys,
            Box::new(game_info::Https(update_net::Native::new(agent))),
        ));
        hosts.set_game_info(info.clone());
        if !store.is_read_only() {
            launcher.covers = Some(choosing.service(info, waker.clone()));
        }
    }
    launcher.game_info_keys = hosts.game_info_keys();
    if !second_screen::this_process() && !store.is_read_only() {
        launcher.from_moonlight = from_moonlight::offer();
    }
    {
        // Open on Home when it is on and some PC has a library to show.
        let hosts_view = hosts.ui_view();
        let sources = launcher.library_sources(&hosts_view);
        if console::opens_on_home(settings.console_home, &sources) {
            launcher.go(Screen::Home);
        }
    }
    #[cfg(feature = "demo-library")]
    {
        let mut hosts_view = hosts.ui_view();
        ui::demo::fill(&mut hosts_view, &mut launcher, &gui.ctx);
        hosts.apply_ui_demo(hosts_view);
    }
    let save_failed_told = false;
    // A file that is there but cannot be read is not an identity to create a new one over: its
    // pairing key may still be recovered, so it stays as it is and the player is told.
    let mut identity_unreadable = false;
    let identity = if cfg!(feature = "demo-library") {
        None
    } else {
        match identity_store.identity() {
            Ok(Some(saved)) => match ClientIdentity::from_pem(
                saved.unique_id,
                &saved.certificate_pem,
                &saved.private_key_pem,
            ) {
                Ok(identity) => {
                    launcher.identity_ready = true;
                    Some(identity)
                }
                Err(e) => {
                    eprintln!(
                        "nightjar: stored identity unusable ({e}); not creating a new one over it"
                    );
                    let reason = format!(
                        "{} ({e})",
                        crate::strings::tr(crate::strings::PAIRING_KEY_UNREADABLE)
                    );
                    // The first-run screen keeps saying this (identity_error); a toast now, no modal over startup.
                    launcher.toast(format!(
                        "{}: {}",
                        crate::strings::tr("No pairing key"),
                        reason
                    ));
                    launcher.identity_error = Some(reason);
                    identity_unreadable = true;
                    None
                }
            },
            Ok(None) => None,
            Err(e) => {
                eprintln!("nightjar: {e}; not creating a new pairing key");
                let reason = format!(
                    "{} ({e})",
                    crate::strings::tr(crate::strings::PAIRING_KEY_UNREADABLE)
                );
                launcher.toast(format!(
                    "{}: {}",
                    crate::strings::tr("No pairing key"),
                    reason
                ));
                launcher.identity_error = Some(reason);
                identity_unreadable = true;
                None
            }
        }
    };
    if let Some(error) = &restore_failed {
        let (title, body) = app::backup::restore_failed(error);
        launcher.notify(title, body);
    }
    let screenshot_dir = std::env::var_os("NIGHTJAR_SCREENSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_screenshot_dir(&store));
    let mut pads = Gamepads::default();
    pads.mappings = mappings;
    pads.configure(&settings);
    pads.set_sc26_waker(Some(waker.clone()));
    let shows_launcher = !cfg!(feature = "demo-library")
        && open_play::shows_launcher(
            cli.is_some(),
            std::env::var_os("NIGHTJAR_AUTOSTREAM").is_some(),
        );
    let updates = update_check::Updates::start(
        settings.check_updates && shows_launcher,
        settings.beta_releases,
        shows_launcher,
        waker.clone(),
        store.dir().join("update-skipped.txt"),
    );
    let open_play = open_play::at_launch(
        &store,
        &mut launcher,
        &hosts,
        shows_launcher,
        open_play::opened_by_player(
            by_command_line,
            std::env::var_os("NIGHTJAR_AUTOSTREAM").is_some(),
            opened_by_link,
        ),
        started,
    );
    let store_dir = store.dir().to_path_buf();
    let store_read_only = store.is_read_only();
    let mcp_settings_sig = (
        settings.mcp_allow_requests,
        settings.assistant_safety.cooldown_ms,
        settings.assistant_safety.rate,
    );
    let mut mcp_bridge = None;
    (_, launcher.mcp_bridge_status) =
        mcp_bridge::follow(&mut mcp_bridge, &settings, &mcp_bridge_cli, &waker);
    if let (Some(bridge), Some(pin)) = (&mcp_bridge, &mut launcher.pin) {
        bridge.watch_pin(pin);
    }
    if let ui::McpBridgeStatus::Failed(error) = &launcher.mcp_bridge_status
        && mcp_bridge_cli.asks_for_bridge()
    {
        return Err(error.clone());
    }
    #[cfg(windows)]
    let hdr_screens = store.dir().join("hdr-screens");
    let mut app = App {
        window,
        renderer,
        #[cfg(any(windows, target_os = "linux"))]
        recovery: render_device::Recovery::default(),
        gui,
        gui_overlay: std::ptr::null_mut(),
        store,
        identity_store,
        hosts,
        launcher,
        work: workstation::WorkCoordinator::new(),
        latency_bench: Default::default(),
        hdr_cal_painter: Default::default(),
        pads,
        pad_poll: PadPoll::default(),
        pad_activity: Default::default(),
        attempts: stream::Attempts::default(),
        probe: None,
        library_probe: LibraryProbe::Ready,
        packed_probed: None,
        ending_probes: Vec::new(),
        waking: wol::Wakes::default(),
        away_wake: app::AwayWakeUi::default(),
        wake_relay_worker: hosts::wake_relay_worker::WakeRelayController::new(
            store_dir,
            store_read_only,
            waker.clone(),
        ),
        wake_relay_synced: None,
        wake_relay_dirty: true,
        streaming: None,
        loop_times: LoopTimes::default(),
        lock_watch: Default::default(),
        steam_layout: Default::default(),
        overlay: StreamOverlay::default(),
        pending_power_handed: std::collections::HashMap::new(),
        abr_stops: Vec::new(),
        teardowns: Vec::new(),
        pending_launch: None,
        pending_replace: None,
        pending_client_commands: None,
        quitting_on_leave: None,
        pending_end: None,
        added: None,
        pair_again: None,
        taking_over: None,
        identity: None,
        shortcut_file: None,
        moonlight_file: None,
        moonlight_read: None,
        latency_csv_file: None,
        backup: Default::default(),
        game_shortcut: None,
        color_lut_file: None,
        folder_pick: None,
        choosing,
        network_query: None,
        network_watch: network::Watch::start(waker.clone()),
        usb: app::usb_plugged::Usb::new(waker.clone()),
        power_probe: Some(power::probe(waker.clone())),
        power_request: None,
        network_test: None,
        rate_page: Default::default(),
        network_launch: None,
        hdr_wait: None,
        sdr_once: false,
        #[cfg(windows)]
        hdr_switch: nightjar_desktop_media::hdr_switch::HdrSwitch::new(
            hdr_screens,
            Arc::new(nightjar_desktop_media::hdr_switch::windows::Desktop),
            waker.clone(),
        ),
        failed_launch: None,
        kept: Default::default(),
        links,
        link_page: None,
        spotlight: games_outside::Spotlight::default(),
        top_shelf: top_shelf::TopShelf::default(),
        control,
        #[cfg(feature = "demo-library")]
        demo: demo_driver::start(waker.clone()),
        waker: waker.clone(),
        wake_event,
        screenshot_dir,
        screenshot_requested: false,
        stick_nav: app::StickNav::default(),
        trigger_nav: app::TriggerNav::default(),
        nav_repeat: nav_repeat::NavRepeat::default(),
        cli_disable_ui_gamepad,
        tray: tray::SystemTray::new(waker.clone()),
        ui_feedback: ui_feedback::LauncherFeedback::default(),
        quit_requested: false,
        pointer: handheld::Pointer::new(handheld::gamescope()),
        hdr_note: None,
        screen_awake: sdl::LauncherAwake::default(),
        stream_screen: Default::default(),
        kms_notes: Vec::new(),
        packed_note: None,
        pyrowave_note: None,
        steamos_vrr_overlay_note: None,
        tip_pcs: 0,
        full_chroma_off: None,
        running: true,
        autostream: autostream::Autostream::from_env(),
        updates,
        open_play,
        cli,
        second_screen: None,
        split: None,
        split_takeover: None,
        color_probed: None,
        base_probed: None,
        base_probe_retried: None,
        #[cfg(target_os = "linux")]
        renderer_state: RendererState::for_launcher(
            settings.renderer,
            vulkan_video,
            (gpu && sdl::renderer_name(renderer) != "gpu").then(|| {
                sdl::gpu_renderer_failure().unwrap_or_else(|| {
                    format!("SDL made {:?} instead", sdl::renderer_name(renderer))
                })
            }),
        ),
        // Linux & macOS (Unix): Windows manages calibration swapchain switching in `win_renderer.rs`.
        #[cfg(unix)]
        hdr_calibration_swapchain: UnixHdrCalibrationSwapchain::default(),
        #[cfg(windows)]
        calibration_display_hdr: false,
        #[cfg(target_os = "linux")]
        kms_hdr_cal: None,
        #[cfg(target_os = "linux")]
        kms_hdr_cal_attempted: false,
        gpu_failure: None,
        #[cfg(windows)]
        graphics_card: settings.graphics_card,
        #[cfg(windows)]
        graphics_card_blocked: None,
        #[cfg(target_os = "linux")]
        renderer_choice_blocked: None,
        #[cfg(target_os = "linux")]
        renderer_choice_retry: None,
        #[cfg(any(target_os = "linux", target_os = "tvos"))]
        hdr_leave_retry: None,
        pin_pending: None,
        select_read: SelectRead::default(),
        move_watch: Default::default(),
        title_bar: *theme::NIGHT,
        launcher_window_mode: launcher_mode,
        window_changed: true,
        hdr_probed_for_settings: false,
        save_failed_told,
        mcp_bridge,
        mcp_bridge_cli,
        mcp_settings_sig,
        assist_viewed: None,
        assist_title: None,
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        pending_ios_events: Vec::new(),
        #[cfg(target_os = "ios")]
        iphone: iphone::Phone::default(),
    };
    match identity {
        Some(identity) => {
            app.hosts.set_identity(Arc::new(identity));
            app.hosts.poll(true, None);
        }
        // The demo library has no identity: without one nothing can ask a PC.
        None if cfg!(feature = "demo-library") => {}
        // A file that could not be read keeps its place; a new identity would replace it.
        None if identity_unreadable => {}
        None => {
            let (sender, receiver) = channel();
            let waker = app.waker.clone();
            std::thread::spawn(move || {
                let _ = sender.send(ClientIdentity::generate().map_err(|e| e.to_string()));
                waker();
            });
            app.identity = Some(receiver);
        }
    }
    Ok(Some(Box::new(app)))
}

impl App {
    fn step(&mut self) {
        self.sync_wake_relay();
        self.sync_tray();
        self.sync_mcp_bridge();
        self.handle_tray_events();
        if self.store.failed_late() {
            self.save_failed();
        }
        self.answer_control();
        if !self.running {
            return;
        }
        self.updates
            .hold(self.streaming.is_some() || self.launch_pending());
        self.sync_beta_releases();
        if self.streaming.is_some() {
            // The stream watches the network itself (`RoamWatch`), and the launcher's pages are
            // not on screen to show it.
            self.network_watch.pace(network::Pace::Paused);
            self.stream_frame();
        } else {
            self.poll_mcp_bridge_idle();
            self.sync_assist();
            self.launcher_frame();
        }
        self.open_play_step();
        self.sync_assist_title();
    }
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn finish_app(mut app: App) -> Result<(), String> {
    eprintln!("nightjar: leaving");
    app.shutdown();
    // The window is gone, and a fullscreen mode with it: the screen goes back last, after the
    // second screen has put back its own.
    #[cfg(windows)]
    {
        nightjar_desktop_media::second_screen::wait_ended();
        app.hdr_switch.finish();
    }
    if app.autostream.as_ref().is_some_and(|a| a.failed) {
        logpipe::shutdown();
        std::process::exit(2);
    }
    match app.cli.and_then(|c| c.failed) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

// Test only, and declared down here: `strings.rs` reads this file up to its first test item.
#[cfg(test)]
mod ui_sdl_tests;

#[cfg(test)]
mod tests;
