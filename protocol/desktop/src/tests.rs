use crate::ios_bridge::DisplayInfo;
use crate::startup::ios_window_pixels;

use super::{first_frame_line, window_needs_a_frame};

#[test]
fn hdr_enabled_at_startup_still_prepares_hdr10_for_the_first_stream() {
    use crate::handheld::{self, Output, RendererNow, RendererSwitch};
    let settings = crate::config::Settings {
        hdr: true,
        ..Default::default()
    };
    for choice in [crate::config::Renderer::Auto, crate::config::Renderer::Gpu] {
        let state = super::RendererState::for_launcher(choice, true, None);
        assert!(state.vulkan_video);
        let now = RendererNow {
            gpu: true,
            hdr_swapchain: true,
            made_for_hdr: state.made_for_hdr,
            gpu_failed: state.gpu_failed.is_some(),
            pq_unused: handheld::pq_unused(false, Some(Ok(Output::Scrgb)), true, false),
            hdr_unreachable: false,
            flow_missing: false,
        };
        assert_eq!(
            handheld::renderer_switch(
                state.choice,
                now,
                settings.gpu_need(),
                settings.hdr,
                true,
                false
            ),
            Some(RendererSwitch::ForHdr),
            "the launcher's scRGB output has never tried PQ"
        );
        assert_eq!(
            handheld::renderer_switch(state.choice, now, None, false, true, false),
            Some(RendererSwitch::ForSdr),
            "SDR streams step back from an HDR swapchain"
        );
        let prepared = RendererNow {
            made_for_hdr: true,
            ..now
        };
        assert_eq!(
            handheld::renderer_switch(
                state.choice,
                prepared,
                settings.gpu_need(),
                settings.hdr,
                true,
                false
            ),
            None,
            "a prepared HDR stream does not rebuild again"
        );
    }
}

/// A launcher at rest presents nothing, but what the window itself lost has to come back.
#[test]
fn the_window_changing_asks_for_a_frame_and_a_worker_or_the_pointer_does_not() {
    for kind in [
        SDL_EVENT_WINDOW_EXPOSED,
        SDL_EVENT_WINDOW_RESIZED,
        SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED,
        SDL_EVENT_WINDOW_RESTORED,
        SDL_EVENT_RENDER_TARGETS_RESET,
        SDL_EVENT_RENDER_DEVICE_LOST,
    ] {
        assert!(window_needs_a_frame(kind), "{}", kind.0);
    }
    for kind in [SDL_EVENT_MOUSE_MOTION, SDL_EVENT_USER, SDL_EVENT_KEY_DOWN] {
        assert!(!window_needs_a_frame(kind), "{}", kind.0);
    }
}

#[test]
fn the_launch_line_comes_once_with_the_time() {
    let said = std::sync::atomic::AtomicBool::new(false);
    assert_eq!(first_frame_line(&said, None), None, "no start, no number");
    let line = first_frame_line(&said, Some(std::time::Duration::from_millis(412)));
    assert_eq!(
        line.as_deref(),
        Some("nightjar: launch to first frame 412 ms")
    );
    assert_eq!(
        first_frame_line(&said, Some(std::time::Duration::from_secs(9))),
        None,
        "once"
    );
}

/// Stream here too on a resume joins; a PC that did not answer never does.
#[test]
fn who_plays_decides_how_a_start_goes_on() {
    use super::{LaunchKind, SelectStep, select_step};
    let tv = || Some(("Game".to_owned(), "TV".to_owned()));
    // Resume on "came back", and a selected game.
    assert_eq!(
        select_step(true, false, tv(), false),
        SelectStep::Ask("Game".into(), "TV".into())
    );
    assert_eq!(
        select_step(true, false, tv(), true),
        SelectStep::Ask("Game".into(), "TV".into()),
        "it asks first"
    );
    assert_eq!(
        select_step(false, false, tv(), true),
        SelectStep::Ask("Game".into(), "TV".into())
    );
    assert_eq!(select_step(true, false, None, true), SelectStep::Join);
    assert_eq!(select_step(true, false, None, false), SelectStep::Start);
    assert_eq!(
        select_step(false, false, None, true),
        SelectStep::Start,
        "a plain start launches beside it"
    );
    // Stream here too on "did not move".
    assert_eq!(select_step(true, true, tv(), false), SelectStep::Join);
    assert_eq!(select_step(true, true, None, true), SelectStep::Join);
    assert_eq!(select_step(true, true, None, false), SelectStep::Start);
    assert_eq!(LaunchKind::stream_here_too(true), LaunchKind::JoinRunning);
    assert_eq!(LaunchKind::stream_here_too(false), LaunchKind::Stream);
}

/// Vulkan video's renderer is left out only when every decoder setting a stream can use says
/// Software: a host's, an app's or a profile's override counts as the global setting does.
#[test]
fn hardware_decoding_counts_every_override_of_the_decoder_setting() {
    use super::{
        any_hardware_decoding,
        config::{DecoderPreference, Overrides, Settings},
    };
    let decoder = |decoder| {
        let mut own = Overrides::default();
        own.capture(
            &Settings {
                decoder,
                ..Default::default()
            },
            &["decoder"],
        );
        own
    };
    let (software, auto) = (
        Settings {
            decoder: DecoderPreference::Software,
            ..Default::default()
        },
        Settings::default(),
    );
    let other = Overrides::default();
    assert!(!any_hardware_decoding(&software, []), "Software everywhere");
    assert!(
        !any_hardware_decoding(&software, [&other, &decoder(DecoderPreference::Software)]),
        "overrides that leave it Software"
    );
    assert!(
        any_hardware_decoding(&software, [&other, &decoder(DecoderPreference::Auto)]),
        "a host that decodes in hardware"
    );
    assert!(any_hardware_decoding(&auto, []));
    assert!(
        any_hardware_decoding(&auto, [&decoder(DecoderPreference::Software)]),
        "other hosts still use the global setting"
    );
}

/// Linux's renderer is made for the graphics chip's own search from the start where a PC, a game or
/// a profile alone chose it, too.
#[test]
fn the_chips_own_search_counts_every_override_of_frame_generation() {
    use super::{
        any_chip_search,
        config::{FrameGeneration, Overrides, Settings},
    };
    let set = |frame_generation| Settings {
        frame_generation,
        ..Default::default()
    };
    let own = |frame_generation| {
        let mut own = Overrides::default();
        own.capture(&set(frame_generation), &["frame_generation"]);
        own
    };
    let (off, chip) = (set(FrameGeneration::Off), set(FrameGeneration::Chip));
    assert!(!any_chip_search(&off, []));
    let others = [
        &Overrides::default(),
        &own(FrameGeneration::Automatic),
        &own(FrameGeneration::Own),
    ];
    assert!(!any_chip_search(&off, others), "nobody chose it");
    assert!(any_chip_search(
        &off,
        [others[0], &own(FrameGeneration::Chip)]
    ));
    assert!(any_chip_search(&chip, [&own(FrameGeneration::Off)]));
}

/// The GPU renderer's device gets Vulkan video's extensions and decode queues, or the DMA-BUF
/// import ones VAAPI's pictures are mapped with, only when a stream can use them: on Linux,
/// with hardware decoding somewhere and `NIGHTJAR_VULKAN_VIDEO` or `NIGHTJAR_VAAPI_VULKAN_MAP`
/// not 0. Otherwise it is made as before Vulkan video (PyroWave's plan alone).
#[test]
fn the_renderer_asks_for_vulkan_video_only_when_a_stream_can_decode_with_it() {
    use super::{vulkan_video::Choice, vulkan_video_possible};
    for choice in [Choice::Default, Choice::First] {
        for map in [false, true] {
            assert_eq!(
                vulkan_video_possible(true, choice, map),
                cfg!(target_os = "linux"),
                "{choice:?}"
            );
            assert!(
                !vulkan_video_possible(false, choice, map),
                "{choice:?} with Software everywhere"
            );
        }
    }
    assert!(
        !vulkan_video_possible(true, Choice::Off, false),
        "both switched off"
    );
    assert_eq!(
        vulkan_video_possible(true, Choice::Off, true),
        cfg!(target_os = "linux"),
        "NIGHTJAR_VULKAN_VIDEO=0 still maps VAAPI's pictures"
    );
}

#[test]
fn input_only_through_a_small_stream_asks_for_the_smallest_stream_and_leaves_the_pc_alone() {
    let mut settings = config::Settings {
        width: 3840,
        height: 2160,
        fps: 120,
        bitrate_kbps: 80_000,
        vrr: true,
        virtual_display: true,
        audio: config::AudioChannels::Surround71,
        ..Default::default()
    };
    settings.prefer_yuv444 = true;
    settings.sdr_10bit = true;
    settings.upscaling = config::Upscaling::Fsr1;
    settings.frame_warp = true;
    settings.motion_cover = true;
    settings.frame_generation = config::FrameGeneration::Automatic;
    super::small_stream(&mut settings);
    assert!(
        !settings.prefer_yuv444 && !settings.sdr_10bit,
        "a stream nobody sees offers no 4:4:4 or 10-bit"
    );
    assert_eq!(
        settings.upscaling,
        config::Upscaling::Bilinear,
        "nor upscaling"
    );
    assert!(
        !settings.frame_warp && !settings.motion_cover && !settings.frame_generation.on(),
        "nor Frame Warp, Smooth over lost frames or Frame generation"
    );
    assert_eq!(
        (
            settings.width,
            settings.height,
            settings.fps,
            settings.bitrate_kbps
        ),
        (640, 360, 30, 500)
    );
    assert_eq!(settings.audio, config::AudioChannels::Stereo);
    assert!(
        !settings.virtual_display && !settings.vrr && settings.play_audio_on_host,
        "the PC's display and speakers stay as they are"
    );
}

/// Input-only and microphone-only sessions need no GPU renderer: Linux neither switches to it
/// for them nor refuses them with Renderer set to OpenGL.
#[test]
fn a_session_nobody_sees_needs_no_gpu_renderer() {
    let mut settings = config::Settings {
        hdr: true,
        prefer_yuv444: true,
        sdr_10bit: true,
        upscaling: config::Upscaling::Fsr1,
        codec: config::CodecPreference::PyroWave,
        frame_warp: true,
        motion_cover: true,
        frame_generation: config::FrameGeneration::Automatic,
        ..Default::default()
    };
    assert!(settings.needs_gpu());
    super::input_only_settings(&mut settings);
    assert_eq!(settings.gpu_need(), None);
    assert!(
        !settings.frame_warp && !settings.motion_cover && !settings.frame_generation.on(),
        "no picture to shift or to predict"
    );
    assert_eq!(
        (
            settings.codec,
            settings.width,
            settings.height,
            settings.fps
        ),
        (config::CodecPreference::H264, 1280, 720, 60)
    );
}

#[test]
fn speakers_only_plays_in_the_background_without_microphone_input_or_display_changes() {
    let direction = super::stream::AudioOnly::Speakers;
    let mut settings = config::Settings {
        microphone: true,
        mute_audio: true,
        mute_on_focus_loss: true,
        controllers: true,
        clipboard_sync: true,
        virtual_display: true,
        vrr: true,
        host_display: config::HostDisplay::Exclusive,
        audio_output_device: "Headphones".into(),
        ..Default::default()
    };
    super::audio_only_settings(&mut settings, direction);
    assert!(!settings.microphone && !settings.mute_audio && !settings.mute_on_focus_loss);
    assert!(!settings.controllers && !settings.clipboard_sync && settings.no_usb_devices);
    assert!(!settings.virtual_display && !settings.vrr);
    assert_eq!(settings.host_display, config::HostDisplay::HostDefault);
    assert!(settings.play_audio_on_host);
    assert_eq!(settings.audio_output_device, "Headphones");
    let app = super::audio_only_app(direction);
    assert_eq!(app.id, 0);
    assert!(!app.is_control_action());
    assert_eq!(
        super::LaunchKind::of_plan(false, false, Some(direction)),
        super::LaunchKind::AudioOnly(direction)
    );
}

#[test]
fn microphone_only_sends_the_microphone_and_names_no_app() {
    let mut settings = config::Settings {
        microphone: false,
        controllers: true,
        clipboard_sync: true,
        ..Default::default()
    };
    super::audio_only_settings(&mut settings, super::stream::AudioOnly::Microphone);
    assert!(
        settings.microphone,
        "the microphone goes, whatever the stream setting says"
    );
    assert!(!settings.controllers && !settings.clipboard_sync && settings.no_usb_devices);
    assert!(settings.play_audio_on_host, "the PC keeps its sound");
    let app = super::audio_only_app(super::stream::AudioOnly::Microphone);
    assert_eq!(app.id, super::AUDIO_ONLY_APP_ID);
    assert!(!app.is_control_action());
    assert_eq!(
        super::LaunchKind::AudioOnly(super::stream::AudioOnly::Microphone).log_suffix(),
        ", microphone only"
    );
    assert_eq!(
        super::LaunchKind::JoinRunning.log_suffix(),
        ", joining the running game"
    );
    // A start made again (full chroma refused after its launch) keeps its kind.
    assert_eq!(
        super::LaunchKind::of_plan(false, false, None),
        super::LaunchKind::Stream
    );
    assert_eq!(
        super::LaunchKind::of_plan(true, false, None),
        super::LaunchKind::JoinRunning
    );
    assert_eq!(
        super::LaunchKind::of_plan(false, true, None),
        super::LaunchKind::SmallInputOnly
    );
    assert_eq!(
        super::LaunchKind::of_plan(false, false, Some(super::stream::AudioOnly::Microphone)),
        super::LaunchKind::AudioOnly(super::stream::AudioOnly::Microphone)
    );
    assert_eq!(super::mic_only_title(false, false, false), "Microphone on");
    assert_eq!(
        super::mic_only_title(true, false, false),
        "Microphone muted"
    );
    // A failed microphone is not called muted, also once it was muted for the failure.
    assert_eq!(
        super::mic_only_title(true, true, false),
        "Microphone unavailable"
    );
    // The PC plays another device's microphone; muted says more.
    assert_eq!(
        super::mic_only_title(false, false, true),
        "Microphone in use on another device"
    );
    assert_eq!(super::mic_only_title(true, false, true), "Microphone muted");
}

/// Holding Ctrl+Alt+Shift+H or Escape doesn't flip the sheet or the menu with each repeat,
/// and Back acts on the page that is drawn: the Session page before a sheet it hides.
#[test]
fn menu_keys_ignore_repeats_and_back_leaves_the_drawn_page() {
    use super::{MenuStep, menu_step};
    use shortcuts::Action;
    let sheet = Some(Action::StreamShortcuts);
    let controls = Some(Action::StreamControls);
    assert_eq!(
        menu_step(sheet, false, false, false, false, false),
        MenuStep::ToggleSheet
    );
    assert_eq!(
        menu_step(sheet, false, true, true, false, false),
        MenuStep::Swallow
    );
    assert_eq!(
        menu_step(controls, false, true, false, false, false),
        MenuStep::Swallow
    );
    assert_eq!(
        menu_step(None, true, true, false, true, false),
        MenuStep::Swallow,
        "a held Escape"
    );
    assert_eq!(
        menu_step(None, true, false, true, true, false),
        MenuStep::CloseSessionPage
    );
    assert_eq!(
        menu_step(controls, false, false, false, true, false),
        MenuStep::CloseSessionPage
    );
    assert_eq!(
        menu_step(None, true, false, true, false, false),
        MenuStep::CloseSheet
    );
    assert_eq!(
        menu_step(controls, false, false, true, false, false),
        MenuStep::CloseMenu
    );
    assert_eq!(
        menu_step(None, true, false, false, false, false),
        MenuStep::CloseMenu
    );
    assert_eq!(
        menu_step(
            Some(Action::SendClipboard),
            false,
            true,
            false,
            false,
            false
        ),
        MenuStep::Pass
    );
    assert_eq!(
        menu_step(None, false, false, false, false, false),
        MenuStep::Pass
    );
    // Back from a page a tile opened goes to the grid; the sheet and the Session page draw over it first.
    assert_eq!(
        menu_step(None, true, false, false, false, true),
        MenuStep::ClosePage
    );
    assert_eq!(
        menu_step(None, true, false, true, false, true),
        MenuStep::CloseSheet
    );
    assert_eq!(
        menu_step(None, true, false, false, true, true),
        MenuStep::CloseSessionPage
    );
    assert_eq!(
        menu_step(controls, false, false, false, false, true),
        MenuStep::CloseMenu,
        "the controls chord closes from any page"
    );
}

#[test]
fn the_overlay_sits_in_its_corner() {
    use config::OverlayCorner;
    use ui::safe_area::SafeAreaInsets;
    let none = SafeAreaInsets::ZERO;
    let look = ui::stream_hud::StatsLook::default();
    assert_eq!(
        super::overlay_anchor(OverlayCorner::TopLeft, none, look),
        (egui::Align2::LEFT_TOP, egui::vec2(16.0, 16.0))
    );
    assert_eq!(
        super::overlay_anchor(OverlayCorner::BottomRight, none, look),
        (egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
    );
    assert_eq!(
        super::overlay_anchor(OverlayCorner::TopRight, none, look).0,
        egui::Align2::RIGHT_TOP
    );
    assert_eq!(
        super::overlay_anchor(OverlayCorner::BottomLeft, none, look).0,
        egui::Align2::LEFT_BOTTOM
    );
    // iPhone Duo closed in landscape: the camera is in the top left corner.
    let camera = SafeAreaInsets { left: 84.0, ..none };
    assert_eq!(
        super::overlay_anchor(OverlayCorner::TopLeft, camera, look),
        (egui::Align2::LEFT_TOP, egui::vec2(100.0, 16.0))
    );
}

/// Exercise the real faces and galleys on both sides, including the HDR title,
/// long readings and the absence of a reading. No renderer or stream is needed.
#[test]
fn translated_debug_overlay_wraps_inside_each_side_with_real_glyphs() {
    use egui::{Align2, Pos2, Rect, Vec2, vec2};
    use nightjar_desktop_config::{
        performance::Readings,
        strings::{Lang, with_lang},
    };
    use nightjar_desktop_ui::theme;
    use ui::stream_hud::{Stats, StatsLook, stats_in};
    crate::startup::register_hooks();
    for lang in [Lang::ZhHans, Lang::ZhHant, Lang::Ko, Lang::De, Lang::En] {
        with_lang(lang, || {
            let ctx = egui::Context::default();
            let system = crate::font_loader::system_fonts(lang);
            if theme::needs_fallback(lang) && system.regular.is_none() {
                eprintln!("skipped {lang:?}: system font unavailable");
                return;
            }
            theme::apply(&ctx);
            ctx.set_fonts(theme::definitions(system));
            let mut rows = Readings::new(Vec::new(), true);
            rows.frames(12345.0, 12344.0, 12343.0);
            rows.plain("Host processing", "7.0 ms".into());
            rows.host_to_network(1234.5, 987.6);
            rows.plain("Host waits for drawing", "—".into());
            let title = "7680 × 4320 120 fps, AV1 · HDR10+";
            let panel = Stats::Debug {
                title,
                lines: &rows.rows,
            };
            let compact = Stats::Compact {
                mark: "●",
                health: [255; 3],
                text: "12345.0 fps · 12345 ms RTT · 100.0% · 100% · 18:30",
                notice: None,
            };
            for (width, scale) in [(240.0, 1.0), (315.0, 1.5)] {
                let screen = Rect::from_min_size(Pos2::ZERO, vec2(width * 2.0, 900.0));
                for what in [panel, compact] {
                    for pass in 0..3 {
                        let mut rects = [Rect::NOTHING; 2];
                        let mut output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            },
                            |ui| {
                                for (i, rect) in rects.iter_mut().enumerate() {
                                    let area = Rect::from_min_size(
                                        egui::pos2(i as f32 * width, 0.0),
                                        vec2(width, screen.height()),
                                    );
                                    let (corner, offset) = if i == 0 {
                                        (Align2::LEFT_TOP, Vec2::splat(8.0))
                                    } else {
                                        (Align2::RIGHT_TOP, vec2(-8.0, 8.0))
                                    };
                                    *rect = stats_in(
                                        ui.ctx(),
                                        (area, i),
                                        corner,
                                        offset,
                                        what,
                                        StatsLook::new(80, scale),
                                    );
                                    if pass == 2 {
                                        assert!(
                                            area.contains_rect(*rect),
                                            "{lang:?} {area:?} {rect:?}"
                                        );
                                    }
                                }
                            },
                        );
                        output.textures_delta.clear();
                        if pass != 2 {
                            continue;
                        }
                        let mut drawn = 0;
                        for shape in output.shapes {
                            let egui::Shape::Text(t) = shape.shape else {
                                continue;
                            };
                            let ink = t.galley.mesh_bounds.translate(t.pos.to_vec2());
                            if !ink.is_finite() {
                                continue;
                            }
                            assert!(
                                shape.clip_rect.expand(1.0).contains_rect(ink),
                                "{lang:?} {ink:?} {:?}",
                                shape.clip_rect
                            );
                            assert!(
                                rects.iter().any(|r| r.expand(1.0).contains_rect(ink)),
                                "{lang:?} {ink:?} {rects:?}"
                            );
                            for section in &t.galley.job.sections {
                                let text = &t.galley.job.text
                                    [section.byte_range.start.0..section.byte_range.end.0];
                                assert!(
                                    ctx.fonts_mut(|f| f.has_glyphs(&section.format.font_id, text)),
                                    "{lang:?}: {text}"
                                );
                            }
                            drawn += 1;
                        }
                        assert_eq!(
                            drawn,
                            if matches!(what, Stats::Debug { .. }) {
                                18
                            } else {
                                4
                            }
                        );
                    }
                }
            }
        });
    }
}

/// Long languages: Statistics and the Compact line stay on the screen.
#[test]
fn the_translated_overlay_fits_the_screen() {
    use nightjar_desktop_config::strings::{Lang, with_lang};
    use nightjar_desktop_media::stream::overlay::{Measures, compact, statistics};
    use ui::stream_hud::{Stats, StatsLook, stats};
    let measures = Measures {
        rendered_fps: Some(60.0),
        received_fps: Some(120.0),
        refresh_hz: Some(60.0),
        video_mbps: Some(198.2),
        wire_mbps: Some(218.4),
        loss_percent: Some(10.55),
        network_ms: Some(118.0),
        variance_ms: Some(12.0),
        host_ms: Some(14.4),
        host_to_network_ms: Some(16.8),
        capture_ms: Some(12.1),
        decode_ms: Some(10.15),
        render_ms: Some(10.42),
        decoder_sw: Some(true),
        decoder_drops: Some(125),
        bit_depth: Some(10),
        chroma: Some("4:4:4"),
        ..Measures::default()
    };
    for lang in [Lang::De, Lang::Ru, Lang::Pl] {
        with_lang(lang, || {
            let lines = statistics("3840x2160 120 fps, AV1", &measures);
            let line = compact(&measures);
            let title = &lines[0].1;
            let ctx = egui::Context::default();
            nightjar_desktop_ui::theme::apply(&ctx);
            for (size, what) in [
                (
                    egui::vec2(640.0, 480.0),
                    Stats::Lines {
                        title,
                        lines: &lines[1..],
                    },
                ),
                (
                    egui::vec2(1280.0, 720.0),
                    Stats::Compact {
                        mark: "●",
                        health: [255; 3],
                        text: &line.text,
                        notice: None,
                    },
                ),
            ] {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                let mut rect = egui::Rect::NOTHING;
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    ctx.run_ui(input, |ui| {
                        let ctx = ui.ctx().clone();
                        let corner = egui::Align2::LEFT_TOP;
                        let gap = egui::Vec2::splat(8.0);
                        rect = stats(&ctx, corner, gap, what, StatsLook::default());
                    })
                    .textures_delta
                    .clear();
                }
                assert!(screen.contains_rect(rect), "{lang:?}: {rect:?} in {size}");
            }
        });
    }
}

/// The Control Center is drawn at a size of its own, with the overlay in the same pass: opening it
/// moves the overlay by no pixel of the screen, whatever sizes are set.
#[test]
fn the_overlay_stays_where_it_is_while_the_control_center_is_open() {
    use config::OverlayCorner::{BottomLeft, BottomRight, TopLeft, TopRight};
    use nightjar_policy::overlay::{
        CONTROL_CENTER_SCALE_STEPS, Center, OVERLAY_SIZE_STEPS, SizeOn, Viewed,
    };
    use ui::stream_hud::{Stats, StatsLook, stats};
    const SCREEN: egui::Vec2 = egui::vec2(3840.0, 2160.0);
    let lines = [("FPS".to_owned(), "119.9 shown".to_owned())];
    let ctx = egui::Context::default();
    nightjar_desktop_ui::theme::apply(&ctx);
    // The distances to the two edges of its corner, in pixels, in a pass at `zoom` percent.
    let gaps = |on: SizeOn, zoom: f32, size: u32, corner| {
        ctx.set_zoom_factor(zoom / 100.0);
        let pixels = on.pixels_per_point * zoom / 100.0;
        let mut rect = egui::Rect::NOTHING;
        // An area knows its size, which the right and lower corners need, from the pass before.
        for _ in 0..3 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN / pixels)),
                ..Default::default()
            };
            let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            viewport.native_pixels_per_point = Some(on.pixels_per_point);
            ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                let look = StatsLook::sized(100, size, on, &ctx);
                let safe = ui::safe_area::SafeAreaInsets::ZERO;
                let (anchor, offset) = super::overlay_anchor(corner, safe, look);
                let what = Stats::Lines {
                    title: "3840x2160 120 fps, AV1",
                    lines: &lines,
                };
                rect = stats(&ctx, anchor, offset, what, look);
            })
            .textures_delta
            .clear();
        }
        let rect = rect * pixels;
        let x = rect.left().min(SCREEN.x - rect.right());
        egui::vec2(x, rect.top().min(SCREEN.y - rect.bottom()))
    };
    for (interface, screen, pixels_per_point) in [
        (100.0, 100.0, 1.0),
        (85.0, 100.0, 2.0),
        (100.0, 100.0, 1.25),
        (200.0, 200.0, 1.0),
        (150.0, 100.0, 1.5),
    ] {
        let on = SizeOn {
            interface,
            screen,
            pixels_per_point,
            viewed: Viewed::Desk,
            many_strokes: false,
        };
        let design = 16.0 * interface / 100.0 * pixels_per_point;
        let sizes = std::iter::once(0).chain(OVERLAY_SIZE_STEPS);
        let scales = std::iter::once(0).chain(CONTROL_CENTER_SCALE_STEPS);
        for (size, scale) in sizes
            .zip([0, 65].into_iter().cycle())
            .chain(scales.map(|s| (0, s)))
        {
            let center = Center::on(&on, scale, false).zoom;
            for corner in [TopLeft, TopRight, BottomLeft, BottomRight] {
                for (what, zoom) in [("closed", interface), ("open", center)] {
                    let off = (gaps(on, zoom, size, corner) - egui::Vec2::splat(design)).abs();
                    assert!(
                        off.max_elem() <= 0.75,
                        "{on:?}, overlay {size}, center {scale}, {corner:?}, {what}: {off:?} pixels off"
                    );
                }
            }
        }
    }
}

use super::*;
use nightjar_core::console::pictures::{Choice, PcApp};
use std::sync::Arc;

#[test]
fn exclusive_fullscreen_keeps_a_vrr_panels_top_refresh() {
    // A 240 Hz panel whose desktop runs at 120 Hz.
    let modes = [240.0, 165.0, 144.0, 120.0, 60.0, 120.0, 60.0];
    assert_eq!(
        fullscreen_refresh_hz(true, &modes, 60),
        240.0,
        "a 60 fps stream gets the 240 Hz mode, not the desktop's 120"
    );
    assert_eq!(
        fullscreen_refresh_hz(false, &modes, 60),
        60.0,
        "without VRR a mode at the stream's rate"
    );
    assert_eq!(
        fullscreen_refresh_hz(true, &[], 120),
        120.0,
        "no modes known"
    );
}

#[test]
fn native_resolution_is_the_display_in_pixels_at_any_scaling() {
    // Windows and X11: SDL gives pixels at density 1 at any scaling (4K at 200% and 175%).
    assert_eq!(mode_pixels(3840, 2160, 1.0), (3840, 2160));
    // Wayland at 200%, and at 175% through fractional scaling (3840 / 2194 points).
    assert_eq!(mode_pixels(1920, 1080, 2.0), (3840, 2160));
    assert_eq!(mode_pixels(2194, 1234, 3840.0 / 2194.0), (3840, 2160));
    // macOS: a 14" MacBook Pro looks like 1512x982 at density 2.
    assert_eq!(mode_pixels(1512, 982, 2.0), (3024, 1964));
    // No density reported counts as 1.
    assert_eq!(mode_pixels(2560, 1440, 0.0), (2560, 1440));
}

/// SDL's pixel density as measured on an iPad with a 2420x1668 panel and Display Zoom on More Space,
/// where the window that fills the screen is 1408x970 points.
const IPAD_MORE_SPACE_DENSITY: f32 = 1.7194602;

#[test]
fn ios_window_pixels_use_panel_pixels_when_an_ipad_fills_its_screen() {
    for (label, window, density, panel) in [
        (
            "11-inch More Space",
            (1408, 970),
            IPAD_MORE_SPACE_DENSITY,
            (2420, 1668),
        ),
        ("11-inch Default", (1210, 834), 2.0, (2420, 1668)),
        (
            "11-inch portrait",
            (970, 1408),
            IPAD_MORE_SPACE_DENSITY,
            (1668, 2420),
        ),
        ("13-inch Default", (1376, 1032), 2.0, (2752, 2064)),
    ] {
        let info = DisplayInfo {
            is_pad: true,
            fills_screen: true,
            native_width: panel.0,
            native_height: panel.1,
            ..Default::default()
        };
        assert_eq!(ios_window_pixels(&info, window, density), panel, "{label}");
    }
}

#[test]
fn ios_window_pixels_use_window_density_outside_full_screen_ipad() {
    let info = DisplayInfo {
        is_pad: true,
        native_width: 2420,
        native_height: 1668,
        ..Default::default()
    };
    // UIKit's side gives the panel turned as the window is.
    let upright = DisplayInfo {
        native_width: 1668,
        native_height: 2420,
        ..info
    };
    for (label, info, window, expected) in [
        (
            "the screen's size, not said to fill it",
            info,
            (1408, 970),
            (2421, 1668),
        ),
        ("half the screen", upright, (704, 970), (1211, 1668)),
        ("a point narrower", info, (1407, 970), (2419, 1668)),
    ] {
        assert_eq!(
            ios_window_pixels(&info, window, IPAD_MORE_SPACE_DENSITY),
            expected,
            "{label}"
        );
    }
    // Synthetic: no iPhone has this panel. Only `is_pad` differs from an iPad that fills its screen.
    let phone = DisplayInfo {
        is_pad: false,
        fills_screen: true,
        ..info
    };
    assert_eq!(
        ios_window_pixels(&phone, (1408, 970), IPAD_MORE_SPACE_DENSITY),
        (2421, 1668)
    );
}

#[test]
fn ios_window_pixels_handle_missing_native_dimensions_density_and_window_size() {
    for (label, native_width, native_height) in
        [("no native width", 0, 1668), ("no native height", 2420, 0)]
    {
        let info = DisplayInfo {
            is_pad: true,
            fills_screen: true,
            native_width,
            native_height,
            ..Default::default()
        };
        assert_eq!(
            ios_window_pixels(&info, (1408, 970), IPAD_MORE_SPACE_DENSITY),
            (2421, 1668),
            "{label}"
        );
    }
    let info = DisplayInfo {
        is_pad: true,
        native_width: 1668,
        native_height: 2420,
        scale: 2.0,
        ..Default::default()
    };
    assert_eq!(ios_window_pixels(&info, (704, 970), 0.0), (1408, 1940));
    assert_eq!(ios_window_pixels(&info, (0, 0), 0.0), (1668, 2420));
    // Neither a density nor a scale: a point counts as one pixel.
    assert_eq!(
        ios_window_pixels(&DisplayInfo::default(), (704, 970), 0.0),
        (704, 970)
    );
    assert_eq!(
        ios_window_pixels(&DisplayInfo::default(), (0, 0), 0.0),
        (1, 1)
    );
}

#[test]
fn ios_window_pixels_feed_native_stream_modes_at_every_scale() {
    use crate::config::Settings;
    use crate::stream_types::{Display, stream_mode};

    let info = DisplayInfo {
        is_pad: true,
        fills_screen: true,
        native_width: 2420,
        native_height: 1668,
        ..Default::default()
    };
    let (width, height) = ios_window_pixels(&info, (1408, 970), IPAD_MORE_SPACE_DENSITY);
    let display = Display {
        width,
        height,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let mut settings = Settings {
        width: 0,
        height: 0,
        fps: 0,
        ..Default::default()
    };
    // Round each scaled axis to the nearest pixel, then align up to an even number.
    // 67% uses two thirds, so 2420 * 2 / 3 rounds to 1613 before alignment.
    // Only 100% and 50% differ from what the 2421x1668 read before gave (2422 and 1212 wide). The
    // other steps and the fixed size below guard against regressions.
    for (percent, expected) in [
        (100, (2420, 1668, 120)),
        (85, (2058, 1418, 120)),
        (75, (1816, 1252, 120)),
        (67, (1614, 1112, 120)),
        (50, (1210, 834, 120)),
    ] {
        settings.native_scale = percent;
        let (width, height, fps, _) = stream_mode(&settings, display);
        assert_eq!((width, height, fps), expected, "{percent}%");
    }
    settings.width = 1920;
    settings.height = 1080;
    let (width, height, fps, _) = stream_mode(&settings, display);
    assert_eq!((width, height, fps), (1920, 1080, 120));
}

// nightjar#118: a Mac's scaled mode draws a backing store larger than the panel (a 3840x2160 Dell
// at "looks like 2560x1440" is 5120x2880), and Native asked the PC for that. The panel's own size
// from its native mode wins; without one SDL's mode stays.
#[test]
fn native_resolution_on_a_mac_is_the_panel_not_the_scaled_backing_store() {
    let dell = display_from_mode(Some((2560, 1440, 2.0, 60.0)), Some((3840, 2160)));
    assert_eq!((dell.width, dell.height), (3840, 2160));
    let built_in = display_from_mode(Some((1512, 982, 2.0, 120.0)), Some((3024, 1964)));
    assert_eq!(
        (built_in.width, built_in.height),
        (3024, 1964),
        "the default scaled mode of a 14\" MacBook Pro"
    );
    let scaled = display_from_mode(Some((1800, 1169, 2.0, 120.0)), Some((3024, 1964)));
    assert_eq!(
        (scaled.width, scaled.height),
        (3024, 1964),
        "its \"more space\" mode draws 3600x2338"
    );
    let unlisted = display_from_mode(Some((2560, 1440, 2.0, 60.0)), None);
    assert_eq!(
        (unlisted.width, unlisted.height),
        (5120, 2880),
        "no native mode listed: SDL's mode"
    );
    assert_eq!(dell.refresh_hz, 60.0);
}

// Regression (review): a display without a reported rate paced at the 60 Hz fallback, and the
// overlay judged frames against it and could say "60 Hz screen".
#[test]
fn the_overlay_only_gets_a_refresh_rate_the_display_reported() {
    let reported = display_from_mode(Some((2560, 1440, 1.0, 143.9)), None);
    assert_eq!(
        (reported.refresh_hz, reported.reported_refresh_hz()),
        (143.9, Some(143.9))
    );
    for refresh in [0.0, -1.0, f32::NAN] {
        let fallback = display_from_mode(Some((2560, 1440, 1.0, refresh)), None);
        assert_eq!(
            (fallback.refresh_hz, fallback.reported_refresh_hz()),
            (60.0, None),
            "pacing keeps 60 Hz"
        );
    }
    let none = display_from_mode(None, None);
    assert_eq!(
        (none.width, none.refresh_hz, none.reported_refresh_hz()),
        (1920, 60.0, None)
    );
}

#[test]
fn the_color_probe_runs_once_per_decoder() {
    let mut cache = None;
    let mut runs = 0;
    let mut probe = |hardware| {
        probed_once(&mut cache, hardware, || {
            runs += 1;
            (runs, format!("run {runs}"))
        })
    };
    assert_eq!(probe(Hardware::None), (1, "run 1".to_owned()));
    assert_eq!(
        probe(Hardware::None),
        (1, "run 1".to_owned()),
        "the same decoder is not checked again"
    );
    assert_eq!(
        probe(Hardware::Vaapi),
        (2, "run 2".to_owned()),
        "another decoder is"
    );
    assert_eq!(probe(Hardware::None), (3, "run 3".to_owned()));
}

#[test]
fn pyrowave_fallback_stays_visible_with_connection_warnings_hidden() {
    let fallback = "This PC doesn’t offer PyroWave, so Nightjar uses HEVC Main10.";
    let toast = |hide, hdr| {
        stream_start_toast(
            hide,
            Some("Network"),
            Some(fallback),
            None,
            true,
            [hdr, None, Some(fallback)],
        )
    };
    let hidden = toast(true, None).unwrap();
    assert_eq!(hidden, fallback);
    // Dual screen can fail in the same pass, before the stream's first draw.
    let error = "The second screen could not be opened.";
    assert_eq!(
        nightjar_desktop_media::stream::joined_toast(Some((&hidden, std::time::Duration::ZERO)), error),
        format!("{fallback}\n{error}")
    );
    assert_eq!(
        toast(true, Some("No HDR")),
        Some(format!("No HDR\n{fallback}"))
    );
    assert_eq!(toast(false, None), Some(format!("Network\n{fallback}")));
}

#[test]
fn a_stream_starts_with_what_became_of_4_4_4_and_10_bit_next_to_the_warning() {
    shortcuts::isolate_thread_hotkeys_for_test();
    let prefix = if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )) {
        "Control+Option+Shift"
    } else {
        "Ctrl+Alt+Shift"
    };
    let ctrl = if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )) {
        "Control"
    } else {
        "Ctrl"
    };
    assert_eq!(
        start_toast(None, None, None, true),
        format!(
            "{prefix}+Tab opens controls, {prefix}+Q leaves the stream, {prefix}+Z frees the mouse"
        )
    );
    // It names the key the layout has there: the key labelled Y on QWERTZ.
    crate::shortcuts_runtime::use_layout(&[(
        sdl3_sys::everything::SDL_SCANCODE_Z,
        sdl3_sys::everything::SDLK_Y,
    )]);
    assert_eq!(
        start_toast(None, None, None, true),
        format!(
            "{prefix}+Tab opens controls, {prefix}+Q leaves the stream, {prefix}+Y frees the mouse"
        )
    );
    crate::shortcuts_runtime::use_layout(&[]);
    // The hint follows the hotkeys as bound.
    shortcuts::record_hotkey("quit", &["CTRL".into(), "F9".into()]).unwrap();
    shortcuts::turn_off_hotkey("capture").unwrap();
    assert_eq!(
        start_toast(None, None, None, true),
        format!("{prefix}+Tab opens controls, {ctrl}+F9 leaves the stream")
    );
    assert_eq!(
        start_toast(None, Some("Streaming in YUV 4:4:4."), None, true),
        "Streaming in YUV 4:4:4."
    );
    assert_eq!(
        start_toast(
            Some("Wi-Fi name unavailable."),
            Some("Streaming in YUV 4:4:4."),
            None,
            true
        ),
        "Wi-Fi name unavailable.\nStreaming in YUV 4:4:4."
    );
    assert_eq!(
        start_toast(Some("Wi-Fi name unavailable."), None, None, true),
        "Wi-Fi name unavailable."
    );
    // Ordinary hints and update notices are hidden by default.
    let defaults = crate::config::Settings::default();
    assert!(defaults.hide_connection_warnings);
    assert_eq!(
        stream_start_toast(
            defaults.hide_connection_warnings,
            Some("Wi-Fi name unavailable."),
            Some("Streaming in YUV 4:4:4."),
            Some("Press Start+Back for the menu or to leave".into()),
            true,
            [None; 3],
        ),
        None
    );
    assert_eq!(
        stream_start_toast(false, None, Some("Streaming in YUV 4:4:4."), None, true, [None; 3])
            .as_deref(),
        Some("Streaming in YUV 4:4:4.")
    );
    assert_eq!(
        host_update_start_toast(defaults.hide_connection_warnings, Some("8.0.1")),
        None
    );
    assert!(
        host_update_start_toast(false, Some("8.0.1"))
            .is_some_and(|text| text.contains("Rubylight 8.0.1"))
    );
}

#[test]
fn under_gamescope_the_launcher_window_opens_borderless_fullscreen() {
    let deck = create_window_flags(handheld::start_window(WindowMode::Windowed, true), false);
    assert!(deck.0 & SDL_WINDOW_FULLSCREEN.0 != 0 && deck.0 & SDL_WINDOW_BORDERLESS.0 != 0);
    assert!(
        deck.0 & SDL_WINDOW_HIDDEN.0 != 0,
        "shown after the GUI is ready"
    );
    let windowed = create_window_flags(handheld::start_window(WindowMode::Windowed, false), false);
    assert_eq!(
        windowed.0,
        (SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY | SDL_WINDOW_HIDDEN).0
    );
    // The Window setting opens the launcher as it opens its streams' window, on a desktop.
    for mode in [
        WindowMode::Fullscreen,
        WindowMode::Borderless,
        WindowMode::Space,
    ] {
        let desktop = create_window_flags(handheld::start_window(mode, false), false);
        assert!(desktop.0 & SDL_WINDOW_FULLSCREEN.0 != 0, "{mode:?}");
        assert_eq!(
            desktop.0 & SDL_WINDOW_BORDERLESS.0,
            0,
            "SDL's fullscreen has no border"
        );
    }
    assert_eq!(
        stream_window_mode(WindowMode::Fullscreen, true, false),
        WindowMode::Borderless,
        "no exclusive mode under gamescope"
    );
    assert_eq!(
        stream_window_mode(WindowMode::Fullscreen, false, false),
        WindowMode::Fullscreen
    );
    assert_eq!(
        stream_window_mode(WindowMode::Windowed, true, false),
        WindowMode::Windowed
    );
    assert_eq!(
        stream_window_mode(WindowMode::Space, true, false),
        WindowMode::Space
    );
    // Straight to the display the window keeps the display's mode whatever the setting.
    for mode in [
        WindowMode::Fullscreen,
        WindowMode::Windowed,
        WindowMode::Borderless,
        WindowMode::Space,
    ] {
        assert_eq!(
            stream_window_mode(mode, false, true),
            WindowMode::Borderless
        );
    }
}

#[test]
fn macos_defers_fullscreen_until_after_window_is_shown() {
    assert!(defer_fullscreen_until_shown(true, true));
    assert!(!defer_fullscreen_until_shown(true, false));
    assert!(!defer_fullscreen_until_shown(false, true));
    assert!(!defer_fullscreen_until_shown(false, false));

    for mode in [
        WindowMode::Fullscreen,
        WindowMode::Borderless,
        WindowMode::Space,
    ] {
        let start = handheld::start_window(mode, false);
        assert!(start.fullscreen, "{mode:?} requests fullscreen");
        let defer = defer_fullscreen_until_shown(true, start.fullscreen);
        assert!(defer, "macOS defers fullscreen for {mode:?}");
        let flags = create_window_flags(start, defer);
        assert_eq!(
            flags.0,
            (SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY | SDL_WINDOW_HIDDEN).0,
            "macOS never passes SDL_WINDOW_HIDDEN | SDL_WINDOW_FULLSCREEN to SDL_CreateWindow ({mode:?})"
        );
    }

    let windowed = handheld::start_window(WindowMode::Windowed, false);
    assert!(!defer_fullscreen_until_shown(true, windowed.fullscreen));
    assert_eq!(
        create_window_flags(windowed, false).0,
        (SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY | SDL_WINDOW_HIDDEN).0
    );
}

#[test]
fn the_pointer_follows_real_controller_and_mouse_input_only() {
    // SAFETY: plain C unions, zeroed then filled by type.
    let event = |kind: SDL_EventType, fill: &dyn Fn(&mut SDL_Event)| unsafe {
        let mut e: SDL_Event = std::mem::zeroed();
        e.r#type = kind.0;
        fill(&mut e);
        e
    };
    let axis = |value: i16| event(SDL_EVENT_GAMEPAD_AXIS_MOTION, &|e| e.gaxis.value = value);
    let trigger = |axis_id: SDL_GamepadAxis, value: i16| {
        event(SDL_EVENT_GAMEPAD_AXIS_MOTION, &|e| {
            e.gaxis.axis = axis_id.0 as u8;
            e.gaxis.value = value;
        })
    };
    let motion = |which: SDL_MouseID| event(SDL_EVENT_MOUSE_MOTION, &|e| e.motion.which = which);
    let button =
        |which: SDL_MouseID| event(SDL_EVENT_MOUSE_BUTTON_DOWN, &|e| e.button.which = which);
    assert_eq!(
        pointer_input(&event(SDL_EVENT_GAMEPAD_BUTTON_DOWN, &|_| {})),
        handheld::Input::Controller
    );
    assert_eq!(pointer_input(&axis(20000)), handheld::Input::Controller);
    assert_eq!(pointer_input(&axis(-20000)), handheld::Input::Controller);
    assert_eq!(
        pointer_input(&trigger(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, 32767)),
        handheld::Input::Other,
        "triggers do not hide the cursor or drop pointer mode"
    );
    assert_eq!(
        pointer_input(&trigger(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, 32767)),
        handheld::Input::Other
    );
    assert_eq!(
        pointer_input(&axis(1500)),
        handheld::Input::Other,
        "stick or trigger jitter"
    );
    assert_eq!(pointer_input(&axis(-1500)), handheld::Input::Other);
    assert_eq!(
        pointer_input(&motion(SDL_MouseID(1))),
        handheld::Input::Mouse,
        "the trackpad"
    );
    assert_eq!(
        pointer_input(&button(SDL_MouseID(1))),
        handheld::Input::Mouse
    );
    assert_eq!(
        pointer_input(&motion(SDL_TOUCH_MOUSEID)),
        handheld::Input::Other,
        "a touch tap"
    );
    assert_eq!(
        pointer_input(&button(SDL_TOUCH_MOUSEID)),
        handheld::Input::Other
    );
    assert_eq!(
        pointer_input(&button(SDL_PEN_MOUSEID)),
        handheld::Input::Other
    );
    assert_eq!(
        pointer_input(&event(SDL_EVENT_MOUSE_WHEEL, &|e| e.wheel.which =
            SDL_TOUCH_MOUSEID)),
        handheld::Input::Other
    );
    assert_eq!(
        pointer_input(&event(SDL_EVENT_KEY_DOWN, &|_| {})),
        handheld::Input::Other
    );
}

#[test]
fn under_gamescope_a_stream_starts_with_start_back_and_the_hdr_note() {
    use crate::config::{GamepadMenuCombo, GamepadQuitCombo};
    let name = |combo: GamepadQuitCombo| format!("{combo:?}");
    let pad = |menu| pad_menu_hint(menu, GamepadQuitCombo::StartSelectLbRb, None, name);
    assert_eq!(
        start_toast(None, None, pad(GamepadMenuCombo::StartSelect), true),
        "Press Start+Back for the menu or to leave"
    );
    assert_eq!(
        pad_menu_hint(
            GamepadMenuCombo::StartSelect,
            GamepadQuitCombo::StartSelectLbRb,
            Some("Options+Share".into()),
            name
        ),
        Some("Press Options+Share for the menu or to leave".into()),
        "a DualSense's own names, on an Apple TV"
    );
    assert_eq!(
        start_toast(
            None,
            Some(HDR_OFF_NOTE),
            pad(GamepadMenuCombo::StartSelect),
            true
        ),
        HDR_OFF_NOTE,
        "a note replaces the hint"
    );
    // The hint follows "Buttons to show/hide the Control Center"; Unset leaves it to the hotkeys.
    assert_eq!(
        start_toast(None, None, pad(GamepadMenuCombo::LbRbAB), true),
        "Press LbRbAB for the menu or to leave"
    );
    assert_eq!(pad(GamepadMenuCombo::Unset), None);
    assert_eq!(
        pad(GamepadMenuCombo::StartSelectLbRb),
        None,
        "the quit combo leaves the stream"
    );
    assert_eq!(
        shortcuts::stream_controls_mask(),
        1 << SDL_GAMEPAD_BUTTON_START.0 | 1 << SDL_GAMEPAD_BUTTON_BACK.0,
        "the hint's chord is the one the stream opens its menu with"
    );
}

#[test]
fn an_hdr_stream_straight_to_the_display_says_what_keeps_it_in_sdr() {
    assert_eq!(
        kms_no_hdr(Some("PyroWave"), false),
        "PyroWave needs the GPU renderer, which has no HDR output here."
    );
    assert_eq!(
        kms_no_hdr(None, true),
        "HDR10 is not available on this display."
    );
    assert_eq!(
        kms_no_hdr(None, false),
        "HDR is unavailable on this display with the current renderer."
    );
}

#[test]
fn hdr_is_auto_only_while_nobody_turned_it_on_by_hand() {
    use nightjar_policy::simple_profile::Hdr;
    let auto = config::Settings {
        hdr: true,
        ..Default::default()
    };
    let by_hand = config::Settings {
        simple_hdr: Hdr::Off,
        ..auto.clone()
    };
    let own = layer(&auto, &["hdr"]);
    let unrelated = layer(&auto, &["fps", "simple_hdr"]);
    assert!(hdr_is_auto(&auto, [None, None, None], false));
    assert!(hdr_is_auto(
        &auto,
        [Some(&unrelated), None, Some(&unrelated)],
        false
    ));
    assert!(
        !hdr_is_auto(&by_hand, [None, None, None], false),
        "the switch under Video"
    );
    for layers in [
        [Some(&own), None, None],
        [None, Some(&own), None],
        [None, None, Some(&own)],
    ] {
        assert!(!hdr_is_auto(&auto, layers, false), "a layer's own switch");
    }
    assert!(!hdr_is_auto(&auto, [None, None, None], true), "--hdr");
}

#[test]
fn a_launch_logs_what_asked_for_it() {
    assert_eq!(
        launch_line(LaunchFrom::Launcher, 5, false, false),
        "launch from launcher: app 5"
    );
    assert_eq!(
        launch_line(LaunchFrom::Launcher, 5, true, false),
        "launch from launcher: app 5, resume"
    );
    assert_eq!(
        launch_line(LaunchFrom::Replace, 7, false, true),
        "launch from launcher, quit and start: app 7, ignored: another stream is starting"
    );
    assert_eq!(
        launch_line(LaunchFrom::Autostream, 1, false, false),
        "launch from autostream: app 1"
    );
    assert_eq!(
        launch_line(LaunchFrom::CommandLine, 2, true, false),
        "launch from command line: app 2, resume"
    );
}

#[test]
fn a_launch_waits_for_an_app_list_being_read_again_instead_of_dropping() {
    let app = nightjar_core::http::App {
        name: "Desktop".into(),
        id: 5,
        hdr_supported: false,
        uuid: String::new(),
        host_index: None,
        art_version: String::new(),
        desktop: false,
        control: nightjar_core::http::AppControl::None,
        monitor_resume: false,
    };
    assert!(
        matches!(launch_app(&Apps::Loading, 5), LaunchApp::Wait),
        "a reload in flight keeps the launch"
    );
    assert!(
        matches!(launch_app(&Apps::Loaded(std::sync::Arc::new(vec![app.clone()])), 5), LaunchApp::Ready(a) if a.id == 5)
    );
    assert!(matches!(
        launch_app(&Apps::Loaded(std::sync::Arc::new(vec![app])), 6),
        LaunchApp::Missing
    ));
    assert!(matches!(launch_app(&Apps::NotLoaded, 5), LaunchApp::Gone));
    // A reload that ends in an error is shown, not dropped.
    assert!(
        matches!(launch_app(&Apps::Failed("x".into()), 5), LaunchApp::Failed(why) if why == "x")
    );
}

#[test]
fn the_window_on_another_display_or_mode_is_told_apart() {
    for kind in [
        SDL_EVENT_WINDOW_DISPLAY_CHANGED,
        SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED,
        SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED,
        SDL_EVENT_DISPLAY_ADDED,
        SDL_EVENT_DISPLAY_REMOVED,
        SDL_EVENT_DISPLAY_MOVED,
    ] {
        assert!(another_display(kind), "{:#x}", kind.0);
    }
    assert!(!another_display(SDL_EVENT_WINDOW_MOVED) && !another_display(SDL_EVENT_WINDOW_RESIZED));
}

#[test]
fn mac_display_reconfigured_covers_hotplug_clamshell_scale_notch_and_hdr_events() {
    for kind in [
        SDL_EVENT_WINDOW_DISPLAY_CHANGED,
        SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED,
        SDL_EVENT_WINDOW_HDR_STATE_CHANGED,
        SDL_EVENT_WINDOW_ICCPROF_CHANGED,
        SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED,
        SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED,
        SDL_EVENT_DISPLAY_CONTENT_SCALE_CHANGED,
        SDL_EVENT_DISPLAY_USABLE_BOUNDS_CHANGED,
        SDL_EVENT_DISPLAY_ORIENTATION,
        SDL_EVENT_DISPLAY_ADDED,
        SDL_EVENT_DISPLAY_REMOVED,
        SDL_EVENT_DISPLAY_MOVED,
    ] {
        assert!(mac_display_reconfigured(kind), "{:#x}", kind.0);
    }
    for kind in [
        SDL_EVENT_WINDOW_MOVED,
        SDL_EVENT_WINDOW_RESIZED,
        SDL_EVENT_MOUSE_MOTION,
        SDL_EVENT_KEY_DOWN,
    ] {
        assert!(!mac_display_reconfigured(kind), "{:#x}", kind.0);
    }
}

// #315: on a Mac an SDR picture's layer names its display's color space, which display/mode/profile events change.
#[test]
fn a_new_color_profile_counts_as_other_display_colors_like_another_display_or_mode() {
    for kind in [
        SDL_EVENT_WINDOW_ICCPROF_CHANGED,
        SDL_EVENT_WINDOW_DISPLAY_CHANGED,
        SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED,
        SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED,
        SDL_EVENT_DISPLAY_ADDED,
        SDL_EVENT_DISPLAY_REMOVED,
        SDL_EVENT_DISPLAY_MOVED,
    ] {
        assert!(other_display_colors(kind), "{:#x}", kind.0);
    }
    for kind in [
        SDL_EVENT_WINDOW_MOVED,
        SDL_EVENT_WINDOW_RESIZED,
        SDL_EVENT_WINDOW_FOCUS_GAINED,
        SDL_EVENT_WINDOW_HDR_STATE_CHANGED,
        SDL_EVENT_MOUSE_MOTION,
    ] {
        assert!(!other_display_colors(kind), "{:#x}", kind.0);
    }
}

#[test]
fn hdr_display_refreshes_on_hdr_display_hotplug_and_focus_events() {
    assert!(app::refreshes_hdr_display(
        SDL_EVENT_WINDOW_HDR_STATE_CHANGED
    ));
    assert!(app::refreshes_hdr_display(SDL_EVENT_WINDOW_DISPLAY_CHANGED));
    assert!(app::refreshes_hdr_display(
        SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED
    ));
    assert!(app::refreshes_hdr_display(
        SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED
    ));
    assert!(app::refreshes_hdr_display(SDL_EVENT_DISPLAY_ADDED));
    assert!(app::refreshes_hdr_display(SDL_EVENT_DISPLAY_REMOVED));
    assert!(app::refreshes_hdr_display(SDL_EVENT_DISPLAY_MOVED));
    assert!(app::refreshes_hdr_display(SDL_EVENT_WINDOW_FOCUS_GAINED));
    assert!(!app::refreshes_hdr_display(SDL_EVENT_WINDOW_MOVED));
    assert!(!app::refreshes_hdr_display(SDL_EVENT_KEY_DOWN));
}

#[test]
fn a_second_file_dialog_is_refused_on_the_page_and_a_late_choice_is_reported() {
    use folders_page::tests::{Fake, calls, settle, waker};
    let fake = Arc::new(Fake::default());
    let mut folders = folders_page::SharedFolders::default();
    folders.open(7, fake.clone(), waker());
    settle(&mut folders, 7);
    let mut slot = None;
    let (_sender, receiver) = std::sync::mpsc::channel();
    start_folder_pick(
        &mut slot,
        &mut folders,
        7,
        |at| FolderPick::Upload { host: 7, at },
        || receiver,
    );
    assert!(slot.is_some());
    start_folder_pick(
        &mut slot,
        &mut folders,
        7,
        |_| panic!("no second pick"),
        || panic!("no second dialog"),
    );
    let said = folders.state_for(7).unwrap().transfer_error.clone();
    assert_eq!(
        said.as_deref(),
        Some("A file dialog is already open. Finish it first.")
    );

    let (pick, _) = slot.take().unwrap();
    assert_eq!(
        finish_folder_pick(&mut folders, pick, Ok(None)),
        None,
        "cancelled"
    );
    let pick = FolderPick::Download {
        host: 7,
        at: folders_page::Place::Folders,
        name: "a.txt".into(),
        size: 3,
    };
    let (title, body) = finish_folder_pick(&mut folders, pick, Err("no portal".into())).unwrap();
    assert_eq!(
        (title.as_str(), body.as_str()),
        ("File dialog unavailable", "no portal")
    );

    // The page was left while the dialog was open.
    folders.poll(None);
    let at = folders_page::Place::Folders;
    let pick = FolderPick::Upload { host: 7, at };
    let (title, body) =
        finish_folder_pick(&mut folders, pick, Ok(Some(std::env::temp_dir()))).unwrap();
    assert_eq!(title, "Transfer not started");
    assert!(
        body.contains("closed while the file dialog was open"),
        "{body}"
    );
    assert_eq!(calls(&fake), ["folders"]);
}

fn record(unique_id: &str) -> config::HostRecord {
    config::HostRecord {
        unique_id: unique_id.into(),
        name: format!("{unique_id} on the PC"),
        address: "192.0.2.7".into(),
        manual: true,
        ..Default::default()
    }
}

/// A private directory owned by one test. Never reuse or remove a previous
/// process's directory, even if its process id has been recycled.
pub(crate) struct Folder(std::path::PathBuf);

impl Folder {
    pub(crate) fn new(name: &str) -> Self {
        Self::new_in(&std::env::temp_dir(), name)
    }

    pub(crate) fn new_in(base: &std::path::Path, name: &str) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let base = base.canonicalize().unwrap();
        let builder = &mut std::fs::DirBuilder::new();
        // On Linux and macOS only this user may enter the test socket directory.
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("nj-{name}-{}-{n}", std::process::id()));
            match builder.create(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("creating {}: {e}", dir.display()),
            }
        }
    }
}

impl std::ops::Deref for Folder {
    type Target = std::path::Path;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<std::path::Path> for Folder {
    fn as_ref(&self) -> &std::path::Path {
        self
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
            && !std::thread::panicking()
        {
            panic!("cleaning {}: {e}", self.0.display());
        }
    }
}

#[test]
fn temporary_folders_keep_other_cases_intact_and_clean_up_on_unwind() {
    let other = Folder::new("scope");
    let dir = Folder::new("scope");
    let path = dir.to_path_buf();
    std::fs::write(dir.join("leftover"), b"partial download").unwrap();
    let result = std::panic::catch_unwind(move || {
        let _dir = dir;
        panic!("test interrupted");
    });
    assert!(result.is_err());
    assert!(!path.exists());
    assert!(other.is_dir());
}

fn temp_store(tag: &str) -> (config::Store, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("nightjar-main-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    (config::Store::at(dir.clone()).unwrap(), dir)
}

#[test]
fn a_name_chosen_for_a_pc_is_saved_and_comes_back_after_a_restart() {
    let (store, dir) = temp_store("rename");
    let mut hosts = Hosts::without_discovery(vec![record("a")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    rename_host(&mut hosts, &store, id, "  Living room  ").unwrap();
    assert_eq!(
        store.hosts()[0].alias.as_deref(),
        Some("Living room"),
        "saved trimmed"
    );
    let restarted = Hosts::without_discovery(store.hosts(), Arc::new(|| {}));
    assert_eq!(restarted.list[0].display_name(), "Living room");
    rename_host(&mut hosts, &store, id, "").unwrap();
    assert_eq!(
        store.hosts()[0].alias,
        None,
        "an empty name brings the PC's own back"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn removing_a_pc_leaves_nothing_of_it_behind() {
    let (store, dir) = temp_store("remove");
    let mut hosts = Hosts::without_discovery(vec![record("gone"), record("kept")], Arc::new(|| {}));
    let gone = hosts.list[0].id;
    let recent = |host: &str| config::Recent {
        host: host.into(),
        install_id: String::new(),
        app_id: 1,
        title: "G".into(),
        at: 1,
    };
    let mut recents = vec![recent("gone"), recent("kept")];
    let star = |host: &str| config::Favourite {
        host: host.into(),
        install_id: String::new(),
        app_id: 1,
        title: "G".into(),
    };
    let mut favourites = vec![star("gone"), star("kept")];
    store.save_favourites(&favourites).unwrap();
    for host in ["gone", "kept"] {
        let cover = store.art_path(host, 1, "");
        std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
        std::fs::write(cover, b"x").unwrap();
    }
    let pictures = ChosenPictures::open(store.dir());
    for host in ["gone", "kept"] {
        let picture = Some(host.as_bytes());
        pictures.choose(app_one_of(host), picture).unwrap();
    }
    hosts.set_chosen(pictures.list());
    save_hosts(&store, &hosts).unwrap();
    let game = config::OpenGame {
        host: "gone".into(),
        install_id: String::new(),
        app_id: 1,
        title: "G".into(),
    };
    store
        .save_open_play(&config::OpenPlayState {
            game: Some(game.clone()),
            armed: false,
        })
        .unwrap();
    let mut open_game = Some(game);
    remove_host(
        &mut hosts,
        &store,
        &mut recents,
        &mut favourites,
        &mut open_game,
        gone,
    )
    .unwrap();
    assert_eq!(
        open_game, None,
        "the settings page and game menu forget its chosen game"
    );
    assert_eq!(store.open_play().game, None);
    assert_eq!(store.hosts().len(), 1);
    assert_eq!(store.hosts()[0].unique_id, "kept");
    assert_eq!(recents.len(), 1);
    assert_eq!(store.recents().len(), 1, "recent.json is filtered");
    assert_eq!(favourites.len(), 1);
    assert_eq!(
        store.favourites()[0].host,
        "kept",
        "favourites.json is filtered"
    );
    assert!(!store.art_path("gone", 1, "").exists());
    assert!(store.art_path("kept", 1, "").exists());
    assert_eq!(pictures.of(&app_one_of("gone")), None);
    assert!(pictures.of(&app_one_of("kept")).is_some());
    let files = std::fs::read_dir(dir.join("console").join("pictures"));
    assert_eq!(files.unwrap().count(), 1, "a photo of somebody's goes too");
    std::fs::remove_dir_all(dir).ok();
}

/// The app with number 1 of PC `host`, as somebody chose a picture for it.
fn app_one_of(host: &str) -> PcApp {
    PcApp {
        host: host.into(),
        app_id: 1,
        title: "G".into(),
        ..PcApp::default()
    }
}

#[test]
fn a_pc_that_was_set_up_again_takes_the_place_of_its_old_card() {
    let (store, dir) = temp_store("replace");
    let pc = |unique_id: &str, name: &str| config::HostRecord {
        name: name.into(),
        ..record(unique_id)
    };
    let old = config::HostRecord {
        alias: Some("Living room".into()),
        own_wake_macs: vec!["00:1a:2b:3c:4d:5e".into()],
        ..pc("old", "Den")
    };
    let records = vec![old, pc("other", "Desk"), pc("new", "Den")];
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    let ids: Vec<u64> = hosts.list.iter().map(|h| h.id).collect();
    let mut recents = vec![config::Recent {
        host: "old".into(),
        install_id: String::new(),
        app_id: 1,
        title: "G".into(),
        at: 1,
    }];
    let mut favourites = vec![config::Favourite {
        host: "old".into(),
        install_id: String::new(),
        app_id: 1,
        title: "G".into(),
    }];
    let pictures = ChosenPictures::open(store.dir());
    pictures.choose(app_one_of("old"), Some(b"photo")).unwrap();
    let mut open_game = None;
    let mut replace = |hosts: &mut Hosts, new: u64| {
        let lists = (&mut recents, &mut favourites);
        replace_host(
            hosts,
            &store,
            lists.0,
            lists.1,
            &mut open_game,
            (ids[0], new),
        )
        .unwrap();
        hosts.list.len()
    };
    assert_eq!(replace(&mut hosts, ids[2]), 3, "the old one may be back");
    hosts.list[0].reach = hosts::Reach::Offline;
    hosts.list[0].error = Some(hosts::ANOTHER_PC_ANSWERS.into());
    assert_eq!(replace(&mut hosts, ids[1]), 3, "another PC");
    assert!(!hosts.adapters_unread(ids[0], ids[2]), "nothing to compare");
    hosts.list[0].record.wake_macs = vec!["00:1A:2B:3C:4D:5F".into()];
    assert!(hosts.adapters_unread(ids[0], ids[2]));
    hosts.list[2].record.wake_macs = vec!["00:1a:2b:3c:4d:60".into()];
    assert!(!hosts.adapters_unread(ids[0], ids[2]));
    assert_eq!(replace(&mut hosts, ids[2]), 3, "another PC of that name");
    hosts.list[2]
        .record
        .wake_macs
        .push("00:1a:2b:3c:4d:5f".into());
    assert_eq!(replace(&mut hosts, ids[2]), 2);

    let new = &hosts.get(ids[2]).unwrap().record;
    assert_eq!(new.alias.as_deref(), Some("Living room"));
    assert_eq!(new.own_wake_macs, ["00:1a:2b:3c:4d:5e"]);
    assert!(hosts.get(ids[0]).is_none());
    let saved: Vec<String> = store.hosts().into_iter().map(|h| h.unique_id).collect();
    assert_eq!(saved, ["other", "new"]);
    assert_eq!((&*recents[0].host, &*favourites[0].host), ("new", "new"));
    assert_eq!(store.recents()[0].host, "new");
    assert_eq!(store.favourites()[0].host, "new");
    assert_eq!(pictures.of(&app_one_of("old")), None);
    let Some(Choice::Picture(name)) = pictures.of(&app_one_of("new")) else {
        panic!("the chosen picture did not move");
    };
    assert_eq!(std::fs::read(pictures.path(&name)).unwrap(), b"photo");
    assert_eq!(
        hosts.ui_view().get(ids[2]).unwrap().chosen_art(1),
        Some(&*name)
    );
    std::fs::remove_dir_all(dir).ok();
}

// nightjar#115: SDL's Direct3D 11 renderer lost its device while connecting and could not make
// another, and the window kept the connecting screen for minutes with nothing answering. A lost or
// remade device makes the renderer again; a resize of its targets alone does not.
#[test]
fn a_lost_or_remade_render_device_makes_the_renderer_again() {
    assert!(renderer_gone(SDL_EVENT_RENDER_DEVICE_LOST));
    assert!(
        renderer_gone(SDL_EVENT_RENDER_DEVICE_RESET),
        "SDL's own remake loses every texture"
    );
    assert!(!renderer_gone(SDL_EVENT_RENDER_TARGETS_RESET));
    assert!(!renderer_gone(SDL_EVENT_WINDOW_RESIZED));
}

#[test]
fn a_remade_renderer_keeps_its_kind_and_colorspace_until_the_wait_is_over() {
    assert!(sdl::remake_keeps(
        Some("direct3d11"),
        true,
        "direct3d11",
        false
    ));
    assert!(
        !sdl::remake_keeps(None, false, "direct3d11", false),
        "a failed try while the driver restarts is tried again"
    );
    assert!(
        !sdl::remake_keeps(Some("direct3d12"), true, "direct3d11", false),
        "SDL's next renderer is not kept while there is time"
    );
    assert!(
        !sdl::remake_keeps(Some("direct3d11"), false, "direct3d11", false),
        "nor SDR in place of scRGB"
    );
    assert!(
        sdl::remake_keeps(Some("software"), false, "direct3d11", true),
        "then whatever SDL made"
    );
    assert!(
        sdl::remake_keeps(None, false, "direct3d11", true),
        "and none at all ends Nightjar"
    );
}

#[test]
fn a_driver_that_loses_each_new_device_is_not_followed_forever() {
    let mut guard = RemakeGuard::default();
    let start = Instant::now();
    for i in 0..RemakeGuard::MOST {
        assert!(
            guard.allow(start + Duration::from_secs(i as u64)),
            "remake {i}"
        );
    }
    assert!(
        !guard.allow(start + Duration::from_secs(10)),
        "one more within the minute"
    );
    assert!(
        guard.allow(start + RemakeGuard::WITHIN + Duration::from_secs(1)),
        "the first has left the minute"
    );
}

/// SDL lets a window take a new renderer once the old one is gone, of the same kind and in the
/// same colorspace (what `App::recover_renderer` relies on).
#[cfg(windows)]
#[test]
#[ignore = "requires a Direct3D 11 display"]
fn a_lost_renderer_is_made_again_on_the_same_window_in_its_colorspace() {
    let _guard = sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: This test owns SDL and all its resources on one thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", sdl::error());
        let window = SDL_CreateWindow(c"Remake test".as_ptr(), 128, 64, SDL_WINDOW_HIDDEN);
        assert!(!window.is_null(), "{}", sdl::error());
        for linear in [false, true] {
            let old = sdl::create_renderer_with(window, linear, false);
            assert!(!old.is_null(), "{}", sdl::error());
            let kind = sdl::renderer_name(old);
            assert_eq!(kind, "direct3d11");
            assert!(sdl::destroy_renderer(old));
            let made = sdl::remake_renderer(window, linear, &kind, Duration::from_secs(2));
            assert!(!made.is_null(), "{}", sdl::error());
            assert_eq!(sdl::renderer_name(made), kind);
            let space = SDL_GetNumberProperty(
                SDL_GetRendererProperties(made),
                SDL_PROP_RENDERER_OUTPUT_COLORSPACE_NUMBER,
                0,
            );
            assert_eq!(
                space,
                i64::from(if linear {
                    SDL_COLORSPACE_SRGB_LINEAR.0
                } else {
                    SDL_COLORSPACE_SRGB.0
                })
            );
            assert!(
                !sdl::renderer_pointer(made, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER).is_null(),
                "a device to decode on"
            );
            assert!(sdl::destroy_renderer(made));
        }
        // A device still held elsewhere (a launch's, its decoder's) keeps the old swap chain on the
        // window until that device is flushed; without the flush SDL fell to "direct3d" here.
        let old = sdl::create_renderer_with(window, false, false);
        assert!(!old.is_null(), "{}", sdl::error());
        let held = media::DeviceRef::of_device(sdl::renderer_pointer(
            old,
            SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
        ));
        assert!(sdl::destroy_renderer(old));
        held.flush_released();
        // No patience: the first try is kept, whatever it is.
        let made = sdl::remake_renderer(window, false, "direct3d11", Duration::ZERO);
        assert!(!made.is_null(), "{}", sdl::error());
        assert_eq!(
            sdl::renderer_name(made),
            "direct3d11",
            "the held device's swap chain left the window"
        );
        assert!(sdl::destroy_renderer(made));
        drop(held);
        SDL_DestroyWindow(window);
        SDL_Quit();
    }
}

/// A save that fails comes back as an error, so the app tells the player once a run with the
/// folder, instead of only logging it: a read-only config folder otherwise drops every change
/// at the next start without a word.
#[test]
fn a_failed_save_is_told_once_with_the_folder() {
    use crate::app::{first_save_failure, save_failed_text, save_hosts};
    let (store, dir) = temp_store("save-failed");
    // A directory where hosts.json should be: the read fails for a reason that is not "no file",
    // and the store keeps what is there instead of replacing it.
    std::fs::create_dir(dir.join("hosts.json")).unwrap();
    let _ = store.hosts();
    let hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    assert!(
        save_hosts(&store, &hosts).is_err(),
        "the PC list that cannot be saved is reported"
    );
    let text = save_failed_text(store.dir());
    assert!(
        text.contains(&store.dir().display().to_string()),
        "the folder is named: {text}"
    );
    let mut told = false;
    assert!(first_save_failure(&mut told), "the first failure is told");
    assert!(!first_save_failure(&mut told), "one notice a run");
    std::fs::remove_dir_all(dir).ok();
}

/// Overrides holding `keys` from `settings`, as a settings page saves a row.
fn layer(settings: &config::Settings, keys: &[&str]) -> config::Overrides {
    let mut own = config::Overrides::default();
    own.capture(settings, keys);
    own
}

#[test]
fn the_topmost_layer_holding_controllers_is_named() {
    let off = config::Settings {
        controllers: false,
        ..Default::default()
    };
    let on = config::Settings::default();
    let both = &["controllers", "multi_controller"];
    let profile = config::Profile::new(1, "Travel", layer(&off, both));
    let pc = layer(&off, both);
    let game = layer(&on, both);
    let unrelated = layer(&on, &["fps"]);
    assert_eq!(
        ControllersFrom::of_layers(true, None, None, None, false),
        ControllersFrom::Settings
    );
    assert_eq!(
        ControllersFrom::of_layers(
            true,
            Some(&profile),
            Some(&unrelated),
            Some(&unrelated),
            false
        ),
        ControllersFrom::Profile("Travel".into()),
        "layers without the row are passed over"
    );
    assert_eq!(
        ControllersFrom::of_layers(true, Some(&profile), Some(&pc), None, false),
        ControllersFrom::Pc
    );
    assert_eq!(
        ControllersFrom::of_layers(false, Some(&profile), Some(&pc), Some(&game), true),
        ControllersFrom::CommandLine,
        "--multi-controller decides the players over every layer"
    );
    assert_eq!(
        ControllersFrom::of_layers(false, Some(&profile), Some(&pc), Some(&game), false),
        ControllersFrom::Game
    );
    // A game that keeps only the player switch did not turn controllers off: the PC's Off did.
    let players_only = layer(&on, &["multi_controller"]);
    assert_eq!(
        ControllersFrom::of_layers(true, None, Some(&pc), Some(&players_only), true),
        ControllersFrom::Pc,
        "the command line never makes Off"
    );
}

#[test]
fn a_launch_logs_the_controllers_choice_its_layer_and_the_connected_ones() {
    let off = config::Settings {
        controllers: false,
        ..Default::default()
    };
    assert_eq!(
        controllers_line(&off, &ControllersFrom::Pc, &["Xbox Controller"], 0),
        "controllers: off from this PC's settings, 1 connected (Xbox Controller), gamepad mask 0x0"
    );
    assert_eq!(
        controllers_line(
            &config::Settings::default(),
            &ControllersFrom::Settings,
            &["A", "B"],
            3
        ),
        "controllers: player_each from main settings, 2 connected (A, B), gamepad mask 0x3"
    );
    let one = config::Settings {
        multi_controller: false,
        ..Default::default()
    };
    assert_eq!(
        controllers_line(&one, &ControllersFrom::Profile("Home".into()), &[], 1),
        "controllers: one_player from profile \"Home\", 0 connected, gamepad mask 0x1"
    );
}

#[test]
fn controllers_off_with_one_connected_says_where_it_was_turned_off() {
    let off = config::Settings {
        controllers: false,
        ..Default::default()
    };
    assert_eq!(
        controllers_notice(&off, &ControllersFrom::Game, 1).as_deref(),
        Some("Controllers is set to Off for this game, so no controller reaches the PC.")
    );
    assert_eq!(
        controllers_notice(&off, &ControllersFrom::Pc, 2).as_deref(),
        Some("Controllers is set to Off for this PC, so no controller reaches it.")
    );
    assert_eq!(
        controllers_notice(&off, &ControllersFrom::Profile("Travel".into()), 1).as_deref(),
        Some("Controllers is Off in the profile Travel, so no controller reaches the PC.")
    );
    assert_eq!(
        controllers_notice(&off, &ControllersFrom::Settings, 1).as_deref(),
        Some("Controllers is Off in Settings, so no controller reaches the PC.")
    );
    assert_eq!(
        controllers_notice(&off, &ControllersFrom::Pc, 0),
        None,
        "no controller here, nothing to say"
    );
    assert_eq!(
        controllers_notice(&off, &ControllersFrom::StreamKind, 1),
        None,
        "a microphone-only stream or a second screen sends none by design"
    );
    for on in [
        config::Settings::default(),
        config::Settings {
            multi_controller: false,
            ..Default::default()
        },
    ] {
        assert_eq!(
            controllers_notice(&on, &ControllersFrom::Game, 2),
            None,
            "every connected controller is sent"
        );
    }
    // Once a stream: at its start, else for the first controller connected during it.
    let mut stream = ControllersOffNotice::default();
    assert_eq!(
        stream.take(&off, &ControllersFrom::Pc, 0),
        None,
        "nothing connected at the start"
    );
    assert!(
        stream.take(&off, &ControllersFrom::Pc, 1).is_some(),
        "the first controller connected during the stream"
    );
    assert_eq!(
        stream.take(&off, &ControllersFrom::Pc, 2),
        None,
        "a second one is not said again"
    );
    let mut started = ControllersOffNotice::default();
    assert!(
        started.take(&off, &ControllersFrom::Game, 1).is_some(),
        "said at the start"
    );
    assert_eq!(
        started.take(&off, &ControllersFrom::Game, 2),
        None,
        "not again for one connected later"
    );
    let mut kind = ControllersOffNotice::default();
    assert_eq!(kind.take(&off, &ControllersFrom::StreamKind, 1), None);
    assert_eq!(
        kind.take(&off, &ControllersFrom::StreamKind, 2),
        None,
        "a microphone-only stream or second screen never says it"
    );
    crate::strings::with_lang(crate::strings::Lang::De, || {
        assert_eq!(
            controllers_notice(&off, &ControllersFrom::Profile("Reise".into()), 1).as_deref(),
            Some(
                "„Controller“ ist im Profil Reise auf „Aus“ gestellt, daher erreicht kein Controller den PC."
            )
        );
    });
}

#[test]
fn macos_fullscreen_leaves_spaces_for_the_notch() {
    assert_eq!(
        crate::sdl::fullscreen_spaces_hint(true, false),
        Some(c"0"),
        "SDL's own fullscreen covers the notch area"
    );
    assert_eq!(
        crate::sdl::fullscreen_spaces_hint(true, true),
        None,
        "Own Space keeps SDL's Spaces"
    );
    assert_eq!(
        crate::sdl::fullscreen_spaces_hint(false, false),
        None,
        "Windows and Linux keep SDL's defaults"
    );
    assert_eq!(
        crate::sdl::fullscreen_spaces_hint(false, true),
        None,
        "the setting is the Mac's alone"
    );
    assert_eq!(
        crate::config::Settings::default().window_mode,
        if cfg!(target_os = "macos") {
            crate::config::WindowMode::Space
        } else {
            crate::config::WindowMode::Borderless
        },
        "a Mac starts in Own Space, where an Adaptive-Sync display follows the stream"
    );
}

#[test]
fn copies_of_picked_files_go_at_the_next_start_and_nothing_else_does() {
    let temp = std::env::temp_dir().join(format!("nightjar-picked-{}", std::process::id()));
    let inbox = temp.join("io.github.ramazankara.nightjar.ios-Inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(inbox.join("clip.mp4"), b"video").unwrap();
    std::fs::write(temp.join("notes.txt"), b"kept").unwrap();
    startup::clear_picked_copies(&temp);
    assert!(!inbox.exists());
    assert!(temp.join("notes.txt").is_file());
    std::fs::remove_dir_all(&temp).unwrap();
    startup::clear_picked_copies(&temp);
}

#[test]
fn macos_relaunch_detects_app_bundle_and_bounds_wait() {
    use std::path::Path;
    assert_eq!(
        startup::app_bundle_for(Path::new(
            "/Applications/Nightjar.app/Contents/MacOS/nightjar"
        ))
        .as_deref(),
        Some(Path::new("/Applications/Nightjar.app")),
    );
    assert_eq!(
        startup::app_bundle_for(Path::new(
            "/Users/dev/work.app/client/target/debug/nightjar"
        )),
        None,
        "an unrelated ancestor ending in .app is not a bundle",
    );
    assert_eq!(
        startup::app_bundle_for(Path::new("/usr/local/bin/nightjar")),
        None
    );

    let bundle = startup::relaunch_script(true);
    let binary = startup::relaunch_script(false);
    assert!(
        bundle.contains("/usr/bin/open -n \"$2\"") && bundle.contains("150"),
        "{bundle}"
    );
    assert!(
        binary.contains("exec \"$2\"")
            && !binary.contains("/usr/bin/open")
            && binary.contains("150"),
        "{binary}"
    );
}

/// A device still in use is not a renderer failure: only the stream that asked is refused, and the
/// GPU renderer stays on offer for the next one.
// Linux and macOS (unix): RendererState::rebuild_refused and Rebuild are compiled on Unix.
#[test]
#[cfg(unix)]
fn a_busy_switch_does_not_mark_the_gpu_renderer_failed() {
    use super::Rebuild;
    let mut state = super::RendererState::for_launcher(crate::config::Renderer::Auto, false, None);
    let said = state.rebuild_refused(&Rebuild::Busy("busy".into()));
    assert_eq!(said, "busy");
    assert!(state.gpu_failed.is_none(), "busy is no failure");
    assert_eq!(
        state.rebuild_refused(&Rebuild::Failed("no vulkan".into())),
        "no vulkan"
    );
    assert_eq!(
        state.gpu_failed.as_deref(),
        Some("no vulkan"),
        "a renderer that could not be made is remembered"
    );
}

#[test]
fn every_bound_key_has_a_handler() {
    use crate::shortcuts::{Action, Button, KEYS, PAD, Press, Scope, keys_in};
    fn strip(source: &str) -> &str {
        let end = source.find("\n#[cfg(test)]").unwrap_or(source.len());
        &source[..end]
    }
    let input = strip(include_str!("../../desktop-media/src/stream/input.rs"));
    let main = strip(include_str!("main.rs")).to_owned()
        + strip(include_str!("app/launcher.rs"))
        + strip(include_str!("app/session.rs"))
        + strip(include_str!("app/overlay.rs"))
        + strip(include_str!("app/control_center.rs"))
        + strip(include_str!("app/control_center/pages.rs"));
    let help = strip(include_str!("../../desktop-ui/src/ui/help.rs"));
    for binding in KEYS.iter().cloned().chain(keys_in(Scope::Stream)) {
        let name = format!("Action::{:?}", binding.action);
        let handled = match binding.scope {
            Scope::Stream => input.contains(&name) || main.contains(&name),
            Scope::Anywhere => main.contains("Scope::Stream") && main.matches(&name).count() >= 2,
            Scope::Launcher => match binding.action {
                Action::Fullscreen | Action::Screenshot => main.contains(&name),
                Action::Help => help.contains(&name),
                Action::Move
                | Action::Select
                | Action::Back
                | Action::Options
                | Action::AddPc
                | Action::Unstar
                | Action::ZoomIn
                | Action::ZoomOut
                | Action::ZoomReset => true,
                _ => false,
            },
        };
        assert!(
            handled,
            "{:?} in {:?} has no handler",
            binding.action, binding.scope
        );
    }
    for binding in PAD {
        let name = format!("Action::{:?}", binding.action);
        let handled = match (binding.scope, binding.press) {
            (Scope::Launcher, Press::Any(_)) => {
                binding.action == Action::Move || main.contains(&name)
            }
            // The stream controls chord is the default "Buttons to show/hide the Control Center", which
            // the gamepad's chords read through menu_combo_mask.
            (Scope::Stream, Press::Together(_)) => {
                include_str!("../../desktop-config/src/gamepad_types.rs")
                    .contains("stream_controls_mask()")
                    && include_str!("../../desktop-media/src/gamepad.rs")
                        .contains("menu_combo_mask(self.menu_combo, self.quit_combo)")
            }
            (Scope::Stream, Press::QuitCombo) => include_str!("../../desktop-media/src/gamepad.rs")
                .contains("quit_mask(self.quit_combo)"),
            (Scope::Stream, Press::Hold(Button::Start)) => {
                include_str!("../../desktop-media/src/controller_mouse.rs").contains("750")
            }
            _ => false,
        };
        assert!(
            handled,
            "{:?} {:?} has no handler",
            binding.action, binding.press
        );
    }
}

#[test]
fn the_pages_that_show_the_link_speed_are_the_ones_read_often() {
    use crate::network::Pace;
    use crate::ui::Screen;
    assert_eq!(Screen::Profiles.network_pace(), Pace::Live);
    assert_eq!(Screen::HostSettings(1).network_pace(), Pace::Live);
    for screen in [
        Screen::Home,
        Screen::AllGames,
        Screen::Game { host: 1, app: 2 },
        Screen::Hosts,
        Screen::Apps(1),
        Screen::Settings,
    ] {
        assert_eq!(screen.network_pace(), Pace::Idle, "{screen:?}");
    }
}

#[test]
fn desktop_host_store_roundtrips_android_slots_and_unknown_extra_fields() {
    use nightjar_core::hosts::{EndpointSlot, HostEntry, HostStore};
    let (_, dir) = temp_store("bidirectional-hosts");
    let store = HostStore::open(&dir);

    let mut android = HostEntry::default();
    android.shared.unique_id = "pc-bi".into();
    android.shared.name = "Rig".into();
    android.shared.address = "192.168.1.50".into();
    android.shared.http_port = 47989;
    android.shared.manual = true;
    android.local_endpoint = EndpointSlot::new("192.168.1.50", 47989);
    android.remote_endpoint = EndpointSlot::new("203.0.113.50", 48989);
    android.manual_endpoint = EndpointSlot::new("rig.example", 47989);
    android.ipv6_endpoint = EndpointSlot::new("2001:db8::50", 47989);
    android.pinned_endpoint = EndpointSlot::new("192.168.1.50", 47989);
    android
        .extra
        .insert("future_android_key".into(), serde_json::json!({"v": 2}));
    assert!(store.upsert(android.clone()).unwrap());

    let mut desktop_records =
        store.load_records::<config::HostRecord, _>(config::keep_readable_settings_value);
    assert_eq!(desktop_records.len(), 1);
    desktop_records[0].https_port = 47984;
    desktop_records[0].other_addresses = vec!["10.0.0.50".into()];
    desktop_records[0].own_wake_macs = vec!["aa:bb:cc:dd:ee:01".into()];
    desktop_records[0].internet_play = Some("secret".into());
    store.save_records(&desktop_records).unwrap();

    let after_desktop = store.get_by_uuid("pc-bi").unwrap();
    assert_eq!(after_desktop.local_endpoint, android.local_endpoint);
    assert_eq!(after_desktop.remote_endpoint, android.remote_endpoint);
    assert_eq!(after_desktop.manual_endpoint, android.manual_endpoint);
    assert_eq!(after_desktop.ipv6_endpoint, android.ipv6_endpoint);
    assert_eq!(after_desktop.pinned_endpoint, android.pinned_endpoint);
    assert_eq!(
        after_desktop.extra.get("future_android_key"),
        Some(&serde_json::json!({"v": 2}))
    );
    assert_eq!(after_desktop.shared.https_port, 47984);
    assert_eq!(after_desktop.shared.other_addresses, vec!["10.0.0.50"]);
    assert_eq!(
        after_desktop.shared.own_wake_macs,
        vec!["aa:bb:cc:dd:ee:01"]
    );
    assert_eq!(
        after_desktop.shared.internet_play.as_deref(),
        Some("secret")
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn startup_hooks_propagate_internet_play_setting_to_core() {
    crate::startup::register_hooks();
    let (store, dir) = temp_store("internet-play-hook");

    let mut settings = store.settings();
    assert!(
        settings.internet_play,
        "Play over the internet defaults to on"
    );
    assert!(
        nightjar_core::internet::enabled(),
        "loading settings must propagate Play over the internet to nightjar_core"
    );

    settings.internet_play = false;
    store.save_settings(&settings).unwrap();
    assert!(
        !nightjar_core::internet::enabled(),
        "turning Play over the internet off must update nightjar_core"
    );

    settings.internet_play = true;
    store.save_settings(&settings).unwrap();
    assert!(
        nightjar_core::internet::enabled(),
        "turning Play over the internet back on must update nightjar_core"
    );

    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn overlay_diagnostics_has_single_report_a_problem_control() {
    let pages = include_str!("app/control_center/pages.rs");
    let start = pages
        .find("fn overlay_diagnostics(")
        .expect("overlay_diagnostics method");
    let rest = &pages[start..];
    let end = rest
        .find("fn doctor(")
        .expect("doctor follows overlay_diagnostics");
    let arm = &rest[..end];
    assert_eq!(
        arm.matches("tr(\"Copy diagnostics\")").count(),
        1,
        "diagnostics fold should keep one Copy diagnostics button"
    );
    assert_eq!(
        arm.matches("tr(\"Report a problem\")").count(),
        1,
        "Overlay and diagnostics should expose exactly one Report a problem action"
    );
}

#[test]
fn launcher_fullscreen_and_screenshot_ignore_key_repeat() {
    use nightjar_desktop_config::shortcuts::Action;
    use sdl3_sys::everything::{
        SDL_KMOD_NONE, SDL_KeyboardEvent, SDL_SCANCODE_F11, SDL_SCANCODE_F12,
    };

    let make = |scancode, repeat| SDL_KeyboardEvent {
        scancode,
        r#mod: SDL_KMOD_NONE,
        repeat,
        ..Default::default()
    };

    assert_eq!(
        app::launcher_hotkey_action(&make(SDL_SCANCODE_F11, false)),
        Some(Action::Fullscreen)
    );
    assert_eq!(
        app::launcher_hotkey_action(&make(SDL_SCANCODE_F11, true)),
        None
    );
    assert_eq!(
        app::launcher_hotkey_action(&make(SDL_SCANCODE_F12, false)),
        Some(Action::Screenshot)
    );
    assert_eq!(
        app::launcher_hotkey_action(&make(SDL_SCANCODE_F12, true)),
        None
    );
}
