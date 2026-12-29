//! Nightjar on Linux without a desktop session: on a console or kiosk box with no Wayland or X11
//! (or when asked to), SDL's KMSDRM video driver opens the display straight through DRM KMS and
//! reads keyboards, mice and controllers from evdev, so the launcher (PCs, games, settings) and
//! a stream started from the command line work as on a desktop, fullscreen. During a stream the
//! decoded VA-API pictures go straight to a display plane (`stream::kms_scanout`), with the
//! overlay and menu on a plane above them, HDR metadata, VRR, content type Game and async flips.
//!
//! This module decides whether that mode is on (`decide`), from the "Display output" setting, the
//! `--kms` / `--no-kms` flags and the session; the decision goes to the log with its reason.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "DRM KMS is Linux-only; the decisions are tested everywhere"))]

pub mod plan;
#[cfg(target_os = "linux")]
pub mod drm;

use std::ffi::OsString;

use crate::config::DisplayOutput;

/// Forces KMS for this start, whatever the setting says.
pub const KMS_ARG: &str = "--kms";
/// Forces the desktop's window for this start.
pub const NO_KMS_ARG: &str = "--no-kms";

/// Takes `--kms` and `--no-kms` out of the arguments: Some(true) for KMS, Some(false) for the
/// desktop, None for neither; the last one given wins.
pub fn split_flag(args: Vec<OsString>) -> (Vec<OsString>, Option<bool>) {
    let mut flag = None;
    let rest = args
        .into_iter()
        .filter(|arg| {
            let found = if arg == KMS_ARG { Some(true) } else if arg == NO_KMS_ARG { Some(false) } else { None };
            if found.is_some() { flag = found; }
            found.is_none()
        })
        .collect();
    (rest, flag)
}

/// The desktop sessions SDL could show a window in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// `WAYLAND_DISPLAY`, or the default `wayland-0` socket in `XDG_RUNTIME_DIR`.
    pub wayland: bool,
    /// `DISPLAY`.
    pub x11: bool,
}

impl Session {
    /// Read through `var` and `connectable` (the environment and a socket probe; tests give
    /// their own). The default-socket branch probes by connecting, not by existence: socket
    /// files outlive their compositor across session switches, so a leftover `wayland-0`
    /// file must not read as a live Wayland session.
    pub fn read(var: impl Fn(&str) -> Option<OsString>, connectable: impl Fn(&std::path::Path) -> bool) -> Self {
        let set = |name: &str| var(name).is_some_and(|value| !value.is_empty());
        let wayland = set("WAYLAND_DISPLAY")
            || var("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()).is_some_and(|dir| connectable(&std::path::Path::new(&dir).join("wayland-0")));
        Self { wayland, x11: set("DISPLAY") }
    }

    pub fn any(self) -> bool {
        self.wayland || self.x11
    }
}

/// Whether a Unix socket at `path` accepts a connection: a live compositor, not the file it
/// leaves behind when it dies. Off Unix there is no such socket to probe.
// Linux/Unix: DRM KMS sessions live behind Unix sockets; probe them live.
#[cfg(unix)]
pub fn socket_connectable(path: &std::path::Path) -> bool {
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

/// [`socket_connectable`] off Unix, where the default-socket branch never runs a session.
// Non-Unix (Windows/macOS): no KMS Unix socket exists to probe.
#[cfg(not(unix))]
pub fn socket_connectable(path: &std::path::Path) -> bool {
    path.exists()
}

/// Where Nightjar shows itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// A window on the desktop (Wayland or X11), as always.
    Desktop,
    /// SDL's KMSDRM video driver, straight on the display.
    Kms,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub backend: Backend,
    /// The log line's reason.
    pub why: String,
    /// The SDL video drivers to ask for, None to leave the environment's `SDL_VIDEO_DRIVER` to
    /// SDL. The desktop pins Wayland and X11: SDL's own order would fall through to KMSDRM.
    pub driver_hint: Option<&'static str>,
}

/// The backend for this start. `SDL_VIDEO_DRIVER` in the environment is SDL's to follow and wins
/// over everything; then the flags, then the setting; Automatic draws through KMS only where no
/// desktop session is there to show a window in.
pub fn decide(flag: Option<bool>, setting: DisplayOutput, session: Session, sdl_video_driver: Option<&str>) -> Decision {
    if let Some(driver) = sdl_video_driver.filter(|d| !d.is_empty()) {
        let kms = driver.split(',').next().is_some_and(|first| first.trim() == "kmsdrm");
        let ignored = match flag {
            Some(asked) if asked != kms => format!("; {} is ignored", if asked { KMS_ARG } else { NO_KMS_ARG }),
            _ => String::new(),
        };
        return Decision { backend: if kms { Backend::Kms } else { Backend::Desktop }, why: format!("SDL_VIDEO_DRIVER is {driver}{ignored}"), driver_hint: None };
    }
    let (kms, why) = match (flag, setting) {
        (Some(true), _) => (true, format!("{KMS_ARG} was given")),
        (Some(false), _) => (false, format!("{NO_KMS_ARG} was given")),
        (None, DisplayOutput::Kms) => (true, "Display output is set to straight to the display".to_owned()),
        (None, DisplayOutput::Desktop) => (false, "Display output is set to the desktop".to_owned()),
        (None, DisplayOutput::Automatic) if session.any() => (false, format!("a {} session is there", if session.wayland { "Wayland" } else { "X11" })),
        (None, DisplayOutput::Automatic) => (true, "no Wayland or X11 session is there".to_owned()),
    };
    Decision { backend: if kms { Backend::Kms } else { Backend::Desktop }, why, driver_hint: Some(if kms { KMS_DRIVER } else { DESKTOP_DRIVERS }) }
}

/// SDL's video driver for straight to the display.
pub const KMS_DRIVER: &str = "kmsdrm";
/// SDL's video drivers for the desktop, in SDL's own order: never KMSDRM behind the desktop's back.
pub const DESKTOP_DRIVERS: &str = "wayland,x11";

/// The renderer KMS mode draws with: OpenGL (EGL on GBM), on which SDL keeps DRM master on its
/// own descriptor, so a stream's pictures can go on display planes; the GPU renderer's Vulkan
/// display surface takes the display for itself, so with it every stream is composited. The
/// Renderer setting at Automatic takes OpenGL with video planes on; a renderer chosen by hand is
/// kept, and then (GPU) the log says the planes are off.
pub fn renderer_for(choice: crate::config::Renderer, video_planes: bool) -> Option<bool> {
    use crate::config::Renderer;
    match choice {
        Renderer::Auto if video_planes => Some(false),
        _ => None,
    }
}

/// What a failed start through the desktop says when no Wayland or X11 session is there: the
/// desktop was asked for (flag or setting), so SDL does not fall back to the display on its own.
pub fn desktop_failure(error: &str) -> String {
    format!(
        "Nightjar found no Wayland or X11 session to show its window in ({error}). Start it in a desktop session, or choose Straight to the display (Settings, Display output, or {KMS_ARG}) to draw on the display from a text console."
    )
}

/// What a failed start in KMS mode says: SDL's error and what it usually means. `connected` is
/// how many connectors of the card have a display, None when the cards could not be read.
pub fn start_failure(error: &str, connected: Option<usize>) -> String {
    if connected == Some(0) {
        return format!(
            "Nightjar could not open the display through KMS ({error}): no connected display was found on the graphics card. Connect a display and turn it on, or choose another card with SDL_KMSDRM_DEVICE_INDEX."
        );
    }
    format!(
        "Nightjar could not open the display through KMS ({error}). It needs read and write access to /dev/dri/card* and /dev/input/event* \
         (the video and input groups, or a seat from logind), and no other program showing on that display. Run it from a text console, or pass {NO_KMS_ARG} in a desktop session."
    )
}

/// Straight to the display the GPU renderer can rarely be made (Vulkan finds no display while
/// SDL's KMSDRM holds it), and the plain renderer draws no shader passes: what needs them plays
/// without them, with a notice, instead of refusing the stream. Turns off Upscaling and Sharper
/// colored text, then Less color banding unless the video planes (`planes`, asked with what is
/// left) show the 10-bit pictures themselves; returns what it turned off (`Settings::gpu_need`
/// names). HDR and PyroWave keep their own checks, which say what they found.
pub fn without_gpu(settings: &mut crate::config::Settings, planes: impl Fn(&crate::config::Settings) -> bool) -> Vec<&'static str> {
    use crate::config::Upscaling;
    let mut off = Vec::new();
    // MetalFX (macOS) never runs here and needs no shader pass: it stays chosen, as Bilinear.
    if !matches!(settings.upscaling, Upscaling::Bilinear | Upscaling::MetalFx) {
        settings.upscaling = Upscaling::Bilinear;
        off.push("upscaling");
    }
    if settings.prefer_yuv444 {
        settings.prefer_yuv444 = false;
        off.push("4:4:4");
    }
    if settings.sdr_10bit && !planes(settings) {
        settings.sdr_10bit = false;
        off.push("10-bit SDR");
    }
    off
}

/// The process's own decision, made once before SDL starts (`set`), for the rest of the run.
static BACKEND: std::sync::OnceLock<Backend> = std::sync::OnceLock::new();

pub fn set(backend: Backend) {
    let _ = BACKEND.set(backend);
}

/// `--kms` or `--no-kms` from the command line (`split_flag`), kept for `run`'s decision.
static FLAG: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();

pub fn set_flag(flag: Option<bool>) {
    let _ = FLAG.set(flag);
}

pub fn flag() -> Option<bool> {
    FLAG.get().copied().flatten()
}

/// Nightjar draws through KMS this run.
pub fn active() -> bool {
    BACKEND.get() == Some(&Backend::Kms)
}

/// Opt in to the Raspberry Pi request decoder for eligible HEVC streams.
pub fn hevc_drm_prime() -> bool {
    cfg!(target_os = "linux") && std::env::var("NIGHTJAR_HEVC_DRM_PRIME").as_deref() == Ok("1")
}

/// The probe and the stream use the same output policy. On KMS keep the
/// plane requirement. A desktop window can always take a transferred NV12 frame.
pub(crate) fn prime_for_stream(kms_planes: bool) -> bool {
    prime_enabled(BACKEND.get().copied(), kms_planes, hevc_drm_prime())
}

fn prime_enabled(backend: Option<Backend>, kms_planes: bool, opted_in: bool) -> bool {
    opted_in && match backend {
        Some(Backend::Desktop) => true,
        Some(Backend::Kms) => kms_planes,
        None => false,
    }
}

/// Whether SDL's cursor can't reach the display: straight to the display on the GPU renderer,
/// the Vulkan driver holds DRM master, so SDL cannot set the display's cursor plane. The
/// launcher then draws its pointer itself, and a stream asks the host to keep its cursor in the
/// video rather than send cursor shapes.
pub fn sdl_cursor_hidden(renderer_name: &str) -> bool {
    active() && renderer_name == "gpu"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(wayland: bool, x11: bool) -> Session {
        Session { wayland, x11 }
    }

    #[test]
    fn prime_requires_opt_in_and_only_kms_needs_planes() {
        for backend in [Backend::Desktop, Backend::Kms] {
            for planes in [false, true] {
                assert!(!prime_enabled(Some(backend), planes, false));
            }
        }
        assert!(prime_enabled(Some(Backend::Desktop), false, true));
        assert!(prime_enabled(Some(Backend::Kms), true, true));
        assert!(!prime_enabled(Some(Backend::Kms), false, true));
        assert!(!prime_enabled(None, false, true));
    }

    #[test]
    fn the_flags_come_out_of_the_arguments_and_the_last_one_wins() {
        let args = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(split_flag(args(&["--host", "pc"])), (args(&["--host", "pc"]), None));
        assert_eq!(split_flag(args(&["--kms", "--host", "pc"])), (args(&["--host", "pc"]), Some(true)));
        assert_eq!(split_flag(args(&["--kms", "--no-kms"])), (Vec::new(), Some(false)));
    }

    #[test]
    fn a_session_is_wayland_display_the_default_socket_or_display() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |name: &str| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v));
        let none = |_: &std::path::Path| false;
        assert_eq!(Session::read(env(&[]), none), session(false, false));
        assert_eq!(Session::read(env(&[("WAYLAND_DISPLAY", "wayland-1")]), none), session(true, false));
        assert_eq!(Session::read(env(&[("DISPLAY", ":0")]), none), session(false, true));
        assert_eq!(Session::read(env(&[("DISPLAY", "")]), none), session(false, false), "an empty variable is none");
        let socket = |path: &std::path::Path| path == std::path::Path::new("/run/user/1000/wayland-0");
        assert_eq!(Session::read(env(&[("XDG_RUNTIME_DIR", "/run/user/1000")]), socket), session(true, false), "SDL connects to wayland-0 by default");
        assert_eq!(Session::read(env(&[("XDG_RUNTIME_DIR", "/run/user/1000")]), none), session(false, false), "a leftover socket file that accepts no connection is no session");
    }

    #[test]
    fn automatic_draws_through_kms_only_without_a_session() {
        let d = decide(None, DisplayOutput::Automatic, session(false, false), None);
        assert_eq!((d.backend, d.driver_hint), (Backend::Kms, Some("kmsdrm")));
        assert!(d.why.contains("no Wayland or X11"));
        let d = decide(None, DisplayOutput::Automatic, session(true, true), None);
        assert_eq!((d.backend, d.driver_hint), (Backend::Desktop, Some(DESKTOP_DRIVERS)));
        assert!(d.why.contains("Wayland"));
        assert!(decide(None, DisplayOutput::Automatic, session(false, true), None).why.contains("X11"));
    }

    #[test]
    fn the_setting_and_the_flags_decide_over_the_session() {
        assert_eq!(decide(None, DisplayOutput::Kms, session(true, false), None).backend, Backend::Kms);
        assert_eq!(decide(None, DisplayOutput::Desktop, session(false, false), None).backend, Backend::Desktop);
        assert_eq!(decide(Some(true), DisplayOutput::Desktop, session(true, false), None).backend, Backend::Kms);
        let d = decide(Some(false), DisplayOutput::Kms, session(false, false), None);
        // The desktop pins SDL to Wayland and X11, so SDL cannot fall back to KMSDRM by itself.
        assert_eq!((d.backend, d.driver_hint), (Backend::Desktop, Some("wayland,x11")));
        assert!(d.why.contains("--no-kms"));
        assert_eq!(decide(None, DisplayOutput::Desktop, session(false, false), None).driver_hint, Some(DESKTOP_DRIVERS));
    }

    #[test]
    fn start_failures_name_the_missing_desktop_or_display() {
        let desktop = desktop_failure("No available video device");
        assert!(desktop.contains("no Wayland or X11 session") && desktop.contains("Straight to the display") && desktop.contains(KMS_ARG), "{desktop}");
        let none = start_failure("error getting KMSDRM displays information", Some(0));
        assert!(none.contains("no connected display was found") && !none.contains("read and write access"), "{none}");
        for connected in [Some(1), None] {
            assert!(start_failure("Permission denied", connected).contains("read and write access"));
        }
    }

    #[test]
    fn sdl_video_driver_in_the_environment_wins_and_a_flag_against_it_is_said_to_be_ignored() {
        let d = decide(Some(true), DisplayOutput::Kms, session(false, false), Some("wayland"));
        assert_eq!((d.backend, d.driver_hint), (Backend::Desktop, None));
        assert!(d.why.contains("--kms is ignored"), "{}", d.why);
        let d = decide(None, DisplayOutput::Desktop, session(true, false), Some("kmsdrm,offscreen"));
        assert_eq!((d.backend, d.driver_hint), (Backend::Kms, None), "SDL tries its list in order");
        assert_eq!(decide(None, DisplayOutput::Automatic, session(false, false), Some("")).backend, Backend::Kms, "an empty variable is unset");
    }

    #[test]
    fn without_the_gpu_renderer_a_kms_stream_plays_without_what_needs_it() {
        use crate::config::{Settings, Upscaling};
        let mut settings = Settings { upscaling: Upscaling::Fsr1, prefer_yuv444: true, sdr_10bit: true, hdr: true, ..Settings::default() };
        assert_eq!(without_gpu(&mut settings, |_| false), ["upscaling", "4:4:4", "10-bit SDR"]);
        assert_eq!((settings.upscaling, settings.prefer_yuv444, settings.sdr_10bit), (Upscaling::Bilinear, false, false));
        assert!(settings.hdr, "HDR keeps its own check");
        assert_eq!(settings.gpu_need(), Some("HDR"));
        // Video planes show 10-bit pictures themselves.
        let mut planes = Settings { sdr_10bit: true, ..Settings::default() };
        assert!(without_gpu(&mut planes, |s| s.upscaling == Upscaling::Bilinear).is_empty());
        assert!(planes.sdr_10bit);
        assert!(without_gpu(&mut Settings::default(), |_| false).is_empty());
        // MetalFX needs no shader pass, so nothing is reported off and the choice stays.
        let mut metalfx = Settings { upscaling: Upscaling::MetalFx, ..Settings::default() };
        assert!(without_gpu(&mut metalfx, |_| false).is_empty());
        assert_eq!(metalfx.upscaling, Upscaling::MetalFx);
    }

    #[test]
    fn automatic_renderer_takes_opengl_for_video_planes_and_a_chosen_renderer_stays() {
        use crate::config::Renderer;
        assert_eq!(renderer_for(Renderer::Auto, true), Some(false));
        assert_eq!(renderer_for(Renderer::Auto, false), None);
        assert_eq!(renderer_for(Renderer::Gpu, true), None);
        assert_eq!(renderer_for(Renderer::OpenGl, true), None);
    }
}
