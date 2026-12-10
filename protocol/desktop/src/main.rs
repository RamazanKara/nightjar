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
mod autostart;
mod autostream;
mod cli;
mod conn_test;
#[cfg(windows)]
mod crash_dump;
#[cfg(feature = "demo-library")]
mod demo_driver;
mod font_loader;
mod game_info;
mod gui;
mod hdr_calibration_render;
mod hosts;
mod hotkey_sdl;
mod input_source;
mod link_channel;
mod live_glass;
mod logfile;
mod logpipe;
mod move_watch;
mod network_test;
mod open_play;
mod page_hosts;
mod pin_clock;
mod power;
mod self_update;
mod startup;
mod tray;
mod ui_feedback;
mod update_check;
mod update_net;
mod window_place;
mod wol;

mod crates;
pub use crates::*;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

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
    /// Windows: D3D11 device-loss recovery, remake guard, lost devices, and deferred reconnect.
    #[cfg(windows)]
    recovery: render_device::Recovery,
    gui: Gui,
    /// The software renderer of a stream's overlay plane (`kms_scanout`) the gui's textures are
    /// on; null while they are on `renderer`.
    gui_overlay: *mut SDL_Renderer,
    store: Store,
    host_store: nightjar_core::hosts::HostStore,
    identity_store: nightjar_core::hosts::IdentityStore,
    hosts: Hosts,
    launcher: Launcher,
    latency_bench: latency_bench::Bench,
    hdr_cal_painter: hdr_calibration_render::Painter,
    pads: Gamepads,
    pad_poll: PadPoll,
    pad_activity: stream::direct_motion::PadActivity,
    /// The starts connecting and those just cancelled or timed out, whose workers may still run.
    attempts: stream::Attempts,
    /// A start's decoder checks, on a worker thread (`LaunchProbe`); the start waits for them.
    probe: Option<LaunchProbe>,
    /// The packed full-chroma check's answer per decoder and renderer device, as `color_probed`
    /// keeps its own; None until the first launch that needs it.
    packed_probed: Option<(Hardware, Result<u8, String>)>,
    /// Decoder checks let go of (cancelled, timed out, or their device was lost) whose workers run on.
    ending_probes: Vec<LaunchProbe>,
    /// The PC being woken and the clock of its resends ("Waking <PC>…").
    waking: wol::Wakes,
    away_wake: app::AwayWakeUi,
    wake_relay_worker: hosts::wake_relay_worker::WakeRelayController,
    streaming: Option<(Streaming, TimerResolution)>,
    /// Session-lock observer for the running stream (started in `begin_stream`); while
    /// the desktop is locked the pump mutes microphone and playback.
    session_lock: Option<stream::session_lock::SessionLock>,
    /// The locked state the pump last acted on, so lock handling is edge-triggered.
    session_locked: bool,
    /// Whether the microphone was already muted when the current lock began.
    lock_mic_was_muted: bool,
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
    /// The PC and game being quit because the player chose quit on leave for it.
    quitting_on_leave: Option<(u64, String)>,
    /// The message for a stream the PC failed, until the PC said why (`show_pending_end`).
    pending_end: Option<PendingEnd>,
    identity: Option<Receiver<Result<ClientIdentity, String>>>,
    shortcut_file: Option<(bool, sdl::FileChoice)>,
    /// Where Export latency CSV saves the last stream's measurements, being chosen.
    latency_csv_file: Option<sdl::FileChoice>,
    /// A folder to download into, or a file to upload, being chosen for the shared folder browser.
    folder_pick: Option<(FolderPick, sdl::FileChoice)>,
    /// The network read for a start, which waits for it.
    network_query: Option<Receiver<network::Network>>,
    /// The network as the launcher shows and uses it between starts.
    network_watch: network::Watch,
    /// What this PC's power allows, being asked once at start.
    power_probe: Option<Receiver<Vec<power::Offer>>>,
    /// A shut down, restart or sleep under way, and the system's answer to it.
    power_request: Option<(power::Offer, Receiver<Result<(), String>>)>,
    network_test: Option<network_test::Test>,
    /// Host, app, resume, and Input-only through a small stream.
    network_launch: Option<(u64, i32, bool, LaunchKind)>,
    /// Until when the start in `network_launch` waits for the window's HDR report.
    hdr_wait: Option<Instant>,
    /// The start a failed start's card offers to make again (`Command::RetryLaunch`).
    failed_launch: Option<(u64, i32, bool, LaunchKind)>,
    /// A pairing link from the system, until the launcher can ask about it.
    links: Arc<link_channel::Inbox>,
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
    ui_feedback: ui_feedback::UiFeedbackPlayer,
    /// True once an explicit quit (`SDL_EVENT_QUIT` or tray Quit) was requested, bypassing hide-to-tray.
    quit_requested: bool,
    /// Under gamescope, hidden while a controller is in use outside streams.
    pointer: handheld::Pointer,
    /// The stream being started plays in SDR although HDR was asked for (gamescope without HDR): its start says so.
    hdr_note: bool,
    /// The launcher keeps the screen awake for a while after controller input or a stream.
    screen_awake: sdl::LauncherAwake,
    /// What the stream being started plays without, straight to the display without the GPU renderer
    /// (`kms::without_gpu`): its start says so.
    kms_notes: Vec<String>,
    /// Full chroma was asked for and the stream being started runs without it: its start says so.
    packed_note: Option<String>,
    /// macOS: why PyroWave decodes on the processor for the stream starting, for its start notices.
    pyrowave_note: Option<String>,
    /// SteamOS Gamescope: non-blocking VRR warning when Steam's Performance Overlay is off.
    steamos_vrr_overlay_note: Option<String>,
    /// SteamOS BenQ GR10 dock VRR preflight already ran for the launch currently in progress.
    dock_vrr_checked: bool,
    /// SteamOS BenQ GR10 dock VRR preflight warning (permission or failure), shown non-blockingly.
    dock_vrr_note: Option<String>,
    /// The PC (by id) refused full chroma after this start's launch: the start made again for it
    /// runs without it (`full_chroma::decide`).
    full_chroma_off: Option<u64>,
    running: bool,
    autostream: Option<autostream::Autostream>,
    cli: Option<cli::CliLaunch>,
    /// Dual screen mode: the second screen's process, for as long as this stream runs.
    second_screen: Option<second_screen::Companion>,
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
    #[cfg(target_os = "linux")]
    hdr_leave_retry: Option<Instant>,
    /// The stream start that waits for the PIN screen.
    pin_pending: Option<PinPending>,
    /// Selecting a game waits for the PC to say who plays it.
    select_read: bool,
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
    /// Events queued by iOS's `SDL_AppEvent` callback for the next `SDL_AppIterate` pass.
    #[cfg(target_os = "ios")]
    pending_ios_events: Vec<SDL_Event>,
}

#[cfg(target_os = "ios")]
mod ios_main {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::{c_char, c_int, c_void};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct IosState {
        app: RefCell<App>,
        backgrounded: AtomicBool,
        need_suspend: AtomicBool,
        need_resume: AtomicBool,
        need_low_mem: AtomicBool,
        events: Mutex<Vec<SDL_Event>>,
    }

    pub(super) fn enter() {
        LAUNCH.get_or_init(std::time::Instant::now);
        nightjar_core::http::set_app_version(VERSION);
        // SAFETY: SDL_RunApp hands control to UIKit's UIApplicationMain and invokes `sdl_main`.
        let code = unsafe {
            SDL_RunApp(0, std::ptr::null_mut(), Some(sdl_main), std::ptr::null_mut())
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
        ) {
            Ok(app) => {
                let state = Box::new(IosState {
                    app: RefCell::new(*app),
                    backgrounded: AtomicBool::new(false),
                    need_suspend: AtomicBool::new(false),
                    need_resume: AtomicBool::new(false),
                    need_low_mem: AtomicBool::new(false),
                    events: Mutex::new(Vec::new()),
                });
                // SAFETY: `appstate` is owned by SDL until `app_quit` reclaims it.
                unsafe {
                    *appstate = Box::into_raw(state).cast();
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

    unsafe extern "C" fn app_event(
        appstate: *mut c_void,
        event: *mut SDL_Event,
    ) -> SDL_AppResult {
        if appstate.is_null() || event.is_null() {
            return SDL_APP_CONTINUE;
        }
        // SAFETY: `appstate` points to the live `IosState` created in `app_init`; `event` is SDL's.
        let state = unsafe { &*(appstate as *const IosState) };
        let ev = unsafe { *event };
        let kind = SDL_EventType(unsafe { ev.r#type });
        match kind {
            SDL_EVENT_WILL_ENTER_BACKGROUND => {
                if !state.backgrounded.swap(true, Ordering::SeqCst) {
                    ios_bridge::stop_haptics();
                    if let Ok(mut app) = state.app.try_borrow_mut() {
                        let app = &mut *app;
                        let window = app.window;
                        app.ui_feedback.suspend_for_stream();
                        if let Some((streaming, _)) = app.streaming.as_mut() {
                            streaming.suspend_for_background(window, &mut app.pads);
                        }
                        app.save_for_next_run();
                    } else {
                        state.need_suspend.store(true, Ordering::SeqCst);
                    }
                }
                SDL_APP_CONTINUE
            }
            SDL_EVENT_DID_ENTER_BACKGROUND => {
                state.backgrounded.store(true, Ordering::SeqCst);
                SDL_APP_CONTINUE
            }
            SDL_EVENT_WILL_ENTER_FOREGROUND => SDL_APP_CONTINUE,
            SDL_EVENT_DID_ENTER_FOREGROUND => {
                state.backgrounded.store(false, Ordering::SeqCst);
                state.need_suspend.store(false, Ordering::SeqCst);
                state.need_resume.store(true, Ordering::SeqCst);
                SDL_APP_CONTINUE
            }
            SDL_EVENT_LOW_MEMORY => {
                state.need_low_mem.store(true, Ordering::SeqCst);
                SDL_APP_CONTINUE
            }
            SDL_EVENT_TERMINATING => {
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
                if let Ok(mut q) = state.events.lock() {
                    q.push(ev);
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
        if state.backgrounded.load(Ordering::SeqCst) {
            if state.need_suspend.swap(false, Ordering::SeqCst)
                && let Ok(mut app) = state.app.try_borrow_mut()
            {
                let app = &mut *app;
                let window = app.window;
                app.ui_feedback.suspend_for_stream();
                if let Some((streaming, _)) = app.streaming.as_mut() {
                    streaming.suspend_for_background(window, &mut app.pads);
                }
                app.save_for_next_run();
            }
            // Never submit Metal / GPU commands while iOS has backgrounded the app.
            return SDL_APP_CONTINUE;
        }
        let Ok(mut app) = state.app.try_borrow_mut() else {
            return SDL_APP_CONTINUE;
        };
        if state.need_resume.swap(false, Ordering::SeqCst) {
            app.window_changed = true;
            let window = app.window;
            if let Some((streaming, _)) = app.streaming.as_mut() {
                streaming.resume_from_foreground(window);
            } else {
                app.ui_feedback.resume_after_stream();
            }
        }
        if state.need_low_mem.swap(false, Ordering::SeqCst) {
            app.hosts.renderer_changed();
        }
        if let Ok(mut q) = state.events.lock()
            && !q.is_empty()
        {
            app.pending_ios_events.append(&mut q);
        }
        app.step();
        let keep_running = app.running;
        drop(app);
        // Drain any background suspend deferred while `app.step()` held the `RefCell` borrow,
        // since UIKit pauses `app_iterate` immediately upon entering the background.
        if state.backgrounded.load(Ordering::SeqCst)
            && state.need_suspend.swap(false, Ordering::SeqCst)
            && let Ok(mut app) = state.app.try_borrow_mut()
        {
            let app = &mut *app;
            let window = app.window;
            app.ui_feedback.suspend_for_stream();
            if let Some((streaming, _)) = app.streaming.as_mut() {
                streaming.suspend_for_background(window, &mut app.pads);
            }
            app.save_for_next_run();
        }
        if keep_running {
            SDL_APP_CONTINUE
        } else {
            SDL_APP_SUCCESS
        }
    }

    unsafe extern "C" fn app_quit(appstate: *mut c_void, _result: SDL_AppResult) {
        if !appstate.is_null() {
            // SAFETY: `appstate` was created with `Box::into_raw` in `app_init` and is freed once here.
            let state = unsafe { Box::from_raw(appstate as *mut IosState) };
            let mut app = state.app.into_inner();
            eprintln!("nightjar: leaving");
            app.shutdown();
        }
        logpipe::shutdown();
    }
}

#[cfg(target_os = "ios")]
fn main() {
    ios_main::enter();
}

#[cfg(not(target_os = "ios"))]
fn main() {
    // Nightjar as root, holding one USB device for the Nightjar that asked for the password:
    // nothing else of the app starts, and nothing of the user's is read or written.
    #[cfg(target_os = "macos")]
    if let Some(code) =
        nightjar_desktop_media::usb_macos_root::helper(std::env::args_os().skip(1))
    {
        std::process::exit(code);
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
    // Package checks run without a window: `nightjar --check-pyrowave <report file>`.
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|flag| flag == "--check-pyrowave") {
        let Some(report) = args.next() else {
            eprintln!("nightjar: --check-pyrowave needs a report file");
            std::process::exit(64);
        };
        std::process::exit(stream::pyrowave_mode::package_check(std::path::Path::new(
            &report,
        )));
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
    let (args, second_screen_join) = second_screen::split_join(args);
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
    let error_box = cli::shows_error_box(launch.as_ref());
    if let Err(e) = run(
        launch,
        open_play::Started {
            at_sign_in,
            after_setup,
        },
        link,
        disable_ui_gamepad,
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

#[cfg(not(target_os = "ios"))]
fn run(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
) -> Result<(), String> {
    let Some(mut app) = init_app_or_restart(launch, started, link, cli_disable_ui_gamepad)? else {
        return Ok(());
    };
    while app.running {
        app.step();
    }
    finish_app(*app)
}

#[cfg(not(target_os = "ios"))]
fn init_app_or_restart(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
) -> Result<Option<Box<App>>, String> {
    init_app_inner(launch, started, link, cli_disable_ui_gamepad)
}

#[cfg(target_os = "ios")]
fn init_app(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
) -> Result<Box<App>, String> {
    init_app_inner(launch, started, link, cli_disable_ui_gamepad)?
        .ok_or_else(|| "unexpected restart request on iOS".to_owned())
}

fn init_app_inner(
    launch: Option<cli::Launch>,
    started: open_play::Started,
    link: Option<String>,
    cli_disable_ui_gamepad: bool,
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
    let host_store =
        nightjar_core::hosts::HostStore::open(store.dir()).with_read_only(store.is_read_only());
    let identity_store =
        nightjar_core::hosts::IdentityStore::open(store.dir()).with_read_only(store.is_read_only());
    let settings = store.settings();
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
    stream::scan_sync::restore(&store.scan_untrusted().displays);
    let profiles = store.profiles();
    let mappings = store.controller_mappings();
    let hosts =
        host_store.load_records::<config::HostRecord, _>(config::keep_readable_settings_value);
    let (gpu, vulkan_video) = startup::choose_renderer_gpu(&settings, &hosts, &profiles);

    // The GPU before the renderer: Windows applies Nightjar's graphics preference at a start, so
    // a preference that changed now ends this start for a new one (once).
    #[cfg(windows)]
    if !second_screen::this_process()
        && gpu_adapters::choose_at_start(
            settings.graphics_card,
            any_yuv444_asked(&store, &settings),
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
    });

    let mut gui = Gui::new();
    startup::prime_gui_touch(&mut gui);
    // Before the window shows: UI Automation's adapter has to be on it from the start.
    if let Err(e) = gui.attach_accessibility(window, waker.clone()) {
        eprintln!("nightjar: screen readers cannot read this window: {e}");
    }
    startup::show_window(window, defer_fullscreen);
    theme::apply(&gui.ctx);
    let display = display_of(window);
    gui.set_refresh(display.refresh_hz);
    shortcuts::set_hotkeys(store.hotkeys());
    let mut launcher = Launcher::new(settings.clone(), profiles, store.shortcuts(), display);
    launcher.ios = cfg!(target_os = "ios");
    launcher.hdr_display = sdl::display_hdr_capable(window, renderer);
    launcher.profiles.screen = screen_of(window);
    launcher.hdr_calibration_store = store.hdr_calibrations();
    if let Some(screen) = &launcher.profiles.screen {
        launcher.current_display_id = screen.id.clone();
        launcher.current_display_name = screen.name.clone();
    } else {
        launcher.current_display_id = format!("display:{}x{}", display.width, display.height);
        launcher.current_display_name = format!("{}x{}", display.width, display.height);
    }
    // SAFETY: a live window.
    launcher.fullscreen_modes = fullscreen_modes(unsafe { SDL_GetDisplayForWindow(window) });
    // The System theme's light or dark; SDL tells of a change (SDL_EVENT_SYSTEM_THEME_CHANGED).
    launcher.system_light = sdl::system_light();
    // SAFETY: a query without arguments, on the main thread after SDL_Init.
    launcher.screen_keyboard = unsafe { SDL_HasScreenKeyboardSupport() };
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
    launcher.favourites = store.favourites();
    launcher.hidden_games = store.hidden_games();
    launcher.system_languages = sdl::preferred_languages();
    startup::configure_display_tearing(window, renderer, &mut launcher, display);

    let opened_by_link = link.is_some();
    let links = Arc::new(link_channel::Inbox::default());
    if let Some(link) = link {
        links.put(link);
    }
    // A frontend's start ends with its stream, and a link waiting behind it would be lost: the
    // link starts its own window then.
    if launch.is_none()
        && !cfg!(feature = "demo-library")
        && let Err(e) = link_channel::listen(links.clone(), waker.clone())
    {
        eprintln!("nightjar: pairing links do not come to this window: {e}");
    }
    #[cfg(not(feature = "demo-library"))]
    let records =
        host_store.load_records::<config::HostRecord, _>(config::keep_readable_settings_value);
    #[cfg(feature = "demo-library")]
    let records = ui::demo::records();
    // An install from before Home's setup card that has a PC paired made its first pairing long ago.
    if records
        .iter()
        .any(|record| record.server_certificate.is_some())
        && launcher.paired_before_setup_card()
        && let Err(e) = store.save_settings(&launcher.settings)
    {
        eprintln!("nightjar: saving settings failed: {e}");
    }
    // The demo library looks for nobody, and the second screen streams from the first's PC.
    let mut hosts = if cfg!(feature = "demo-library") || second_screen::this_process() {
        Hosts::without_discovery(records, waker.clone())
    } else {
        Hosts::new(records, waker.clone())
    };
    hosts.set_wake_on_lan(
        launcher
            .profiles
            .settings(
                &launcher.settings,
                launcher.network.kind(&launcher.profiles.home_wifi),
            )
            .wake_on_lan,
    );
    let cli = match launch {
        Some(_) if std::env::var_os("NIGHTJAR_AUTOSTREAM").is_some() => {
            return Err("--host and NIGHTJAR_AUTOSTREAM both ask for a stream; give one".into());
        }
        Some(launch) => Some(cli::CliLaunch::new(launch, &hosts)?),
        None => None,
    };
    hosts.load_cached_libraries(&store);
    if !cfg!(feature = "demo-library") && !second_screen::this_process() {
        hosts.load_wake_relay_keys(store.dir());
    }
    hosts.load_cached_hubs(&store);
    // SteamGridDB and IGDB with the player's keys; the demo and the second screen stay offline.
    if !cfg!(feature = "demo-library") && !second_screen::this_process() {
        let agent = "Nightjar".to_string();
        let keys = game_info::load_keys(store.dir());
        hosts.set_game_info(std::sync::Arc::new(game_info::GameInfo::new(
            store.dir(),
            keys,
            Box::new(game_info::Https(update_net::Native::new(agent))),
        )));
    }
    launcher.game_info_keys = hosts.game_info_keys();
    {
        // Open on Home when it is on and some PC has a library to show.
        let hosts_view = hosts.ui_view();
        let sources: Vec<console::Source> =
            hosts_view.list.iter().map(console::Source::of).collect();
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
                    launcher.toast(format!("{}: {}", crate::strings::tr("No pairing key"), reason));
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
                launcher.toast(format!("{}: {}", crate::strings::tr("No pairing key"), reason));
                launcher.identity_error = Some(reason);
                identity_unreadable = true;
                None
            }
        }
    };
    let screenshot_dir = std::env::var_os("NIGHTJAR_SCREENSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| store.dir().join("screenshots"));
    let mut pads = Gamepads::default();
    pads.mappings = mappings;
    pads.configure(&settings);
    let updates = update_check::Updates::start(
        settings.check_updates
            && !cfg!(feature = "demo-library")
            && cli.is_none()
            && std::env::var_os("NIGHTJAR_AUTOSTREAM").is_none(),
        waker.clone(),
        store.dir().join("update-skipped.txt"),
    );
    let open_play = open_play::at_launch(
        &store,
        &mut launcher,
        &hosts,
        open_play::opened_by_player(
            cli.is_some(),
            std::env::var_os("NIGHTJAR_AUTOSTREAM").is_some(),
            opened_by_link,
        ),
        started,
    );
    let store_dir = store.dir().to_path_buf();
    let store_read_only = store.is_read_only();
    let mut app = App {
        window,
        renderer,
        #[cfg(windows)]
        recovery: render_device::Recovery::default(),
        gui,
        gui_overlay: std::ptr::null_mut(),
        store,
        host_store,
        identity_store,
        hosts,
        launcher,
        latency_bench: Default::default(),
        hdr_cal_painter: Default::default(),
        pads,
        pad_poll: PadPoll::default(),
        pad_activity: Default::default(),
        attempts: stream::Attempts::default(),
        probe: None,
        packed_probed: None,
        ending_probes: Vec::new(),
        waking: wol::Wakes::default(),
        away_wake: app::AwayWakeUi::default(),
        wake_relay_worker: hosts::wake_relay_worker::WakeRelayController::new(
            store_dir,
            store_read_only,
            waker.clone(),
        ),
        streaming: None,
        session_lock: None,
        session_locked: false,
        lock_mic_was_muted: false,
        overlay: StreamOverlay::default(),
        pending_power_handed: std::collections::HashMap::new(),
        abr_stops: Vec::new(),
        teardowns: Vec::new(),
        pending_launch: None,
        pending_replace: None,
        quitting_on_leave: None,
        pending_end: None,
        identity: None,
        shortcut_file: None,
        latency_csv_file: None,
        folder_pick: None,
        network_query: None,
        network_watch: network::Watch::start(waker.clone()),
        power_probe: Some(power::probe(waker.clone())),
        power_request: None,
        network_test: None,
        network_launch: None,
        hdr_wait: None,
        failed_launch: None,
        links,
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
        tray: tray::SystemTray::new(waker),
        ui_feedback: ui_feedback::UiFeedbackPlayer::new(),
        quit_requested: false,
        pointer: handheld::Pointer::new(handheld::gamescope()),
        hdr_note: false,
        screen_awake: sdl::LauncherAwake::default(),
        kms_notes: Vec::new(),
        packed_note: None,
        pyrowave_note: None,
        steamos_vrr_overlay_note: None,
        dock_vrr_checked: false,
        dock_vrr_note: None,
        full_chroma_off: None,
        running: true,
        autostream: autostream::Autostream::from_env(),
        updates,
        open_play,
        cli,
        second_screen: None,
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
        #[cfg(target_os = "linux")]
        hdr_leave_retry: None,
        pin_pending: None,
        select_read: false,
        move_watch: Default::default(),
        title_bar: *theme::NIGHT,
        launcher_window_mode: launcher_mode,
        window_changed: true,
        hdr_probed_for_settings: false,
        save_failed_told,
        #[cfg(target_os = "ios")]
        pending_ios_events: Vec::new(),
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
        self.handle_tray_events();
        if !self.running {
            return;
        }
        self.updates.hold(
            self.streaming.is_some()
                || self.attempts.is_connecting()
                || self.network_launch.is_some()
                || self.probe.is_some(),
        );
        if self.streaming.is_some() {
            // The stream watches the network itself (`RoamWatch`), and the launcher's pages are
            // not on screen to show it.
            self.network_watch.pace(network::Pace::Paused);
            self.stream_frame();
        } else {
            self.launcher_frame();
        }
        self.open_play_step();
    }
}

#[cfg(not(target_os = "ios"))]
fn finish_app(mut app: App) -> Result<(), String> {
    eprintln!("nightjar: leaving");
    app.shutdown();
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
