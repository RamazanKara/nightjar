//! Render-device loss detection, recovery guard and reconnect state across the launcher and stream.

use sdl3_sys::everything::*;
#[cfg(any(windows, target_os = "linux"))]
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
#[cfg(any(windows, target_os = "linux", test, feature = "test-support"))]
use std::collections::VecDeque;
#[cfg(any(windows, target_os = "linux", test, feature = "test-support"))]
use std::time::{Duration, Instant};

use crate::media;
#[cfg(any(windows, target_os = "linux"))]
use crate::stream::LaunchPlan;

/// SDL's events after which the renderer's device is gone: made again by SDL with every texture
/// lost (`SDL_EVENT_RENDER_DEVICE_RESET`), or not at all (`SDL_EVENT_RENDER_DEVICE_LOST`), when
/// SDL's Direct3D 11 renderer draws and presents nothing ever again.
pub fn renderer_gone(kind: SDL_EventType) -> bool {
    matches!(kind, SDL_EVENT_RENDER_DEVICE_RESET | SDL_EVENT_RENDER_DEVICE_LOST)
}

/// Whether SDL already queued a render-device reset or loss event.
/// Checked before reading Direct3D 11 renderer properties or calling `SDL_SetRenderVSync`: once
/// SDL3's `D3D11_HandleDeviceLost` ran, its device or swap-chain pointer may be null or freed.
pub fn event_pending() -> bool {
    // SAFETY: `SDL_HasEvent` only inspects SDL's event queue on the main thread.
    unsafe {
        SDL_HasEvent(SDL_EVENT_RENDER_DEVICE_RESET.0)
            || SDL_HasEvent(SDL_EVENT_RENDER_DEVICE_LOST.0)
    }
}

/// Events still forwarded to a running stream after its render device is lost (window/app close
/// and SDL's own device-loss events), avoiding renderer/swapchain-touching events like display or
/// HDR changes.
pub fn is_exit_event(kind: SDL_EventType) -> bool {
    matches!(
        kind,
        SDL_EVENT_QUIT
            | SDL_EVENT_WINDOW_CLOSE_REQUESTED
            | SDL_EVENT_RENDER_DEVICE_RESET
            | SDL_EVENT_RENDER_DEVICE_LOST
    )
}

/// Why the stream ends after SDL's render device event `kind`: the stream's textures and the
/// decoder's GPU planes are gone with the device, and the picture would freeze without a word.
pub(crate) fn ended_reason(kind: SDL_EventType) -> Option<&'static str> {
    match kind {
        SDL_EVENT_RENDER_DEVICE_RESET => {
            Some("The graphics driver was reset, which ended the stream. Connect again.")
        }
        SDL_EVENT_RENDER_DEVICE_LOST => {
            Some("The graphics device was lost (the driver stopped or the GPU was removed), which ended the stream. Connect again.")
        }
        _ => None,
    }
}

/// The message for a stream ended by a lost render device when detected outside SDL's events
/// (for instance `SDL_RenderPresent` failing on `DXGI_ERROR_DEVICE_RESET`).
pub fn lost_reason() -> &'static str {
    "The graphics driver was reset, which ended the stream. Connect again."
}

/// Returns a renderer pointer property unless SDL already queued a render-device reset/loss event
/// (after `D3D11_HandleDeviceLost` fails, SDL's device and swap-chain pointers may be dangling).
#[cfg(windows)]
pub fn live_renderer_pointer(
    renderer: *mut SDL_Renderer,
    name: *const std::ffi::c_char,
) -> *mut std::ffi::c_void {
    if event_pending() {
        return std::ptr::null_mut();
    }
    crate::sdl::renderer_pointer(renderer, name)
}

/// Pure decision behind [`after_present_lost`]: whether a present observed render-device loss,
/// including when `SDL_RenderPresent` returned `true` after `D3D11_HandleDeviceLost` queued
/// `SDL_EVENT_RENDER_DEVICE_RESET` or when MSYS2 SDL3 hit `DXGI_ERROR_DEVICE_RESET` without an event.
pub(crate) fn after_present_lost_for(present_failed: bool, pending: bool, removed: bool) -> bool {
    let _ = present_failed;
    pending || removed
}

/// Checks whether a present observed render-device loss (whether `SDL_RenderPresent` returned
/// `false` on `DXGI_ERROR_DEVICE_RESET`/`REMOVED`, or returned `true` after SDL's own
/// `D3D11_HandleDeviceLost` queued `SDL_EVENT_RENDER_DEVICE_RESET`), logging the diagnostic reason.
pub(crate) fn after_present_lost(present_failed: bool, device: &media::DeviceRef) -> bool {
    let pending = event_pending();
    let removed = device.removed_reason();
    if after_present_lost_for(present_failed, pending, removed.is_some()) {
        if let Some(why) = &removed {
            eprintln!("nightjar: render device lost during present ({why})");
        } else if present_failed {
            eprintln!(
                "nightjar: present failed after render device loss ({})",
                crate::sdl::error()
            );
        } else {
            eprintln!("nightjar: render device reset/lost queued during present");
        }
        true
    } else {
        if present_failed {
            eprintln!("nightjar: SDL_RenderPresent failed: {}", crate::sdl::error());
        }
        false
    }
}

/// How often the renderer may be made again (`App::recover_renderer`): a driver that loses
/// every new device would otherwise have Nightjar make it again forever, showing nothing.
#[cfg(any(windows, target_os = "linux", test, feature = "test-support"))]
#[derive(Default)]
pub struct RemakeGuard(VecDeque<Instant>);

#[cfg(any(windows, target_os = "linux", test, feature = "test-support"))]
impl RemakeGuard {
    pub const MOST: usize = 5;
    pub const WITHIN: Duration = Duration::from_secs(60);

    /// Whether the renderer may be made again at `now`, counted when it may: at most `MOST` times
    /// within `WITHIN`.
    pub fn allow(&mut self, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|&at| now.saturating_duration_since(at) >= Self::WITHIN)
        {
            self.0.pop_front();
        }
        if self.0.len() >= Self::MOST {
            return false;
        }
        self.0.push_back(now);
        true
    }
}

/// Renderer device-loss recovery state stored on `App` (Windows D3D11 and Linux Vulkan/OpenGL).
#[cfg(any(windows, target_os = "linux"))]
#[derive(Default)]
pub struct Recovery {
    /// SDL's render device was lost or reset (`renderer_gone`), or `SDL_RenderPresent` observed
    /// a removed device; the launcher's next frame runs `recover_renderer`.
    pub lost: bool,
    /// Rate limit for renderer remakes (`RemakeGuard`).
    pub remakes: RemakeGuard,
    /// Windows: references to lost D3D11 devices from ended streams or failed launcher presents,
    /// kept until `recover_renderer` logs their removal reason and flushes deferred releases on them.
    #[cfg(windows)]
    pub lost_devices: Vec<media::DeviceRef>,
    /// Mid-stream reconnect waiting for `recover_renderer` to replace the lost renderer.
    pub pending_reconnect: Option<LaunchPlan>,
    /// Shared per-stream device-loss flags kept through asynchronous teardown so a decoder
    /// reporting `VK_ERROR_DEVICE_LOST` after `Streaming` drops still triggers renderer recovery.
    watched_losses: Vec<Arc<AtomicBool>>,
}

#[cfg(any(windows, target_os = "linux"))]
impl Recovery {
    pub fn is_lost(&self) -> bool {
        self.lost
            || event_pending()
            || self
                .watched_losses
                .iter()
                .any(|flag| flag.load(Ordering::Acquire))
    }

    /// Registers a stream/connect attempt's shared device-loss flag so late loss during async
    /// teardown is still observed by the launcher loop. Deduplicates by `Arc::ptr_eq`.
    pub fn watch_loss(&mut self, flag: Arc<AtomicBool>) {
        if flag.load(Ordering::Acquire) {
            self.lost = true;
            return;
        }
        if !self.watched_losses.iter().any(|existing| Arc::ptr_eq(existing, &flag)) {
            self.watched_losses.push(flag);
        }
    }

    /// Promotes any fired watched flag into `self.lost` and retires flags whose producers have
    /// all dropped (synchronized via `Arc::get_mut`).
    pub fn poll_watched_losses(&mut self) {
        self.watched_losses.retain_mut(|flag| {
            if flag.load(Ordering::Acquire) {
                self.lost = true;
                return false;
            }
            if let Some(exclusive) = Arc::get_mut(flag) {
                if *exclusive.get_mut() {
                    self.lost = true;
                }
                return false;
            }
            true
        });
    }

    /// Drops watched flags belonging to the replaced renderer after recovery.
    pub fn clear_watched_losses(&mut self) {
        self.watched_losses.clear();
    }

    #[cfg(windows)]
    pub fn remember_device(&mut self, device: media::DeviceRef) {
        if device.is_some() {
            self.lost_devices.push(device);
        }
    }

    pub fn defer_reconnect(&mut self, mut plan: LaunchPlan) {
        plan.device = media::DeviceRef::default();
        self.pending_reconnect = Some(plan);
    }

    /// The reconnect that waited for the new renderer. Lost again meanwhile, it waits for the next
    /// one: the recovery ends a start that is under way.
    pub fn take_reconnect(&mut self) -> Option<LaunchPlan> {
        if self.is_lost() {
            return None;
        }
        self.pending_reconnect.take()
    }

    #[cfg(windows)]
    pub fn check_launcher_present_failure(&mut self, present_failed: bool, device_raw: *mut std::ffi::c_void) -> bool {
        if event_pending() {
            return true;
        }
        if present_failed {
            let device = media::DeviceRef::of_device(device_raw);
            if device.is_removed() {
                self.remember_device(device);
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HostRecord, Settings};
    use crate::stream::{color_probe, connect, present::PacingMode, recovery, Display, Exit, LaunchPlan};
    use nightjar_core::http::{App, AppRole, ClientIdentity, ServerInfo};
    use std::sync::Arc;

    /// Tier 1.5 + Tier 3.2: a lost render device no longer tells the user to restart Nightjar, and
    /// `Exit::RenderDeviceLost` triggers automatic reconnect on Windows only once video started.
    #[test]
    fn render_device_lost_exit_retries_after_video_started_on_windows_and_never_says_restart() {
        for kind in [SDL_EVENT_RENDER_DEVICE_RESET, SDL_EVENT_RENDER_DEVICE_LOST] {
            let reason = ended_reason(kind).expect("ends the stream");
            assert!(
                !reason.contains("Restart Nightjar"),
                "recovery remakes the renderer without restarting: {reason}"
            );
        }
        let exit = Exit::RenderDeviceLost(lost_reason().into());
        assert_eq!(
            exit.retryable(true),
            cfg!(any(windows, target_os = "linux")),
            "Windows and Linux reconnect after renderer recovery"
        );
        assert!(
            !exit.retryable(false),
            "never auto-reconnects when the stream never showed video"
        );
    }

    /// A stream of game 7, which the PC reports running.
    fn plan_of_game_7() -> LaunchPlan {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>7</currentgame><state>SUNSHINE_SERVER_BUSY</state><RustHostVersion>3.0.0</RustHostVersion></root>"#;
        LaunchPlan {
            host_id: 1,
            profile_id: None,
            host_name: "PC".into(),
            record: HostRecord::default(),
            info: ServerInfo::parse(xml, 47989).expect("the answer parses"),
            native: None,
            identity: Arc::new(ClientIdentity::generate().expect("identity")),
            app: App {
                id: 7,
                name: "Game".into(),
                hdr_supported: false,
                uuid: String::new(),
                host_index: None,
                art_version: String::new(),
                desktop: false,
                control: nightjar_core::http::AppControl::None,
                monitor_resume: false,
            },
            settings: Settings::default(),
            controllers_from: crate::app_types::ControllersFrom::Settings,
            display: Display {
                width: 1920,
                height: 1080,
                refresh_hz: 60.0,
                refresh_reported: true,
            },
            display_luminance: None,
            hdr_calibration: None,
            color_lut_store: Default::default(),
            lut_assets_dir: std::path::PathBuf::new(),
            display_id: String::new(),
            display_name: String::new(),
            pacing: PacingMode::Immediate,
            vrr: false,
            hardware: crate::media::Hardware::None,
            device: crate::media::DeviceRef::default(),
            gpu_decoder: None,
            dmabuf: false,
            kms_planes: false,
            metal_renderer: false,
            gpu_renderer: false,
            color_decodable: (0, String::new()),
            base_decodable: color_probe::Base::software(),
            packed_modes: 0,
            without_444: None,
            gamepad_mask: 0,
            launch_controllers: Default::default(),
            resume: false,
            launch_monitor: None,
            reconnecting: false,
            pyrowave_fallback_shown: false,
            full_color_lost_shown: false,
            join: false,
            joined: false,
            confirm_replace: false,
            pause_and_play: None,
            network: crate::network::Network::default(),
            host_link_mbps: 0,
            pace: None,
            bitrate_limit_kbps: 0,
            small_stream_input_only: false,
            above_pad: false,
            audio_only: None,
            microphone_muted: false,
            listed: true,
            negotiated_packet_size: 0,
            start_or_resume: false,
            resume_bitrate_kbps: None,
            bitrate_before_manual: None,
            resume_quality: None,
            client_commands: Default::default(),
            usb: Default::default(),
            recovery: None,
            video_shown: false,
        }
    }

    /// Tier 3.2: mid-stream device-loss reconnect obeys `auto_reconnect`, `away` and `AppRole`,
    /// and requests an immediate first attempt (`retry_now`) once `recover_renderer` succeeds.
    #[test]
    fn device_loss_reconnect_plan_respects_auto_reconnect_away_and_role() {
        let plan = plan_of_game_7();
        let now = recovery::now_ms();
        let mut rejoined =
            connect::automatic_rejoin(&plan, AppRole::Stream, true, false, 10_000, true, true)
                .expect("mid-stream device loss produces an automatic resume plan");
        assert!(rejoined.resume && rejoined.video_shown);
        let budget = rejoined.recovery.as_mut().expect("recovery backoff attached");
        assert_eq!(
            budget.next_delay(now),
            Some(0),
            "retry_now starts immediately after renderer recovery"
        );
        assert!(
            connect::automatic_rejoin(&plan, AppRole::Stream, false, false, 10_000, true, true)
                .is_none(),
            "auto_reconnect off"
        );
        assert!(
            connect::automatic_rejoin(&plan, AppRole::Stream, true, true, 10_000, true, true)
                .is_none(),
            "window minimized/hidden"
        );
        assert!(
            connect::automatic_rejoin(&plan, AppRole::RemoteMonitor, true, false, 10_000, true, true)
                .is_none(),
            "remote monitor"
        );
    }

    /// A second graphics reset while the renderer is made again ends every start: the stream then
    /// waits for the next renderer instead of ending with a message.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_reconnect_waits_for_the_next_renderer_when_the_device_is_lost_again() {
        let _guard = crate::sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut recovery = Recovery::default();
        recovery.defer_reconnect(plan_of_game_7());
        // SAFETY: this test owns SDL's event queue, and only sets the event's type.
        unsafe {
            assert!(SDL_InitSubSystem(SDL_INIT_EVENTS));
            let mut event: SDL_Event = std::mem::zeroed();
            event.r#type = SDL_EVENT_RENDER_DEVICE_LOST.0;
            assert!(SDL_PushEvent(&mut event));
            assert!(recovery.take_reconnect().is_none());
            SDL_FlushEvent(SDL_EVENT_RENDER_DEVICE_LOST.0);
            assert!(recovery.take_reconnect().is_some());
            SDL_QuitSubSystem(SDL_INIT_EVENTS);
        }
    }

    /// "Resume" and "Running Game" lead to the game the PC runs: its own remaps, and again after a
    /// reconnect, which goes on as that game.
    #[test]
    fn a_reconnect_from_a_resume_tile_plays_with_the_running_games_remaps() {
        use crate::controller_layers::{ControlLayer, ScopeMaps};
        let maps = |to: u32| -> ScopeMaps {
            let layer: ControlLayer =
                serde_json::from_value(serde_json::json!({ "b16": to })).expect("a layer");
            ScopeMaps::from([("usb:1532:0717".to_owned(), layer)])
        };
        let mut plan = plan_of_game_7();
        plan.record.save_game_maps("", 7, maps(0x1000));
        plan.record.save_game_maps("", 9, maps(0x2000));
        plan.app.id = 9;
        plan.app.control = nightjar_core::http::AppControl::Resume;
        let again = |plan: &LaunchPlan| {
            connect::automatic_rejoin(plan, AppRole::Stream, true, false, 10_000, true, true)
                .expect("a reconnect")
        };
        let rejoined = again(&plan);
        assert_eq!(rejoined.app.id, 7);
        assert_eq!(rejoined.controller_layers().game, maps(0x1000));
        assert_eq!(again(&rejoined).controller_layers().game, maps(0x1000));
    }

    /// Tier 1.5: `Teardown::join_until` waits for a teardown worker and preserves the handle on
    /// timeout (used on Windows by `App::recover_renderer` before destroying the old renderer).
    #[test]
    fn teardown_join_until_waits_for_worker_and_preserves_handle_on_timeout() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let mut td = crate::stream::spawn_background(move || {
            let _ = rx.recv();
        });
        assert!(
            !td.join_until(Instant::now() + Duration::from_millis(10)),
            "times out while worker runs"
        );
        assert!(!td.finished(), "handle preserved when still running");
        tx.send(()).unwrap();
        assert!(
            td.join_until(Instant::now() + Duration::from_secs(5)),
            "joins cleanly once finished"
        );
        assert!(td.finished());
    }

    /// Tier 1.3: `after_present_lost_for` catches SDL3's `D3D11_HandleDeviceLost` even when
    /// `SDL_RenderPresent` returned `true` (queuing `SDL_EVENT_RENDER_DEVICE_RESET`), as well as
    /// MSYS2 SDL3's `DXGI_ERROR_DEVICE_RESET` (false without a queued event).
    #[test]
    fn after_present_lost_detects_device_loss_even_when_present_returned_true() {
        assert!(!after_present_lost_for(false, false, false));
        assert!(!after_present_lost_for(true, false, false), "transient non-loss failure");
        assert!(after_present_lost_for(false, true, false), "SDL queued RENDER_DEVICE_RESET and returned true");
        assert!(after_present_lost_for(true, true, false), "SDL queued RENDER_DEVICE_LOST and returned false");
        assert!(after_present_lost_for(true, false, true), "DXGI_ERROR_DEVICE_RESET without SDL event");
        assert!(after_present_lost_for(false, false, true), "device already removed");
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn recovery_watched_loss_catches_late_teardown_loss_and_retires_clean_flags() {
        let mut recovery = Recovery::default();
        let late = Arc::new(AtomicBool::new(false));
        let clean = Arc::new(AtomicBool::new(false));
        recovery.watch_loss(late.clone());
        recovery.watch_loss(late.clone()); // duplicate ignored so Arc::get_mut can still retire it
        recovery.watch_loss(clean.clone());
        assert_eq!(recovery.watched_losses.len(), 2);
        assert!(!recovery.lost);

        // Producer drops without signalling loss -> retired on poll without latching `lost`.
        drop(clean);
        recovery.poll_watched_losses();
        assert_eq!(recovery.watched_losses.len(), 1);
        assert!(!recovery.lost);

        // Producer signals late loss during async teardown, then drops -> latches `lost` even if
        // `Streaming` is already gone.
        late.store(true, Ordering::Release);
        drop(late);
        recovery.poll_watched_losses();
        assert!(recovery.lost, "late post-exit device loss must latch recovery.lost");
        assert!(recovery.watched_losses.is_empty());
    }
}
