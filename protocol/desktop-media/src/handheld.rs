//! Steam Deck and other Linux handhelds in Game Mode, where gamescope is the compositor: Nightjar
//! starts fullscreen without a border, hides the pointer while a controller is in use, and asks
//! gamescope's swapchain for HDR (scRGB, else HDR10 as PQ) instead of the window's HDR state,
//! which SDL cannot read there. A desktop's launcher takes the Window setting's mode instead.
//! Everything here is pure, so the tests need no gamescope. Only [`overlay`] asks the X server.

pub mod overlay;

use std::ffi::OsStr;
use std::sync::OnceLock;
use crate::config::{Renderer, WindowMode};

/// Gamescope runs this session: `XDG_CURRENT_DESKTOP` names it (Game Mode sets
/// `gamescope`; a list is colon-separated), `GAMESCOPE_WAYLAND_DISPLAY` is set, which gamescope
/// sets for everything it starts, nested or embedded, or `WAYLAND_DISPLAY` itself names a
/// gamescope socket (`gamescope-<n>`), as a launcher exporting only that variable leaves it.
pub fn gamescope_in(xdg_current_desktop: Option<&OsStr>, gamescope_wayland_display: Option<&OsStr>, wayland_display: Option<&OsStr>) -> bool {
    let desktop = xdg_current_desktop.and_then(OsStr::to_str).unwrap_or("");
    desktop.split(':').any(|name| name.trim().eq_ignore_ascii_case("gamescope"))
        || gamescope_wayland_display.is_some_and(|display| !display.is_empty())
        || wayland_display.is_some_and(is_gamescope_display_name)
}

/// Whether `display` is exactly a gamescope socket name (`gamescope-<digits>`, as a path's
/// file name too): `gamescope-0-ei` (the libei socket) and `wayland-0` are not gamescope.
fn is_gamescope_display_name(display: &OsStr) -> bool {
    let Some(name) = display.to_str() else { return false };
    let base = name.rsplit('/').next().unwrap_or(name);
    base.strip_prefix("gamescope-").is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

/// [`gamescope_in`] for this process's environment, read once.
pub fn gamescope() -> bool {
    static GAMESCOPE: OnceLock<bool> = OnceLock::new();
    *GAMESCOPE.get_or_init(|| {
        gamescope_in(
            std::env::var_os("XDG_CURRENT_DESKTOP").as_deref(),
            std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").as_deref(),
            std::env::var_os("WAYLAND_DISPLAY").as_deref(),
        )
    })
}

/// The socket gamescope's Vulkan layer (its WSI layer, which offers the HDR swapchains) talks to
/// gamescope over: `GAMESCOPE_WAYLAND_DISPLAY` in `XDG_RUNTIME_DIR`, or the path itself when it
/// is absolute. None when there is no such display to check.
pub fn gamescope_socket(xdg_runtime_dir: Option<&OsStr>, gamescope_wayland_display: Option<&OsStr>) -> Option<std::path::PathBuf> {
    let display = std::path::Path::new(gamescope_wayland_display.filter(|d| !d.is_empty())?);
    if display.is_absolute() {
        return Some(display.to_owned());
    }
    Some(std::path::Path::new(xdg_runtime_dir.filter(|d| !d.is_empty())?).join(display))
}

/// The layer is turned off (`DISABLE_GAMESCOPE_WSI`) when its socket is not there: a Flatpak
/// without `xdg-run/gamescope-0` showed its swapchain then blocks until gamescope ends, where
/// without the layer the output is SDR with its reason.
pub fn gamescope_layer_off(socket: Option<&std::path::Path>, exists: impl Fn(&std::path::Path) -> bool) -> bool {
    socket.is_some_and(|socket| !exists(socket))
}

/// How the launcher's window opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartWindow {
    /// Fullscreen on the desktop's mode (never an exclusive mode change).
    pub fullscreen: bool,
    pub borderless: bool,
    /// The saved place and size from the last launch apply; a fullscreen launcher returns to them
    /// when the setting, or the Fullscreen hotkey, gives it a window again.
    pub restore_place: bool,
}

/// The launcher's window mode. Under gamescope, and straight to the display (KMS), it fills the
/// screen without a border from the start whatever the setting: there is no desktop to return
/// to, and a saved windowed place means nothing. On a desktop, the Window setting's Fullscreen
/// and Borderless both fill the screen on the desktop's mode, without a title bar and without an
/// exclusive mode change (the mode switch belongs to a stream); Windowed is the ordinary window.
pub fn launcher_window_mode(mode: WindowMode, fills_screen: bool) -> WindowMode {
    match mode {
        WindowMode::Windowed if !fills_screen => WindowMode::Windowed,
        _ => WindowMode::Borderless,
    }
}

/// [`launcher_window_mode`] as the flags of the window at creation. Fullscreen here is SDL's
/// fullscreen on the desktop's mode, as gamescope and KMS already open.
pub fn start_window(mode: WindowMode, fills_screen: bool) -> StartWindow {
    let fullscreen = launcher_window_mode(mode, fills_screen) != WindowMode::Windowed;
    StartWindow { fullscreen, borderless: fills_screen, restore_place: !fills_screen }
}

/// The window fills the screen with no desktop around it: gamescope, or straight to the display.
pub fn fills_screen() -> bool {
    gamescope() || crate::kms::active()
}

/// The launcher window's size at creation: 1280x800 on a desktop. Straight to the display, the
/// display's current mode (`screen`): SDL's KMSDRM sets the mode closest to the window's windowed
/// size, so a 1280x800 window would take a 4K TV down to 720p for the launcher and the stream.
/// On a desktop, Auto's `zoom` above 100 % grows the window with it, as far as 90 % of the screen,
/// so the pages keep the room they are laid out for.
pub fn start_size(kms: bool, screen: Option<(i32, i32)>, zoom: u32) -> (i32, i32) {
    match screen {
        Some((w, h)) if kms && w > 0 && h > 0 => (w, h),
        Some((w, h)) if zoom > 100 && w > 0 && h > 0 => {
            let grow = |base: i32, room: i32| (base * zoom as i32 / 100).min(room * 9 / 10).max(base);
            (grow(1280, w), grow(800, h))
        }
        _ => (1280, 800),
    }
}

/// What an input event is, for the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Controller,
    Mouse,
    /// Keys, touch and the rest leave the pointer as it is.
    Other,
}

/// The pointer outside streams: under gamescope it hides with the first controller input and
/// comes back with the mouse (on a Deck, the trackpads). Elsewhere it is never touched.
#[derive(Debug, Default)]
pub struct Pointer {
    gamescope: bool,
    hidden: bool,
}

impl Pointer {
    pub fn new(gamescope: bool) -> Self {
        Self { gamescope, hidden: false }
    }

    /// Some(visible) when the pointer has to change for `input`.
    pub fn input(&mut self, input: Input) -> Option<bool> {
        match input {
            Input::Controller if self.gamescope && !self.hidden => {
                self.hidden = true;
                Some(false)
            }
            Input::Mouse if self.hidden => {
                self.hidden = false;
                Some(true)
            }
            _ => None,
        }
    }

    /// A stream showed the pointer again on leaving (its cursor's clear): back to shown.
    pub fn shown(&mut self) {
        self.hidden = false;
    }
}

/// The swapchain colour spaces the window's Vulkan surface offers (with gamescope, its WSI layer).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub struct Offered {
    /// Extended sRGB linear on RGBA16F.
    pub scrgb: bool,
    /// HDR10 (ST 2084) on RGB10A2.
    pub hdr10: bool,
}

/// What the renderer presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "macos", target_os = "ios", target_os = "tvos"),
    allow(dead_code, reason = "Linux output negotiation diagnostics")
)]
pub enum Output {
    /// Linear light on an fp16 swapchain, SDL's own HDR path.
    Scrgb,
    /// SDL draws linear light and the present encodes it as BT.2020 PQ (the patched SDL's pass).
    Pq,
}

/// Why the output is SDR, for the log and, under gamescope, the stream's note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "macos", target_os = "ios", target_os = "tvos"),
    allow(dead_code, reason = "Linux output negotiation diagnostics")
)]
pub enum SdrReason {
    /// The software renderer was asked for: no swapchain to ask.
    NoGpuRenderer,
    /// The compositor reports no HDR for the window, and this is not gamescope.
    DisplayNotHdr,
    /// Neither scRGB nor HDR10 is offered.
    NotOffered,
    /// HDR10 is offered, but the PQ renderer could not be made.
    PqFailed,
    /// scRGB is offered, but the renderer's swapchain did not take it.
    SwapchainRefused,
    /// Only HDR10 is offered on a desktop and the renderer is not made for an HDR stream: PQ output
    /// is for HDR streams.
    PqWithoutHdrStream,
    /// Straight to the display (KMS), HDR on the GPU renderer is off for this Vulkan driver
    /// ([`kms_gpu_hdr`]); the Automatic or OpenGL renderer shows HDR on video planes.
    KmsHdrOff,
    /// Straight to the display (KMS), the renderer is not made for an HDR stream: the display
    /// leaves SDR for HDR streams only ([`kms_hdr_stream_only`]).
    KmsWithoutHdrStream,
    /// The renderer is not made for an HDR stream: Wayland and gamescope keep SDR swapchains
    /// for the launcher and SDR streams so SDR streams do not hold a display in HDR (`nightjar#216`).
    SdrStream,
}

impl SdrReason {
    pub fn says(self) -> &'static str {
        match self {
            Self::NoGpuRenderer => "the GPU renderer is not in use",
            Self::DisplayNotHdr => "the compositor reports no HDR for this window",
            Self::NotOffered => "the swapchain offers neither scRGB nor HDR10",
            Self::PqFailed => "HDR10 is offered but the PQ renderer could not be made",
            Self::SwapchainRefused => "scRGB is offered but the swapchain did not take it",
            Self::PqWithoutHdrStream => "only HDR10 is offered, and PQ output is used for HDR streams only",
            Self::KmsHdrOff => "HDR straight to the display is off for this Vulkan driver; the Automatic or OpenGL renderer shows HDR on video planes",
            Self::KmsWithoutHdrStream => "straight to the display, HDR output is used for HDR streams only, as on video planes",
            Self::SdrStream => "HDR output is used for HDR streams only",
        }
    }
}

/// The output to try. SDL's window HDR state (`window_hdr`) is what a desktop compositor says;
/// gamescope's Xwayland window never has one, so there the swapchain's colour spaces decide.
/// Only an HDR stream (`hdr_stream`) uses an HDR swapchain: the launcher and SDR streams stay on
/// SDR (just like macOS and Linux KMS) so SDR streams never keep a Wayland or gamescope display
/// in HDR (`nightjar#216`).
/// For an HDR stream, `prefer_pq` picks HDR10 PQ first (desktop default, or gamescope with
/// `NIGHTJAR_GAMESCOPE_PQ=1`), falling back to scRGB when PQ is not offered or `prefer_pq` is
/// false (gamescope's default [`scrgb_first`] or after PQ failed this run).
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn choose(
    gpu: bool,
    gamescope: bool,
    window_hdr: bool,
    hdr_stream: bool,
    prefer_pq: bool,
    offered: Offered,
) -> Result<Output, SdrReason> {
    if !gpu {
        return Err(SdrReason::NoGpuRenderer);
    }
    if !hdr_stream {
        return Err(SdrReason::SdrStream);
    }
    if !window_hdr && !gamescope {
        return Err(SdrReason::DisplayNotHdr);
    }
    if gamescope {
        return if offered.hdr10 && prefer_pq {
            Ok(Output::Pq)
        } else if offered.scrgb {
            Ok(Output::Scrgb)
        } else if offered.hdr10 {
            Ok(Output::Pq)
        } else {
            Err(SdrReason::NotOffered)
        };
    }
    if offered.hdr10 && prefer_pq {
        Ok(Output::Pq)
    } else if offered.scrgb {
        Ok(Output::Scrgb)
    } else if offered.hdr10 {
        Err(SdrReason::PqWithoutHdrStream)
    } else {
        Err(SdrReason::NotOffered)
    }
}

/// The output to try when `failed` could not be made: a desktop's PQ falls back to scRGB where it
/// is offered (KDE's scRGB is known to work), never straight to SDR.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn fallback(failed: Output, offered: Offered) -> Option<Output> {
    (failed == Output::Pq && offered.scrgb).then_some(Output::Scrgb)
}

/// The renderer presents HDR another way than the HDR10 PQ an HDR stream would get ([`choose`]):
/// HDR10 offered, the last decision was not PQ, PQ has not failed this run (`pq_failed`: its
/// fallback stays), and gamescope is not kept at scRGB ([`scrgb_first`]). A stream asking for HDR
/// makes it again for PQ once ([`renderer_switch`]).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn pq_unused(
    scrgb_first: bool,
    decision: Option<Result<Output, SdrReason>>,
    hdr10_offered: bool,
    pq_failed: bool,
) -> bool {
    // A renderer made again would be refused HDR for the same driver ([`kms_gpu_hdr`]).
    !scrgb_first && hdr10_offered && !pq_failed && decision != Some(Ok(Output::Pq)) && decision != Some(Err(SdrReason::KmsHdrOff))
}

/// `1` turns HDR on the GPU renderer straight to the display (KMS) on whatever the driver, `0`
/// off ([`kms_gpu_hdr`]).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const KMS_GPU_HDR_ENVIRONMENT: &str = "NIGHTJAR_KMS_GPU_HDR";

/// The first Mesa whose `VK_KHR_display` no longer frees an HDR swapchain with a page flip still
/// to come ([`kms_gpu_hdr`]): mesa#17046. None while no released Mesa has the fix.
pub const KMS_HDR_FIXED_MESA: Option<(u32, u32, u32)> = None;

/// The first Mesa whose `VK_KHR_display` offers HDR10 (its connector's Colorspace and HDR metadata).
pub const KMS_HDR_FIRST_MESA: (u32, u32, u32) = (25, 3, 0);

/// The Mesa version in a Vulkan driver's driverInfo ("Mesa 26.3.1 - kisak-mesa PPA",
/// "Mesa 26.0.0-devel (git-1a2b3c)"): None for other drivers.
pub fn mesa_version(driver_info: &str) -> Option<(u32, u32, u32)> {
    // The "Mesa " a version follows: the driver's name can say Mesa too ("Intel open-source Mesa
    // driver Mesa 25.2.8").
    let rest = driver_info.match_indices("Mesa ").map(|(at, _)| &driver_info[at + 5..]).find(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let mut parts = digits.split('.').map(|part| part.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}

/// Whether the GPU renderer may present HDR straight to the display (KMS, `VK_KHR_display`), by
/// its Vulkan driver's driverInfo (`driver_info`) and [`KMS_GPU_HDR_ENVIRONMENT`] (`env`); Err
/// says why not, for the log. Mesa offers it from 25.3, but up to a Mesa with the fix
/// ([`KMS_HDR_FIXED_MESA`]) destroying a swapchain that had HDR metadata leaves a page flip
/// event for its freed image, which crashes the process at the next swapchain's flip
/// (`wsi_display_page_flip_handler2`; docs/kms-gpu-hdr.md). Nightjar replaces its renderer
/// between the launcher and an HDR stream, so it stays off there; HDR streams straight to the
/// display play on video planes with the OpenGL renderer. Other drivers are untested.
pub fn kms_gpu_hdr(driver_info: &str, env: Option<&OsStr>) -> Result<(), String> {
    match env.and_then(OsStr::to_str) {
        Some("1") => return Ok(()),
        Some("0") => return Err(format!("{KMS_GPU_HDR_ENVIRONMENT} is 0")),
        _ => {}
    }
    let Some(version) = mesa_version(driver_info) else {
        return Err(format!("the Vulkan driver ({driver_info}) is not Mesa, and only Mesa's is known; {KMS_GPU_HDR_ENVIRONMENT}=1 tries it"));
    };
    let (major, minor, patch) = version;
    if version < KMS_HDR_FIRST_MESA {
        return Err(format!("Mesa {major}.{minor}.{patch} offers no HDR straight to the display (Mesa 25.3 and later do)"));
    }
    if KMS_HDR_FIXED_MESA.is_some_and(|fixed| version >= fixed) {
        return Ok(());
    }
    Err(format!(
        "Mesa {major}.{minor}.{patch} can crash when an HDR swapchain straight to the display is replaced (docs/kms-gpu-hdr.md); {KMS_GPU_HDR_ENVIRONMENT}=1 turns it on with a Mesa that has the fix"
    ))
}

/// Straight to the display (KMS) the GPU renderer's swapchain is what puts the display in HDR, so
/// only a renderer made for an HDR stream (`hdr_stream`) keeps `plan`'s HDR output, as on video
/// planes: the launcher and SDR streams stay SDR, whatever the swapchain offers and whether HDR
/// was asked for before.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn kms_hdr_stream_only(plan: Plan, hdr_stream: bool) -> Plan {
    match plan.decision {
        Ok(_) if !hdr_stream => Plan { decision: Err(SdrReason::KmsWithoutHdrStream), set_window_hdr: false, rebuild: false },
        _ => plan,
    }
}

/// Set to `1`, gamescope's HDR streams try HDR10 PQ instead of scRGB (opt-in; scRGB is the
/// default under gamescope because some drivers create a PQ swapchain that renders black).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const GAMESCOPE_PQ_ENVIRONMENT: &str = "NIGHTJAR_GAMESCOPE_PQ";

/// Gamescope's HDR streams keep scRGB first by default: disabled only when
/// [`GAMESCOPE_PQ_ENVIRONMENT`] (`value`) is `1`. When true, the renderer's makers hand [`plan`]
/// no HDR stream, and [`pq_unused`] finds nothing to switch, while PQ is still used when only
/// HDR10 (and not scRGB) is offered.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn scrgb_first(gamescope: bool, value: Option<&OsStr>) -> bool {
    gamescope && value != Some(OsStr::new("1"))
}

/// [`scrgb_first`] for this process.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn keeps_scrgb_first() -> bool {
    scrgb_first(gamescope(), std::env::var_os(GAMESCOPE_PQ_ENVIRONMENT).as_deref())
}

/// The compositor's window HDR state: SDL's flag, unless Nightjar set it itself for an earlier
/// renderer of the same window (a second attempt after a zero-copy renderer failed).
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn window_hdr_reported(flag: bool, set_by_nightjar: bool) -> bool {
    flag && !set_by_nightjar
}

/// What `sdl::hdr_output` does with the first renderer it was handed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub struct Plan {
    pub decision: Result<Output, SdrReason>,
    /// Set the window's HDR state to [`gamescope_hdr_properties`] (the compositor reports none).
    pub set_window_hdr: bool,
    /// Make the renderer again: SDL reads the window's HDR state, and PQ's present, at creation.
    pub rebuild: bool,
}

/// `display_hdr`: a display of the compositor has HDR on. Only an HDR stream (`hdr_stream`)
/// requests an HDR swapchain; SDR streams and the launcher stay on SDR (`SdrReason::SdrStream`)
/// so Wayland and gamescope never keep an scRGB HDR swapchain when streaming SDR (`nightjar#216`).
/// `prefer_pq` chooses HDR10 PQ ahead of scRGB when offered (desktop default, or gamescope with
/// `NIGHTJAR_GAMESCOPE_PQ=1`).
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn plan(
    gamescope: bool,
    window_hdr: bool,
    display_hdr: bool,
    hdr_stream: bool,
    prefer_pq: bool,
    offered: Offered,
) -> Plan {
    let decision = choose(
        true,
        gamescope,
        window_hdr || (display_hdr && hdr_stream),
        hdr_stream,
        prefer_pq,
        offered,
    );
    match decision {
        Ok(output) if !gamescope => Plan { decision, set_window_hdr: false, rebuild: output == Output::Pq },
        Ok(output) => Plan { decision, set_window_hdr: !window_hdr, rebuild: output == Output::Pq || !window_hdr },
        Err(_) => Plan { decision, set_window_hdr: false, rebuild: false },
    }
}

/// The output once the renderer is (re)made: SDR when it could not be made or its swapchain did
/// not take HDR.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn settle(output: Output, made: bool, hdr_taken: bool) -> Result<Output, SdrReason> {
    match (made && hdr_taken, output) {
        (true, output) => Ok(output),
        (false, Output::Pq) => Err(SdrReason::PqFailed),
        (false, Output::Scrgb) => Err(SdrReason::SwapchainRefused),
    }
}

/// The log line for the renderer's output decision: the renderer, what the swapchain offers, and
/// what was chosen or why it is SDR. `hdr_stream`: made for an HDR stream ([`choose`]).
/// `pq_failed`: PQ was tried first and could not be made, so the output is its [`fallback`].
#[allow(clippy::too_many_arguments)]
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn describe(
    renderer: &str,
    gamescope: bool,
    window_hdr: bool,
    display_hdr: bool,
    hdr_asked: bool,
    hdr_stream: bool,
    offered: Offered,
    decision: Result<Output, SdrReason>,
    pq_failed: bool,
) -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let pending = if !gamescope && !window_hdr { ", pending the window's report" } else { "" };
    let fell_back = if pq_failed { ", as HDR10 PQ could not be made" } else { "" };
    let output = match decision {
        Ok(Output::Scrgb) => format!("HDR as scRGB{pending}{fell_back}"),
        Ok(Output::Pq) => format!("HDR as HDR10 PQ (BT.2020, ST 2084){pending}"),
        Err(reason) => format!("SDR, {}", reason.says()),
    };
    format!(
        "renderer {renderer:?}: swapchain offers scRGB {}, HDR10 {}; gamescope {}, window HDR {}, display HDR {}, HDR asked {}, for an HDR stream {}; output {output}",
        yes(offered.scrgb), yes(offered.hdr10), yes(gamescope), yes(window_hdr), yes(display_hdr), yes(hdr_asked), yes(hdr_stream)
    )
}

/// SDR white and the peak gamescope's HDR output is drawn for, in nits, when SDL has no window
/// HDR state to take them from: BT.2408's reference white, and the 1000-nit peak HDR10 masters
/// and the Steam Deck OLED's panel share. Gamescope maps what is above its display's peak.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub const GAMESCOPE_SDR_WHITE_NITS: f32 = 203.0;
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub const GAMESCOPE_PEAK_NITS: f32 = 1000.0;

/// SDL's window HDR properties for those: SDR white in scRGB units (80 nits each) and the
/// headroom over it.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn gamescope_hdr_properties() -> (f32, f32) {
    (GAMESCOPE_SDR_WHITE_NITS / 80.0, GAMESCOPE_PEAK_NITS / GAMESCOPE_SDR_WHITE_NITS)
}

/// The window property the patched SDL's renderer takes its SDR white from, in place of the
/// window's own level (`vendor/sdl3-src/patches/renderer-sdr-white.patch`): a float, in scRGB units.
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub const RENDERER_SDR_WHITE_PROPERTY: &std::ffi::CStr = c"SDL.window.renderer.sdr_white_level";

/// The SDR white SDL's renderer draws its linear output with, in scRGB units (80 nits each),
/// where Nightjar sets it ([`RENDERER_SDR_WHITE_PROPERTY`]); None leaves the window's own level.
/// A desktop's scRGB: 1.0. Mesa describes an scRGB swapchain to a Wayland compositor with the
/// colour management protocol's default luminances, where 1.0 is the reference white, which the
/// compositor shows as its SDR white. SDL 3.4.20 reports the window's SDR white as the
/// compositor's reference luminance over 80 nits (2.5 at 203 nits) and its renderer multiplies
/// all it draws by that: the launcher and SDR streams came out that many times too bright.
/// PQ's present encodes 1.0 as 80 nits, absolute, so the window's own level is right there, and
/// with its headroom gives an HDR stream the display's peak. Under gamescope Nightjar sets the
/// window's HDR state itself ([`gamescope_hdr_properties`]).
#[cfg(any(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    test,
    feature = "test-support"
))]
pub fn renderer_sdr_white(gamescope: bool, output_pq: bool) -> Option<f32> {
    (!gamescope && !output_pq).then_some(1.0)
}

/// The light of a screen Windows shows HDR on, as an HDR stream draws for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenLevels {
    /// The white Windows shows SDR with, in scRGB units (80 nits each).
    pub white: f32,
    /// The brightest the picture is drawn, in nits.
    pub peak: f32,
    /// The screen named no peak above its SDR white, so [`Self::ASSUMED_PEAK_NITS`] stands in.
    pub assumed: bool,
}

impl ScreenLevels {
    /// What HDR10 pictures are commonly mastered for, and what a host takes for an unknown screen:
    /// they pass as they are, and the screen does with its highlights what it can.
    pub const ASSUMED_PEAK_NITS: f32 = 1000.0;

    /// From what Windows reports: the screen's peak in nits and its SDR white in scRGB units. Some
    /// screens name no peak, and the SDR brightness slider can go above the one they name. SDL
    /// takes both for a screen without HDR (`WIN_GetHDRProperties`: a headroom above 1 is HDR).
    pub fn read(peak: f32, white: f32) -> Self {
        let white = if white.is_finite() { white.max(1.0) } else { 1.0 };
        let named = Self { white, peak, assumed: false };
        // The headroom SDL works out, not `peak > white * 80`: rounding can leave that one at 1.
        if named.headroom().is_finite() && named.headroom() > 1.0 {
            return named;
        }
        // Above any white, or SDL's renderer would not draw HDR.
        Self { white, peak: Self::ASSUMED_PEAK_NITS.max(white * 160.0), assumed: true }
    }

    /// As SDL has it.
    pub fn headroom(&self) -> f32 {
        self.peak / 80.0 / self.white
    }
}

/// What to do about a window's HDR state on Windows ([`follow_screen`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Follow {
    Keep,
    Set(ScreenLevels),
    Clear,
}

/// `sdl_says`: SDL itself reports HDR for the window on this very screen, and its levels stay.
/// `has_hdr`: the window has HDR, set by Nightjar or reported by SDL for this or an earlier screen.
/// `screen`: what Windows says of the window's screen, None while it shows SDR.
pub fn follow_screen(sdl_says: bool, has_hdr: bool, screen: Option<ScreenLevels>) -> Follow {
    match screen {
        Some(_) if sdl_says => Follow::Keep,
        Some(levels) => Follow::Set(levels),
        None if has_hdr => Follow::Clear,
        None => Follow::Keep,
    }
}

/// What the log adds to a window's HDR report: the SDR white and headroom the compositor gave SDL
/// for the window (`white` in scRGB units), and the SDR white its renderer draws with (`drawn`).
pub fn describe_levels(white: f32, headroom: f32, drawn: Option<f32>) -> String {
    let drawn = drawn.map(|drawn| format!(", drawn with SDR white {drawn:.2}")).unwrap_or_default();
    format!("SDR white {:.0} nits, headroom {headroom:.2}{drawn}", white * 80.0)
}

/// Under gamescope, or when the platform allows an SDR fallback (Auto on KMS and Apple TV,
/// or a shader renderer on Apple TV), a missing HDR output gets a note instead of a refusal.
pub fn hdr_stream(asked: bool, output_hdr: bool, gamescope: bool, allow_sdr: bool) -> HdrStream {
    match (asked, output_hdr) {
        (false, _) => HdrStream::Sdr,
        (true, true) => HdrStream::Hdr,
        (true, false) if gamescope || allow_sdr => HdrStream::SdrWithNote,
        (true, false) => HdrStream::Refuse,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrStream {
    Hdr,
    Sdr,
    SdrWithNote,
    Refuse,
}

/// The window's HDR report can still turn HDR on: the swapchain took HDR and a display has it on.
/// Whether the renderer's swapchain can take HDR. With an SDL GPU device (Linux's "gpu" renderer)
/// its swapchain decides (`swapchain_hdr`). Without one, Windows' Direct3D 11 renderer follows the
/// window, while Linux's OpenGL renderer never presents HDR: Nightjar picks it at start when no
/// saved setting asks for HDR, and an HDR stream's start switches to the GPU renderer
/// ([`renderer_switch`]); another display would not help.
pub fn renderer_takes_hdr(windows: bool, gpu_device: bool, swapchain_hdr: bool) -> bool {
    if gpu_device { swapchain_hdr } else { windows }
}

pub fn hdr_report_can_come(swapchain_hdr: bool, display_hdr: bool) -> bool {
    swapchain_hdr && display_hdr
}

/// What an HDR stream refused on a desktop can do about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrRefusal {
    /// No display has HDR on.
    TurnHdrOn,
    /// A display has HDR on, and the renderer cannot present it: Linux's GPU renderer could not be
    /// made (`RendererSwitch`), or its swapchain did not take HDR when it was made for this stream.
    RendererSdr,
    /// The swapchain is ready and a display has HDR on, and this window has no HDR: another display's.
    MoveWindow,
}

impl HdrRefusal {
    /// Which case it is, for the log.
    pub fn case(self) -> &'static str {
        match self {
            Self::TurnHdrOn => "no display has HDR on",
            Self::RendererSdr => "the renderer has no HDR",
            Self::MoveWindow => "another display has HDR on",
        }
    }
}

pub fn hdr_refusal(swapchain_hdr: bool, display_hdr: bool) -> HdrRefusal {
    match (swapchain_hdr, display_hdr) {
        (_, false) => HdrRefusal::TurnHdrOn,
        (false, true) => HdrRefusal::RendererSdr,
        (true, true) => HdrRefusal::MoveWindow,
    }
}

/// The Linux renderer as a stream's start finds it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RendererNow {
    /// SDL's "gpu" renderer (else OpenGL, or software).
    pub gpu: bool,
    /// Its swapchain takes HDR.
    pub hdr_swapchain: bool,
    /// It was made for an HDR stream with a display's HDR on: making it again would change nothing.
    pub made_for_hdr: bool,
    /// The GPU renderer could not be made this run: a stream does not try again (each try makes a
    /// working renderer again), it is refused saying why.
    pub gpu_failed: bool,
    /// Its HDR is not the HDR10 PQ a desktop HDR stream would get ([`pq_unused`]).
    pub pq_unused: bool,
    /// PQ failed this run and the swapchain offers no scRGB: making it again for HDR would land on
    /// SDR again, so an HDR stream keeps it.
    pub hdr_unreachable: bool,
    /// The stream wants NVIDIA's optical flow, which its device has only when made for it
    /// (`sdl::optical_flow_missing`).
    pub flow_missing: bool,
}

/// Why a stream's start makes Linux's renderer again on the same window, before its checks.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererSwitch {
    /// From OpenGL to the GPU renderer, which the stream needs for this (`Settings::gpu_need`, or
    /// Vulkan video).
    ToGpu(&'static str),
    /// The GPU renderer again, for HDR: it was made for SDR, before a display had HDR on or a
    /// setting asked for HDR, and an SDR swapchain stays SDR; or made for scRGB on a desktop that
    /// offers the HDR10 PQ an HDR stream gets.
    ForHdr,
    /// The GPU renderer again, for SDR: an SDR stream must step back from a previous HDR swapchain
    /// (scRGB or PQ) so Wayland and gamescope do not stay in HDR mode (`nightjar#216`).
    ForSdr,
    /// The GPU renderer again, for the optical flow of frame generation: it was chosen after the
    /// renderer was made. The stream plays without it too, with Nightjar's own search.
    ForFlow,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl RendererSwitch {
    pub fn reason(self) -> &'static str {
        match self {
            Self::ToGpu(why) => why,
            Self::ForHdr => "HDR",
            Self::ForSdr => "SDR",
            Self::ForFlow => "optical flow",
        }
    }

    /// Whether the stream cannot start as it is set without it.
    pub fn needed(self) -> bool {
        self != Self::ForFlow
    }
}

/// Whether a stream's start switches Linux's renderer, and why. Nightjar starts on OpenGL when no
/// saved setting needs the GPU renderer (VAAPI pictures reach it as DMA-BUFs, `dmabuf`), so a
/// setting turned on later switches here instead of needing a restart. `need`: what in the stream's
/// settings needs the GPU renderer; `hdr`: it asks for HDR; `display_hdr`: a display has HDR on;
/// `busy`: a stream or a launch may use the renderer's device. On the GPU renderer, an SDR stream
/// steps back from an HDR swapchain (`RendererSwitch::ForSdr`) so Wayland and gamescope leave HDR
/// (`nightjar#216`), matching macOS and Linux KMS. Whatever it is made again for, it gets optical
/// flow when that is wanted; for that alone it is made again last. HDR alone with no display's HDR on keeps OpenGL:
/// the stream is refused either way, and the zero-copy path stays for the next SDR stream. The
/// Renderer setting at OpenGL (`choice`) never switches: the stream's check refuses it, naming the
/// setting.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn renderer_switch(choice: Renderer, now: RendererNow, need: Option<&'static str>, hdr: bool, display_hdr: bool, busy: bool) -> Option<RendererSwitch> {
    if busy || choice == Renderer::OpenGl || now.gpu_failed {
        return None;
    }
    if now.gpu && !hdr && now.hdr_swapchain {
        return Some(RendererSwitch::ForSdr);
    }
    if !now.gpu {
        return need.filter(|&why| why != "HDR" || display_hdr).map(RendererSwitch::ToGpu);
    }
    if hdr
        && display_hdr
        && (!now.hdr_swapchain || now.pq_unused)
        && !now.made_for_hdr
        && !now.hdr_unreachable
    {
        return Some(RendererSwitch::ForHdr);
    }
    now.flow_missing.then_some(RendererSwitch::ForFlow)
}

/// Whether a stream goes back from the GPU renderer to OpenGL for video planes. Straight to the
/// display at Automatic (`kms_auto_planes`, from `kms::renderer_for`), the launcher draws on
/// OpenGL so that streams go on video planes, which show HDR and 10-bit pictures; a stream that
/// needed the GPU renderer (shader upscaling, PyroWave, 4:4:4) left it on GPU. A later stream
/// that planes can show (`stream_on_planes`, as on OpenGL) goes back to OpenGL, once nothing
/// uses the device (`busy`), rather than play without planes until Nightjar restarts.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn back_to_planes(kms_auto_planes: bool, gpu: bool, stream_on_planes: bool, busy: bool) -> bool {
    kms_auto_planes && gpu && stream_on_planes && !busy
}

/// Whether the launcher makes the renderer again for SDR after an HDR stream. Straight to the
/// display (`kms`) the GPU renderer's HDR swapchain is what keeps the display in HDR, so once
/// nothing uses its device (`busy`) the renderer made for that stream (`made_for_hdr`) and
/// presenting HDR (`hdr_swapchain`) goes, as the video planes go back to SDR after a stream on
/// OpenGL. Elsewhere the compositor decides the display's mode, and the renderer stays for the
/// next HDR stream.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn sdr_after_hdr_stream(kms: bool, made_for_hdr: bool, hdr_swapchain: bool, busy: bool) -> bool {
    kms && made_for_hdr && hdr_swapchain && !busy
}

/// Whether HDR can reach a display, for the renderer switch: gamescope presents HDR whatever the
/// displays report, as in [`plan`]; elsewhere a display has HDR on.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn hdr_display(gamescope: bool, any_display_hdr: bool) -> bool {
    gamescope || any_display_hdr
}

/// Whether Linux starts on the GPU renderer: the Renderer setting, or at Auto whether a saved
/// setting or Vulkan video needs it (`needed`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn starts_on_gpu(choice: Renderer, needed: bool) -> bool {
    match choice {
        Renderer::Auto => needed,
        Renderer::OpenGl => false,
        Renderer::Gpu => true,
    }
}

/// The renderer a changed Renderer setting makes at once, with nothing streaming: Some(true) for the
/// GPU renderer, Some(false) for OpenGL, None to keep the one there (`gpu`). Auto keeps either: it
/// moves up when a stream needs it ([`renderer_switch`]), never down.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn renderer_for_choice(choice: Renderer, gpu: bool) -> Option<bool> {
    match choice {
        Renderer::Auto => None,
        Renderer::OpenGl => gpu.then_some(false),
        Renderer::Gpu => (!gpu).then_some(true),
    }
}

/// Whether a stream whose `need` (`Settings::gpu_need`) finds no GPU renderer is refused before
/// its checks. HDR (SDR may do on an SDR display) and PyroWave (its probe says more) refuse in
/// their own checks.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn refused_without_gpu(need: &str) -> bool {
    !matches!(need, "HDR" | "PyroWave")
}

#[cfg(test)]
mod tests;
