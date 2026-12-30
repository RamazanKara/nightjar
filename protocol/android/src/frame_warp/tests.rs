use super::*;
use nightjar_core::frame_warp_v2::{DEFAULT_ROW, FrameWarpV2Meta, Status as V2Status};

#[test]
fn the_ring_finds_frames_by_their_exact_time_and_forgets_old_ones() {
    let mut ring = FrameRing::new();
    assert_eq!(
        ring.find(0),
        None,
        "an empty ring knows no time, not even zero"
    );
    for frame in 0..FRAME_RING as u32 + 10 {
        ring.note(1_000 + i64::from(frame) * 8_333, frame + 100);
    }
    let newest = FRAME_RING as u32 + 9;
    assert_eq!(
        ring.find(1_000 + i64::from(newest) * 8_333),
        Some(newest + 100)
    );
    assert_eq!(
        ring.find(1_000 + 10 * 8_333),
        Some(110),
        "the oldest still kept"
    );
    assert_eq!(ring.find(1_000 + 9 * 8_333), None, "pushed out");
    assert_eq!(
        ring.find(1_000 + 10 * 8_333 + 1),
        None,
        "only an exact time counts"
    );
    ring.clear();
    assert_eq!(ring.find(1_000 + i64::from(newest) * 8_333), None);
}

#[test]
fn a_repeated_time_finds_the_newest_frame() {
    let mut ring = FrameRing::new();
    ring.note(5_000, 1);
    ring.note(6_000, 2);
    ring.note(5_000, 3);
    assert_eq!(ring.find(5_000), Some(3));
    assert_eq!(ring.find(6_000), Some(2));
}

#[test]
fn masks_pack_one_byte_per_cell_rows_from_the_top() {
    let mut mask = Mask::new(7, 40, 3);
    mask.set(0, 0, true);
    mask.set(31, 0, true);
    mask.set(32, 0, true);
    mask.set(39, 2, true);
    mask.set(5, 1, true);
    let mut out = vec![9u8; 40 * 3];
    assert!(pack_r8(&mask, &mut out));
    for y in 0..3u16 {
        for x in 0..40u16 {
            let expected = if mask.get(x, y) { CELL_SET } else { CELL_CLEAR };
            assert_eq!(
                out[usize::from(y) * 40 + usize::from(x)],
                expected,
                "cell {x},{y}"
            );
        }
    }
    assert_eq!(out.iter().filter(|&&c| c == CELL_SET).count(), 5);
    assert!(!pack_r8(&mask, &mut [0u8; 40 * 3 - 1]), "too small");
    let mut larger = vec![7u8; 40 * 3 + 2];
    assert!(pack_r8(&mask, &mut larger));
    assert_eq!(&larger[120..], &[7, 7], "nothing past the cells is written");
}

#[test]
fn warps_encode_their_mask_and_inactive_draws_as_is() {
    let inactive = Warp {
        pixels: [3.0, 4.0],
        uv: [0.1, 0.2],
        lens: [0.05, -0.02, 1.001, 1.004],
        active: false,
        armed: false,
        mask_generation: Some(3),
        v2: [0.35, 2.0, 0.75, 33.0],
    };
    assert_eq!(
        WARP_STILL,
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0],
        "no shift, a flat picture, no row"
    );
    assert_eq!(encode_warp(&inactive), (WARP_INACTIVE, WARP_STILL));
    let armed_still = Warp {
        armed: true,
        ..inactive
    };
    assert_eq!(
        encode_warp(&armed_still),
        (WARP_NO_MASK, WARP_STILL),
        "locked at rest keeps Android inter-frame reprojection armed with an identity draw"
    );
    let active = Warp {
        active: true,
        mask_generation: None,
        ..inactive
    };
    assert_eq!(
        encode_warp(&active),
        (
            WARP_NO_MASK,
            [
                0.1, 0.2, 3.0, 4.0, 0.05, -0.02, 1.001, 1.004, 0.35, 2.0, 0.75, 33.0
            ]
        ),
        "the shift, then the lens terms, then the shader row as the core gives it"
    );
    let flat = Warp {
        lens: FLAT,
        ..active
    };
    assert_eq!(
        encode_warp(&flat).1,
        [
            0.1, 0.2, 3.0, 4.0, 0.0, 0.0, 1.0, 1.0, 0.35, 2.0, 0.75, 33.0
        ]
    );
    // A warp before the host's first meta carries the core's default fill and probe.
    let first = Warp {
        active: true,
        ..Warp::default()
    };
    assert_eq!(encode_warp(&first).1[8..], DEFAULT_ROW);
    let masked = Warp {
        mask_generation: Some(65535),
        ..active
    };
    assert_eq!(encode_warp(&masked).0, 65535);
}

#[test]
fn mask_updates_follow_the_generation_the_renderer_holds() {
    assert_eq!(mask_update(None, -1), MaskUpdate::Unchanged);
    assert_eq!(
        mask_update(None, 4),
        MaskUpdate::Cleared,
        "the stream ended"
    );
    let warp = FrameWarp::new(Some(CONTROLLER), MASK_MAX_WIDTH);
    assert_eq!(mask_update(Some(&warp), -1), MaskUpdate::Unchanged);
    let mut mask = Mask::new(4, 8, 2);
    mask.set(1, 1, true);
    warp.on_mask(mask.clone());
    assert_eq!(
        mask_update(Some(&warp), -1),
        MaskUpdate::New(Arc::new(mask.clone()))
    );
    assert_eq!(mask_update(Some(&warp), 4), MaskUpdate::Unchanged);
    assert_eq!(mask_update(Some(&warp), 3), MaskUpdate::New(Arc::new(mask)));
    warp.on_mask(Mask::new(5, 8, 2));
    assert_eq!(
        mask_update(Some(&warp), 4),
        MaskUpdate::Cleared,
        "a clear mask clears"
    );
    assert_eq!(mask_update(Some(&warp), -1), MaskUpdate::Unchanged);
}

fn model(mouse: bool, stick: bool) -> Model {
    Model {
        generation: 2,
        mouse_locked: mouse,
        stick_locked: stick,
        picture_width: 1920,
        picture_height: 1080,
        mouse_gain: [0.94, -0.9],
        stick_gain: [850.0, 900.0],
        lag_us: 38_400,
        confidence: 0.92,
        ..Model::default()
    }
}

#[test]
fn status_numbers_say_what_the_overlay_shows() {
    let mut n = [9.0; STATUS_NUMBERS];
    assert_eq!(status_numbers(false, true, false, None, &mut n), STATUS_OFF);
    assert_eq!(n, NO_NUMBERS);
    assert_eq!(
        NO_NUMBERS,
        [0.0, 0.0, 0.0, 0.0, -1.0, 0.0],
        "no confidence yet"
    );
    assert_eq!(
        status_numbers(true, false, false, None, &mut n),
        STATUS_NOT_OFFERED
    );
    assert_eq!(
        status_numbers(true, true, false, None, &mut n),
        STATUS_LEARNING
    );
    assert_eq!(n, NO_NUMBERS, "before the stream's Frame Warp runs");
    let mut status = Status {
        pixels: [12.0, 5.0],
        peak: 41.0,
        ..Status::default()
    };
    assert_eq!(
        status_numbers(true, true, false, Some(&status), &mut n),
        STATUS_LEARNING,
        "no model yet"
    );
    status.model = Some(model(false, false));
    assert_eq!(
        status_numbers(true, true, false, Some(&status), &mut n),
        STATUS_LEARNING,
        "unlocked"
    );
    status.model = Some(model(true, true));
    assert_eq!(
        status_numbers(true, true, false, Some(&status), &mut n),
        STATUS_MOUSE
    );
    assert_eq!(n, [0.94, 38.4, 13.0, 41.0, -1.0, 0.0], "no meta yet");
    status.model = Some(model(false, true));
    assert_eq!(
        status_numbers(true, true, false, Some(&status), &mut n),
        STATUS_STICK
    );
    assert_eq!(n, [900.0, 38.4, 13.0, 41.0, -1.0, 0.0]);
    status.peak = 1.0;
    status_numbers(true, true, false, Some(&status), &mut n);
    assert_eq!(
        n[3], 13.0,
        "the peak is never below the shift shown with it"
    );
    assert_eq!(
        status_numbers(true, true, true, Some(&status), &mut n),
        STATUS_DECLINED
    );
    assert_eq!(n, NO_NUMBERS);
    assert_eq!(
        status_numbers(true, false, true, Some(&status), &mut n),
        STATUS_NOT_OFFERED,
        "not offered says more than declined"
    );
}

#[test]
fn status_numbers_carry_the_confidence_and_the_gyro_lock() {
    let mut n = [9.0; STATUS_NUMBERS];
    let locked = FrameWarpV2Meta {
        flags: meta_flags::GYRO_LOCKED,
        ..FrameWarpV2Meta::default()
    };
    let mut status = Status {
        pixels: [3.0, 4.0],
        model: Some(model(true, false)),
        v2: V2Status {
            confidence: 0.5,
            meta: Some(locked),
            gyro_packets: 9,
        },
        ..Status::default()
    };
    assert_eq!(
        status_numbers(true, true, false, Some(&status), &mut n),
        STATUS_MOUSE
    );
    assert_eq!(n, [0.94, 38.4, 5.0, 5.0, 0.5, 1.0]);
    // Learning shows them too, as the gyro alone may hold the shift.
    status.model = Some(model(false, false));
    assert_eq!(
        status_numbers(true, true, false, Some(&status), &mut n),
        STATUS_LEARNING
    );
    assert_eq!(n, [0.0, 0.0, 0.0, 0.0, 0.5, 1.0]);
    let unlocked = FrameWarpV2Meta {
        flags: meta_flags::HUD_SOFT_EDGE,
        ..locked
    };
    status.v2 = V2Status {
        confidence: 1.5,
        meta: Some(unlocked),
        gyro_packets: 9,
    };
    status_numbers(true, true, false, Some(&status), &mut n);
    assert_eq!(n[4..], [1.0, 0.0], "held to 0..1, the gyro unlocked");
    status.v2 = V2Status {
        confidence: 0.75,
        meta: None,
        gyro_packets: 9,
    };
    status_numbers(true, true, false, Some(&status), &mut n);
    assert_eq!(
        n[4..],
        [-1.0, 0.0],
        "the envelope before the host's first meta is no confidence"
    );
    assert_eq!(
        status_numbers(true, true, true, Some(&status), &mut n),
        STATUS_DECLINED
    );
    assert_eq!(n, NO_NUMBERS);
}

#[test]
fn model_lines_name_the_lock_and_numbers() {
    let line = model_line(&model(true, false));
    assert!(
        line.contains("model 2 mouse locked for 1920x1080"),
        "{line}"
    );
    assert!(line.contains("0.940/-0.900 px/count"), "{line}");
    assert!(line.contains("lag 38.4 ms"), "{line}");
    assert!(line.ends_with(", no lens"), "{line}");
    let lens = model_line(&Model {
        focal: 960.0,
        ..model(true, false)
    });
    assert!(lens.ends_with(", a 90 degree lens"), "{lens}");
    assert!(model_line(&model(false, false)).contains("unlocked"));
}

#[test]
fn panel_changes_reach_both_native_draw_and_peek_and_reset_on_stop() {
    use nightjar_core::frame_warp::{Tag, Tags};
    let _serial = crate::engine::tests_serial();
    let warp = FrameWarp::new(Some(CONTROLLER), MASK_MAX_WIDTH);
    begin(Some(warp.clone()));
    warp.on_model(Model {
        max_offset: [400.0, 200.0],
        stick_exponent: 1.0,
        ..model(false, true)
    });
    warp.note_controller(0, (32767, 0));
    warp.on_tags(&Tags {
        model_generation: 2,
        tags: vec![Tag {
            frame: 7,
            controller_seq: 1,
            controller_held_us: 0,
            ..Tag::default()
        }],
    });
    let now = Instant::now();
    warp.warp_at(7, now);
    warp.warp_at(7, now + Duration::from_millis(200));
    set_display(120.0, 0);
    let peek = peek_for(Some(7)).1;
    assert!(peek[10] < 0.0);
    assert_eq!(warp_for(Some(7)).1[10], peek[10]);
    set_display(90.0, 1);
    let turned = warp_for(Some(7)).1;
    assert!(turned[6] < 1.0);
    assert_eq!(turned[10], 0.0);
    set_display(60.0, -1);
    assert_eq!(warp_for(Some(7)).1[6..8], [1.0, 1.0]);
    end();
    assert_eq!(read_current().scanout.rotation, None);
    assert_eq!(read_current().scanout.lead, Duration::ZERO);
}

#[test]
fn peeking_is_not_drawing() {
    let _serial = crate::engine::tests_serial();
    let warp = FrameWarp::new(Some(CONTROLLER), MASK_MAX_WIDTH);
    begin(Some(warp.clone()));
    warp.on_model(model(true, false));
    for _ in 0..5 {
        assert_eq!(
            peek_for(Some(7)),
            warp_for(Some(7)),
            "the same shift either way"
        );
    }
    let drawn = warp.status();
    for _ in 0..50 {
        peek_for(Some(7));
        peek_for(None);
    }
    let peeked = warp.status();
    assert_eq!(
        (peeked.warped, peeked.extrapolated, peeked.untagged),
        (drawn.warped, drawn.extrapolated, drawn.untagged),
        "only drawn pictures count"
    );
    assert_eq!(peek_for(None), (WARP_INACTIVE, WARP_STILL));
    end();
    assert_eq!(
        peek_for(Some(7)),
        (WARP_INACTIVE, WARP_STILL),
        "no stream, nothing to shift"
    );
}

#[test]
fn the_c_table_draws_as_is_without_a_stream() {
    // Serialised with the engine's tests: this reads the stream's state.
    let _serial = crate::engine::tests_serial();
    end();
    assert_eq!((API.frame_for_pts)(5), -1);
    // One float more than the table writes: nothing past WARP_FLOATS is touched.
    let mut out = [7.0f32; WARP_FLOATS + 1];
    assert_eq!(unsafe { (API.warp)(3, out.as_mut_ptr()) }, WARP_INACTIVE);
    assert_eq!(out[..WARP_FLOATS], WARP_STILL);
    assert_eq!(out[WARP_FLOATS], 7.0);
    assert_eq!(
        unsafe { (API.warp)(-1, std::ptr::null_mut()) },
        WARP_INACTIVE
    );
    let mut peeked = [7.0f32; WARP_FLOATS + 1];
    assert_eq!(unsafe { (API.peek)(3, peeked.as_mut_ptr()) }, WARP_INACTIVE);
    assert_eq!(peeked[..WARP_FLOATS], WARP_STILL);
    assert_eq!(peeked[WARP_FLOATS], 7.0);
    assert_eq!(
        unsafe { (API.peek)(-1, std::ptr::null_mut()) },
        WARP_INACTIVE
    );
    let (mut w, mut h) = (0u32, 0u32);
    assert_eq!(
        unsafe { (API.mask)(-1, &mut w, &mut h, std::ptr::null_mut(), 0) },
        MASK_UNCHANGED
    );
    assert_eq!(
        unsafe { (API.mask)(2, &mut w, &mut h, std::ptr::null_mut(), 0) },
        MASK_CLEARED
    );
    assert_eq!((API.input_seq)(), 0);
    assert_eq!((API.stick_deflected)(), 0);
    assert_eq!(input_state(), 0);
    assert_eq!(API.version, API_VERSION);
    assert_ne!(api_address(), 0);
}

#[test]
fn the_input_state_packs_the_count_below_the_stick() {
    assert_eq!(pack_input_state(0, false), 0);
    assert_eq!(pack_input_state(7, false), 7);
    assert_eq!(
        pack_input_state(u32::MAX, false),
        0xFFFF_FFFF,
        "the count stays positive"
    );
    assert_eq!(pack_input_state(7, true), INPUT_STICK_DEFLECTED | 7);
    assert_eq!(
        pack_input_state(u32::MAX, true) as u32,
        u32::MAX,
        "Java reads the count as the low int"
    );
}

#[test]
fn the_c_table_counts_the_input_noted() {
    let _serial = crate::engine::tests_serial();
    let warp = FrameWarp::new(Some(CONTROLLER), MASK_MAX_WIDTH);
    begin(Some(warp.clone()));
    let before = (API.input_seq)();
    warp.note_mouse(4, -2);
    let after = (API.input_seq)();
    assert_ne!(after, before, "a mouse move is new input");
    assert_eq!(input_state() as u32, after);
    assert_eq!((API.stick_deflected)(), i32::from(warp.stick_deflected()));
    end();
    assert_eq!((API.input_seq)(), 0, "no stream, nothing counted");
}

#[test]
fn the_c_table_reads_the_streams_frames_and_mask() {
    let _serial = crate::engine::tests_serial();
    let warp = FrameWarp::new(Some(CONTROLLER), MASK_MAX_WIDTH);
    begin(Some(warp.clone()));
    note_frame(16_000, 41);
    assert_eq!((API.frame_for_pts)(16_000), 41);
    assert_eq!((API.frame_for_pts)(16_001), -1);
    let mut out = [7.0f32; WARP_FLOATS];
    assert_eq!(
        unsafe { (API.warp)(41, out.as_mut_ptr()) },
        WARP_INACTIVE,
        "no model yet"
    );
    assert_eq!(out, WARP_STILL);
    let mut peeked = [7.0f32; WARP_FLOATS];
    assert_eq!(
        unsafe { (API.peek)(41, peeked.as_mut_ptr()) },
        WARP_INACTIVE,
        "peek agrees with warp"
    );
    assert_eq!(peeked, WARP_STILL);

    let mut mask = Mask::new(9, 3, 2);
    mask.set(2, 1, true);
    warp.on_mask(mask);
    let (mut w, mut h) = (0u32, 0u32);
    assert_eq!(
        unsafe { (API.mask)(-1, &mut w, &mut h, std::ptr::null_mut(), 0) },
        MASK_TOO_SMALL
    );
    assert_eq!((w, h), (3, 2));
    let mut cells = [1u8; 6];
    assert_eq!(
        unsafe { (API.mask)(-1, &mut w, &mut h, cells.as_mut_ptr(), cells.len()) },
        9
    );
    assert_eq!(cells, [0, 0, 0, 0, 0, CELL_SET]);
    assert_eq!(
        unsafe { (API.mask)(9, &mut w, &mut h, cells.as_mut_ptr(), cells.len()) },
        MASK_UNCHANGED
    );

    decline();
    assert!(declined());
    decline();
    assert!(declined(), "declining twice is declining");
    end();
    assert!(!declined(), "each stream decides again");
    assert_eq!(
        (API.frame_for_pts)(16_000),
        -1,
        "a new stream starts its frames over"
    );
    assert_eq!(
        unsafe { (API.mask)(9, &mut w, &mut h, cells.as_mut_ptr(), cells.len()) },
        MASK_CLEARED
    );
}

#[test]
fn pack_r8_matches_bit_reference_across_word_and_tail_widths() {
    for (width, height) in [
        (0u16, 0u16),
        (1, 1),
        (13, 3),
        (32, 4),
        (33, 5),
        (99, 7),
        (128, 3),
    ] {
        let stride = Mask::stride(width);
        let mut words = Vec::with_capacity(stride * usize::from(height));
        for idx in 0..stride * usize::from(height) {
            words.push(match idx % 5 {
                0 => 0,
                1 => u32::MAX,
                2 => 0xA55A_0FF0,
                3 => 0x0123_4567,
                _ => 0x89AB_CDEF,
            });
        }
        let mask = Mask {
            generation: 7,
            width,
            height,
            words,
        };
        let cells = usize::from(width) * usize::from(height);
        let mut actual = vec![0x55u8; cells];
        assert!(pack_r8(&mask, &mut actual));

        let mut expected = vec![0u8; cells];
        for y in 0..usize::from(height) {
            let row_words = &mask.words[y * stride..(y + 1) * stride];
            for x in 0..usize::from(width) {
                let set = (row_words[x / 32] >> (x % 32)) & 1 != 0;
                expected[y * usize::from(width) + x] = if set { CELL_SET } else { CELL_CLEAR };
            }
        }
        assert_eq!(actual, expected, "mismatch for {width}x{height}");
    }
}

#[test]
fn the_c_table_reports_leads_only_where_frame_warp_moves_the_camera() {
    let _serial = crate::engine::tests_serial();
    end();
    assert_eq!((API.leads)(), 0, "no stream, no leads");

    // Smooth over lost frames alone: armed for redraws, but never less-camera.
    let cover = FrameWarp::asking(None, MASK_MAX_WIDTH, false, true);
    begin(Some(cover.clone()));
    cover.on_model(model(true, false));
    let drawn = cover.warp_at(1, Instant::now() + Duration::from_secs(10));
    assert_eq!(encode_warp(&drawn).0, WARP_NO_MASK, "redraws stay armed");
    assert_eq!((API.leads)(), 0, "cover alone never leads");

    // Learning does not lead; stick or mouse lock does.
    let warp = FrameWarp::asking(Some(0), MASK_MAX_WIDTH, true, false);
    begin(Some(warp.clone()));
    warp.request(true);
    warp.on_model(model(false, false));
    assert_eq!((API.leads)(), 0, "learning");
    warp.on_model(model(true, false));
    assert_eq!((API.leads)(), 1, "mouse lock");

    let both = FrameWarp::asking(None, MASK_MAX_WIDTH, true, true);
    begin(Some(both.clone()));
    let code = warp_for(Some(1)).0;
    assert_eq!(code, WARP_NO_MASK);
    assert_eq!(gles_draw_result(code) >> 32, 0, "armed but learning");
    both.on_model(model(true, false));
    let locked = gles_draw_result(warp_for(Some(2)).0);
    assert_eq!(locked as i32, WARP_NO_MASK);
    assert_eq!(locked >> 32, 1, "locked with cover");
    assert_eq!(gles_draw_result(WARP_INACTIVE) >> 32, 0);

    // Gyro-only lock leads once a model is present.
    let gyro = FrameWarp::asking(Some(0), MASK_MAX_WIDTH, true, false);
    begin(Some(gyro.clone()));
    gyro.request(true);
    gyro.on_meta(FrameWarpV2Meta {
        flags: meta_flags::GYRO_LOCKED,
        frame: 1,
        ..FrameWarpV2Meta::default()
    });
    assert_eq!((API.leads)(), 0, "no model to shift");
    gyro.on_model(model(false, false));
    assert_eq!((API.leads)(), 1, "gyro lock");

    // Losing the lock keeps the rule through the fade, then drops it at zero.
    let base = Instant::now() + Duration::from_secs(10);
    gyro.warp_at(2, base);
    gyro.warp_at(2, base + Duration::from_millis(200));
    gyro.on_meta(FrameWarpV2Meta {
        flags: 0,
        frame: 3,
        ..FrameWarpV2Meta::default()
    });
    gyro.warp_at(2, base + Duration::from_millis(300));
    assert_eq!((API.leads)(), 1, "still fading, still leads");
    gyro.warp_at(2, base + Duration::from_millis(400));
    assert_eq!((API.leads)(), 0, "fade over, no longer leads");
    end();
    assert_eq!((API.leads)(), 0);
}
