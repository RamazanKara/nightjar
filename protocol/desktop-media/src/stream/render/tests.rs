//! Unit tests for the stream picture loop and crop/fallback decisions.

use super::*;

/// With Upscaling set to AI, a picture AI enhancement does not read, or a failed enhancer,
/// draws as bilinear scaling does: straight into the window's target, with no copy for it.
#[test]
fn ai_enhancement_is_in_effect_only_where_it_runs() {
    use config::Upscaling;
    assert!(ai_in_effect(Upscaling::Ai, false, true));
    assert!(
        !ai_in_effect(Upscaling::Ai, true, true),
        "failed this stream"
    );
    assert!(
        !ai_in_effect(Upscaling::Ai, false, false),
        "a picture it does not read"
    );
    assert!(!ai_in_effect(Upscaling::default(), false, true));
}

/// A size or frame rate the PC did not confirm says automatic quality stopped only when it
/// was on: a change from the stream menu or a window on another monitor says the change did
/// not apply.
#[test]
fn an_unconfirmed_mode_says_automatic_quality_stopped_only_when_it_was_on() {
    assert!(unconfirmed_mode_toast(true).contains("Adaptive quality stopped"));
    let manual = unconfirmed_mode_toast(false);
    assert!(!manual.contains("Automatic quality"), "{manual}");
    assert!(manual.contains("did not apply"), "{manual}");
}

/// A picture format the presenter cannot show hands the decoder over after a few pictures in
/// a row, with the time the last was ready (never 0, which means none); a shown picture
/// starts the count over, and so does the hand-over, for the next decoder's pictures.
#[test]
fn pictures_that_cannot_be_shown_hand_the_decoder_over_after_a_few_in_a_row() {
    let mut unshown = Unshown::default();
    for ready_us in 1..UNSHOWN_BEFORE_FALLBACK as u64 {
        assert_eq!(unshown.failed(ready_us), None);
    }
    unshown.shown();
    for ready_us in 1..UNSHOWN_BEFORE_FALLBACK as u64 {
        assert_eq!(
            unshown.failed(ready_us),
            None,
            "a shown picture starts over"
        );
    }
    assert_eq!(unshown.failed(9_000), Some(9_000));
    for _ in 1..UNSHOWN_BEFORE_FALLBACK {
        assert_eq!(unshown.failed(9_500), None, "the next decoder counts anew");
    }
    assert_eq!(unshown.failed(0), Some(1), "never 0");
}

/// The overlay's Render ends where the present call begins: a V-Sync wait or a compositor's
/// layer inside the call is the system's share, not Nightjar's drawing.
#[test]
fn a_frames_drawing_ends_at_the_present_call() {
    assert_eq!(super::frame_shares(1_000, 1_600, 9_900), (600, 8_300));
    assert_eq!(super::frame_shares(1_000, 1_000, 1_000), (0, 0));
    // Clocks that step back count nothing rather than wrap.
    assert_eq!(super::frame_shares(2_000, 1_500, 1_400), (0, 0));
    // Decoded at 200, drawn from 1,000 to 1,600, presented until 9,900: 800 + 8,300 of waiting, so
    // drawing and waiting together are the whole time from decoded to handed over.
    assert_eq!(
        super::display_wait_us(200, 1_000, 1_600, 9_900),
        Some(9_100)
    );
    assert_eq!(super::display_wait_us(1_000, 1_000, 1_600, 1_600), Some(0));
    assert_eq!(super::display_wait_us(0, 1_000, 1_600, 9_900), None);
}

/// `pump`'s crop over a stream: pictures of `coded` size arriving at `t0 + ms`, with `asked`
/// pending since `asked_ms` until a picture confirms it, as `pump` clears it. Returns each
/// picture's visible size and whether it confirmed.
fn stream(
    start: (i32, i32),
    asked: Option<((i32, i32), u64)>,
    pictures: &[((i32, i32), u64)],
) -> Vec<((i32, i32), bool)> {
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    let mut sizes = StreamSizes::new(start);
    let mut pending = asked.map(|(size, ms)| {
        sizes.ask(size);
        (size, at(ms))
    });
    pictures
        .iter()
        .map(|&(coded, ms)| {
            let (visible, confirmed) = sizes.arrive(coded, pending, at(ms));
            if confirmed {
                pending = None;
            }
            (visible, confirmed)
        })
        .collect()
}

#[test]
fn old_pictures_during_a_size_change_keep_their_columns_and_do_not_confirm_it() {
    // An AV1 1920x1080 stream (coded 1920x1082) asked to step its width down to 1904, which AMD
    // codes 1920x1082 as well.
    let shown = stream(
        (1920, 1080),
        Some(((1904, 1080), 0)),
        &[((1920, 1082), 100), ((1920, 1082), 900)],
    );
    assert_eq!(
        shown,
        [((1920, 1080), false); 2],
        "the old size's pictures, before SWITCH_GRACE"
    );
    // After SWITCH_GRACE the PC's new pictures confirm the new size.
    let shown = stream(
        (1920, 1080),
        Some(((1904, 1080), 0)),
        &[((1920, 1082), 100), ((1920, 1082), 1100)],
    );
    assert_eq!(shown, [((1920, 1080), false), ((1904, 1080), true)]);
    // A picture that is exactly an old size stays whole whatever is pending.
    assert_eq!(
        stream(
            (1920, 1080),
            Some(((1904, 1080), 0)),
            &[((1920, 1080), 1100)]
        ),
        [((1920, 1080), false)]
    );
    // Sizes far apart need no grace: 2184x1968 (coded 2240x1968) after 1920x1080.
    let shown = stream(
        (1920, 1080),
        Some(((2184, 1968), 0)),
        &[((1920, 1082), 10), ((2240, 1968), 20)],
    );
    assert_eq!(shown, [((1920, 1080), false), ((2184, 1968), true)]);
}

#[test]
fn pictures_after_a_confirmed_step_down_stay_cropped_to_the_new_size() {
    // 1920x1080 changed to 1904x1080: both coded 1920x1082. Once confirmed, every later
    // picture is the new stream's, cropped to 1904, during and after SWITCH_GRACE.
    let shown = stream(
        (1920, 1080),
        Some(((1904, 1080), 0)),
        &[
            ((1920, 1082), 1100),
            ((1920, 1082), 1200),
            ((1920, 1082), 2500),
            ((1920, 1082), 60_000),
        ],
    );
    assert_eq!(
        shown,
        [
            ((1904, 1080), true),
            ((1904, 1080), false),
            ((1904, 1080), false),
            ((1904, 1080), false)
        ]
    );
}

#[test]
fn a_late_size_applies_the_whole_mode_and_a_confirmation_only_the_rate() {
    let asked = Reconfigure {
        width: 2184,
        height: 1968,
        fps_millihz: 90_000,
    };
    let old = Reconfigure {
        width: 1920,
        height: 1080,
        fps_millihz: 60_000,
    };
    assert_eq!(
        mode_to_apply(true, false, Some(asked), Some(old)),
        Some(ModeApply::Rate(asked))
    );
    assert_eq!(
        mode_to_apply(false, true, None, Some(asked)),
        Some(ModeApply::Whole(asked)),
        "the timeout put the whole mode back"
    );
    assert_eq!(mode_to_apply(false, false, Some(asked), Some(old)), None);
    assert_eq!(mode_to_apply(false, true, None, None), None);
}
#[test]
fn a_size_applied_after_the_timeout_reports_itself_for_its_mode() {
    let t0 = Instant::now();
    let mut sizes = StreamSizes::new((1920, 1080));
    sizes.ask((2184, 1968));
    // The timeout cleared the pending request; the PC switches later.
    assert_eq!(
        sizes.arrive_mode((2240, 1968), None, t0 + Duration::from_secs(6)),
        ((2184, 1968), false, true)
    );
    // A picture of the size the stream already shows is no late apply.
    let (_, _, late) = sizes.arrive_mode((2240, 1968), None, t0 + Duration::from_secs(7));
    assert!(!late);
}
#[test]
fn a_size_the_pc_applies_after_the_timeout_is_still_cropped() {
    // The 5 s timeout cleared the pending 2184x1968 (`pump` drops it); the PC switches later.
    let t0 = Instant::now();
    let mut sizes = StreamSizes::new((1920, 1080));
    sizes.ask((2184, 1968));
    assert_eq!(
        sizes.arrive((2240, 1968), None, t0 + Duration::from_secs(6)),
        ((2184, 1968), false)
    );
    // Another request the PC never answers: the late size stays the stream's.
    sizes.ask((2560, 1440));
    let pending = Some(((2560, 1440), t0 + Duration::from_secs(7)));
    assert_eq!(
        sizes.arrive((2240, 1968), pending, t0 + Duration::from_secs(8)),
        ((2184, 1968), false)
    );
    assert_eq!(
        sizes.arrive((2240, 1968), None, t0 + Duration::from_secs(13)),
        ((2184, 1968), false),
        "after the second timeout"
    );
}

#[test]
fn pictures_of_the_size_before_a_confirmed_change_are_still_cropped() {
    // 2184x1968 confirmed while 1920x1080 pictures (coded 1920x1082) are still queued.
    let shown = stream(
        (1920, 1080),
        Some(((2184, 1968), 0)),
        &[
            ((2240, 1968), 10),
            ((1920, 1082), 20),
            ((2240, 1968), 30),
            ((1920, 1082), 1500),
        ],
    );
    assert_eq!(
        shown,
        [
            ((2184, 1968), true),
            ((1920, 1080), false),
            ((2184, 1968), false),
            ((1920, 1082), false)
        ],
        "the old size expires after SWITCH_GRACE"
    );
}

/// The size a Rubylight PC encodes `asked` at under its Maximum stream resolution `cap`
/// (`capped_encode_size` in rust/core/media-policy/src/display_policy.rs).
fn capped(asked: (i32, i32), cap: (i32, i32)) -> (i32, i32) {
    if asked.0 <= cap.0 && asked.1 <= cap.1 {
        return asked;
    }
    let scale = (f64::from(cap.0) / f64::from(asked.0)).min(f64::from(cap.1) / f64::from(asked.1));
    let fit = |side: i32| (f64::from(side) * scale).round() as i32 & !1;
    (fit(asked.0), fit(asked.1))
}

/// A PC that limits the size it encodes never sends a picture of the size asked for: the app put
/// the size and rate back after five seconds and turned automatic quality off, though the PC had
/// applied both.
#[test]
fn a_size_change_on_a_pc_that_limits_the_size_is_seen() {
    let sizes = [
        (1280, 720),
        (1920, 1080),
        (2560, 1440),
        (3840, 2160),
        (2560, 1600),
        (3440, 1440),
        (5120, 1440),
        (2184, 1968),
        (1968, 2184),
        (1080, 2400),
    ];
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    for cap in [(1280, 720), (1920, 1080), (2560, 1440), (7680, 4320)] {
        for start in sizes {
            for asked in sizes {
                let what = format!("{start:?} to {asked:?} under {cap:?}");
                let (old, new) = (capped(start, cap), capped(asked, cap));
                let mut stream = StreamSizes::new(start);
                assert_eq!(stream.arrive_mode(old, None, at(0)), (old, false, false));
                stream.ask(asked);
                let pending = Some((asked, at(10)));
                if old == new && old == start && asked != start {
                    // The app has seen no limit yet, and a PC that ignored the request sends the
                    // same pictures: this one still counts as not applied.
                    assert!(!stream.shows(asked), "{what}");
                    continue;
                }
                if old == new {
                    // No picture can show the change: the rate has to (`fps_evidence_step`).
                    assert!(stream.shows(asked), "{what}");
                    stream.applied();
                } else {
                    let (_, confirmed, _) = stream.arrive_mode(old, pending, at(20));
                    assert!(!confirmed, "{what}: an old picture");
                    assert!(!stream.shows(asked), "{what}: an old picture");
                    let (visible, confirmed, _) = stream.arrive_mode(new, pending, at(30));
                    assert_eq!((visible, confirmed), (new, true), "{what}");
                }
                assert_eq!(stream.size(), asked, "{what}");
                assert!(stream.shows(asked), "{what}: a change of the rate alone");
                assert_eq!(
                    stream.arrive_mode(new, None, at(40)),
                    (new, false, false),
                    "{what}: the change is reported once"
                );
            }
        }
    }
}

#[test]
fn a_limited_size_that_arrives_after_the_timeout_reports_itself() {
    let t0 = Instant::now();
    let mut sizes = StreamSizes::new((1280, 720));
    sizes.ask((3840, 2160));
    assert_eq!(
        sizes.arrive_mode((1280, 720), None, t0 + Duration::from_secs(6)),
        ((1280, 720), false, false),
        "still the old size"
    );
    assert_eq!(
        sizes.arrive_mode((1920, 1080), None, t0 + Duration::from_secs(7)),
        ((1920, 1080), false, true)
    );
}

/// A PC without a limit still has to send the size asked for: its smaller pictures are the old
/// ones, also where both sizes have one shape, and one of another shape is another stream's.
#[test]
fn pictures_of_another_size_do_not_confirm_a_larger_one() {
    let shown = stream(
        (1920, 1080),
        Some(((3840, 2160), 0)),
        &[
            ((1920, 1080), 10),
            ((1920, 1080), 4900),
            ((1600, 1200), 4950),
        ],
    );
    assert!(shown.iter().all(|&(_, confirmed)| !confirmed), "{shown:?}");
    let mut sizes = StreamSizes::new((1920, 1080));
    sizes.ask((3840, 2160));
    assert!(!sizes.shows((3840, 2160)));
}

#[test]
fn a_size_edited_in_the_menu_but_not_applied_does_not_change_the_crop() {
    // A 2184x1968 stream (coded 2240x1968); the menu's size editor writes `requested_mode`
    // while the user steps to 2200, but only `request_mode` (Apply) asks `StreamSizes`.
    let t0 = Instant::now();
    let mut sizes = StreamSizes::new((2184, 1968));
    assert_eq!(sizes.arrive((2240, 1968), None, t0), ((2184, 1968), false));
    // Applied, the PC's new pictures are cropped to it.
    sizes.ask((2200, 1968));
    assert_eq!(
        sizes.arrive(
            (2240, 1968),
            Some(((2200, 1968), t0)),
            t0 + Duration::from_millis(10)
        ),
        ((2200, 1968), true)
    );
}

/// The header named a packed 4:4:4 stream by the setting asked for: its size is the logical one.
#[test]
fn a_packed_or_pyrowave_setup_gives_the_pictures_size() {
    let packed = session::VideoSetup {
        format: nightjar_core::sdp::VIDEO_FORMAT_H264,
        width: 3840,
        height: 1080,
        fps: 60,
        chroma_packing: 1,
        logical_width: 1920,
        logical_height: 1080,
        color_space: 1,
        color_range: 0,
    };
    assert_eq!(setup_size(&packed), (1920, 1080));
    assert_eq!(
        setup_size(&session::VideoSetup {
            logical_width: 0,
            logical_height: 0,
            chroma_packing: 0,
            width: 2560,
            height: 1440,
            ..packed
        }),
        (2560, 1440)
    );
}

#[test]
fn full_viewport_video_skips_redundant_clear_and_letterboxed_or_warped_keeps_it() {
    use super::flip::skip_window_clear;

    // Exact 4K fit covers the entire viewport -> skip 66 MB RGBA16F clear.
    let full_4k = SDL_FRect {
        x: 0.0,
        y: 0.0,
        w: 3840.0,
        h: 2160.0,
    };
    assert!(skip_window_clear(true, &full_4k, (3840, 2160), true, false));

    // Fill scaling overhanging past viewport edges also covers every pixel.
    let fill_crop = SDL_FRect {
        x: -320.0,
        y: 0.0,
        w: 4480.0,
        h: 2160.0,
    };
    assert!(skip_window_clear(
        true,
        &fill_crop,
        (3840, 2160),
        true,
        false
    ));

    // Letterboxed or pillarboxed picture exposes border pixels -> must clear.
    let letterboxed = SDL_FRect {
        x: 0.0,
        y: 140.0,
        w: 3840.0,
        h: 1880.0,
    };
    assert!(!skip_window_clear(
        true,
        &letterboxed,
        (3840, 2160),
        true,
        false
    ));
    let pillarboxed = SDL_FRect {
        x: 240.0,
        y: 0.0,
        w: 3360.0,
        h: 2160.0,
    };
    assert!(!skip_window_clear(
        true,
        &pillarboxed,
        (3840, 2160),
        true,
        false
    ));

    // Missing opaque video, active Frame Warp, forced resize/display flush, or invalid dimensions -> must clear.
    assert!(!skip_window_clear(
        false,
        &full_4k,
        (3840, 2160),
        true,
        false
    ));
    assert!(!skip_window_clear(
        true,
        &full_4k,
        (3840, 2160),
        false,
        false
    ));
    assert!(!skip_window_clear(true, &full_4k, (3840, 2160), true, true));
    assert!(!skip_window_clear(true, &full_4k, (0, 2160), true, false));
    assert!(!skip_window_clear(
        true,
        &SDL_FRect {
            x: f32::NAN,
            ..full_4k
        },
        (3840, 2160),
        true,
        false
    ));
}

#[test]
fn linux_opengl_skips_clear_only_for_opaque_full_viewport_sdr_video() {
    use super::flip::{skip_window_clear_opengl, skip_window_clear_opengl_conditions};

    let full_4k = SDL_FRect {
        x: 0.0,
        y: 0.0,
        w: 3840.0,
        h: 2160.0,
    };
    let output = (3840, 2160);
    let skip = |renderer_opengl,
                kms,
                pq_output,
                hdr,
                read_back,
                has_video,
                dst: SDL_FRect,
                warp_identity,
                output_changed| {
        skip_window_clear_opengl(renderer_opengl, || {
            skip_window_clear_opengl_conditions(
                kms,
                pq_output,
                hdr,
                read_back,
                has_video,
                &dst,
                output,
                warp_identity,
                output_changed,
            )
        })
    };

    // Confirmed SDL OpenGL renderer, SDR, opaque full-viewport video: skip the clear.
    assert!(skip(
        true, false, false, false, false, true, full_4k, true, false
    ));
    let fill_crop = SDL_FRect {
        x: -320.0,
        y: 0.0,
        w: 4480.0,
        h: 2160.0,
    };
    assert!(skip(
        true, false, false, false, false, true, fill_crop, true, false
    ));

    // SDL GPU/Vulkan, Metal, KMS (video planes or kmsdrm) keep clearing: not stock OpenGL.
    assert!(!skip(
        false, false, false, false, false, true, full_4k, true, false
    ));
    assert!(!skip(
        true, true, false, false, false, true, full_4k, true, false
    ));

    // PQ / video-only settle, HDR and screenshot read-back frames keep clearing.
    assert!(!skip(
        true, false, true, false, false, true, full_4k, true, false
    ));
    assert!(!skip(
        true, false, false, true, false, true, full_4k, true, false
    ));
    assert!(!skip(
        true, false, false, false, true, true, full_4k, true, false
    ));

    // Letterbox/pillarbox, missing video, Frame Warp, resize/output change or invalid dimensions keep clearing.
    let letterboxed = SDL_FRect {
        x: 0.0,
        y: 140.0,
        w: 3840.0,
        h: 1880.0,
    };
    let pillarboxed = SDL_FRect {
        x: 240.0,
        y: 0.0,
        w: 3360.0,
        h: 2160.0,
    };
    assert!(!skip(
        true,
        false,
        false,
        false,
        false,
        true,
        letterboxed,
        true,
        false
    ));
    assert!(!skip(
        true,
        false,
        false,
        false,
        false,
        true,
        pillarboxed,
        true,
        false
    ));
    assert!(!skip(
        true, false, false, false, false, false, full_4k, true, false
    ));
    assert!(!skip(
        true, false, false, false, false, true, full_4k, false, false
    ));
    assert!(!skip(
        true, false, false, false, false, true, full_4k, true, true
    ));
    assert!(!skip(
        true,
        false,
        false,
        false,
        false,
        true,
        SDL_FRect {
            x: f32::NAN,
            ..full_4k
        },
        true,
        false
    ));
}

#[test]
fn non_opengl_renderers_skip_the_linux_clear_skip_checks() {
    use super::flip::skip_window_clear_opengl;

    let mut checked = false;
    assert!(!skip_window_clear_opengl(false, || {
        checked = true;
        true
    }));
    assert!(
        !checked,
        "non-OpenGL renderers must not evaluate the remaining clear-skip conditions"
    );
    assert!(skip_window_clear_opengl(true, || true));
}

#[test]
fn desktop_phase_lock_requires_host_support_client_setting_and_vsync_mode() {
    use super::phase_lock_active;
    use crate::stream::present::PacingMode;

    assert!(phase_lock_active(true, true, PacingMode::Vsync));
    assert!(!phase_lock_active(true, false, PacingMode::Vsync));
    assert!(!phase_lock_active(false, true, PacingMode::Vsync));
    assert!(!phase_lock_active(true, true, PacingMode::HostTimes));
    assert!(!phase_lock_active(true, true, PacingMode::Immediate));
}

/// What the presents' turns ask beside the pacing (`Pacer::may_take_turns`). A frame loop cannot run
/// here, so this reads the code, as other tests of the loop do.
#[test]
fn presents_take_turns_only_on_a_desktop_that_answers_for_them() {
    let pacing = include_str!("pacing.rs").replace("\r\n", "\n");
    let turns = &pacing[pacing.find("fn sync_turns(").expect("sync_turns")..];
    let turns = &turns[..turns.find(";\n        if self.turns").expect("its end")];
    for asked in [
        "= self.on_wayland\n",
        "&& self.glass.answers()\n",
        "&& self.split.is_none()\n",
        "&& (self.pacer).may_take_turns(self.glass.turn.as_fast_as(refresh_us))\n",
        "&& !self.frame_gen_takes_refreshes()\n",
        "&& !self.kms_engaged()\n",
        "&& !crate::sdl::tears(renderer)\n",
        "&& self.active_display().reported_refresh_hz().is_some()\n",
        "&& self.glass.turn.at_a_time().is_some()\n",
        "GLASS_TURN_ENV)",
    ] {
        assert!(turns.contains(asked), "{asked}");
    }
    // Asked before a picture is taken, and what is left out then is told to it.
    let present = include_str!("../render.rs").replace("\r\n", "\n");
    let at = |what: &str| present.find(what).unwrap_or_else(|| panic!("{what}"));
    let (asks, waits) = (
        at("self.sync_turns(renderer);"),
        at("if self.glass_turn_us(now).is_some() {\n                return false;"),
    );
    let takes = at("self.pacer.take_due_for_kms(");
    let tells = at(
        "if dropped > 0 && self.turns && self.pacer.bridges_gaps() {\n            self.glass.left_out(now);",
    );
    assert!(asks < waits && waits < takes && takes < tells);
}

#[derive(Debug, PartialEq)]
enum Step {
    Lent(direct_motion::Rules),
    Delay(u64),
    Back,
}

/// What a wait of `ns` does with `rules` when lending them takes `lending`.
fn lent_steps(ns: u64, rules: direct_motion::Rules, lending: Duration) -> Vec<Step> {
    let steps = std::cell::RefCell::new(Vec::new());
    delay_lent(
        ns,
        || rules,
        |rules| {
            if rules.is_some() {
                std::thread::sleep(lending);
            }
            (steps.borrow_mut()).push(rules.map_or(Step::Back, Step::Lent));
        },
        |ns| steps.borrow_mut().push(Step::Delay(ns)),
    );
    steps.into_inner()
}

/// What the filter may send in a captured stream without a menu.
fn playing() -> direct_motion::Rules {
    direct_motion::Rules {
        keys: Some(direct_motion::KeyRules {
            system_keys: true,
            right_alt_as_meta: false,
            swap_macos_modifiers: false,
            command_as_ctrl: false,
        }),
        clicks: Some(direct_motion::ClickRules {
            nav_buttons: true,
            shift_wheel_vertical: false,
            scroll_speed: 100,
            pointer: None,
        }),
        pads: true,
        pads_local_actions: true,
        stick_points: true,
        right_drag: true,
    }
}

/// The last wait before a picture (up to 1.5 ms) lends all that `direct_rules` allows but the
/// controllers, for its own time only.
#[test]
fn the_last_wait_before_a_picture_lends_the_input_and_takes_it_back() {
    for ns in [LENDS_FROM_NS, 700_000, 1_400_000, 1_500_000] {
        let steps = lent_steps(ns, playing(), Duration::ZERO);
        let lent = direct_motion::Rules {
            pads: false,
            ..playing()
        };
        assert_eq!(steps.first(), Some(&Step::Lent(lent)), "{ns}");
        assert_eq!(steps.last(), Some(&Step::Back), "{ns}");
        // A busy machine may take the whole of a short wait to get here.
        match &steps[1..steps.len() - 1] {
            [] => {}
            [Step::Delay(left)] => assert!((1..=ns).contains(left), "{left} of {ns}"),
            other => panic!("{ns}: {other:?}"),
        }
    }
}

/// The picture is due when it was: lending that takes a part of the wait shortens the rest, and
/// lending that takes all of it leaves none.
#[test]
fn the_time_lending_takes_comes_off_the_wait() {
    let steps = lent_steps(60_000_000_000, playing(), Duration::from_millis(20));
    let [Step::Lent(_), Step::Delay(left), Step::Back] = steps[..] else {
        panic!("{steps:?}");
    };
    assert!(left <= 59_980_000_000, "{left}");
    let steps = lent_steps(1_400_000, playing(), Duration::from_millis(3));
    assert!(
        matches!(steps[..], [Step::Lent(_), Step::Back]),
        "{steps:?}"
    );
}

/// A wait of next to nothing is a plain one, whose rules nobody asks for, and so is any wait while
/// the menu has the keys or the capture is gone.
#[test]
fn a_tiny_wait_and_one_without_keys_to_lend_are_plain() {
    for ns in [0, 1, 1_000, LENDS_FROM_NS - 1] {
        let waited = std::cell::Cell::new(None);
        delay_lent(
            ns,
            || panic!("asked for the rules of {ns} ns"),
            |_| panic!("lent for {ns} ns"),
            |ns| waited.set(Some(ns)),
        );
        assert_eq!(waited.get(), Some(ns));
    }
    let menu = direct_motion::Rules {
        keys: None,
        clicks: None,
        ..playing()
    };
    // Nothing here waits for `ns`, so it is long: a short one is over when Windows wakes a sleep of
    // 400 us after a whole timer tick.
    let ns = 60_000_000_000;
    let steps = lent_steps(ns, menu, Duration::ZERO);
    assert!(
        matches!(steps.as_slice(), [Step::Delay(left)] if *left > 0 && *left <= ns),
        "expected plain delay for remaining time without lending: {steps:?}"
    );
    let waited = std::cell::Cell::new(None);
    delay_lent(
        ns,
        || {
            std::thread::sleep(Duration::from_micros(400));
            menu
        },
        |_| panic!("lent without keys"),
        |left| waited.set(Some(left)),
    );
    assert!(
        matches!(waited.get(), Some(left) if left <= ns - 400_000),
        "expected rule setup time deducted on no-keys fallback: {:?}",
        waited.get()
    );
}
