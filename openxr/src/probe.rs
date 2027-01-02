//! Two-minute headset probe runner and zero-PII diagnostic report formatter.
//!
//! Because Nightjar maintainers do not own Quest 3 or Steam Frame test devices, a volunteer can
//! launch this probe once, read the pass/fail summary on screen, and share the generated report
//! file. The report intentionally contains NO hostnames, IP addresses, account names, or device
//! serial numbers.

use crate::abi::*;
use crate::runtime::OpenXrRuntime;
use crate::screen::ScreenConfig;
use crate::session::{FrameOutcome, OpenXrScreenSession, SessionConfig, VideoSurfacePath};
use std::fmt::Write as _;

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

/// Extension capability matrix reported by the headset's OpenXR runtime.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProbeExtensions {
    pub android_create_instance: bool,
    pub opengl_es_enable: bool,
    pub android_surface_swapchain: bool,
    pub fb_android_surface_swapchain_create: bool,
    pub composition_layer_cylinder: bool,
    pub fb_passthrough: bool,
    pub fb_display_refresh_rate: bool,
    pub ext_hand_tracking: bool,
    pub fb_hand_tracking_aim: bool,
}

/// Zero-PII result of a two-minute headset probe run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeReport {
    pub android_api_level: u32,
    pub runtime_name: String,
    pub extensions: ProbeExtensions,
    pub video_path: VideoPathRecommendation,
    pub quad_frames_submitted: u32,
    pub cylinder_frames_submitted: u32,
    pub failure_reason: Option<String>,
}

impl ProbeReport {
    /// Short one-screen summary for the headset user.
    pub fn screen_summary(&self) -> String {
        let status = if self.failure_reason.is_none() {
            "PASS"
        } else {
            "FALLBACK"
        };
        format!(
            "Nightjar Headset Probe: {status}\nVideo path: {:?}\nQuad frames: {} | Cylinder frames: {}\nPassthrough ext: {} | Refresh-rate ext: {} | Hand-aim ext: {}",
            self.video_path,
            self.quad_frames_submitted,
            self.cylinder_frames_submitted,
            yes_no(self.extensions.fb_passthrough),
            yes_no(self.extensions.fb_display_refresh_rate),
            yes_no(self.extensions.fb_hand_tracking_aim),
        )
    }

    /// Plain-text report saved to `nightjar-xr-probe-report.txt`. Contains zero personal data.
    pub fn format_report_file(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# Nightjar OpenXR Headset Probe Report (no personal data)"
        );
        let _ = writeln!(out, "android_api_level={}", self.android_api_level);
        let _ = writeln!(out, "runtime_name={}", self.runtime_name);
        let _ = writeln!(out, "video_path={:?}", self.video_path);
        let _ = writeln!(
            out,
            "ext_android_create_instance={}",
            self.extensions.android_create_instance
        );
        let _ = writeln!(
            out,
            "ext_opengl_es_enable={}",
            self.extensions.opengl_es_enable
        );
        let _ = writeln!(
            out,
            "ext_android_surface_swapchain={}",
            self.extensions.android_surface_swapchain
        );
        let _ = writeln!(
            out,
            "ext_fb_android_surface_swapchain_create={}",
            self.extensions.fb_android_surface_swapchain_create
        );
        let _ = writeln!(
            out,
            "ext_composition_layer_cylinder={}",
            self.extensions.composition_layer_cylinder
        );
        let _ = writeln!(out, "ext_fb_passthrough={}", self.extensions.fb_passthrough);
        let _ = writeln!(
            out,
            "ext_fb_display_refresh_rate={}",
            self.extensions.fb_display_refresh_rate
        );
        let _ = writeln!(
            out,
            "ext_hand_tracking={}",
            self.extensions.ext_hand_tracking
        );
        let _ = writeln!(
            out,
            "ext_fb_hand_tracking_aim={}",
            self.extensions.fb_hand_tracking_aim
        );
        let _ = writeln!(out, "quad_frames_submitted={}", self.quad_frames_submitted);
        let _ = writeln!(
            out,
            "cylinder_frames_submitted={}",
            self.cylinder_frames_submitted
        );
        let _ = writeln!(
            out,
            "failure_reason={}",
            self.failure_reason.as_deref().unwrap_or("none")
        );
        out
    }
}

/// Runs a short, fail-safe OpenXR capability and layer-submission probe.
/// Never panics and always releases all OpenXR handles before returning.
pub fn run_probe<R: OpenXrRuntime>(
    runtime: R,
    config: SessionConfig,
    android_api_level: u32,
    frames_per_shape: u32,
) -> ProbeReport {
    let available = match runtime.enumerate_instance_extensions() {
        Ok(list) => list,
        Err(err) => {
            return ProbeReport {
                android_api_level,
                runtime_name: "unavailable".into(),
                extensions: ProbeExtensions::default(),
                video_path: VideoPathRecommendation::FlatWindowFallback,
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
        ext_hand_tracking: has(XR_EXT_HAND_TRACKING_EXT),
        fb_hand_tracking_aim: has(XR_FB_HAND_TRACKING_AIM_EXT),
    };

    let mut session = match OpenXrScreenSession::open(runtime, config) {
        Ok(s) => s,
        Err(err) => {
            return ProbeReport {
                android_api_level,
                runtime_name: "open_failed".into(),
                extensions,
                video_path: VideoPathRecommendation::FlatWindowFallback,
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

    let mut quad_frames_submitted = 0u32;
    let mut cylinder_frames_submitted = 0u32;
    let mut failure_reason = None;

    // Submit flat quad frames.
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
    fn quest3_probe_passes_and_emits_zero_pii_report() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        let leaks = fake.leak_tracker();
        fake.push_session_state(XR_SESSION_STATE_READY);

        let report = run_probe(fake, SessionConfig::default(), 34, 5);
        assert_eq!(
            report.video_path,
            VideoPathRecommendation::DirectAndroidSurfaceSwapchain
        );
        assert_eq!(report.quad_frames_submitted, 5);
        assert_eq!(report.cylinder_frames_submitted, 5);
        assert!(report.failure_reason.is_none());
        assert_eq!(leaks.live_objects(), 0);

        let text = report.format_report_file();
        assert!(text.contains("android_api_level=34"));
        assert!(text.contains("ext_fb_android_surface_swapchain_create=true"));
        assert!(text.contains("failure_reason=none"));
    }

    #[test]
    fn steam_frame_lepton_without_surface_swapchain_exercises_gles_fallback() {
        let mut fake = FakeOpenXrRuntime::steam_frame_lepton_without_surface_swapchain();
        let leaks = fake.leak_tracker();
        fake.push_session_state(XR_SESSION_STATE_READY);

        let report = run_probe(fake, SessionConfig::default(), 34, 5);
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
}
