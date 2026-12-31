use super::*;

fn os(s: &str) -> Option<&OsStr> {
    Some(OsStr::new(s))
}

#[test]
fn gamescope_is_found_by_its_desktop_name_or_wayland_display() {
    assert!(gamescope_in(os("gamescope"), None, None), "Game Mode");
    assert!(gamescope_in(os("KDE:gamescope"), None, None), "a list");
    assert!(gamescope_in(os("Gamescope"), None, None));
    assert!(gamescope_in(None, os("gamescope-0"), None), "nested gamescope keeps the desktop's name");
    assert!(gamescope_in(os("KDE"), os("gamescope-0"), None));
    assert!(gamescope_in(None, None, os("gamescope-0")), "a launcher exporting only WAYLAND_DISPLAY");
    assert!(gamescope_in(None, None, os("/run/user/1000/gamescope-1")), "as a socket path");
    assert!(!gamescope_in(None, None, os("gamescope-0-ei")), "the libei socket is not the display");
    assert!(!gamescope_in(None, None, os("wayland-0")));
    assert!(!gamescope_in(None, None, os("gamescope-")));
    assert!(!gamescope_in(os("KDE"), None, None), "Desktop Mode");
    assert!(!gamescope_in(os("GNOME"), os(""), None), "an empty variable is no gamescope");
    assert!(!gamescope_in(os("notgamescope"), None, None));
    assert!(!gamescope_in(None, None, None));
}

#[test]
fn gamescopes_layer_goes_off_only_when_its_socket_is_missing() {
    let socket = gamescope_socket(os("/run/user/1000"), os("gamescope-0")).unwrap();
    assert_eq!(socket, std::path::Path::new("/run/user/1000").join("gamescope-0"));
    assert_eq!(gamescope_socket(os("/run/user/1000"), os("/tmp/gs/gamescope-1")).unwrap(), std::path::Path::new("/tmp/gs/gamescope-1"));
    assert_eq!(gamescope_socket(os("/run/user/1000"), None), None, "no gamescope display, nothing to check");
    assert_eq!(gamescope_socket(os("/run/user/1000"), os("")), None);
    assert_eq!(gamescope_socket(None, os("gamescope-0")), None);
    assert!(gamescope_layer_off(Some(&socket), |_| false), "a sandbox without the socket");
    assert!(!gamescope_layer_off(Some(&socket), |_| true));
    assert!(!gamescope_layer_off(None, |_| false));
}

#[test]
fn under_gamescope_the_window_is_borderless_fullscreen_and_stays_so() {
    let deck = start_window(WindowMode::Windowed, true);
    assert!(deck.fullscreen && deck.borderless);
    assert!(!deck.restore_place, "a saved windowed place is not used");
    let windowed = start_window(WindowMode::Windowed, false);
    assert_eq!(windowed, StartWindow { fullscreen: false, borderless: false, restore_place: true });
}

#[test]
fn on_a_desktop_fullscreen_and_borderless_open_the_launcher_fullscreen_without_a_title_bar() {
    for mode in [WindowMode::Fullscreen, WindowMode::Borderless, WindowMode::Space] {
        let start = start_window(mode, false);
        assert!(start.fullscreen, "{mode:?}");
        assert!(!start.borderless, "the fullscreen window has no border of its own");
        assert!(start.restore_place, "the saved place is what a window returns to");
    }
    // The handheld and straight-to-the-display window keeps the display's mode whatever the setting.
    for mode in [WindowMode::Fullscreen, WindowMode::Borderless, WindowMode::Space, WindowMode::Windowed] {
        assert_eq!(launcher_window_mode(mode, true), WindowMode::Borderless, "{mode:?}");
    }
}

#[test]
fn straight_to_the_display_the_launcher_opens_at_the_displays_mode() {
    assert_eq!(start_size(true, Some((3840, 2160)), 200), (3840, 2160));
    assert_eq!(start_size(false, Some((3840, 2160)), 100), (1280, 800), "a desktop window keeps its size");
    assert_eq!(start_size(true, None, 100), (1280, 800), "no mode read: SDL picks");
    assert_eq!(start_size(true, Some((0, 0)), 100), (1280, 800));
    assert_eq!(start_size(false, Some((3840, 2160)), 200), (2560, 1600), "Auto at 200 % keeps 1280x800 points");
    assert_eq!(start_size(false, Some((2880, 1800)), 250), (2592, 1620), "no larger than 90 % of the screen");
    assert_eq!(start_size(false, None, 200), (1280, 800));
}

#[test]
fn the_pointer_hides_for_a_controller_only_under_gamescope() {
    let mut pointer = Pointer::new(true);
    assert_eq!(pointer.input(Input::Mouse), None, "already shown");
    assert_eq!(pointer.input(Input::Controller), Some(false));
    assert_eq!(pointer.input(Input::Controller), None, "hidden once");
    assert_eq!(pointer.input(Input::Other), None, "keys leave it hidden");
    assert_eq!(pointer.input(Input::Mouse), Some(true), "the trackpad brings it back");
    assert_eq!(pointer.input(Input::Mouse), None);
    pointer.input(Input::Controller);
    pointer.shown();
    assert_eq!(pointer.input(Input::Mouse), None, "a stream's end showed it");
    assert_eq!(pointer.input(Input::Controller), Some(false));

    let mut desktop = Pointer::new(false);
    assert_eq!(desktop.input(Input::Controller), None);
    assert_eq!(desktop.input(Input::Mouse), None);
}

#[test]
fn gamescope_takes_scrgb_first_a_desktop_hdr_stream_pq_and_sdr_says_why() {
    let both = Offered { scrgb: true, hdr10: true };
    let pq_only = Offered { scrgb: false, hdr10: true };
    let scrgb_only = Offered { scrgb: true, hdr10: false };
    assert_eq!(choose(true, true, false, true, true, both), Ok(Output::Pq), "gamescope's HDR stream with PQ opt-in");
    assert_eq!(choose(true, true, false, true, false, both), Ok(Output::Scrgb), "gamescope's HDR stream defaults to scRGB");
    assert_eq!(choose(true, true, false, true, true, scrgb_only), Ok(Output::Scrgb), "gamescope without HDR10: scRGB");
    assert_eq!(choose(true, true, false, true, false, pq_only), Ok(Output::Pq), "gamescope HDR stream offering only HDR10");
    assert_eq!(choose(true, true, false, false, false, both), Err(SdrReason::SdrStream), "gamescope SDR stream steps back to SDR");
    assert_eq!(choose(true, true, false, false, false, pq_only), Err(SdrReason::SdrStream), "gamescope SDR stream stays SDR even on PQ-only");
    assert_eq!(choose(true, false, true, true, true, both), Ok(Output::Pq), "a desktop HDR stream presents as HDR10 PQ");
    assert_eq!(choose(true, false, true, true, true, pq_only), Ok(Output::Pq));
    assert_eq!(choose(true, false, true, true, true, scrgb_only), Ok(Output::Scrgb), "no HDR10: scRGB");
    assert_eq!(choose(true, false, true, true, false, both), Ok(Output::Scrgb), "desktop HDR stream after PQ failed falls back to scRGB");
    assert_eq!(choose(true, false, true, true, false, pq_only), Err(SdrReason::PqWithoutHdrStream), "PQ-only desktop after PQ failed");
    assert_eq!(choose(true, false, true, false, false, both), Err(SdrReason::SdrStream), "Wayland SDR stream never keeps scRGB");
    assert_eq!(choose(true, true, false, true, true, Offered::default()), Err(SdrReason::NotOffered), "gamescope without --hdr-enabled");
    assert_eq!(choose(true, false, false, true, true, both), Err(SdrReason::DisplayNotHdr), "a desktop with HDR off");
    assert_eq!(choose(false, true, true, true, true, both), Err(SdrReason::NoGpuRenderer));
}

#[test]
fn a_desktops_pq_that_fails_falls_back_to_scrgb_not_sdr() {
    let both = Offered { scrgb: true, hdr10: true };
    assert_eq!(fallback(Output::Pq, both), Some(Output::Scrgb), "KDE's scRGB");
    assert_eq!(fallback(Output::Pq, Offered { scrgb: false, hdr10: true }), None, "nothing else offered: SDR with the reason");
    assert_eq!(fallback(Output::Scrgb, both), None, "scRGB failing is the last HDR try");
    assert_eq!(settle(Output::Pq, true, false), Err(SdrReason::PqFailed), "the first try");
    assert_eq!(settle(fallback(Output::Pq, both).unwrap(), true, true), Ok(Output::Scrgb), "the second");
}

#[test]
fn a_desktop_renderer_without_pq_is_made_again_for_an_hdr_stream_once() {
    assert!(pq_unused(false, Some(Ok(Output::Scrgb)), true, false), "scRGB made for an SDR setting");
    assert!(pq_unused(false, Some(Err(SdrReason::DisplayNotHdr)), true, false));
    assert!(!pq_unused(false, Some(Ok(Output::Pq)), true, false));
    assert!(!pq_unused(false, Some(Ok(Output::Scrgb)), false, false), "no HDR10 offered");
    assert!(!pq_unused(true, Some(Ok(Output::Scrgb)), true, false), "gamescope kept at scRGB by default");
    assert!(scrgb_first(true, None) && scrgb_first(true, Some("0".as_ref())) && scrgb_first(true, Some("".as_ref())) && !scrgb_first(true, Some("1".as_ref())));
    assert!(!scrgb_first(false, None) && !scrgb_first(false, Some("0".as_ref())) && !scrgb_first(false, Some("1".as_ref())), "a desktop's PQ has its own switches");
    let scrgb = RendererNow { gpu: true, hdr_swapchain: true, made_for_hdr: false, gpu_failed: false, pq_unused: true, hdr_unreachable: false, flow_missing: false };
    assert_eq!(renderer_switch(Renderer::Auto, scrgb, Some("HDR"), true, true, false), Some(RendererSwitch::ForHdr));
    assert_eq!(renderer_switch(Renderer::Auto, scrgb, None, false, true, false), Some(RendererSwitch::ForSdr), "an SDR stream steps back from scRGB");
    assert_eq!(RendererSwitch::ForSdr.reason(), "SDR");
    let tried = RendererNow { made_for_hdr: true, ..scrgb };
    assert_eq!(renderer_switch(Renderer::Auto, tried, Some("HDR"), true, true, false), None, "PQ fell back to scRGB once: no second try");
    assert_eq!(renderer_switch(Renderer::Auto, tried, None, false, true, false), Some(RendererSwitch::ForSdr), "an SDR stream steps back after an HDR stream");
    let sdr_after_pq = RendererNow { hdr_swapchain: false, pq_unused: false, hdr_unreachable: true, ..scrgb };
    assert_eq!(renderer_switch(Renderer::Auto, sdr_after_pq, Some("HDR"), true, true, false), None,
        "PQ failed and no scRGB: making the renderer again would land on SDR again");
}

/// A PQ renderer that could not be made fell back to scRGB; a renderer made again later this
/// run for another reason (the Renderer setting) is scRGB too, and no HDR stream tries PQ again.
#[test]
fn pq_that_failed_once_is_not_tried_again_this_run() {
    assert!(!pq_unused(false, Some(Ok(Output::Scrgb)), true, true), "the fallback stays");
    assert!(!pq_unused(false, Some(Err(SdrReason::PqFailed)), true, true));
    let fallback = RendererNow { gpu: true, hdr_swapchain: true, made_for_hdr: false, gpu_failed: false, pq_unused: pq_unused(false, Some(Ok(Output::Scrgb)), true, true), hdr_unreachable: false, flow_missing: false };
    assert_eq!(renderer_switch(Renderer::Auto, fallback, Some("HDR"), true, true, false), None, "made again later, scRGB still serves HDR");
    let sdr = RendererNow { hdr_swapchain: false, ..fallback };
    assert_eq!(renderer_switch(Renderer::Auto, sdr, Some("HDR"), true, true, false), Some(RendererSwitch::ForHdr), "an SDR swapchain still needs HDR");
}

/// HDR swapchains (both PQ and scRGB) are made only for HDR streams; the launcher and SDR streams
/// stay SDR on Wayland and gamescope (`nightjar#216`), matching macOS and Linux KMS.
#[test]
fn hdr_swapchains_are_made_only_for_hdr_streams() {
    let both = Offered { scrgb: true, hdr10: true };
    let pq_only = Offered { scrgb: false, hdr10: true };
    assert_eq!(plan(false, true, true, false, false, both), Plan { decision: Err(SdrReason::SdrStream), set_window_hdr: false, rebuild: false }, "Wayland launcher/SDR stays SDR");
    assert_eq!(plan(false, true, true, true, true, both), Plan { decision: Ok(Output::Pq), set_window_hdr: false, rebuild: true }, "the HDR stream's switch");
    assert_eq!(plan(false, true, true, true, false, both), Plan { decision: Ok(Output::Scrgb), set_window_hdr: false, rebuild: false }, "HDR stream after PQ failed falls back to scRGB");
    assert_eq!(plan(false, true, true, false, false, pq_only).decision, Err(SdrReason::SdrStream), "HDR10 alone waits for the HDR stream");
    assert_eq!(plan(false, true, true, true, true, pq_only).decision, Ok(Output::Pq));
    assert_eq!(plan(true, false, false, false, false, both), Plan { decision: Err(SdrReason::SdrStream), set_window_hdr: false, rebuild: false }, "gamescope SDR stream stays SDR");
    assert_eq!(plan(true, false, false, true, true, pq_only).decision, Ok(Output::Pq), "gamescope HDR stream with PQ");
}

#[test]
fn a_second_renderer_does_not_take_nightjars_own_hdr_state_for_the_compositors() {
    assert!(window_hdr_reported(true, false), "a desktop compositor's HDR");
    assert!(!window_hdr_reported(true, true), "set by the first renderer under gamescope");
    assert!(!window_hdr_reported(false, false));
    let both = Offered { scrgb: true, hdr10: true };
    // The second attempt under gamescope for an HDR stream plans as the first did: set the state and rebuild.
    let second = plan(true, window_hdr_reported(true, true), false, true, false, both);
    assert_eq!(second, Plan { decision: Ok(Output::Scrgb), set_window_hdr: true, rebuild: true });
}

#[test]
fn the_renderer_is_made_again_for_pq_or_a_window_hdr_state_nightjar_sets() {
    let both = Offered { scrgb: true, hdr10: true };
    let pq_only = Offered { scrgb: false, hdr10: true };
    assert_eq!(plan(true, false, false, true, false, both), Plan { decision: Ok(Output::Scrgb), set_window_hdr: true, rebuild: true }, "gamescope HDR scRGB");
    assert_eq!(plan(true, false, false, true, false, pq_only), Plan { decision: Ok(Output::Pq), set_window_hdr: true, rebuild: true }, "gamescope HDR PQ-only");
    assert_eq!(plan(true, false, false, true, true, both), Plan { decision: Ok(Output::Pq), set_window_hdr: true, rebuild: true }, "gamescope's HDR stream: PQ, the window's state set first");
    assert_eq!(plan(false, true, false, true, false, both), Plan { decision: Ok(Output::Scrgb), set_window_hdr: false, rebuild: false }, "desktop HDR stream scRGB fallback keeps renderer");
    assert_eq!(plan(false, true, false, true, true, both), Plan { decision: Ok(Output::Pq), set_window_hdr: false, rebuild: true }, "a desktop HDR stream's PQ");
    assert_eq!(plan(true, false, false, true, false, Offered::default()), Plan { decision: Err(SdrReason::NotOffered), set_window_hdr: false, rebuild: false });
    assert_eq!(plan(false, true, false, true, false, pq_only).decision, Err(SdrReason::PqWithoutHdrStream));
}

// nightjar#80: KDE on Bazzite offers both colour spaces, but a hidden Wayland window has no HDR
// state yet when the renderer is made for an HDR stream, so `display_hdr` carries it until SDL reports.
#[test]
fn a_wayland_display_with_hdr_keeps_the_hdr_renderer_before_the_window_is_told() {
    let both = Offered { scrgb: true, hdr10: true };
    let pq_only = Offered { scrgb: false, hdr10: true };
    let scrgb_only = Offered { scrgb: true, hdr10: false };
    assert_eq!(plan(false, false, true, true, true, scrgb_only), Plan { decision: Ok(Output::Scrgb), set_window_hdr: false, rebuild: false }, "SDL's own report sets the state");
    assert_eq!(plan(false, false, true, true, false, both), Plan { decision: Ok(Output::Scrgb), set_window_hdr: false, rebuild: false }, "scRGB fallback when PQ failed");
    assert_eq!(plan(false, false, true, true, true, both), Plan { decision: Ok(Output::Pq), set_window_hdr: false, rebuild: true }, "PQ follows SDL's report as scRGB does");
    assert_eq!(plan(false, false, false, true, true, both).decision, Err(SdrReason::DisplayNotHdr), "no display with HDR stays on the SDR swapchain");
    assert_eq!(plan(false, false, true, true, true, pq_only).decision, Ok(Output::Pq));
    assert_eq!(plan(true, false, true, true, false, both), Plan { decision: Ok(Output::Scrgb), set_window_hdr: true, rebuild: true }, "gamescope HDR stream as before");
}

#[test]
fn sdr_streams_always_use_sdr_swapchain_even_when_display_or_window_is_hdr() {
    let both = Offered { scrgb: true, hdr10: true };
    assert_eq!(plan(false, false, true, false, false, both).decision, Err(SdrReason::SdrStream), "no added fp16 for SDR streams");
    assert_eq!(plan(false, true, true, false, false, both).decision, Err(SdrReason::SdrStream), "SDR stream on HDR Wayland window steps back to SDR");
    assert_eq!(plan(true, false, true, false, false, both).decision, Err(SdrReason::SdrStream), "SDR stream under gamescope steps back to SDR");
}

#[test]
fn a_refused_hdr_stream_says_what_helps() {
    assert!(hdr_report_can_come(true, true), "worth a short wait");
    assert!(!hdr_report_can_come(false, true), "an SDR swapchain gets no report that helps");
    assert!(!hdr_report_can_come(true, false));
    assert_eq!(hdr_refusal(true, true), HdrRefusal::MoveWindow, "the window is on an SDR display while another has HDR");
    assert_eq!(hdr_refusal(false, true), HdrRefusal::RendererSdr, "the renderer cannot present HDR");
    assert_eq!(hdr_refusal(true, false), HdrRefusal::TurnHdrOn);
    assert_eq!(hdr_refusal(false, false), HdrRefusal::TurnHdrOn);
}

// nightjar#534: Windows had HDR on, and SDL called the screen SDR for its peak alone.
#[test]
fn a_screen_in_hdr_has_room_for_hdr_whatever_peak_it_names() {
    let (near, above) = (100..400)
        .map(|step| step as f32 / 100.0)
        .map(|white| (white, (white * 80.0).next_up()))
        .find(|(white, peak)| peak / 80.0 / white == 1.0)
        .expect("a peak above the white whose headroom rounds to 1");
    for (case, peak, white, drawn, assumed) in [
        ("a normal HDR screen", 1000.0, 2.5, 1000.0, false),
        ("a dim one, just above its white", 270.0, 3.0, 270.0, false),
        ("no peak named", 0.0, 3.0, 1000.0, true),
        ("a peak below the SDR white", 400.0, 6.0, 1000.0, true),
        ("a peak at the SDR white", 240.0, 3.0, 1000.0, true),
        ("no number", f32::NAN, 3.0, 1000.0, true),
        ("a white above the peak assumed", 0.0, 15.0, 2400.0, true),
        ("no white named either", 0.0, 0.0, 1000.0, true),
        ("a white that is no number", 0.0, f32::INFINITY, 1000.0, true),
        ("a peak a rounding above the SDR white", above, near, 1000.0, true),
    ] {
        let levels = ScreenLevels::read(peak, white);
        assert_eq!((levels.peak, levels.assumed), (drawn, assumed), "{case}");
        assert!(levels.headroom() > 1.0, "SDL's renderer draws HDR only above 1: {case}");
        if !assumed {
            assert_eq!(levels.headroom(), peak / 80.0 / white, "as SDL has it: {case}");
        }
    }
}

#[test]
fn nightjar_speaks_for_the_screen_only_where_sdl_does_not() {
    let levels = ScreenLevels::read(0.0, 3.0);
    for has_hdr in [false, true] {
        assert_eq!(follow_screen(false, has_hdr, Some(levels)), Follow::Set(levels), "also over a report for another screen");
    }
    assert_eq!(follow_screen(true, true, Some(levels)), Follow::Keep, "SDL's own levels stay");
    for sdl_says in [false, true] {
        assert_eq!(follow_screen(sdl_says, true, None), Follow::Clear, "HDR went off, or a move to a screen in SDR");
    }
    assert_eq!(follow_screen(false, false, None), Follow::Keep, "a screen in SDR");
}

/// Nightjar issue 80: HDR switched on after a start without it left KDE on the OpenGL
/// renderer, and the dialog said to move the window to the HDR display it was already on.
#[test]
fn the_opengl_renderer_never_takes_hdr_and_no_other_display_helps() {
    let opengl = renderer_takes_hdr(false, false, false);
    assert!(!opengl);
    assert!(!hdr_report_can_come(opengl, true), "no window report can help OpenGL");
    assert_eq!(hdr_refusal(opengl, true), HdrRefusal::RendererSdr);
    assert!(renderer_takes_hdr(true, false, false), "Direct3D 11 follows the window");
    assert!(renderer_takes_hdr(false, true, true));
    assert!(!renderer_takes_hdr(false, true, false));
}

/// Nightjar issue 80, without the restart: HDR turned on after a start on OpenGL switches to
/// the GPU renderer at the stream's start.
#[test]
fn a_stream_that_needs_the_gpu_renderer_switches_to_it_at_its_start() {
    let opengl = RendererNow { gpu: false, hdr_swapchain: false, made_for_hdr: false, gpu_failed: false, pq_unused: false, hdr_unreachable: false, flow_missing: false };
    assert_eq!(renderer_switch(Renderer::Auto, opengl, Some("HDR"), true, true, false), Some(RendererSwitch::ToGpu("HDR")));
    assert_eq!(renderer_switch(Renderer::Auto, opengl, Some("upscaling"), false, false, false), Some(RendererSwitch::ToGpu("upscaling")), "SDR needs it too");
    assert_eq!(renderer_switch(Renderer::Auto, opengl, Some("PyroWave"), true, false, false), Some(RendererSwitch::ToGpu("PyroWave")));
    assert_eq!(renderer_switch(Renderer::Auto, opengl, Some("HDR"), true, false, false), None, "no display has HDR on: refused either way, OpenGL stays");
    assert_eq!(renderer_switch(Renderer::Auto, opengl, None, false, true, false), None, "an SDR stream keeps OpenGL's zero-copy path");
    assert_eq!(renderer_switch(Renderer::Auto, opengl, Some("HDR"), true, true, true), None, "never under a stream or a launch");
}

/// A Steam Deck under gamescope: no display reports HDR, gamescope presents it anyway, so HDR
/// turned on later switches as `plan` would have started.
#[test]
fn hdr_under_gamescope_switches_though_no_display_reports_it() {
    assert!(hdr_display(true, false));
    assert!(hdr_display(false, true));
    assert!(!hdr_display(false, false));
    let opengl = RendererNow { gpu: false, hdr_swapchain: false, made_for_hdr: false, gpu_failed: false, pq_unused: false, hdr_unreachable: false, flow_missing: false };
    assert_eq!(renderer_switch(Renderer::Auto, opengl, Some("HDR"), true, hdr_display(true, false), false), Some(RendererSwitch::ToGpu("HDR")));
    let sdr = RendererNow { gpu: true, ..opengl };
    assert_eq!(renderer_switch(Renderer::Auto, sdr, Some("HDR"), true, hdr_display(true, false), false), Some(RendererSwitch::ForHdr));
}

#[test]
fn the_gpu_renderer_is_made_again_for_hdr_once_and_never_left() {
    let sdr = RendererNow { gpu: true, hdr_swapchain: false, made_for_hdr: false, gpu_failed: false, pq_unused: false, hdr_unreachable: false, flow_missing: false };
    assert_eq!(renderer_switch(Renderer::Auto, sdr, Some("HDR"), true, true, false), Some(RendererSwitch::ForHdr), "made for SDR at start");
    assert_eq!(RendererSwitch::ForHdr.reason(), "HDR");
    let tried = RendererNow { made_for_hdr: true, ..sdr };
    assert_eq!(renderer_switch(Renderer::Auto, tried, Some("HDR"), true, true, false), None, "made for HDR already: the refusal says why");
    let hdr = RendererNow { gpu: true, hdr_swapchain: true, made_for_hdr: false, gpu_failed: false, pq_unused: false, hdr_unreachable: false, flow_missing: false };
    assert_eq!(renderer_switch(Renderer::Auto, hdr, Some("HDR"), true, true, false), None);
    assert_eq!(renderer_switch(Renderer::Auto, sdr, Some("HDR"), true, false, false), None, "no display has HDR on");
    assert_eq!(renderer_switch(Renderer::Auto, sdr, None, false, true, false), None, "an SDR stream never goes back to OpenGL");
}

/// The graphics chip's own search chosen on a GPU renderer that is there already, which was made without it.
#[test]
fn the_gpu_renderer_is_made_again_for_optical_flow_last_of_all() {
    let sdr = RendererNow {
        gpu: true,
        hdr_swapchain: false,
        made_for_hdr: false,
        gpu_failed: false,
        pq_unused: false,
        hdr_unreachable: false,
        flow_missing: true,
    };
    for choice in [Renderer::Auto, Renderer::Gpu] {
        assert_eq!(
            renderer_switch(choice, sdr, None, false, false, false),
            Some(RendererSwitch::ForFlow)
        );
    }
    assert_eq!(
        renderer_switch(Renderer::Auto, sdr, Some("HDR"), true, true, false),
        Some(RendererSwitch::ForHdr),
        "it comes with the one for HDR"
    );
    let hdr = RendererNow {
        hdr_swapchain: true,
        made_for_hdr: true,
        ..sdr
    };
    assert_eq!(
        renderer_switch(Renderer::Auto, hdr, Some("HDR"), true, true, false),
        Some(RendererSwitch::ForFlow)
    );
    assert_eq!(
        renderer_switch(Renderer::Auto, hdr, None, false, true, false),
        Some(RendererSwitch::ForSdr)
    );
    let unreachable = RendererNow {
        hdr_unreachable: true,
        ..sdr
    };
    assert_eq!(
        renderer_switch(Renderer::Auto, unreachable, Some("HDR"), true, true, false),
        Some(RendererSwitch::ForFlow)
    );
    assert_eq!(
        renderer_switch(Renderer::Auto, sdr, None, false, false, true),
        None,
        "never under a stream"
    );
    let made = RendererNow {
        flow_missing: false,
        ..sdr
    };
    assert_eq!(
        renderer_switch(Renderer::Auto, made, None, false, false, false),
        None,
        "once"
    );
    let opengl = RendererNow { gpu: false, ..sdr };
    assert_eq!(
        renderer_switch(Renderer::Auto, opengl, None, false, false, false),
        None,
        "frame generation asks for the GPU renderer itself"
    );
    assert!(
        !RendererSwitch::ForFlow.needed(),
        "the stream plays without it"
    );
    assert!(
        RendererSwitch::ForHdr.needed()
            && RendererSwitch::ForSdr.needed()
            && RendererSwitch::ToGpu("HDR").needed()
    );
}

#[test]
fn the_renderer_setting_decides_the_start_the_switch_and_a_change() {
    let opengl = RendererNow { gpu: false, hdr_swapchain: false, made_for_hdr: false, gpu_failed: false, pq_unused: false, hdr_unreachable: false, flow_missing: false };
    let gpu = RendererNow { gpu: true, ..opengl };
    assert!(!starts_on_gpu(Renderer::Auto, false), "OpenGL's zero-copy path for SDR");
    assert!(starts_on_gpu(Renderer::Auto, true));
    assert!(!starts_on_gpu(Renderer::OpenGl, true), "the setting wins over what needs the GPU");
    assert!(starts_on_gpu(Renderer::Gpu, false));
    assert_eq!(renderer_switch(Renderer::OpenGl, opengl, Some("HDR"), true, true, false), None, "OpenGL stays: the stream is refused");
    assert_eq!(renderer_switch(Renderer::OpenGl, gpu, Some("HDR"), true, true, false), None);
    assert_eq!(renderer_switch(Renderer::Gpu, opengl, Some("upscaling"), false, false, false), Some(RendererSwitch::ToGpu("upscaling")));
    let failed = RendererNow { gpu_failed: true, ..opengl };
    for choice in [Renderer::Auto, Renderer::Gpu] {
        assert_eq!(renderer_switch(choice, failed, Some("upscaling"), false, false, false), None, "a GPU renderer that failed this run is not tried for each stream");
        assert_eq!(renderer_switch(choice, RendererNow { gpu: true, ..failed }, Some("HDR"), true, true, false), None, "nor made again for HDR");
    }
    assert_eq!(renderer_switch(Renderer::Gpu, gpu, Some("HDR"), true, true, false), Some(RendererSwitch::ForHdr));
    for need in ["upscaling", "4:4:4", "10-bit SDR", "packed full chroma"] {
        assert!(refused_without_gpu(need), "{need} on OpenGL is refused, not drawn without it");
    }
    assert!(!refused_without_gpu("HDR") && !refused_without_gpu("PyroWave"), "they refuse in their own checks");
    assert_eq!(renderer_for_choice(Renderer::Gpu, false), Some(true));
    assert_eq!(renderer_for_choice(Renderer::Gpu, true), None);
    assert_eq!(renderer_for_choice(Renderer::OpenGl, true), Some(false), "both ways when the user picks it");
    assert_eq!(renderer_for_choice(Renderer::OpenGl, false), None);
    assert_eq!(renderer_for_choice(Renderer::Auto, true), None, "Auto never moves down");
    assert_eq!(renderer_for_choice(Renderer::Auto, false), None, "and up only for a stream");
}

#[test]
fn a_renderer_that_fails_or_refuses_hdr_falls_back_to_sdr_and_says_which() {
    assert_eq!(settle(Output::Pq, true, true), Ok(Output::Pq));
    assert_eq!(settle(Output::Scrgb, true, true), Ok(Output::Scrgb));
    assert_eq!(settle(Output::Pq, false, false), Err(SdrReason::PqFailed));
    assert_eq!(settle(Output::Pq, true, false), Err(SdrReason::PqFailed));
    assert_eq!(settle(Output::Scrgb, true, false), Err(SdrReason::SwapchainRefused));
    assert_eq!(settle(Output::Scrgb, false, false), Err(SdrReason::SwapchainRefused));
}

#[test]
fn the_log_names_the_renderer_the_offer_and_the_decision() {
    let both = Offered { scrgb: true, hdr10: true };
    let line = describe("gpu", true, false, false, true, false, Offered { scrgb: false, hdr10: true }, Ok(Output::Pq), false);
    assert_eq!(line, "renderer \"gpu\": swapchain offers scRGB no, HDR10 yes; gamescope yes, window HDR no, display HDR no, HDR asked yes, for an HDR stream no; output HDR as HDR10 PQ (BT.2020, ST 2084)");
    let sdr = describe("gpu", true, false, false, false, false, Offered::default(), Err(SdrReason::NotOffered), false);
    assert!(sdr.ends_with("output SDR, the swapchain offers neither scRGB nor HDR10"), "{sdr}");
    let pending = describe("gpu", false, false, true, false, false, both, Ok(Output::Scrgb), false);
    assert!(pending.ends_with("display HDR yes, HDR asked no, for an HDR stream no; output HDR as scRGB, pending the window's report"), "{pending}");
    let reported = describe("gpu", false, true, true, false, false, both, Ok(Output::Scrgb), false);
    assert!(reported.ends_with("output HDR as scRGB"), "{reported}");
    let setting = describe("gpu", false, true, true, true, false, both, Ok(Output::Scrgb), false);
    assert!(setting.ends_with("HDR asked yes, for an HDR stream no; output HDR as scRGB"), "a saved HDR setting at start: {setting}");
    let desktop_pq = describe("gpu", false, true, true, true, true, both, Ok(Output::Pq), false);
    assert!(desktop_pq.ends_with("gamescope no, window HDR yes, display HDR yes, HDR asked yes, for an HDR stream yes; output HDR as HDR10 PQ (BT.2020, ST 2084)"), "{desktop_pq}");
    let pq_pending = describe("gpu", false, false, true, true, true, both, Ok(Output::Pq), false);
    assert!(pq_pending.ends_with("output HDR as HDR10 PQ (BT.2020, ST 2084), pending the window's report"), "{pq_pending}");
    let fell_back = describe("gpu", false, true, true, true, true, both, Ok(Output::Scrgb), true);
    assert!(fell_back.ends_with("output HDR as scRGB, as HDR10 PQ could not be made"), "{fell_back}");
}

#[test]
fn gamescope_hdr_is_drawn_for_reference_white_and_a_1000_nit_peak() {
    let (white, headroom) = gamescope_hdr_properties();
    assert!((white - 2.5375).abs() < 1e-4, "{white}");
    assert!((headroom * GAMESCOPE_SDR_WHITE_NITS - 1000.0).abs() < 1e-2, "{headroom}");
    assert!(headroom > 1.0, "SDL's HDR is on only above 1");
}

#[test]
fn a_desktops_scrgb_is_drawn_with_sdr_white_at_one_whatever_the_compositor_reports() {
    // SDL 3.4.20 reports reference luminance / 80 for a Wayland window (2.5 at 203 nits): on
    // scRGB, where 1.0 already is the compositor's SDR white, the launcher came out that much too bright.
    assert_eq!(renderer_sdr_white(false, false), Some(1.0), "the launcher and SDR streams on a desktop's scRGB");
    assert_eq!(renderer_sdr_white(false, true), None, "PQ's present keeps the window's level: an HDR stream's peak comes from it");
    assert_eq!(renderer_sdr_white(true, false), None, "gamescope's scRGB keeps the HDR state Nightjar sets on the window");
    assert_eq!(renderer_sdr_white(true, true), None);
    // The property SDL's renderer reads is the one the patch adds.
    let patch = include_str!("../../../vendor/sdl3-src/patches/renderer-sdr-white.patch");
    let name = RENDERER_SDR_WHITE_PROPERTY.to_str().unwrap();
    assert!(patch.contains(&format!("SDL_GetFloatProperty(window_props, \"{name}\", 0.0f)")), "{name} is not what the patch reads");
    assert!(patch.contains("+++ b/src/render/SDL_render.c"));
}

#[test]
fn a_window_hdr_report_says_the_compositors_levels_and_what_is_drawn() {
    assert_eq!(describe_levels(2.5375, 4.926, Some(1.0)), "SDR white 203 nits, headroom 4.93, drawn with SDR white 1.00");
    assert_eq!(describe_levels(2.5375, 4.926, Some(2.5375)), "SDR white 203 nits, headroom 4.93, drawn with SDR white 2.54");
    assert_eq!(describe_levels(1.0, 1.0, None), "SDR white 80 nits, headroom 1.00");
}

#[test]
fn an_hdr_stream_without_hdr_output_plays_sdr_with_a_note_only_under_gamescope() {
    assert_eq!(hdr_stream(true, true, true, false), HdrStream::Hdr);
    assert_eq!(hdr_stream(true, false, true, false), HdrStream::SdrWithNote);
    assert_eq!(hdr_stream(true, false, false, false), HdrStream::Refuse, "the desktop's dialog stays");
    assert_eq!(hdr_stream(false, false, true, false), HdrStream::Sdr);
    assert_eq!(hdr_stream(false, true, false, false), HdrStream::Sdr);
}

#[test]
fn hdr_at_auto_straight_to_the_display_plays_sdr_with_a_note() {
    assert_eq!(hdr_stream(true, false, false, true), HdrStream::SdrWithNote, "PyroWave or an upscaler on a tty");
    assert_eq!(hdr_stream(true, true, false, true), HdrStream::Hdr, "Auto keeps HDR where it can be shown");
    assert_eq!(hdr_stream(false, false, false, true), HdrStream::Sdr);
}

#[test]
fn automatic_goes_back_to_video_planes_after_a_gpu_stream() {
    // Straight to the display at Automatic, after a stream that needed the GPU renderer.
    assert!(back_to_planes(true, true, true, false), "a stream planes can show goes back to OpenGL");
    assert!(!back_to_planes(true, true, true, true), "not while the device is still in use");
    assert!(!back_to_planes(true, true, false, false), "a stream that needs the GPU renderer stays on it");
    assert!(!back_to_planes(true, false, true, false), "already on OpenGL");
    // GPU chosen by hand, planes off, or not straight to the display: the renderer is kept.
    assert!(!back_to_planes(false, true, true, false));
}

#[test]
fn mesa_version_reads_driver_info() {
    assert_eq!(mesa_version("Mesa 26.3.1 - kisak-mesa PPA"), Some((26, 3, 1)));
    assert_eq!(mesa_version("Intel open-source Mesa driver Mesa 25.2.8-0ubuntu0.24.04.5"), Some((25, 2, 8)));
    assert_eq!(mesa_version("Mesa 26.0.0-devel (git-1a2b3c)"), Some((26, 0, 0)));
    assert_eq!(mesa_version("Mesa 26.1"), Some((26, 1, 0)));
    assert_eq!(mesa_version("580.95.05"), None, "NVIDIA's driverInfo");
    assert_eq!(mesa_version("Mesa"), None);
}

#[test]
fn kms_gpu_hdr_waits_for_a_fixed_mesa() {
    use std::ffi::OsStr;
    assert!(kms_gpu_hdr("Mesa 25.2.8", None).unwrap_err().contains("offers no HDR"), "before 25.3");
    let crash = kms_gpu_hdr("Mesa 26.3.1 - kisak-mesa PPA", None).unwrap_err();
    assert!(crash.contains("can crash") && crash.contains(KMS_GPU_HDR_ENVIRONMENT), "{crash}");
    assert!(kms_gpu_hdr("580.95.05", None).unwrap_err().contains("not Mesa"));
    assert_eq!(kms_gpu_hdr("Mesa 26.3.1", Some(OsStr::new("1"))), Ok(()), "a Mesa with the fix, by hand");
    assert_eq!(kms_gpu_hdr("580.95.05", Some(OsStr::new("1"))), Ok(()));
    assert!(kms_gpu_hdr("Mesa 99.0.0", Some(OsStr::new("0"))).is_err(), "0 turns it off");
    if let Some(fixed) = KMS_HDR_FIXED_MESA {
        let (major, minor, patch) = fixed;
        assert_eq!(kms_gpu_hdr(&format!("Mesa {major}.{minor}.{patch}"), None), Ok(()));
    }
}

#[test]
fn kms_hdr_off_does_not_switch_the_renderer_again() {
    assert!(!pq_unused(false, Some(Err(SdrReason::KmsHdrOff)), true, false));
}

#[test]
fn kms_hdr_renderer_goes_back_to_sdr_after_the_stream() {
    // Straight to the display, the HDR swapchain made for the stream is what keeps the TV in HDR.
    assert!(sdr_after_hdr_stream(true, true, true, false));
    // Not while a stream or a start still uses the device: asked again later.
    assert!(!sdr_after_hdr_stream(true, true, true, true));
    // Not under a compositor, which decides the display's mode: the renderer waits for the next HDR stream.
    assert!(!sdr_after_hdr_stream(false, true, true, false));
    // Not when the KMS guard kept the stream's renderer at SDR, nor for a renderer not made for HDR.
    assert!(!sdr_after_hdr_stream(true, true, false, false));
    assert!(!sdr_after_hdr_stream(true, false, true, false));
}

#[test]
fn kms_keeps_hdr_output_for_hdr_streams_only() {
    let scrgb = Offered { scrgb: true, hdr10: true };
    let launcher = plan(false, false, true, false, false, scrgb);
    assert_eq!(launcher.decision, Err(SdrReason::SdrStream), "launcher stays SDR everywhere");
    let hdr_plan = Plan { decision: Ok(Output::Scrgb), set_window_hdr: false, rebuild: false };
    assert_eq!(kms_hdr_stream_only(hdr_plan, false), Plan { decision: Err(SdrReason::KmsWithoutHdrStream), set_window_hdr: false, rebuild: false });
    let stream = plan(false, false, true, true, true, scrgb);
    assert_eq!(kms_hdr_stream_only(stream, true), stream, "an HDR stream keeps PQ");
    let fallback = plan(false, false, true, true, false, scrgb);
    assert_eq!(kms_hdr_stream_only(fallback, true), fallback, "an HDR stream after PQ failed keeps scRGB");
    let sdr = plan(false, false, true, false, false, Offered { scrgb: false, hdr10: true });
    assert_eq!(kms_hdr_stream_only(sdr, false), sdr, "an SDR plan keeps its reason");
    assert!(pq_unused(false, Some(Err(SdrReason::KmsWithoutHdrStream)), true, false), "an HDR stream still makes the renderer again for PQ");
}

#[test]
fn gamescope_hdr_defaults_to_scrgb_with_pq_fallback_and_opt_in() {
    let both = Offered { scrgb: true, hdr10: true };
    let pq_only = Offered { scrgb: false, hdr10: true };

    // Gamescope defaults to scRGB-first unless NIGHTJAR_GAMESCOPE_PQ=1.
    let default_scrgb_first = scrgb_first(true, None);
    assert!(default_scrgb_first);
    assert_eq!(
        plan(true, false, false, true, !default_scrgb_first, both).decision,
        Ok(Output::Scrgb),
        "gamescope HDR defaults to scRGB when offered"
    );
    assert!(!pq_unused(default_scrgb_first, Some(Ok(Output::Scrgb)), true, false));

    // When only HDR10 PQ is offered (no scRGB), gamescope still falls back to PQ.
    assert_eq!(
        plan(true, false, false, true, !default_scrgb_first, pq_only).decision,
        Ok(Output::Pq),
        "gamescope still uses PQ when scRGB is not offered"
    );

    // NIGHTJAR_GAMESCOPE_PQ=1 explicitly opts gamescope back into PQ-first.
    let pq_opt_in_scrgb_first = scrgb_first(true, Some(OsStr::new("1")));
    assert!(!pq_opt_in_scrgb_first);
    assert_eq!(
        plan(true, false, false, true, !pq_opt_in_scrgb_first, both).decision,
        Ok(Output::Pq),
        "NIGHTJAR_GAMESCOPE_PQ=1 opts into PQ under gamescope"
    );

    // SDR streams under gamescope never keep scRGB or PQ (`nightjar#216`).
    assert_eq!(
        plan(true, false, false, false, false, both).decision,
        Err(SdrReason::SdrStream),
        "gamescope SDR stream uses SDR swapchain"
    );

    // Physical desktop HDR (!gamescope) stays untouched and still picks PQ for HDR streams.
    assert!(!scrgb_first(false, None));
    assert!(!scrgb_first(false, Some(OsStr::new("1"))));
    assert_eq!(
        plan(false, true, true, true, true, both).decision,
        Ok(Output::Pq),
        "desktop HDR stream still picks PQ"
    );
}

#[test]
fn kmsdrm_vulkan_window_patch_reconfigures_kmsdrm_window_and_clears_cursor() {
    let patch = include_str!("../../../vendor/sdl3-src/patches/window-vulkan-kmsdrm.patch");
    assert!(patch.contains("+++ b/src/render/gpu/SDL_render_gpu.c"));
    assert!(patch.contains("SDL_strcmp(video_driver, \"kmsdrm\") == 0"));
    assert!(patch.contains("SDL_ReconfigureWindow(window, vulkan_flags)"));
    assert!(patch.contains("+++ b/src/video/kmsdrm/SDL_kmsdrmmouse.c"));
    assert!(patch.contains("KMSDRM_drmModeSetCursor(viddata->drm_fd, dispdata->crtc.crtc->crtc_id, 0, 0, 0)"));
}
