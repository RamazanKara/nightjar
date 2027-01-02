//! Two-minute headset probe runner and zero-PII diagnostic report formatter.
//!
//! Because Nightjar maintainers do not own Quest 3 or Steam Frame test devices, a volunteer can
//! launch this probe once, read the pass/fail summary on screen, and send the generated report
//! right from the headset. Every line uses short tokens (< 32 chars) separated by `": "` so
//! `RedactedLog.redact()` preserves all headset facts while still stripping any personal data.

use crate::abi::*;
use crate::runtime::OpenXrRuntime;
use crate::screen::ScreenConfig;
use crate::session::{
    FrameOutcome, OpenXrScreenSession, SessionConfig, SessionLifecycle, VideoSurfacePath,
};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// Which video presentation path the headset supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoPathRecommendation {
    /// Zero-copy `MediaCodec` -> `XR_KHR_android_surface_swapchain` directly sampled by compositor.
    DirectAndroidSurfaceSwapchain,
    /// Fallback active (e.g., Steam Frame / Lepton without native surface swapchain):
    /// `MediaCodec` -> `SurfaceTexture` (GLES OES) -> standard OpenXR GLES swapchain.
    SurfaceTextureFallbackActive,
    /// No OpenXR runtime or usable graphics swapchain available; stay on standard Android 2D window.
    FlatWindowFallback,
}

impl VideoPathRecommendation {
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::DirectAndroidSurfaceSwapchain => "direct_surface",
            Self::SurfaceTextureFallbackActive => "gles_fallback",
            Self::FlatWindowFallback => "flat_window",
        }
    }
}

/// Extension capability matrix advertised by the headset's OpenXR runtime.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProbeExtensions {
    pub android_create_instance: bool,
    pub opengl_es_enable: bool,
    pub android_surface_swapchain: bool,
    pub fb_android_surface_swapchain_create: bool,
    pub composition_layer_cylinder: bool,
    pub fb_passthrough: bool,
    pub fb_display_refresh_rate: bool,
}

/// Zero-PII result of a two-minute headset probe run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeReport {
    pub android_api_level: u32,
    pub runtime_name: String,
    pub extensions: ProbeExtensions,
    pub video_path: VideoPathRecommendation,
    pub ready_reached: bool,
    pub gles_image_released: bool,
    pub quad_frames_submitted: u32,
    pub cylinder_frames_submitted: u32,
    pub failure_reason: Option<String>,
}

impl ProbeReport {
    /// Short one-screen summary for the headset user.
    pub fn screen_summary(&self) -> String {
        let status = if self.failure_reason.is_none() && self.ready_reached {
            "PASS"
        } else {
            "FALLBACK"
        };
        format!(
            "Nightjar Headset Probe: {status}\nVideo path: {}\nQuad frames: {} | Cylinder frames: {}\nPassthrough: {} | Refresh rate: {}",
            self.video_path.short_label(),
            self.quad_frames_submitted,
            self.cylinder_frames_submitted,
            yes_no(self.extensions.fb_passthrough),
            yes_no(self.extensions.fb_display_refresh_rate),
        )
    }

    /// Plain-text report with zero personal data and short tokens (< 32 chars) so
    /// `RedactedLog.redact()` never turns legitimate lines into `[data]`.
    pub fn format_report_file(&self) -> String {
        let mut out = String::new();
        let runtime_clean: String = self
            .runtime_name
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .take(64)
            .collect();
        let _ = writeln!(out, "# Nightjar Headset Probe (no personal data)");
        let _ = writeln!(out, "api_level: {}", self.android_api_level);
        let _ = writeln!(out, "runtime: {runtime_clean}");
        let _ = writeln!(out, "path: {}", self.video_path.short_label());
        let _ = writeln!(out, "ready_reached: {}", self.ready_reached);
        let _ = writeln!(out, "gles_image_released: {}", self.gles_image_released);
        let _ = writeln!(
            out,
            "adv android_instance: {}",
            self.extensions.android_create_instance
        );
        let _ = writeln!(out, "adv opengl_es: {}", self.extensions.opengl_es_enable);
        let _ = writeln!(
            out,
            "adv surface_swapchain: {}",
            self.extensions.android_surface_swapchain
        );
        let _ = writeln!(
            out,
            "adv fb_surface_create: {}",
            self.extensions.fb_android_surface_swapchain_create
        );
        let _ = writeln!(
            out,
            "adv cylinder_layer: {}",
            self.extensions.composition_layer_cylinder
        );
        let _ = writeln!(
            out,
            "adv fb_passthrough: {}",
            self.extensions.fb_passthrough
        );
        let _ = writeln!(
            out,
            "adv fb_refresh_rate: {}",
            self.extensions.fb_display_refresh_rate
        );
        let _ = writeln!(out, "quad_frames: {}", self.quad_frames_submitted);
        let _ = writeln!(out, "cylinder_frames: {}", self.cylinder_frames_submitted);
        let _ = writeln!(
            out,
            "failure: {}",
            self.failure_reason.as_deref().unwrap_or("none")
        );
        out
    }
}

/// Runs a short, fail-safe OpenXR capability and layer-submission probe with default wait budget.
pub fn run_probe<R: OpenXrRuntime>(
    runtime: R,
    config: SessionConfig,
    android_api_level: u32,
    frames_per_shape: u32,
) -> ProbeReport {
    run_probe_with_wait(
        runtime,
        config,
        android_api_level,
        frames_per_shape,
        Duration::from_secs(5),
        |_tex_id| {},
    )
}

/// Runs the OpenXR probe, waiting up to `max_ready_wait` for `XR_SESSION_STATE_READY`, releasing
/// at least one swapchain image in GLES fallback mode (invoking `on_gles_texture` so the caller
/// can clear/draw into the acquired texture), and submitting both flat quad and curved cylinder
/// layers. Always releases all OpenXR handles before returning.
pub fn run_probe_with_wait<R: OpenXrRuntime, F: FnMut(u32)>(
    mut runtime: R,
    config: SessionConfig,
    android_api_level: u32,
    frames_per_shape: u32,
    max_ready_wait: Duration,
    mut on_gles_texture: F,
) -> ProbeReport {
    // Android Khronos OpenXR loader requires xrInitializeLoaderKHR BEFORE enumerating extensions!
    if let Some(android) = config.android
        && let Err(err) =
            runtime.initialize_loader_android(android.application_vm, android.loader_context)
    {
        return ProbeReport {
            android_api_level,
            runtime_name: "loader_init_failed".into(),
            extensions: ProbeExtensions::default(),
            video_path: VideoPathRecommendation::FlatWindowFallback,
            ready_reached: false,
            gles_image_released: false,
            quad_frames_submitted: 0,
            cylinder_frames_submitted: 0,
            failure_reason: Some(err.to_string()),
        };
    }

    let available = match runtime.enumerate_instance_extensions() {
        Ok(list) => list,
        Err(err) => {
            return ProbeReport {
                android_api_level,
                runtime_name: "unavailable".into(),
                extensions: ProbeExtensions::default(),
                video_path: VideoPathRecommendation::FlatWindowFallback,
                ready_reached: false,
                gles_image_released: false,
                quad_frames_submitted: 0,
                cylinder_frames_submitted: 0,
                failure_reason: Some(err.to_string()),
            };
        }
    };
    let has = |name: &str| available.iter().any(|ext| ext == name);
    let extensions = ProbeExtensions {
        android_create_instance: has(XR_KHR_ANDROID_CREATE_INSTANCE_EXT),
        opengl_es_enable: has(XR_KHR_OPENGL_ES_ENABLE_EXT),
        android_surface_swapchain: has(XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT),
        fb_android_surface_swapchain_create: has(XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT),
        composition_layer_cylinder: has(XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT),
        fb_passthrough: has(XR_FB_PASSTHROUGH_EXT),
        fb_display_refresh_rate: has(XR_FB_DISPLAY_REFRESH_RATE_EXT),
    };

    let mut session = match OpenXrScreenSession::open(runtime, config) {
        Ok(s) => s,
        Err(err) => {
            return ProbeReport {
                android_api_level,
                runtime_name: "open_failed".into(),
                extensions,
                video_path: VideoPathRecommendation::FlatWindowFallback,
                ready_reached: false,
                gles_image_released: false,
                quad_frames_submitted: 0,
                cylinder_frames_submitted: 0,
                failure_reason: Some(err.to_string()),
            };
        }
    };
    let runtime_name = session.runtime_name().to_string();
    let video_path = match session.video_surface_path() {
        VideoSurfacePath::DirectAndroidSurface => {
            VideoPathRecommendation::DirectAndroidSurfaceSwapchain
        }
        VideoSurfacePath::GlesSurfaceTextureFallback => {
            VideoPathRecommendation::SurfaceTextureFallbackActive
        }
        VideoSurfacePath::HeadlessSimulated => VideoPathRecommendation::FlatWindowFallback,
    };

    let mut ready_reached = false;
    let mut gles_image_released = false;
    let mut quad_frames_submitted = 0u32;
    let mut cylinder_frames_submitted = 0u32;
    let mut failure_reason = None;

    // C5: Wait up to `max_ready_wait` for XR_SESSION_STATE_READY so real runtimes reach running.
    let deadline = Instant::now() + max_ready_wait;
    loop {
        match session.poll_events() {
            Ok(lc) if lc.is_running() => {
                ready_reached = true;
                break;
            }
            Ok(SessionLifecycle::Exiting | SessionLifecycle::LossPending) => {
                failure_reason = Some("session exited before READY".into());
                break;
            }
            Ok(_) => {
                if Instant::now() >= deadline {
                    failure_reason = Some("timeout waiting for READY".into());
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(err) => {
                failure_reason = Some(err.to_string());
                break;
            }
        }
    }

    // C5: OpenXR requires at least one released swapchain image before submitting a GLES layer.
    if failure_reason.is_none()
        && session.video_surface_path() == VideoSurfacePath::GlesSurfaceTextureFallback
    {
        match session.acquire_fallback_texture() {
            Ok(tex_id) => {
                if tex_id != 0 {
                    on_gles_texture(tex_id);
                }
                if let Err(err) = session.release_fallback_texture() {
                    failure_reason = Some(err.to_string());
                } else {
                    gles_image_released = true;
                }
            }
            Err(err) => {
                failure_reason = Some(err.to_string());
            }
        }
    }

    // Submit flat quad frames.
    if failure_reason.is_none() {
        session.set_screen(ScreenConfig {
            curve: 0.0,
            ..session.screen()
        });
        for _ in 0..frames_per_shape {
            match session.tick_frame() {
                Ok(FrameOutcome::Submitted {
                    is_cylinder: false, ..
                }) => quad_frames_submitted += 1,
                Ok(FrameOutcome::Exited | FrameOutcome::SessionLost) => break,
                Ok(_) => {}
                Err(err) => {
                    failure_reason = Some(err.to_string());
                    break;
                }
            }
        }
    }

    // Submit curved cylinder frames when supported.
    if failure_reason.is_none() && extensions.composition_layer_cylinder {
        session.set_screen(ScreenConfig {
            curve: 0.5,
            ..session.screen()
        });
        for _ in 0..frames_per_shape {
            match session.tick_frame() {
                Ok(FrameOutcome::Submitted {
                    is_cylinder: true, ..
                }) => cylinder_frames_submitted += 1,
                Ok(FrameOutcome::Exited | FrameOutcome::SessionLost) => break,
                Ok(_) => {}
                Err(err) => {
                    failure_reason = Some(err.to_string());
                    break;
                }
            }
        }
    }

    drop(session);

    ProbeReport {
        android_api_level,
        runtime_name,
        extensions,
        video_path,
        ready_reached,
        gles_image_released,
        quad_frames_submitted,
        cylinder_frames_submitted,
        failure_reason,
    }
}

const fn yes_no(v: bool) -> &'static str {
    if v { "yes" } else { "no" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeOpenXrRuntime;

    #[test]
    fn quest3_probe_passes_and_emits_short_tokens_surviving_redaction() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        let leaks = fake.leak_tracker();
        fake.push_session_state(XR_SESSION_STATE_READY);

        let report = run_probe_with_wait(
            fake,
            SessionConfig::default(),
            34,
            5,
            Duration::from_millis(50),
            |_| {},
        );
        assert!(report.ready_reached);
        assert!(!report.gles_image_released);
        assert_eq!(
            report.video_path,
            VideoPathRecommendation::DirectAndroidSurfaceSwapchain
        );
        assert_eq!(report.quad_frames_submitted, 5);
        assert_eq!(report.cylinder_frames_submitted, 5);
        assert!(report.failure_reason.is_none());
        assert_eq!(leaks.live_objects(), 0);

        let text = report.format_report_file();
        assert!(text.contains("api_level: 34"));
        assert!(text.contains("adv fb_surface_create: true"));
        assert!(text.contains("failure: none"));
        // H1: No contiguous token >= 32 chars that RedactedLog would wipe into [data].
        for token in text.split_whitespace() {
            assert!(
                token.len() < 32,
                "token would be redacted by RedactedLog: {token}"
            );
        }
    }

    #[test]
    fn steam_frame_lepton_without_surface_swapchain_releases_gles_image_before_submitting() {
        let mut fake = FakeOpenXrRuntime::steam_frame_lepton_without_surface_swapchain();
        let leaks = fake.leak_tracker();
        fake.push_session_state(XR_SESSION_STATE_READY);

        let mut prepared_tex = 0u32;
        let report = run_probe_with_wait(
            fake,
            SessionConfig::default(),
            34,
            5,
            Duration::from_millis(50),
            |tex| prepared_tex = tex,
        );
        assert!(report.ready_reached);
        assert!(report.gles_image_released);
        assert_eq!(prepared_tex, 101);
        assert_eq!(
            report.video_path,
            VideoPathRecommendation::SurfaceTextureFallbackActive
        );
        assert!(report.extensions.composition_layer_cylinder);
        assert!(!report.extensions.android_surface_swapchain);
        assert!(report.extensions.opengl_es_enable);
        assert_eq!(report.quad_frames_submitted, 5);
        assert_eq!(report.cylinder_frames_submitted, 5);
        assert!(report.failure_reason.is_none());
        assert_eq!(leaks.live_objects(), 0);
    }

    #[test]
    fn probe_reports_timeout_cleanly_when_ready_never_arrives() {
        let fake = FakeOpenXrRuntime::quest3_like();
        let leaks = fake.leak_tracker();
        let report = run_probe_with_wait(
            fake,
            SessionConfig::default(),
            34,
            5,
            Duration::from_millis(20),
            |_| {},
        );
        assert!(!report.ready_reached);
        assert_eq!(report.quad_frames_submitted, 0);
        assert_eq!(
            report.failure_reason.as_deref(),
            Some("timeout waiting for READY")
        );
        assert_eq!(leaks.live_objects(), 0);
    }
}
