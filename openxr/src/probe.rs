//! Two-minute headset probe runner and zero-PII diagnostic report formatter.
//!
//! Every line uses short tokens (< 32 chars) separated by `": "` so `RedactedLog.redact()`
//! preserves all headset facts while stripping any personal data.

use crate::abi::*;
use crate::runtime::OpenXrRuntime;
use crate::screen::ScreenConfig;
use crate::session::{
    FrameOutcome, OpenXrScreenSession, SessionConfig, SessionLifecycle, VideoSurfacePath,
};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoPathRecommendation {
    DirectAndroidSurfaceSwapchain,
    SurfaceTextureFallbackActive,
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
    fn failed(
        android_api_level: u32,
        runtime_name: &str,
        extensions: ProbeExtensions,
        reason: String,
    ) -> Self {
        Self {
            android_api_level,
            runtime_name: runtime_name.into(),
            extensions,
            video_path: VideoPathRecommendation::FlatWindowFallback,
            ready_reached: false,
            gles_image_released: false,
            quad_frames_submitted: 0,
            cylinder_frames_submitted: 0,
            failure_reason: Some(reason),
        }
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
        let e = self.extensions;
        let _ = writeln!(out, "# Nightjar Headset Probe (no personal data)");
        let _ = writeln!(out, "api_level: {}", self.android_api_level);
        let _ = writeln!(out, "runtime: {runtime_clean}");
        let _ = writeln!(out, "path: {}", self.video_path.short_label());
        let _ = writeln!(out, "ready_reached: {}", self.ready_reached);
        let _ = writeln!(out, "gles_image_released: {}", self.gles_image_released);
        let _ = writeln!(out, "adv android_instance: {}", e.android_create_instance);
        let _ = writeln!(out, "adv opengl_es: {}", e.opengl_es_enable);
        let _ = writeln!(
            out,
            "adv surface_swapchain: {}",
            e.android_surface_swapchain
        );
        let _ = writeln!(
            out,
            "adv fb_surface_create: {}",
            e.fb_android_surface_swapchain_create
        );
        let _ = writeln!(out, "adv cylinder_layer: {}", e.composition_layer_cylinder);
        let _ = writeln!(out, "adv fb_passthrough: {}", e.fb_passthrough);
        let _ = writeln!(out, "adv fb_refresh_rate: {}", e.fb_display_refresh_rate);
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

/// Runs the OpenXR probe, waiting up to `max_ready_wait` for `XR_SESSION_STATE_READY`, releasing
/// at least one swapchain image in GLES fallback mode, and submitting both flat quad and curved
/// cylinder layers. Always releases all OpenXR handles before returning.
pub fn run_probe_with_wait<R: OpenXrRuntime, F: FnMut(u32)>(
    mut runtime: R,
    config: SessionConfig,
    android_api_level: u32,
    frames_per_shape: u32,
    max_ready_wait: Duration,
    mut on_gles_texture: F,
) -> ProbeReport {
    // Khronos Android OpenXR loader requires xrInitializeLoaderKHR before enumerating extensions.
    if let Some(android) = config.android
        && let Err(err) =
            runtime.initialize_loader_android(android.application_vm, android.loader_context)
    {
        return ProbeReport::failed(
            android_api_level,
            "loader_init_failed",
            ProbeExtensions::default(),
            err.to_string(),
        );
    }

    let available = match runtime.enumerate_instance_extensions() {
        Ok(list) => list,
        Err(err) => {
            return ProbeReport::failed(
                android_api_level,
                "unavailable",
                ProbeExtensions::default(),
                err.to_string(),
            );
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
            return ProbeReport::failed(
                android_api_level,
                "open_failed",
                extensions,
                err.to_string(),
            );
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

    let (mut ready_reached, mut gles_image_released) = (false, false);
    let (mut quad_frames, mut cylinder_frames) = (0u32, 0u32);
    let mut failure_reason = None;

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
            Ok(_) if Instant::now() >= deadline => {
                failure_reason = Some("timeout waiting for READY".into());
                break;
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(15)),
            Err(err) => {
                failure_reason = Some(err.to_string());
                break;
            }
        }
    }

    if failure_reason.is_none()
        && session.video_surface_path() == VideoSurfacePath::GlesSurfaceTextureFallback
    {
        match session.acquire_fallback_texture() {
            Ok(tex_id) => {
                if tex_id != 0 {
                    on_gles_texture(tex_id);
                }
                match session.release_fallback_texture() {
                    Ok(()) => gles_image_released = true,
                    Err(err) => failure_reason = Some(err.to_string()),
                }
            }
            Err(err) => failure_reason = Some(err.to_string()),
        }
    }

    let mut run_shape = |curve: f32, expect_cyl: bool, count: &mut u32| -> Option<String> {
        session.set_screen(ScreenConfig {
            curve,
            ..session.screen()
        });
        for _ in 0..frames_per_shape {
            match session.tick_frame() {
                Ok(FrameOutcome::Submitted { is_cylinder, .. }) if is_cylinder == expect_cyl => {
                    *count += 1;
                }
                Ok(FrameOutcome::Exited | FrameOutcome::SessionLost) => break,
                Ok(_) => {}
                Err(err) => return Some(err.to_string()),
            }
        }
        None
    };
    if failure_reason.is_none() {
        failure_reason = run_shape(0.0, false, &mut quad_frames);
    }
    if failure_reason.is_none() && extensions.composition_layer_cylinder {
        failure_reason = run_shape(0.5, true, &mut cylinder_frames);
    }

    drop(session);
    ProbeReport {
        android_api_level,
        runtime_name,
        extensions,
        video_path,
        ready_reached,
        gles_image_released,
        quad_frames_submitted: quad_frames,
        cylinder_frames_submitted: cylinder_frames,
        failure_reason,
    }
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
        assert!(
            report.ready_reached && !report.gles_image_released && report.failure_reason.is_none()
        );
        assert_eq!(
            report.video_path,
            VideoPathRecommendation::DirectAndroidSurfaceSwapchain
        );
        assert_eq!(
            (
                report.quad_frames_submitted,
                report.cylinder_frames_submitted
            ),
            (5, 5)
        );
        assert_eq!(leaks.live_objects(), 0);

        let text = report.format_report_file();
        assert!(text.contains("api_level: 34") && text.contains("failure: none"));
        for token in text.split_whitespace() {
            assert!(
                token.len() < 32,
                "token would be redacted by RedactedLog: {token}"
            );
        }
    }

    #[test]
    fn gles_fallback_probe_releases_image_and_timeout_reports_cleanly() {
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
            |t| prepared_tex = t,
        );
        assert!(report.ready_reached && report.gles_image_released && prepared_tex == 101);
        assert_eq!(
            report.video_path,
            VideoPathRecommendation::SurfaceTextureFallbackActive
        );
        assert_eq!(
            (
                report.quad_frames_submitted,
                report.cylinder_frames_submitted
            ),
            (5, 5)
        );
        assert_eq!(leaks.live_objects(), 0);

        let fake_timeout = FakeOpenXrRuntime::quest3_like();
        let leaks2 = fake_timeout.leak_tracker();
        let timed_out = run_probe_with_wait(
            fake_timeout,
            SessionConfig::default(),
            34,
            5,
            Duration::from_millis(20),
            |_| {},
        );
        assert!(!timed_out.ready_reached);
        assert_eq!(
            timed_out.failure_reason.as_deref(),
            Some("timeout waiting for READY")
        );
        assert_eq!(leaks2.live_objects(), 0);
    }
}
