//! Video texture, colour space, HDR/HLG, VideoOnly, plane pass, scaling, and padding tests.

use super::super::*;
use super::{decoded, frame, holding};
// Quitting SDL video destroys every renderer, including those made on a surface without a window.
use crate::sdl::TEST_LOCK;

#[test]
fn a_packed_picture_on_the_other_path_than_the_made_reconstruction_rebuilds_it() {
    assert!(!packed_path_changed(false, true, false), "nothing made yet");
    assert!(
        !packed_path_changed(true, true, true),
        "planes for a Vulkan picture"
    );
    assert!(
        !packed_path_changed(true, false, false),
        "memory for a picture in memory"
    );
    assert!(
        packed_path_changed(true, false, true),
        "the map failed: memory now"
    );
    assert!(
        packed_path_changed(true, true, false),
        "a new decoder maps: planes now"
    );
}

const VIDEO_ALONE: VideoOnlyFrame = VideoOnlyFrame {
    pq_output: true,
    planes_direct: true,
    nothing_else: true,
    read_back: false,
};

#[test]
fn a_frame_is_video_only_when_it_draws_only_the_planes_on_a_pq_output_unless_the_environment_says_0()
 {
    let mut video_only = VideoOnly::of(None);
    assert_eq!(video_only.wanted(VIDEO_ALONE, 0), (true, None));
    for frame in [
        VideoOnlyFrame {
            pq_output: false,
            ..VIDEO_ALONE
        },
        VideoOnlyFrame {
            planes_direct: false,
            ..VIDEO_ALONE
        },
        VideoOnlyFrame {
            nothing_else: false,
            ..VIDEO_ALONE
        },
        VideoOnlyFrame {
            read_back: true,
            ..VIDEO_ALONE
        },
    ] {
        assert_eq!(video_only.wanted(frame, 0), (false, None), "{frame:?}");
    }
    assert!(
        VideoOnly::of(Some(std::ffi::OsStr::new("1")))
            .wanted(VIDEO_ALONE, 0)
            .0
    );
    let mut off = VideoOnly::of(Some(std::ffi::OsStr::new("0")));
    assert_eq!(
        off.wanted(
            VideoOnlyFrame {
                pq_output: false,
                ..VIDEO_ALONE
            },
            0
        ),
        (false, None),
        "nothing to say off PQ"
    );
    let (wanted, line) = off.wanted(VIDEO_ALONE, 0);
    assert!(
        !wanted && line.is_some_and(|line| line.contains(VIDEO_ONLY_ENVIRONMENT)),
        "said once"
    );
    assert_eq!(off.wanted(VIDEO_ALONE, 0), (false, None));
}

#[test]
fn what_sdl_settled_is_said_once() {
    let mut video_only = VideoOnly::of(None);
    assert!(
        video_only
            .settled(true)
            .is_some_and(|line| line.contains("straight"))
    );
    assert_eq!(video_only.settled(true), None);
    assert_eq!(video_only.settled(false), None);
    assert!(
        VideoOnly::of(None)
            .settled(false)
            .is_some_and(|line| line.contains("did not"))
    );
}

#[test]
fn dropped_draws_hold_video_only_frames_off_longer_each_time_then_for_the_stream() {
    let mut video_only = VideoOnly::of(None);
    assert_eq!(video_only.presented(0, 0), None);
    assert!(
        video_only
            .presented(3, 1_000)
            .is_some_and(|line| line.contains("dropped 3") && line.contains("for 2 s"))
    );
    assert!(!video_only.wanted(VIDEO_ALONE, 2_000_999).0, "held for 2 s");
    assert!(video_only.wanted(VIDEO_ALONE, 2_001_000).0);
    assert_eq!(
        video_only.presented(3, 2_001_000),
        None,
        "the count did not grow"
    );
    assert!(
        video_only
            .presented(4, 3_000_000)
            .is_some_and(|line| line.contains("dropped 1") && line.contains("for 4 s"))
    );
    assert!(!video_only.wanted(VIDEO_ALONE, 6_999_999).0);
    assert!(video_only.wanted(VIDEO_ALONE, 7_000_000).0);
    // A renderer made again starts its count at 0: nothing was lost.
    assert_eq!(video_only.presented(0, 7_000_000), None);
    assert!(
        video_only
            .presented(1, 8_000_000)
            .is_some_and(|line| line.contains("for 8 s"))
    );
    assert!(
        video_only
            .presented(2, 20_000_000)
            .is_some_and(|line| line.contains("rest of the stream"))
    );
    assert!(
        !video_only.wanted(VIDEO_ALONE, u64::MAX).0,
        "off for the stream"
    );
}

#[test]
fn a_pq_picture_is_a_ycbcr_colorspace_so_a_p010_texture_can_be_made() {
    // The YUV conversion matrix of an RGB colorspace (SDL_COLORSPACE_HDR10) does not exist.
    for (range, expected) in [
        (1, SDL_COLORSPACE_BT2020_LIMITED),
        (2, SDL_COLORSPACE_BT2020_FULL),
        (0, SDL_COLORSPACE_BT2020_LIMITED),
    ] {
        let space = colorspace(&frame(16, 9, range));
        assert_eq!(space.0, expected.0);
        assert_ne!(space.0, SDL_COLORSPACE_HDR10.0);
        assert_eq!(
            (space.0 >> 28) & 0xf,
            SDL_COLOR_TYPE_YCBCR.0,
            "a YUV texture needs a YCbCr colorspace"
        );
        assert_eq!(
            (space.0 >> 5) & 0x1f,
            SDL_TRANSFER_CHARACTERISTICS_PQ.0,
            "PQ must stay the transfer"
        );
    }
    // A PQ stream whose VUI says nothing about the matrix is still BT.2020.
    assert_eq!(
        colorspace(&frame(16, 2, 0)).0,
        SDL_COLORSPACE_BT2020_LIMITED.0
    );
    assert_eq!(
        colorspace(&frame(1, 1, 0)).0,
        SDL_COLORSPACE_BT709_LIMITED.0
    );
}

#[test]
fn bt2020_sdr_colorspaces_use_bt2020_10bit_transfer_never_pq() {
    // Verify every SDL_DEFINE_COLORSPACE bitfield of the BT.2020 SDR constants (#337).
    for (space, expected_range) in [
        (SDL_COLORSPACE_BT2020_SDR_LIMITED, SDL_COLOR_RANGE_LIMITED.0),
        (SDL_COLORSPACE_BT2020_SDR_FULL, SDL_COLOR_RANGE_FULL.0),
    ] {
        assert_eq!((space.0 >> 28) & 0xf, SDL_COLOR_TYPE_YCBCR.0);
        assert_eq!((space.0 >> 24) & 0xf, expected_range);
        assert_eq!((space.0 >> 20) & 0xf, SDL_CHROMA_LOCATION_LEFT.0);
        assert_eq!((space.0 >> 10) & 0x1f, SDL_COLOR_PRIMARIES_BT2020.0);
        assert_eq!(
            (space.0 >> 5) & 0x1f,
            SDL_TRANSFER_CHARACTERISTICS_BT2020_10BIT.0
        );
        assert_eq!(space.0 & 0x1f, SDL_MATRIX_COEFFICIENTS_BT2020_NCL.0);
        assert_ne!(
            (space.0 >> 5) & 0x1f,
            SDL_TRANSFER_CHARACTERISTICS_PQ.0,
            "SDR BT.2020 must never carry the PQ transfer"
        );
    }

    // 10-bit SDR BT.2020 frames (e.g. transfer 14 or 1, or even PQ VUI while host hdr_mode is off)
    // must use BT2020_SDR_* when `hdr == false`, and never pass a white_point to SDL.
    for (trc, range, expected) in [
        (14, 1, SDL_COLORSPACE_BT2020_SDR_LIMITED),
        (14, 2, SDL_COLORSPACE_BT2020_SDR_FULL),
        (1, 1, SDL_COLORSPACE_BT2020_SDR_LIMITED),
        (16, 1, SDL_COLORSPACE_BT2020_SDR_LIMITED),
    ] {
        let bt2020_sdr = FrameInfo {
            ten_bit: 1,
            ..frame(trc, 9, range)
        };
        let space = colorspace_for(&bt2020_sdr, false);
        assert_eq!(space.0, expected.0, "trc={trc} range={range}");
        assert_eq!(
            (space.0 >> 5) & 0x1f,
            SDL_TRANSFER_CHARACTERISTICS_BT2020_10BIT.0
        );
        assert_eq!(space.0 & 0x1f, SDL_MATRIX_COEFFICIENTS_BT2020_NCL.0);
    }
    assert_eq!(hdr_properties(false, 1.0, None).white_point, None);

    // True HDR PQ frames keep SDL_COLORSPACE_BT2020_LIMITED / FULL with PQ transfer.
    for (range, expected) in [
        (1, SDL_COLORSPACE_BT2020_LIMITED),
        (2, SDL_COLORSPACE_BT2020_FULL),
    ] {
        let pq = FrameInfo {
            ten_bit: 1,
            ..frame(TRC_PQ, 9, range)
        };
        let space = colorspace_for(&pq, true);
        assert_eq!(space.0, expected.0);
        assert_eq!((space.0 >> 5) & 0x1f, SDL_TRANSFER_CHARACTERISTICS_PQ.0);
    }

    // Explicit transfers keep their own space even in an HDR session (HLG, or SDR frames
    // before the host's HDR mode arrives); only PQ or an unspecified 10-bit transfer is PQ.
    for (trc, range, expected) in [
        (14, 1, SDL_COLORSPACE_BT2020_SDR_LIMITED),
        (18, 1, SDL_COLORSPACE_BT2020_SDR_LIMITED),
        (1, 2, SDL_COLORSPACE_BT2020_SDR_FULL),
    ] {
        let explicit = FrameInfo {
            ten_bit: 1,
            ..frame(trc, 9, range)
        };
        let space = colorspace_for(&explicit, true);
        assert_eq!(space.0, expected.0, "trc={trc} range={range}");
        assert_ne!(
            (space.0 >> 5) & 0x1f,
            SDL_TRANSFER_CHARACTERISTICS_PQ.0,
            "explicit transfer {trc} must never be PQ-decoded"
        );
        assert!(!hdr_pq_frame(true, &explicit), "trc={trc}");
    }
    for trc in [0, 2] {
        // Both internal 0 and FFmpeg AVCOL_TRC_UNSPECIFIED (2) treat unspecified 10-bit BT.2020
        // in an HDR session as PQ (HDR10 without VUI transfer), and keep SDR when hdr == false.
        let unspecified = FrameInfo {
            ten_bit: 1,
            ..frame(trc, 9, 1)
        };
        assert_eq!(
            colorspace_for(&unspecified, true).0,
            SDL_COLORSPACE_BT2020_LIMITED.0,
            "trc={trc}"
        );
        assert_eq!(
            colorspace(&unspecified).0,
            SDL_COLORSPACE_BT2020_LIMITED.0,
            "trc={trc}"
        );
        assert!(hdr_pq_frame(true, &unspecified), "trc={trc}");
        assert_eq!(
            colorspace_for(&unspecified, false).0,
            SDL_COLORSPACE_BT2020_SDR_LIMITED.0,
            "trc={trc}"
        );
        assert!(!hdr_pq_frame(false, &unspecified), "trc={trc}");
    }

    #[cfg(windows)]
    {
        assert_eq!(direct_matrix(SDL_COLORSPACE_BT2020_SDR_LIMITED), (2, false));
        assert_eq!(direct_matrix(SDL_COLORSPACE_BT2020_SDR_FULL), (2, true));
    }
}

#[test]
fn unspecified_ffmpeg_color_metadata_falls_back_to_negotiated_setup() {
    use nightjar_core::sdp::{
        COLOR_RANGE_FULL, COLOR_RANGE_LIMITED, COLORSPACE_REC_601, COLORSPACE_REC_709,
        COLORSPACE_REC_2020, VIDEO_FORMAT_H264,
    };
    let make_setup = |color_space: i32, color_range: i32| nightjar_core::session::VideoSetup {
        format: VIDEO_FORMAT_H264,
        width: 1920,
        height: 1080,
        fps: 60,
        chroma_packing: 0,
        logical_width: 1920,
        logical_height: 1080,
        color_space,
        color_range,
    };
    let make_frame = |color_space: i32, color_range: i32| FrameInfo {
        width: 1920,
        height: 1080,
        kind: media::FRAME_NV12,
        ten_bit: 0,
        pts: 0,
        data: [std::ptr::null_mut(); 3],
        linesize: [0; 3],
        color_space,
        color_range,
        color_trc: 0,
        centred_chroma: false,
    };

    let setup_full_601 = make_setup(COLORSPACE_REC_601, COLOR_RANGE_FULL);
    let mut unspecified = make_frame(2, 0); // AVCOL_SPC_UNSPECIFIED, AVCOL_RANGE_UNSPECIFIED
    apply_setup_color_defaults(&mut unspecified, &setup_full_601);
    assert_eq!(unspecified.color_range, 2);
    assert_eq!(unspecified.color_space, 5);
    assert_eq!(
        colorspace_for(&unspecified, false).0,
        SDL_COLORSPACE_BT601_FULL.0
    );

    // Explicit bitstream values win over negotiated setup.
    let setup_limited_2020 = make_setup(COLORSPACE_REC_2020, COLOR_RANGE_LIMITED);
    let mut explicit = make_frame(1, 2); // BT.709, Full
    apply_setup_color_defaults(&mut explicit, &setup_limited_2020);
    assert_eq!(explicit.color_range, 2);
    assert_eq!(explicit.color_space, 1);

    // Explicit identity matrix (AVCOL_SPC_RGB = 0) must not be mistaken for unspecified (2).
    let mut identity = make_frame(0, 0);
    apply_setup_color_defaults(&mut identity, &setup_full_601);
    assert_eq!(identity.color_space, 0);
    assert_eq!(identity.color_range, 2);

    // Limited default still applies when setup requested limited range.
    let setup_limited_709 = make_setup(COLORSPACE_REC_709, COLOR_RANGE_LIMITED);
    let mut unspec_limited = make_frame(2, 0);
    apply_setup_color_defaults(&mut unspec_limited, &setup_limited_709);
    assert_eq!(unspec_limited.color_range, 1);
    assert_eq!(unspec_limited.color_space, 1);

    // Mapped hardware HLG frames preserve resolved setup defaults when their own metadata is unspecified.
    let resolved_hlg = FrameInfo {
        color_space: 9,
        color_range: 2,
        color_trc: TRC_HLG,
        ..make_frame(9, 2)
    };
    let mapped_unspec = make_frame(2, 0);
    let merged = merge_mapped_color_info(mapped_unspec, &resolved_hlg);
    assert_eq!(merged.color_space, 9);
    assert_eq!(merged.color_range, 2);
    assert_eq!(merged.color_trc, TRC_HLG);

    // FFmpeg AVCOL_TRC_UNSPECIFIED (2) is also treated as unspecified on mapped hardware frames.
    let mapped_avcol_unspec = FrameInfo {
        color_trc: 2,
        ..make_frame(2, 0)
    };
    let merged_avcol = merge_mapped_color_info(mapped_avcol_unspec, &resolved_hlg);
    assert_eq!(merged_avcol.color_trc, TRC_HLG);

    // Windows D3D11 10-bit SDR conversion uses linear RGBA64_FLOAT on linear scRGB renderers
    // (avoiding SDL D3D11's un-decoded ABGR2101010 midtone washout) and ABGR2101010 on sRGB.
    assert!(!convert_uses_linear_target(false, false));
    assert!(convert_uses_linear_target(false, true));
    assert!(convert_uses_linear_target(true, false));
    assert!(convert_uses_linear_target(true, true));
}

#[test]
fn the_texture_gets_the_display_white_and_the_peak_as_headroom() {
    let metadata = nightjar_core::control::HdrMetadata {
        max_display_luminance: 1000,
        max_content_light_level: 0,
        ..Default::default()
    };
    // White level 2.5 is 200 nits; a 1000-nit peak is 5x that.
    assert_eq!(
        hdr_properties(true, 2.5, Some(metadata)),
        HdrProperties {
            white_point: Some(200.0),
            headroom: Some(5.0)
        }
    );
    // SDR streams pass no white point.
    assert_eq!(
        hdr_properties(false, 1.0, None),
        HdrProperties {
            white_point: None,
            headroom: None
        }
    );
    // A broken display value (zero, NaN, infinity) is never passed on.
    for white in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            hdr_properties(true, white, Some(metadata)),
            HdrProperties {
                white_point: None,
                headroom: None
            }
        );
    }
    // No metadata, or an empty one, leaves the headroom to SDL.
    assert_eq!(hdr_properties(true, 1.0, None).headroom, None);
    let empty = nightjar_core::control::HdrMetadata::default();
    assert_eq!(hdr_properties(true, 1.0, Some(empty)).headroom, None);
    // On an output without HDR SDL needs one to tone map from.
    assert_eq!(unnamed_headroom(false, 1.0, None), Some(12.5));
    assert_eq!(unnamed_headroom(false, 2.5, Some(empty)), Some(5.0));
    assert_eq!(unnamed_headroom(false, 1.0, Some(metadata)), None, "named");
    assert_eq!(unnamed_headroom(true, 1.0, None), None, "HDR output");
    assert_eq!(unnamed_headroom(false, f32::NAN, None), None);
}

/// VideoToolbox pictures get textures of their own, and without any peak they had no headroom:
/// everything above SDR white was cut off on an output without HDR.
#[test]
fn a_videotoolbox_picture_without_a_peak_is_tone_mapped_on_an_output_without_hdr() {
    let named = nightjar_core::control::HdrMetadata {
        max_display_luminance: 4000,
        ..Default::default()
    };
    let headroom = |output_hdr, metadata, dynamic| {
        videotoolbox_headroom(true, output_hdr, 2.5, metadata, dynamic)
    };
    assert_eq!(headroom(false, None, None), Some(5.0), "1000 nits over 200");
    assert_eq!(headroom(true, None, None), None, "HDR output shows it");
    // The stream's peak comes first, then the picture's own.
    assert_eq!(headroom(false, Some(named), Some(600.0)), Some(20.0));
    assert_eq!(headroom(false, None, Some(600.0)), Some(3.0));
    assert_eq!(headroom(true, None, Some(600.0)), Some(3.0));
    assert_eq!(headroom(false, None, Some(f32::NAN)), Some(5.0));
    assert_eq!(headroom(false, None, Some(0.0)), Some(5.0));
    // An SDR picture has nothing above white.
    assert_eq!(videotoolbox_headroom(false, false, 2.5, None, None), None);
    assert_eq!(
        videotoolbox_headroom(false, false, 2.5, None, Some(600.0)),
        None
    );
}

/// The two rules for a peak together: a picture's own (HDR10+) comes first, then the one the
/// stream names, then on an output without HDR the 1000 nits taken where it names none. A picture
/// that lost its own never leaves the output without a tone map.
#[test]
fn a_picture_that_loses_its_own_peak_falls_back_as_one_that_never_had_one() {
    use crate::stream::packed444::tone;
    let named = |nits| {
        Some(nightjar_core::control::HdrMetadata {
            max_content_light_level: nits,
            ..Default::default()
        })
    };
    assert_eq!(stream_peak(false, 2.5, None), Some(1000.0));
    assert_eq!(stream_peak(false, 2.5, named(0)), Some(1000.0));
    assert_eq!(stream_peak(false, 2.5, named(600)), Some(600.0));
    assert_eq!(stream_peak(true, 2.5, named(600)), Some(600.0));
    assert_eq!(stream_peak(true, 2.5, None), None, "HDR output shows it");
    // Packed 4:4:4 on an SDR output, in the shader: SDL's texture never maps it again.
    let packed = |own, peak, nits| tone::plan(own, peak, stream_peak(false, 1.0, named(nits)));
    assert_eq!(packed(true, Some(400.0), 0), (Some(400.0), Some(1.0)));
    assert_eq!(packed(true, None, 0), (Some(1000.0), Some(1.0)));
    assert_eq!(packed(true, None, 600), (Some(600.0), Some(1.0)));
    // One without HDR10+ stays with SDL, whose texture gets the same 1000 nits.
    assert_eq!(packed(false, None, 0), (None, None));
    assert_eq!(unnamed_headroom(false, 1.0, named(0)), Some(12.5));
}

/// The same in SDL's textures, through `ensure`: Linux and macOS, whose patched SDL follows a
/// picture's peak. The software renderer stands in for one with the patch.
// Linux and macOS (unix): Windows has its own draw pass.
#[cfg(unix)]
#[test]
fn sdls_texture_takes_the_pictures_peak_then_the_streams_then_the_unnamed_one() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: SDL calls on a surface and renderer made and used on this thread.
    unsafe {
        let surface = SDL_CreateSurface(64, 64, SDL_PIXELFORMAT_RGBA32);
        assert!(!surface.is_null(), "{}", crate::sdl::error());
        let renderer = SDL_CreateSoftwareRenderer(surface);
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        SDL_SetBooleanProperty(
            SDL_GetRendererProperties(renderer),
            c"SDL.renderer.texture_headroom_follows".as_ptr(),
            true,
        );
        let mut video = VideoTexture {
            hdr_mode: Some(true),
            hdr_frame: true,
            ..Default::default()
        };
        let headroom = |video: &mut VideoTexture, hdr10_plus| {
            video.followed.peaks.hdr10_plus = hdr10_plus;
            assert!(
                video.ensure(
                    renderer,
                    SDL_PIXELFORMAT_RGBA64_FLOAT,
                    64,
                    64,
                    SDL_COLORSPACE_SRGB_LINEAR,
                    1.0,
                ),
                "{:?}",
                video.failure
            );
            SDL_GetFloatProperty(
                SDL_GetTextureProperties(video.texture),
                SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT,
                0.0,
            )
        };
        assert_eq!(headroom(&mut video, None), 12.5, "nothing named");
        let made = video.texture;
        assert_eq!(headroom(&mut video, Some(400.0)), 5.0, "the picture's own");
        assert_eq!(headroom(&mut video, Some(200.0)), 2.5, "the next scene");
        assert_eq!(headroom(&mut video, None), 12.5, "lost again");
        assert_eq!(video.texture, made, "one texture for all of them");
        video.hdr_metadata = Some(nightjar_core::control::HdrMetadata {
            max_content_light_level: 600,
            ..Default::default()
        });
        assert_eq!(
            headroom(&mut video, Some(400.0)),
            5.0,
            "before the stream's"
        );
        assert_eq!(headroom(&mut video, None), 7.5, "the stream's");
        video.destroy();
        SDL_DestroyRenderer(renderer);
        SDL_DestroySurface(surface);
    }
}

/// Packed 4:4:4 is drawn straight into the window only where nothing has to be tone mapped. A
/// stream that named no peak counted as fitting everywhere, and was cut off at SDR white.
#[test]
fn packed_hdr_without_a_peak_is_not_drawn_straight_into_an_output_without_hdr() {
    let peak = |nits| {
        Some(nightjar_core::control::HdrMetadata {
            max_content_light_level: nits,
            ..Default::default()
        })
    };
    assert!(!packed_peak_fits(false, 1.0, 1.0, None));
    assert!(!packed_peak_fits(false, 1.0, 1.0, peak(0)));
    assert!(packed_peak_fits(true, 4.0, 2.5, None), "HDR output");
    // A named peak decides alone, on either output.
    assert!(packed_peak_fits(true, 5.0, 2.5, peak(1000)));
    assert!(!packed_peak_fits(true, 4.0, 2.5, peak(1000)));
    assert!(packed_peak_fits(false, 1.0, 1.0, peak(80)));
}

/// HDR turned off in the desktop, or the window moved to an SDR monitor, in an HDR stream: its
/// plane pictures are still drawn, with the peak SDL tone maps them down from. They were refused
/// here once, and the stream ended although the notice says that it goes on in SDR.
#[test]
fn an_hdr10_plane_picture_is_drawn_on_an_output_without_hdr() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: SDL calls on a surface and renderer made and used on this thread.
    unsafe {
        let surface = SDL_CreateSurface(64, 64, SDL_PIXELFORMAT_RGBA32);
        assert!(!surface.is_null(), "{}", crate::sdl::error());
        let renderer = SDL_CreateSoftwareRenderer(surface);
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        assert!(!crate::sdl::hdr_available(renderer));
        let mut video = VideoTexture {
            hdr_mode: Some(true),
            hdr_stream: true,
            hdr_frame: true,
            hdr_metadata: Some(nightjar_core::control::HdrMetadata {
                max_display_luminance: 1000,
                ..Default::default()
            }),
            ..Default::default()
        };
        let info = frame(TRC_PQ, 9, 1);
        let layout = media::PlanarLayout {
            width: 1920,
            height: 1080,
            chroma444: false,
            ten_bit: true,
        };
        let parameters = video.planar_target(renderer, &info, layout, 1.0, true);
        assert!(parameters.is_some(), "{:?}", video.failure);
        assert_eq!(
            parameters.map(|parameters| parameters[6] & 2),
            Some(2),
            "read as PQ, not as SDR"
        );
        let headroom = SDL_GetFloatProperty(
            SDL_GetTextureProperties(video.texture),
            SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT,
            0.0,
        );
        assert_eq!(headroom, 12.5, "1000 nits over the 80-nit white of SDR");
        video.destroy();
        SDL_DestroyRenderer(renderer);
        SDL_DestroySurface(surface);
    }
}

/// A PC that sends no peak with its HDR10 stream, on an output without HDR: everything above SDR
/// white was cut off instead of tone mapped.
#[test]
fn an_hdr10_picture_without_a_peak_is_tone_mapped_on_an_output_without_hdr() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: SDL calls on a surface and renderer made and used on this thread.
    unsafe {
        let surface = SDL_CreateSurface(64, 64, SDL_PIXELFORMAT_RGBA32);
        assert!(!surface.is_null(), "{}", crate::sdl::error());
        let renderer = SDL_CreateSoftwareRenderer(surface);
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        let headroom = |video: &VideoTexture| {
            SDL_GetFloatProperty(
                SDL_GetTextureProperties(video.texture),
                SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT,
                0.0,
            )
        };
        let mut video = VideoTexture {
            hdr_mode: Some(true),
            hdr_frame: true,
            ..Default::default()
        };
        let ensure = |video: &mut VideoTexture| {
            video.ensure(
                renderer,
                SDL_PIXELFORMAT_RGBA64_FLOAT,
                64,
                64,
                SDL_COLORSPACE_SRGB_LINEAR,
                1.0,
            )
        };
        assert!(ensure(&mut video), "{:?}", video.failure);
        assert_eq!(headroom(&video), 12.5, "1000 nits over the 80-nit white");
        let made = video.texture;
        assert!(ensure(&mut video));
        assert_eq!(video.texture, made, "made once, not for every picture");
        // An SDR picture has nothing above white.
        video.destroy();
        video.hdr_frame = false;
        assert!(ensure(&mut video));
        assert!(headroom(&video) <= 1.0, "{}", headroom(&video));
        video.destroy();
        SDL_DestroyRenderer(renderer);
        SDL_DestroySurface(surface);
    }
}

#[test]
fn macos_hdr_white_level_maps_sdl_edr_unity_to_bt2408_reference_white() {
    let metadata = nightjar_core::control::HdrMetadata {
        max_display_luminance: 1000,
        max_content_light_level: 0,
        ..Default::default()
    };
    let mac_white = hdr_white_level_for(1.0, true, MACOS_PQ_SDR_WHITE_LEVEL);
    let ios_white = nightjar_policy::hdr_white::level(nightjar_policy::hdr_white::DEFAULT_NITS);
    assert_eq!(
        hdr_white_level_for(1.0, true, ios_white).to_bits(),
        mac_white.to_bits()
    );
    assert_eq!(mac_white.to_bits(), (203.0_f32 / 80.0).to_bits());
    let props = hdr_properties(true, mac_white, Some(metadata));
    assert_eq!(props.white_point, Some(203.0));
    assert!((props.headroom.unwrap() - (1000.0 / 203.0)).abs() < 1e-4);
    // A lower white of the player's own: a brighter picture, with as much more headroom to its peak.
    let own = hdr_properties(
        true,
        hdr_white_level_for(1.0, true, nightjar_policy::hdr_white::level(100)),
        Some(metadata),
    );
    assert_eq!((own.white_point, own.headroom), (Some(100.0), Some(10.0)));
    assert_eq!(hdr_white_level_for(2.5, true, 1.25), 2.5);
    // Windows and Linux keep SDL's 80-nit-unit value untouched.
    assert_eq!(
        hdr_white_level_for(1.0, false, MACOS_PQ_SDR_WHITE_LEVEL),
        1.0
    );
    assert_eq!(
        hdr_white_level_for(2.5, false, MACOS_PQ_SDR_WHITE_LEVEL),
        2.5
    );
    assert_eq!(
        hdr_white_level_for(0.0, false, MACOS_PQ_SDR_WHITE_LEVEL),
        0.001
    );
}

#[test]
fn destroying_the_texture_keeps_what_is_known_about_the_stream() {
    // `ensure` destroys first and reads the PQ flag after; a failing stream logs once, not per picture.
    let mut texture = VideoTexture {
        hdr_frame: true,
        ..Default::default()
    };
    texture.fail("detail".into(), "short".into());
    assert_eq!(texture.failure.as_deref(), Some("short"));
    texture.destroy();
    assert!(texture.hdr_frame, "the PQ flag must survive destroy");
    assert!(texture.is_hdr());
    assert_eq!(texture.logged_failure.as_deref(), Some("detail"));
    assert_eq!(texture.failure.as_deref(), Some("short"));
    assert!(hdr_properties(texture.hdr_frame, 2.5, None).white_point == Some(200.0));
    let mut sdr10 = VideoTexture::new(true, false);
    let mut hdr = VideoTexture::new(true, true);
    sdr10.destroy();
    hdr.destroy();
    assert!(
        !sdr10.hdr_stream && hdr.hdr_stream,
        "what the session negotiated must survive destroy"
    );
}

/// A failed upload keeps the last picture's planes for the present, where SDL would have
/// drawn the texture they never went into; a picture that is not planes clears them.
#[test]
fn a_failed_upload_keeps_the_last_planes_on_screen() {
    let last = Some([1; 8]);
    assert_eq!(planes_after_upload(false, None, last, true, last), last);
    assert_eq!(
        planes_after_upload(true, None, last, true, last),
        None,
        "a decoded picture in the texture replaces them"
    );
    assert_eq!(
        planes_after_upload(true, Some([2; 8]), last, true, Some([2; 8])),
        Some([2; 8])
    );
    assert_eq!(
        planes_after_upload(false, None, last, false, last),
        None,
        "the pass that held them is gone"
    );
    assert_eq!(
        planes_after_upload(false, None, last, true, Some([2; 8])),
        None,
        "a new pass for a new shape never held them"
    );
}

/// Plane pictures wait for the back buffer (`draw_direct`) instead of going through the
/// texture, until a direct draw fails, which holds for the rest of the stream.
// Both Linux and macOS use the Vulkan/Metal plane pass.
#[cfg(unix)]
#[test]
fn plane_pictures_go_straight_to_the_back_buffer_until_that_fails() {
    let mut texture = VideoTexture::default();
    assert!(
        texture.planes_target().is_null(),
        "the plane pass must only copy the planes"
    );
    texture.planes_drawn(texture.planes_target(), [7; 8]);
    assert_eq!(texture.planes_pending, Some([7; 8]));
    // No picture texture yet: SDL has nothing to draw, the planes stay for the next present.
    assert!(!texture.draw_direct(
        std::ptr::null_mut(),
        &SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0
        },
        std::ptr::null_mut()
    ));
    assert_eq!(texture.planes_pending, Some([7; 8]));
    texture.direct_planes_failed = true;
    texture.destroy();
    assert!(
        texture.direct_planes_failed,
        "a failed direct draw must survive destroy"
    );
    assert_eq!(
        texture.planes_pending, None,
        "a new texture has no planes of the old one"
    );
    let fake = std::ptr::NonNull::<SDL_Texture>::dangling().as_ptr();
    texture.texture = fake;
    assert_eq!(texture.planes_target(), fake);
    texture.planes_drawn(fake, [7; 8]);
    assert_eq!(
        texture.planes_pending, None,
        "a picture drawn into the texture is not pending"
    );
    texture.texture = std::ptr::null_mut();
}

/// Issue 120 on the Vulkan plane pass: a picture the display scales is not drawn by the pass,
/// whose taps would filter its colour codes; its planes stay for the video texture, which SDL
/// scales in linear light. The check comes before anything reads the renderer.
// Both Linux and macOS use the Vulkan/Metal plane pass.
#[cfg(unix)]
#[test]
fn a_scaled_plane_picture_goes_through_the_video_texture() {
    let mut texture = VideoTexture {
        width: 1280,
        height: 720,
        ..VideoTexture::default()
    };
    let fake = std::ptr::NonNull::<SDL_Texture>::dangling().as_ptr();
    texture.texture = fake;
    texture.planes_pending = Some([7; 8]);
    let scaled = viewport(
        (1280, 720),
        (1920, 1080),
        crate::config::VideoScaling::Fit,
        false,
    );
    assert!(!texture.draw_direct(std::ptr::null_mut(), &scaled, fake));
    assert_eq!(
        texture.planes_pending,
        Some([7; 8]),
        "the planes wait for the texture's draw"
    );
    assert!(texture.direct_planes_scaled_said);
    assert!(
        !texture.direct_planes_failed,
        "scaling is no failure: an unscaled picture is drawn directly again"
    );
    texture.texture = std::ptr::null_mut();
}

/// The Vulkan plane pass draws a Frame Warp shift in whole picture pixels, as the Windows pass
/// does: a fractional one would filter the colour codes it converts afterwards.
// Both Linux and macOS use the Vulkan/Metal plane pass.
#[cfg(unix)]
#[test]
fn the_plane_pass_shifts_a_warped_picture_in_whole_pixels() {
    use crate::stream::frame_warp::WarpDraw;
    let warp = WarpDraw {
        shift: [3.4 / 1280.0, -0.6 / 720.0],
        ..WarpDraw::default()
    };
    let drawn = direct_draw::unix_direct_warp(&warp, (1280, 720));
    assert!(
        (drawn.shift[0] - 3.0 / 1280.0).abs() < 1e-7 && (drawn.shift[1] + 1.0 / 720.0).abs() < 1e-7,
        "{:?}",
        drawn.shift
    );
    assert_eq!(drawn.lens, warp.lens);
    assert!(direct_draw::unix_direct_warp(&WarpDraw::default(), (1280, 720)).is_identity());
}

/// Software decoding while the SDR brightness slider stands above the peak the screen names: SDL
/// has no headroom there, and its draw of a scaled picture brought all highlights down to SDR white.
#[cfg(windows)]
#[test]
fn a_scaled_software_picture_keeps_its_highlights_where_sdl_has_no_headroom() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a hidden window, its renderer and a picture made and used on this thread.
    unsafe {
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO));
        SDL_SetHint(SDL_HINT_RENDER_DIRECT3D_THREADSAFE, c"1".as_ptr());
        let window = SDL_CreateWindow(c"HDR picture".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
        let renderer = crate::sdl::create_renderer_with(window, true, false);
        assert!(!renderer.is_null() && crate::sdl::renderer_linear(renderer));
        // As `sdl::refollow_screen_hdr` leaves a screen of 400 nits with SDR white at 480: drawn up
        // to 1000 nits, while SDL's own headroom stays 1.
        let props = SDL_GetRendererProperties(renderer);
        let read = SDL_GetFloatProperty(props, SDL_PROP_RENDERER_SDR_WHITE_POINT_FLOAT, 1.0);
        SDL_SetRenderColorScale(renderer, 6.0 / read);
        SDL_SetFloatProperty(props, SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT, 1000.0 / 480.0);
        SDL_SetNumberProperty(props, SDL_PROP_RENDERER_HDR_ENABLED_BOOLEAN, 1);
        let mut video = VideoTexture {
            hdr_mode: Some(true),
            hdr_stream: true,
            hdr_frame: true,
            hdr_metadata: Some(nightjar_core::control::HdrMetadata {
                max_display_luminance: 1000,
                ..Default::default()
            }),
            ..Default::default()
        };
        // Grey of 800 nits: PQ 0.7274, in 10-bit limited codes.
        let luma = [701_u16; 32 * 32];
        let chroma = [512_u16; 16 * 16];
        let info = FrameInfo {
            width: 32,
            height: 32,
            kind: media::FRAME_YUV420P10,
            data: [luma.as_ptr() as *mut u8, chroma.as_ptr() as *mut u8, chroma.as_ptr() as *mut u8],
            linesize: [64, 32, 32],
            ..frame(TRC_PQ, 9, 1)
        };
        let layout = media::PlanarLayout::of(&info).expect("10-bit planes");
        let white = crate::sdl::drawn_white(renderer);
        assert!((white - 6.0).abs() < 0.01);
        assert!(video.upload_planar(renderer, &info, layout, white), "{:?}", video.failure);
        let whole = SDL_FRect { x: 0.0, y: 0.0, w: 64.0, h: 64.0 };
        SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
        SDL_RenderClear(renderer);
        if !video.draw_direct(renderer, &whole, video.texture) {
            video.materialize_planes();
            video.draw(renderer, &whole);
        }
        let surface = SDL_RenderReadPixels(renderer, std::ptr::null());
        // As they stand in the back buffer: SDL would divide by the white it read.
        let read = SDL_GetSurfaceProperties(surface);
        SDL_SetFloatProperty(read, SDL_PROP_SURFACE_SDR_WHITE_POINT_FLOAT, 1.0);
        SDL_SetStringProperty(read, SDL_PROP_SURFACE_TONEMAP_OPERATOR_STRING, c"none".as_ptr());
        let floats = SDL_ConvertSurface(surface, SDL_PIXELFORMAT_RGBA128_FLOAT);
        assert!(!floats.is_null(), "{}", crate::sdl::error());
        let middle = (*floats).pixels.cast::<u8>().add(32 * (*floats).pitch as usize + 32 * 16);
        let nits = 80.0 * *middle.cast::<f32>();
        assert!((nits - 800.0).abs() < 25.0, "{nits} nits");
        SDL_DestroySurface(surface);
        SDL_DestroySurface(floats);
        video.destroy();
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
    }
}

#[test]
fn a_10_bit_sdr_stream_keeps_the_sdr_white_until_the_host_says_hdr() {
    // The bug: every 10-bit picture without the host's HDR mode took the display's SDR white
    // (and HDR conversion), so 10-bit SDR came out too dark or too bright.
    use nightjar_core::sdp::{
        VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10,
    };
    assert!(
        !hdr_negotiated(false, VIDEO_FORMAT_H265_MAIN10),
        "10-bit color (SDR) is not HDR"
    );
    assert!(!hdr_negotiated(false, VIDEO_FORMAT_AV1_MAIN10));
    assert!(hdr_negotiated(true, VIDEO_FORMAT_H265_MAIN10));
    assert!(
        !hdr_negotiated(true, VIDEO_FORMAT_H265),
        "HDR asked for, 8-bit chosen"
    );
    let bt709 = 1;
    assert!(!shows_hdr(
        None,
        hdr_negotiated(false, VIDEO_FORMAT_H265_MAIN10),
        bt709
    ));
    assert!(shows_hdr(
        None,
        hdr_negotiated(true, VIDEO_FORMAT_H265_MAIN10),
        bt709
    ));
    // The PQ transfer, and the host's HDR mode once it is known, still decide.
    assert!(shows_hdr(None, false, 16));
    assert!(!shows_hdr(Some(false), true, 16));
    assert!(shows_hdr(Some(true), false, bt709));
}

#[test]
fn planar_pictures_get_the_plane_shader_flags_of_their_colour_description() {
    let info = |kind, width, height, space, range| FrameInfo {
        kind,
        width,
        height,
        ten_bit: 0,
        ..frame(1, space, range)
    };
    let layout = |info: &FrameInfo| media::PlanarLayout::of(info).unwrap();
    // 8-bit 4:4:4, BT.709 limited: matrix 1, 4:4:4 (32).
    let yuv444 = info(media::FRAME_YUV444P, 64, 32, 1, 1);
    assert_eq!(
        planar_parameters(&yuv444, layout(&yuv444), false, 1.0, 1.0),
        [64, 32, 64, 32, 0, 3, 4 | 32, 1.0f32.to_bits()]
    );
    // 10-bit 4:2:0, BT.601 full: full (1), matrix 0, ten (16), FFmpeg's low-bit samples (64).
    let main10 = info(media::FRAME_YUV420P10, 7, 3, 6, 2);
    assert_eq!(
        planar_parameters(&main10, layout(&main10), false, 1.0, 1.0)[6],
        1 | 16 | 64
    );
    // 10-bit 4:4:4 HDR, BT.2020, white 2.5.
    let hdr = info(media::FRAME_YUV444P10, 16, 16, 9, 1);
    assert_eq!(
        planar_parameters(&hdr, layout(&hdr), true, 2.5, 4.0)[4..],
        [0, 3, 2 | 8 | 16 | 32 | 64, 2.5f32.to_bits()]
    );
    // An HLG one gets the HLG flag (128) beside HDR, so the shader does not read it as PQ;
    // with the host's HDR mode off it is drawn as SDR, without it.
    let hlg = FrameInfo {
        color_trc: TRC_HLG,
        ..hdr
    };
    // Its display comes in place of the wavelet pass's level and operation: a 4 x 200-nit
    // output is an 800-nit HLG display with BT.2100's gamma for it, white staying 2.5.
    let display = crate::stream::hlg::hlg_display(4.0, 200.0);
    assert_eq!(
        planar_parameters(&hlg, layout(&hlg), true, 2.5, 4.0)[4..],
        [
            display.peak.to_bits(),
            display.gamma.to_bits(),
            2 | 8 | 16 | 32 | 64 | 128,
            2.5f32.to_bits()
        ]
    );
    assert_eq!(
        planar_parameters(&hlg, layout(&hlg), false, 1.0, 1.0)[4..],
        [0, 3, 8 | 16 | 32 | 64, 1.0f32.to_bits()]
    );
    // On an SDR output: the 1000-nit reference display with its 203-nit white as SDR white,
    // and the texture says the 1000 / 203 headroom SDL tone maps from.
    assert_eq!(
        planar_parameters(&hlg, layout(&hlg), true, 1.0, 1.0)[4..],
        [
            1000.0f32.to_bits(),
            1.2f32.to_bits(),
            2 | 8 | 16 | 32 | 64 | 128,
            (203.0f32 / 80.0).to_bits()
        ]
    );
    let sdr = planar_hlg(&hlg, true, 1.0, 1.0).unwrap();
    assert_eq!(sdr.peak / sdr.white, 1000.0 / 203.0);
    assert!(
        planar_hlg(&hdr, true, 2.5, 4.0).is_none() && planar_hlg(&hlg, false, 1.0, 1.0).is_none()
    );
    // An HLG picture follows an output that loses HDR; a PQ one is tone mapped there.
    let texture = VideoTexture {
        hlg_frame: true,
        hdr_mode: Some(true),
        ..Default::default()
    };
    assert!(texture.is_hdr() && !texture.needs_hdr_output());
    let texture = VideoTexture {
        hdr_frame: true,
        ..Default::default()
    };
    assert!(texture.needs_hdr_output());
    // Odd 4:2:0 pictures round their chroma up, as FFmpeg does.
    assert_eq!(
        [0, 1, 2].map(|p| layout(&main10).plane_size(p)),
        [(7, 3), (4, 2), (4, 2)]
    );
    assert_eq!(
        [0, 1, 2].map(|p| layout(&yuv444).plane_size(p)),
        [(64, 32); 3]
    );
    // Only the three planar kinds take this path.
    for kind in [
        media::FRAME_NV12,
        media::FRAME_P010,
        media::FRAME_YUV420P,
        media::FRAME_D3D11,
        media::FRAME_WAVELET,
    ] {
        assert!(media::PlanarLayout::of(&info(kind, 64, 32, 1, 1)).is_none());
    }
    assert!(media::PlanarLayout::of(&info(media::FRAME_YUV444P, 0, 32, 1, 1)).is_none());
}

/// A Vulkan video picture goes to the plane shader as the planar picture of its depth and
/// chroma, with the colour flags a software-decoded one gets, and flag 256 in place of 64: its
/// chroma is interleaved and its 10-bit samples sit in the high bits. Never through SDL's P010,
/// which SDL reads as PQ.
// Both Linux and macOS use the Vulkan/Metal plane pass.
#[cfg(unix)]
#[test]
fn a_vulkan_picture_is_drawn_as_the_planar_picture_of_its_depth_and_chroma() {
    // BT.2020 (matrix 2, flag 8), limited range, SDR.
    let info = |kind, ten_bit, color_trc| FrameInfo {
        kind,
        width: 7,
        height: 5,
        ten_bit,
        color_trc,
        ..frame(1, 9, 1)
    };
    let layout = |kind, ten_bit| media::PlanarLayout::of_vulkan(&info(kind, ten_bit, 1)).unwrap();
    let shape = |layout: media::PlanarLayout| (layout.chroma444, layout.ten_bit);
    assert_eq!(shape(layout(media::FRAME_VULKAN, 0)), (false, false));
    assert_eq!(shape(layout(media::FRAME_VULKAN, 1)), (false, true));
    assert_eq!(shape(layout(media::FRAME_VULKAN444, 1)), (true, true));
    assert_eq!(
        [0, 1].map(|p| layout(media::FRAME_VULKAN, 0).plane_size(p)),
        [(7, 5), (4, 3)]
    );
    for kind in [
        media::FRAME_NV12,
        media::FRAME_P010,
        media::FRAME_DMABUF,
        media::FRAME_YUV420P10,
        4,
    ] {
        assert!(
            media::PlanarLayout::of_vulkan(&info(kind, 1, 1)).is_none(),
            "kind {kind}"
        );
    }
    assert!(media::PlanarLayout::of(&info(media::FRAME_VULKAN, 1, 1)).is_none());
    // 10-bit SDR: no HDR flag, the 10-bit flag (16) and 256, never 64.
    let sdr10 = info(media::FRAME_VULKAN, 1, 1);
    let flags = vulkan_flags(
        planar_parameters(&sdr10, layout(media::FRAME_VULKAN, 1), false, 1.0, 1.0),
        true,
    )[6];
    assert_eq!(flags, 8 | 16 | 256);
    // HDR10 and HLG keep their flags.
    let pq = FrameInfo {
        color_trc: TRC_PQ,
        ..sdr10
    };
    assert_eq!(
        vulkan_flags(
            planar_parameters(&pq, layout(media::FRAME_VULKAN, 1), true, 2.5, 4.0),
            true
        )[6],
        2 | 8 | 16 | 256
    );
    let hlg = FrameInfo {
        color_trc: TRC_HLG,
        ..pq
    };
    assert_eq!(
        vulkan_flags(
            planar_parameters(&hlg, layout(media::FRAME_VULKAN, 1), true, 2.5, 4.0),
            true
        )[6],
        2 | 8 | 16 | 128 | 256
    );
    // 8-bit 4:4:4, full range.
    let full = FrameInfo {
        color_range: 2,
        ..info(media::FRAME_VULKAN444, 0, 1)
    };
    assert_eq!(
        vulkan_flags(
            planar_parameters(&full, layout(media::FRAME_VULKAN444, 0), false, 1.0, 1.0),
            true
        )[6],
        1 | 8 | 32 | 256
    );
    assert_eq!(
        vulkan_flags([0, 0, 0, 0, 0, 0, 16 | 64, 0], false)[6],
        16 | 64,
        "other pictures keep 64"
    );
    // A mapped 4:4:4 VAAPI picture: full chroma, 2048 in place of 256, so its whole 10-bit
    // samples are not taken for high bits.
    let interleaved = info(media::FRAME_VULKAN_INTERLEAVED444, 1, 1);
    assert!(media::interleaved_444(&interleaved) && !media::interleaved_444(&sdr10));
    assert_eq!(
        shape(layout(media::FRAME_VULKAN_INTERLEAVED444, 1)),
        (true, true)
    );
    let flags = |info: &FrameInfo, interleaved| {
        interleaved_flags(
            vulkan_flags(
                planar_parameters(info, layout(info.kind, info.ten_bit), false, 1.0, 1.0),
                true,
            ),
            interleaved,
        )[6]
    };
    assert_eq!(flags(&interleaved, true), 8 | 16 | 32 | 2048);
    assert_eq!(
        flags(&info(media::FRAME_VULKAN_INTERLEAVED444, 0, 1), true),
        8 | 32 | 2048
    );
    assert_eq!(
        flags(&sdr10, false),
        8 | 16 | 256,
        "two-plane pictures keep 256"
    );
}

/// SDL's `"gpu"` renderer reads every P010 texture as PQ. A 10-bit SDR picture read into memory
/// therefore takes the plane shader; PQ keeps SDL's upload, and so does every 8-bit picture.
#[test]
fn a_ten_bit_sdr_picture_from_memory_never_reaches_sdls_pq_shader() {
    let info = |kind| FrameInfo {
        kind,
        width: 64,
        height: 32,
        ten_bit: i32::from(kind == media::FRAME_P010),
        color_trc: 1,
        ..frame(1, 1, 1)
    };
    assert!(sdr_p010_through_planes(
        &info(media::FRAME_P010),
        false,
        true
    ));
    assert!(
        !sdr_p010_through_planes(&info(media::FRAME_P010), true, true),
        "PQ"
    );
    assert!(
        !sdr_p010_through_planes(&info(media::FRAME_P010), false, false),
        "another renderer has no plane shader"
    );
    assert!(!sdr_p010_through_planes(
        &info(media::FRAME_NV12),
        false,
        true
    ));
}

/// Hardware decoders (VAAPI, NVDEC, V4L2, VideoToolbox) hand SDL NV12, P010, DMA-BUF, or
/// VideoToolbox pictures, and SDL reads an HLG P010 picture as PQ. When the SDL `"gpu"` renderer
/// is active, an HLG picture routes to the plane shader with the HLG flag; on non-GPU renderers
/// (`"metal"`, `"opengl"`) it falls back safely instead of failing inside `PlanesPass`. SDR and
/// PQ pictures always keep SDL's zero-copy path.
#[test]
fn an_hlg_hardware_picture_routes_through_planes_only_on_gpu_renderer() {
    let info = |kind, color_trc| FrameInfo {
        kind,
        width: 64,
        height: 32,
        ten_bit: i32::from(kind == media::FRAME_P010),
        color_trc,
        ..frame(1, 9, 1)
    };
    for kind in [
        media::FRAME_NV12,
        media::FRAME_P010,
        media::FRAME_DMABUF,
        media::FRAME_VIDEOTOOLBOX,
    ] {
        assert!(
            hlg_through_planes(&info(kind, TRC_HLG), true),
            "kind {kind} on gpu renderer"
        );
        assert!(
            !hlg_through_planes(&info(kind, TRC_HLG), false),
            "kind {kind} must fall back safely on metal/opengl"
        );
        assert!(
            !hlg_through_planes(&info(kind, TRC_PQ), true),
            "PQ kind {kind} stays SDL's"
        );
        assert!(
            !hlg_through_planes(&info(kind, 1), true),
            "SDR kind {kind} stays SDL's"
        );
    }
    // Planar pictures already take the plane shader; the others have no NV12 planes.
    for kind in [
        media::FRAME_YUV420P,
        media::FRAME_YUV420P10,
        media::FRAME_WAVELET,
    ] {
        assert!(
            !hlg_through_planes(&info(kind, TRC_HLG), true),
            "kind {kind}"
        );
    }
    // A P010 picture reads as 10-bit 4:2:0 with its samples moved to the low bits (64), and
    // shown as HDR it gets the HLG flag (128), never PQ.
    let p010 = info(media::FRAME_P010, TRC_HLG);
    let layout = media::PlanarLayout::of_semi_planar(&p010).unwrap();
    assert_eq!(layout.plane_size(1), (32, 16));
    assert_eq!(
        planar_parameters(&p010, layout, true, 2.5, 4.0)[6],
        2 | 8 | 16 | 64 | 128
    );
    let nv12 = info(media::FRAME_NV12, TRC_HLG);
    assert_eq!(
        planar_parameters(
            &nv12,
            media::PlanarLayout::of_semi_planar(&nv12).unwrap(),
            true,
            2.5,
            4.0
        )[6],
        2 | 8 | 128
    );
    assert!(
        media::PlanarLayout::of_semi_planar(&info(media::FRAME_DMABUF, TRC_HLG)).is_none(),
        "VAAPI surface is mapped first"
    );
    assert!(
        media::PlanarLayout::of_semi_planar(&info(media::FRAME_VIDEOTOOLBOX, TRC_HLG)).is_none(),
        "VideoToolbox surface is mapped first"
    );
}

#[test]
fn vendored_sdl3_metal_patch_exposes_command_queue_property_and_is_wired_for_macos() {
    let patch = include_str!("../../../../../vendor/sdl3-src/patches/metal-command-queue.patch");
    assert!(patch.contains("src/render/metal/SDL_render_metal.m"));
    assert!(patch.contains("\"SDL.renderer.metal.command_queue\""));
    assert!(patch.contains("data.mtlcmdqueue"));
    let deps = include_str!("../../../../macos-deps.sh");
    assert!(
        deps.contains("metal-command-queue.patch"),
        "macos-deps.sh must apply the Metal queue patch"
    );
}

#[test]
fn vendored_sdl3_wakeup_and_hdr_patches_are_wired_for_macos() {
    let wakeup = include_str!("../../../../../vendor/sdl3-src/patches/event-wakeup-race.patch");
    assert!(wakeup.contains("src/events/SDL_events.c"));
    assert!(wakeup.contains("SDL_SetAtomicPointer(&_this->wakeup_window, wakeup_window);"));
    assert!(wakeup.contains("SDL_PeepEvents(event, 1, SDL_GETEVENT"));
    let hdr = include_str!("../../../../../vendor/sdl3-src/patches/display-hdr-state.patch");
    assert!(hdr.contains("src/video/SDL_video.c"));
    assert!(hdr.contains("SDL_PROP_DISPLAY_HDR_ENABLED_BOOLEAN"));
    let deps = include_str!("../../../../macos-deps.sh");
    assert!(
        deps.contains("event-wakeup-race.patch"),
        "macos-deps.sh must apply the SDL3 event wakeup race patch"
    );
    assert!(
        deps.contains("display-hdr-state.patch"),
        "macos-deps.sh must apply the SDL3 display HDR state patch"
    );
}

/// The report: an HDR stream showed "Cannot show d3d11 pictures". Needs a Direct3D 11 display.
#[cfg(windows)]
#[test]
#[ignore = "requires a Direct3D 11 display"]
fn sdl_makes_a_p010_texture_in_the_pq_colorspace_we_choose() {
    let _guard = crate::sdl::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // SAFETY: This test owns SDL and all its resources on one thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
        SDL_SetHint(SDL_HINT_RENDER_DRIVER, c"direct3d11".as_ptr());
        let window = SDL_CreateWindow(c"HDR texture test".as_ptr(), 128, 64, SDL_WINDOW_HIDDEN);
        let renderer = crate::sdl::create_renderer(window, true);
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        let make = |space: SDL_Colorspace| {
            let metadata = nightjar_core::control::HdrMetadata {
                max_display_luminance: 1000,
                ..Default::default()
            };
            let mut texture = VideoTexture {
                hdr_frame: true,
                hdr_mode: Some(true),
                hdr_metadata: Some(metadata),
                ..Default::default()
            };
            // A white level of 2.5 is 200 nits, so a 1000-nit peak is 5x headroom.
            let made = texture.ensure(renderer, SDL_PIXELFORMAT_P010, 1920, 1080, space, 2.5);
            let failure = texture.failure.take();
            let properties = if made {
                SDL_GetTextureProperties(texture.texture)
            } else {
                SDL_PropertiesID(0)
            };
            let white =
                SDL_GetFloatProperty(properties, SDL_PROP_TEXTURE_SDR_WHITE_POINT_FLOAT, 0.0);
            let headroom =
                SDL_GetFloatProperty(properties, SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT, 0.0);
            texture.destroy();
            (made, failure, white, headroom)
        };
        let (made, why, white, headroom) = make(colorspace(&frame(16, 9, 1)));
        assert!(made, "{why:?}");
        assert_eq!(
            (white, headroom),
            (200.0, 5.0),
            "the texture must keep the display's white and the peak"
        );
        let (made, why, ..) = make(SDL_COLORSPACE_HDR10);
        assert!(
            !made,
            "SDL accepts an RGB colorspace for P010 now; the HDR10 workaround is unnecessary"
        );
        assert!(why.is_some_and(|why| why.contains("YUV colorspace")));
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_Quit();
    }
}

#[test]
fn the_pyrowave_stage_timers_survive_destroying_the_texture() {
    let mut texture = VideoTexture::default();
    texture.pyrowave_stages.add(0, std::time::Instant::now());
    texture.pyrowave_stages.commit();
    texture.destroy();
    assert_eq!(texture.pyrowave_stages.frames(), 1);
    assert!(texture.pyrowave_stages.summary().is_some());
}

#[test]
fn scaling_matches_android_fit_fill_stretch_native_and_top_alignment() {
    use crate::config::VideoScaling::*;
    for (mode, top, expected) in [
        (Fit, false, [0.0, 152.0, 1280.0, 720.0]),
        (Fit, true, [0.0, 0.0, 1280.0, 720.0]),
        (Fill, false, [-270.0, 0.0, 1820.0, 1024.0]),
        (Fill, true, [-270.0, 0.0, 1820.0, 1024.0]),
        (Stretch, true, [0.0, 0.0, 1280.0, 1024.0]),
        (Native, false, [-320.0, -28.0, 1920.0, 1080.0]),
        (Native, true, [-320.0, 0.0, 1920.0, 1080.0]),
    ] {
        let r = viewport((1920, 1080), (1280, 1024), mode, top);
        assert_eq!([r.x, r.y, r.w, r.h], expected);
    }
    let r = viewport((0, 0), (1280, 1024), Native, true);
    assert_eq!([r.x, r.y, r.w, r.h], [0.0, 0.0, 1280.0, 1024.0]);
}

// Issue 120 on every platform's plane pass (the Vulkan `planesDirect` too): only a picture the
// display shows at its own size skips the video texture.
#[test]
fn only_a_picture_at_the_displays_own_size_skips_the_video_texture() {
    let fit = |picture, area| viewport(picture, area, crate::config::VideoScaling::Fit, false);
    assert!(draws_one_to_one(
        &fit((1920, 1080), (1920, 1080)),
        (1920, 1080)
    ));
    assert!(
        draws_one_to_one(&fit((1920, 1080), (1920, 1200)), (1920, 1080)),
        "letterboxed at its own size"
    );
    assert!(
        !draws_one_to_one(&fit((1280, 720), (1920, 1080)), (1280, 720)),
        "upscaled"
    );
    assert!(
        !draws_one_to_one(&fit((2560, 1440), (1920, 1080)), (2560, 1440)),
        "downscaled"
    );
}

#[test]
fn letterbox_keeps_the_aspect_ratio() {
    let r = letterbox((1920, 1080), (2560, 1600));
    assert_eq!((r.x, r.y, r.w, r.h), (0.0, 80.0, 2560.0, 1440.0));
    let r = letterbox((1920, 1080), (1920, 1080));
    assert_eq!((r.x, r.y, r.w, r.h), (0.0, 0.0, 1920.0, 1080.0));
    let r = letterbox((1280, 1024), (1920, 1080));
    assert_eq!((r.w, r.h), (1350.0, 1080.0));
}

#[test]
fn a_padded_av1_picture_is_drawn_without_its_padding() {
    // AMD's AV1 encoder codes a 2184x1968 stream as 2240x1968 (rust/PERFORMANCE_WORK.md).
    let video = holding((2240, 1968), (2184, 1968));
    assert_eq!(video.size(), (2184, 1968));
    let enlarged = letterbox(video.size(), (4368, 3936));
    let source = video
        .source_rect(video.texture, &enlarged)
        .expect("SDL draws part of the texture");
    assert_eq!(
        (source.x, source.y, source.w, source.h),
        (0.0, 0.0, 2183.5, 1968.0),
        "the 56 padding columns stay out, half a texel in"
    );
    assert!(
        video
            .source_rect(
                std::ptr::NonNull::<SDL_Texture>::dangling()
                    .as_ptr()
                    .wrapping_add(1),
                &enlarged,
            )
            .is_none(),
        "an upscaled or enhanced texture is all picture"
    );
    // Every scaling mode places the stream's size: Fit fills a window of its aspect ratio.
    let fit = viewport(
        video.size(),
        (1092, 984),
        crate::config::VideoScaling::Fit,
        false,
    );
    assert_eq!((fit.x, fit.y, fit.w, fit.h), (0.0, 0.0, 1092.0, 984.0));
    let fill = viewport(
        video.size(),
        (1092, 984),
        crate::config::VideoScaling::Fill,
        false,
    );
    assert_eq!((fill.w, fill.h), (1092.0, 984.0));
    // 1920x1080 is coded as 1920x1082.
    let video = holding((1920, 1082), (1920, 1080));
    assert_eq!(video.size(), (1920, 1080));
    assert_eq!(
        video
            .source_rect(video.texture, &fit)
            .map(|rect| (rect.w, rect.h)),
        Some((1920.0, 1080.0))
    );
}

#[test]
fn padded_video_keeps_the_same_grid_for_plain_lut_warp_and_motion_cover() {
    use crate::stream::{frame_warp_v2::Fill, lut::uv_rect_for_crop};

    let mut video = holding((1920, 1088), (1920, 1080));
    let dst = letterbox(video.size(), video.size());
    let src = video.source_rect(video.texture, &dst).unwrap();
    assert_eq!((src.w, src.h), (dst.w, dst.h));
    let uv = uv_rect_for_crop(1920.0, 1088.0, Some(&src));
    assert_eq!(uv, [0.0, 0.0, 1.0, 1080.0 / 1088.0]);
    // Force the same mesh that both predictors use, even though a zero move normally
    // short-circuits to the plain SDL draw. Include the unmoving HUD.
    let mesh = &mut video.warp_mesh;
    mesh.build(
        [0.0; 2],
        nightjar_core::frame_warp::FLAT,
        [0.0; 2],
        &[[0.25, 0.25, 0.75, 0.75]],
        Fill::of([0.0; 4]),
    );
    let (vertices, _) = mesh.geometry(src, (1920.0, 1088.0), dst);
    assert!(!vertices.is_empty());
    for v in vertices {
        assert!((v.tex_coord.x * 1920.0 - v.position.x).abs() < 0.001);
        assert!((v.tex_coord.y * 1088.0 - v.position.y).abs() < 0.001);
    }
    for (w, h, expected) in [
        (960.0, 540.0, 1080.0),
        (3840.0, 1080.0, 1080.0),
        (1920.0, 2160.0, 1079.5),
        (3840.0, 2160.0, 1079.5),
    ] {
        let rect = video
            .source_rect(video.texture, &SDL_FRect { w, h, ..dst })
            .unwrap();
        assert_eq!((rect.w, rect.h), (1920.0, expected));
        assert!(rect.h * (h - 0.5) / h <= 1079.5);
    }
}

#[test]
fn a_picture_of_the_stream_size_or_smaller_is_drawn_whole() {
    for (texture, stream) in [
        ((1920, 1080), (1920, 1080)),
        ((2184, 1968), (2184, 1968)),
        ((1280, 720), (1920, 1080)),
        ((2560, 1440), (1920, 1080)),
    ] {
        let video = holding(texture, stream);
        assert_eq!(video.size(), texture, "{texture:?} for a {stream:?} stream");
        assert!(
            video
                .source_rect(video.texture, &letterbox(stream, texture))
                .is_none(),
            "SDL draws the whole texture, as before"
        );
    }
    // No stream size known: no crop.
    assert_eq!(holding((2240, 1968), (0, 0)).size(), (2240, 1968));
    // A visible part never reaches past the texture.
    assert_eq!(visible_part((2184, 1968), (2184, 1960)), None);
}

#[test]
fn a_new_texture_drops_the_crop() {
    let mut video = holding((2240, 1968), (2184, 1968));
    video.texture = std::ptr::null_mut();
    video.destroy();
    assert_eq!(video.visible, None);
}

#[test]
fn an_uploaded_padded_picture_is_shown_without_its_padding() {
    // A real decoded 256x256 picture through `upload` on a software renderer (no window), as a
    // 248x248 stream's picture with its padding.
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: SDL calls on a surface and renderer made and used on this thread.
    unsafe {
        let surface = SDL_CreateSurface(256, 256, SDL_PIXELFORMAT_RGBA32);
        assert!(!surface.is_null(), "{}", crate::sdl::error());
        let renderer = SDL_CreateSoftwareRenderer(surface);
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        let mut video = VideoTexture::new(true, false);
        let mut picture = decoded(0);
        picture.setup.chroma_packing = 0;
        let coded = picture
            .picture
            .frame()
            .map(|frame| (frame.info().width, frame.info().height))
            .unwrap();
        assert_eq!(coded, (256, 256));
        picture.visible = Some(nightjar_core::video::crop::visible_size(
            coded,
            &[(248, 248)],
        ));
        assert!(video.upload(renderer, &picture), "{:?}", video.failure);
        assert_eq!(video.size(), (248, 248));
        let dst = letterbox(video.size(), coded);
        let rect = video
            .source_rect(video.texture, &dst)
            .expect("SDL draws part of the texture");
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (0.0, 0.0, 247.5, 247.5));
        // A picture of the stream's size is drawn whole.
        picture.visible = Some(coded);
        assert!(video.upload(renderer, &picture), "{:?}", video.failure);
        assert_eq!(video.size(), coded);
        assert!(video.source_rect(video.texture, &dst).is_none());
        // A PyroWave or packed picture is never cropped by it.
        picture.setup.chroma_packing = 1;
        picture.visible = Some((248, 248));
        video.upload(renderer, &picture);
        assert_ne!(video.size(), (248, 248));
        video.destroy();
        SDL_DestroyRenderer(renderer);
        SDL_DestroySurface(surface);
    }
}

#[cfg(windows)]
#[test]
fn the_direct_pass_reads_only_the_stream_part_of_a_padded_picture() {
    let mut video = holding((2240, 1968), (2184, 1968));
    video.d3d11_picture = true;
    video.copied = true;
    video.d3d11 = std::ptr::NonNull::<c_void>::dangling().as_ptr();
    // The pass's shader samples `picture / textureSize` of the 2240-wide texture.
    assert_eq!(
        video.picture().map(|picture| picture.size),
        Some((2184, 1968))
    );
    assert_eq!(
        video.enhance_source().map(|source| source.picture),
        Some((2184, 1968))
    );
}

#[cfg(windows)]
#[test]
fn an_hdr_stream_is_pq_without_a_pq_transfer_in_the_bitstream() {
    use crate::stream::direct::Transfer::{Pq, Sdr};
    // The host's HDR mode decides, not the VUI: a host that leaves the transfer out still streams PQ.
    assert_eq!(
        picture_transfer(SDL_PIXELFORMAT_P010, Some(true), false, false, false),
        Pq
    );
    // Before the HDR mode arrives, the negotiated HDR or the PQ transfer decides.
    assert_eq!(
        picture_transfer(SDL_PIXELFORMAT_P010, None, true, false, false),
        Pq
    );
    assert_eq!(
        picture_transfer(SDL_PIXELFORMAT_P010, None, false, true, false),
        Pq
    );
    // 10-bit SDR, and HDR mode off, are not PQ.
    assert_eq!(
        picture_transfer(SDL_PIXELFORMAT_P010, None, false, false, false),
        Sdr
    );
    assert_eq!(
        picture_transfer(SDL_PIXELFORMAT_P010, Some(false), true, true, false),
        Sdr
    );
    // An 8-bit picture is never PQ.
    assert_eq!(
        picture_transfer(SDL_PIXELFORMAT_NV12, Some(true), true, true, false),
        Sdr
    );
}

#[cfg(windows)]
#[test]
fn an_hlg_picture_is_hlg_on_every_path_never_pq() {
    use crate::stream::direct::Transfer::{Hlg, Pq, Sdr};
    // The HLG transfer in the VUI makes the picture HLG, with or without the host's HDR mode
    // or negotiated HDR, 10-bit or 8-bit.
    for (hdr_mode, hdr_stream) in [
        (Some(true), true),
        (None, true),
        (None, false),
        (Some(true), false),
    ] {
        assert_eq!(
            picture_transfer(SDL_PIXELFORMAT_P010, hdr_mode, hdr_stream, false, true),
            Hlg,
            "{hdr_mode:?} {hdr_stream}"
        );
        assert_eq!(
            picture_transfer(SDL_PIXELFORMAT_NV12, hdr_mode, hdr_stream, false, true),
            Hlg,
            "{hdr_mode:?} {hdr_stream}"
        );
    }
    assert!(shows_hdr(None, false, TRC_HLG), "HLG is HDR");
    // The host's HDR mode off still means SDR, as it does for PQ.
    assert_eq!(
        picture_transfer(SDL_PIXELFORMAT_P010, Some(false), true, false, true),
        Sdr
    );
    // SDL's shaders know no HLG: whatever it is in, SDL gets the pass's conversion.
    assert!(sdl_needs_rgb(SDL_PIXELFORMAT_P010, Hlg) && sdl_needs_rgb(SDL_PIXELFORMAT_NV12, Hlg));
    assert!(!sdl_needs_rgb(SDL_PIXELFORMAT_P010, Pq));
    // And the picture counts as HDR (upscaler gate, HDR output check).
    let texture = VideoTexture {
        hlg_frame: true,
        ..Default::default()
    };
    assert!(texture.is_hdr());
    assert_eq!(texture.transfer(), Sdr, "no picture format yet");
    let texture = VideoTexture {
        hlg_frame: true,
        format: SDL_PIXELFORMAT_P010,
        ..Default::default()
    };
    assert_eq!(texture.transfer(), Hlg);
}

#[test]
fn native_pictures_route_hlg_by_kind_and_leave_sdr_pq_unspecified_unchanged() {
    use super::super::upload::{NativePictureKind, NativePictureRoute, native_picture_route};
    // Transfer 18 (HLG) is the only transfer that changes a native picture's
    // route, and each kind takes the HLG draw its downstream already makes;
    // SDR (1), PQ (16) and unspecified (0) keep the ordinary sampled, copied
    // or imported route on every kind, exactly as before.
    let kinds = [
        (NativePictureKind::Vk, NativePictureRoute::HlgPlanes),
        (NativePictureKind::D3d12, NativePictureRoute::HlgCopied),
        (NativePictureKind::V4l2, NativePictureRoute::HlgImported),
        (NativePictureKind::Vaapi, NativePictureRoute::HlgImported),
    ];
    for (kind, hlg_route) in kinds {
        assert_eq!(
            native_picture_route(kind, TRC_HLG),
            hlg_route,
            "{kind:?} HLG takes its HLG route"
        );
        for trc in [1, TRC_PQ, 0] {
            assert_eq!(
                native_picture_route(kind, trc),
                NativePictureRoute::Normal,
                "{kind:?} transfer {trc} keeps the ordinary route"
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn sdl_gets_rgb_exactly_when_its_shaders_would_decode_the_picture_wrongly() {
    use crate::stream::direct::Transfer::{Pq, Sdr};
    // SDL decodes P010 as PQ and NV12 as gamma: every case of the one decision.
    for (format, hdr_mode, hdr_stream, hdr_frame) in [
        (SDL_PIXELFORMAT_P010, Some(true), false, false),
        (SDL_PIXELFORMAT_P010, None, false, false),
        (SDL_PIXELFORMAT_P010, Some(false), true, true),
        (SDL_PIXELFORMAT_NV12, Some(true), true, true),
        (SDL_PIXELFORMAT_NV12, None, false, false),
    ] {
        let transfer = picture_transfer(format, hdr_mode, hdr_stream, hdr_frame, false);
        let sdl_decodes_pq = format == SDL_PIXELFORMAT_P010;
        assert_eq!(
            sdl_needs_rgb(format, transfer),
            sdl_decodes_pq != (transfer == Pq),
            "{} {hdr_mode:?} {hdr_stream} {hdr_frame}",
            format.0
        );
    }
    // 10-bit SDR is the case: converted, not shown as PQ.
    assert!(sdl_needs_rgb(SDL_PIXELFORMAT_P010, Sdr));
    assert!(!sdl_needs_rgb(SDL_PIXELFORMAT_P010, Pq));
    assert!(!sdl_needs_rgb(SDL_PIXELFORMAT_NV12, Sdr));
}

#[test]
fn failed_upload_preserves_visible_crop_while_texture_survives() {
    // T7-7: re-running or failing upload while the prior texture stays alive must not wipe crop.
    assert_eq!(
        visible_after_upload(
            Some((1920, 1080)),
            Some((1920, 1080)),
            false,
            true,
            (1920, 1088),
            true
        ),
        Some((1920, 1080))
    );
    // Without a live texture, crop clears to None.
    assert_eq!(
        visible_after_upload(
            Some((1920, 1080)),
            Some((1920, 1080)),
            false,
            true,
            (1920, 1088),
            false
        ),
        None
    );
    // Successful plain upload updates visible crop normally.
    assert_eq!(
        visible_after_upload(None, Some((1920, 1080)), true, true, (1920, 1088), true),
        Some((1920, 1080))
    );
    assert_eq!(
        visible_after_upload(
            Some((1920, 1080)),
            Some((1920, 1088)),
            true,
            true,
            (1920, 1088),
            true
        ),
        None
    );
}

#[test]
fn planes_mode_mismatch_detects_vulkan_and_semi_planar_hlg_transitions() {
    // T7-18: FRAME_VULKAN and semi-planar HLG share identical shader parameters, so mode
    // transitions must force recreating PlanesPass.
    assert!(planes_mode_mismatch(
        Some(PlanesMode::Vulkan),
        PlanesMode::SemiPlanar
    ));
    assert!(planes_mode_mismatch(
        Some(PlanesMode::SemiPlanar),
        PlanesMode::Vulkan
    ));
    assert!(planes_mode_mismatch(
        Some(PlanesMode::PyroWave),
        PlanesMode::Planar
    ));
    assert!(!planes_mode_mismatch(
        Some(PlanesMode::Vulkan),
        PlanesMode::Vulkan
    ));
    assert!(
        planes_mode_mismatch(Some(PlanesMode::VulkanSampled), PlanesMode::Vulkan),
        "native Vulkan sampled-only -> FFmpeg Vulkan must mismatch so copy planes are recreated"
    );
    assert!(
        planes_mode_mismatch(Some(PlanesMode::Vulkan), PlanesMode::VulkanSampled),
        "FFmpeg Vulkan -> native Vulkan sampled-only must mismatch so sampled-only pass replaces copy pass"
    );
    assert!(planes_mode_mismatch(
        Some(PlanesMode::VulkanSampled),
        PlanesMode::SemiPlanar
    ));
    assert!(!planes_mode_mismatch(
        Some(PlanesMode::VulkanSampled),
        PlanesMode::VulkanSampled
    ));
    assert!(!planes_mode_mismatch(None, PlanesMode::SemiPlanar));
}

#[test]
fn invalidated_planes_are_not_restored_after_failed_upload() {
    // T7-3: when a failed upload invalidated previously sampled/held planes (`held == false`),
    // `planes_after_upload` must drop `planes_pending` rather than restoring stale parameters.
    let params = [1920, 1080, 1920, 1080, 0, 3, 256, 1.0f32.to_bits()];
    assert_eq!(
        planes_after_upload(false, None, Some(params), false, Some(params)),
        None
    );
    assert_eq!(
        planes_after_upload(false, None, Some(params), true, Some(params)),
        Some(params)
    );
}

#[test]
fn a_duo_draws_a_picture_of_the_screens_size_pixel_for_pixel_and_fits_every_other() {
    use crate::config::VideoScaling::{Fill, Fit, Native};
    let (inner, outer) = ((2670, 1878), (2034, 1398));
    let on = |picture, area| super::super::geometry::duo_scaling(picture, area, Fit);
    for picture in [(2670, 1808), (2656, 1808), inner] {
        assert_eq!(on(picture, inner), Native, "{picture:?} open");
    }
    for picture in [(2560, 1600), (2560, 1440), (2670, 1808), inner] {
        assert_eq!(
            on(picture, outer),
            Fit,
            "{picture:?} shrinks on the outer screen"
        );
        assert_eq!(
            on(picture, (inner.1, inner.0)),
            Fit,
            "{picture:?} shrinks on the upright screen"
        );
    }
    for area in [inner, outer] {
        assert_eq!(on((1920, 1080), area), Fit, "1080p still grows");
    }
    assert_eq!(
        super::super::geometry::duo_scaling(inner, inner, Fill),
        Fill,
        "only Fit"
    );
    // 16:10 fills the open screen's width.
    assert_eq!(on((2560, 1600), inner), Fit);
    let r = viewport((2560, 1600), inner, on((2560, 1600), inner), false);
    assert_eq!((r.x, r.y, r.w, r.h), (0.0, 104.0, 2670.0, 1669.0));
    // The size the Resolution list offers on Duo: as wide as the screen, bars above and below only.
    let r = viewport((2670, 1808), inner, on((2670, 1808), inner), false);
    assert_eq!((r.x, r.y, r.w, r.h), (0.0, 35.0, 2670.0, 1808.0));
}

#[test]
fn explicit_sdr_survives_hdr_negotiation_in_the_plane_shader() {
    for trc in [0, 1, 2, 14, 16, 18] {
        let info = FrameInfo {
            kind: media::FRAME_YUV420P10,
            ..frame(trc, 9, 1)
        };
        let hdr = picture_hdr(None, true, trc);
        let params = planar_parameters(
            &info,
            media::PlanarLayout::of(&info).unwrap(),
            hdr,
            80.0,
            1.0,
        );
        assert_eq!(params[6] & 2 != 0, !matches!(trc, 1 | 14));
        assert_eq!(params[6] & 128 != 0, trc == 18);
        assert!(picture_hdr(Some(true), false, trc));
        assert!(!picture_hdr(Some(false), true, trc));
        #[cfg(windows)]
        {
            let video = VideoTexture {
                format: SDL_PIXELFORMAT_P010,
                hdr_frame: hdr_pq_frame(hdr, &info),
                hlg_frame: trc == 18,
                ..VideoTexture::new(false, true)
            };
            assert_eq!(
                video.transfer() == crate::stream::direct::Transfer::Sdr,
                matches!(trc, 1 | 14)
            );
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs Vulkan and SDL's offscreen video driver"]
fn padded_stripes_reach_the_screen_at_full_contrast() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Red and green alternate separately. Only padding has blue.
    let pixels: Vec<_> = (0..1920 * 1088)
        .map(|i| {
            if i >= 1920 * 1080 {
                [255u8, 0, 255, 255]
            } else {
                [(i % 2 * 255) as u8, (i / 1920 % 2 * 255) as u8, 0, 255]
            }
        })
        .collect();
    // SAFETY: all SDL resources are local to this thread and outlive their draws.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"offscreen".as_ptr());
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
        let window = SDL_CreateWindow(c"Crop".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
        let renderer = SDL_CreateRenderer(window, c"gpu".as_ptr());
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        let mut video = holding((1920, 1088), (1920, 1080));
        video.texture = SDL_CreateTexture(
            renderer,
            SDL_PIXELFORMAT_RGBA32,
            SDL_TEXTUREACCESS_STATIC,
            1920,
            1088,
        );
        assert!(SDL_UpdateTexture(
            video.texture,
            std::ptr::null(),
            pixels.as_ptr().cast(),
            1920 * 4
        ));
        assert!(SDL_SetTextureScaleMode(video.texture, SDL_SCALEMODE_LINEAR));
        for (h, shift) in [(1080, 0.0), (2160, 0.0), (1080, -0.4)] {
            let target = SDL_CreateTexture(
                renderer,
                SDL_PIXELFORMAT_RGBA32,
                SDL_TEXTUREACCESS_TARGET,
                1920,
                h,
            );
            assert!(SDL_SetRenderTarget(renderer, target));
            let dst = SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: h as f32,
            };
            video.warp.shift = [0.0, shift / 1080.0];
            assert!(video.draw(renderer, &dst));
            let read = SDL_RenderReadPixels(renderer, std::ptr::null());
            assert!(!read.is_null(), "{}", crate::sdl::error());
            let pixel = |x, y| {
                let (mut r, mut g, mut b, mut a) = (0, 0, 0, 0);
                assert!(SDL_ReadSurfacePixel(
                    read, x, y, &mut r, &mut g, &mut b, &mut a
                ));
                [r, g, b]
            };
            let center = [pixel(960, 540), pixel(961, 541)];
            let last = pixel(1919, h - 1);
            eprintln!("height {h} shift {shift}: center {center:?}, last {last:?}");
            if shift != 0.0 {
                assert!(center[0][1].abs_diff(102) <= 1);
                assert_eq!(last[1], 255);
            } else if h == 1080 {
                assert_eq!(center, [[0, 0, 0], [255, 255, 0]]);
            }
            assert_eq!(last[0], 255);
            assert_eq!(last[2], 0);
            SDL_DestroySurface(read);
            assert!(SDL_SetRenderTarget(renderer, std::ptr::null_mut()));
            SDL_DestroyTexture(target);
        }
        video.destroy();
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs Vulkan and SDL's offscreen video driver"]
fn padded_chroma_and_fractional_warp_stop_at_the_last_visible_sample() {
    let _sdl = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: all SDL resources and uploads are local to the test thread.
    unsafe {
        SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"offscreen".as_ptr());
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
        let window = SDL_CreateWindow(c"Padding".as_ptr(), 64, 64, SDL_WINDOW_HIDDEN);
        let renderer = SDL_CreateRenderer(window, c"gpu".as_ptr());
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        let dst = letterbox((1920, 1080), (1920, 1080));
        let target = SDL_CreateTexture(
            renderer,
            SDL_PIXELFORMAT_RGBA32,
            SDL_TEXTUREACCESS_TARGET,
            1920,
            1080,
        );
        assert!(SDL_SetRenderTarget(renderer, target));
        for (format, space, codes, bytes) in [
            (
                SDL_PIXELFORMAT_NV12,
                SDL_COLORSPACE_BT709_LIMITED,
                [96, 108, 174],
                1,
            ),
            (
                SDL_PIXELFORMAT_P010,
                SDL_COLORSPACE_BT2020_LIMITED,
                [68, 122, 136],
                2,
            ),
        ] {
            for width in [1920, 1936] {
                // Alternate luma in a band, with flat color at the edges and black padding.
                let mut pixels = Vec::<u8>::new();
                for y in 0..1088 * 3 / 2 {
                    for x in 0..width {
                        let code = if y < 1088 {
                            if y >= 1080 || x >= 1920 {
                                16
                            } else if (400..800).contains(&x) && y % 2 == 1 {
                                32
                            } else {
                                codes[0]
                            }
                        } else if y < 1088 + 540 && x < 1920 {
                            codes[1 + x as usize % 2]
                        } else {
                            128
                        };
                        if bytes == 2 {
                            pixels.push(0);
                        }
                        pixels.push(code);
                    }
                }
                let mut video = holding((width, 1088), (1920, 1080));
                let props = SDL_CreateProperties();
                for (key, value) in [
                    (SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, i64::from(width)),
                    (SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, 1088),
                    (SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER, i64::from(format.0)),
                    (
                        SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                        i64::from(space.0),
                    ),
                ] {
                    SDL_SetNumberProperty(props, key, value);
                }
                video.texture = SDL_CreateTextureWithProperties(renderer, props);
                SDL_DestroyProperties(props);
                assert!(!video.texture.is_null(), "{}", crate::sdl::error());
                assert!(SDL_UpdateTexture(
                    video.texture,
                    std::ptr::null(),
                    pixels.as_ptr().cast(),
                    width * bytes
                ));
                assert!(SDL_SetTextureScaleMode(video.texture, SDL_SCALEMODE_LINEAR));
                for (shift, flip) in [(0.0, false), (-0.4, false), (0.0, true)] {
                    video.warp.shift = [shift / dst.w, shift / dst.h];
                    if flip {
                        let src = video.source_rect(video.texture, &dst);
                        assert!(crate::stream::frame_warp::render_flipped(
                            renderer,
                            video.texture,
                            src.as_ref(),
                            &dst,
                            &mut video.warp_mesh,
                        ));
                    } else {
                        assert!(video.draw(renderer, &dst));
                    }
                    let read = SDL_RenderReadPixels(renderer, std::ptr::null());
                    assert!(!read.is_null(), "{}", crate::sdl::error());
                    let pixel = |x, y| {
                        let (mut r, mut g, mut b, mut a) = (0, 0, 0, 0);
                        assert!(SDL_ReadSurfacePixel(
                            read, x, y, &mut r, &mut g, &mut b, &mut a
                        ));
                        [r, g, b]
                    };
                    let reference = pixel(960, 540);
                    if shift == 0.0 {
                        let stripe = |row| {
                            if flip {
                                pixel(1319, 1079 - row)
                            } else {
                                pixel(600, row)
                            }
                        };
                        let dark = stripe(1);
                        assert!(reference[0] > dark[0] + 30);
                        // Only the last row shares its luma sample with the clamped chroma.
                        for row in 0..1079 {
                            let expected = if row % 2 == 0 { reference } else { dark };
                            assert_eq!(stripe(row), expected, "luma stripe at row {row}");
                        }
                    }
                    let (x, y) = if flip { (0, 0) } else { (1919, 1079) };
                    let edge = [pixel(x, 540), pixel(960, y), pixel(x, y)];
                    eprintln!(
                        "bytes={bytes} width={width} shift={shift} flip={flip} center={reference:?} edge={edge:?}"
                    );
                    assert!(reference[0] > reference[2]);
                    for sample in edge {
                        assert!(
                            sample
                                .into_iter()
                                .zip(reference)
                                .all(|(a, b)| a.abs_diff(b) <= 1)
                        );
                    }
                    SDL_DestroySurface(read);
                }
                video.destroy();
            }
        }
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
    }
}
