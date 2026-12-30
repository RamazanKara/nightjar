//! Vulkan video against software decoding, through the presenter: FFmpeg decodes the fixtures on
//! the offscreen "gpu" renderer's own Vulkan device (`crate::vulkan_video`), the presenter samples
//! or copies the picture's two planes (`vulkan_video::Planes`) and draws them with the plane
//! shader, and the result must match the software decoder's picture drawn the way the presenter
//! draws it. These need a Vulkan device with video decoding (ANV only with `ANV_VIDEO_DECODE=1`) and
//! SDL's offscreen video driver, so they are ignored; run them one at a time:
//! `ANV_VIDEO_DECODE=1 cargo test -p nightjar-desktop -- --ignored --test-threads=1
//! stream::vulkan_tests_unix`.

use std::ptr;
use std::sync::{Mutex, MutexGuard};

use nightjar_core::sdp::{
    VIDEO_FORMAT_H264_HIGH8_444, VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10,
    VIDEO_FORMAT_H265_REXT8_444,
};
use nightjar_core::session::VideoSetup;
use sdl3_sys::everything::*;

use crate::media::{self, Codec, Hardware, Pictures, Received, VideoDecoder};
use crate::stream::pipeline::Decoded;
use crate::stream::present::VideoTexture;

static GPU: Mutex<()> = Mutex::new(());

fn gpu_lock() -> MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

/// A hidden window with the "gpu" renderer on SDL's offscreen video driver, made as the client
/// makes it for Vulkan video: with the video extensions and SDL's decode queues.
struct Rig {
    window: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
}

impl Rig {
    fn new() -> Self {
        // SAFETY: Plain SDL calls on objects made here.
        unsafe {
            SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"offscreen".as_ptr());
            assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
            let window = SDL_CreateWindow(c"Vulkan video".as_ptr(), 640, 360, SDL_WINDOW_HIDDEN);
            let renderer = crate::sdl::create_renderer_for(window, true, false, true);
            assert!(!renderer.is_null(), "{}", crate::sdl::error());
            assert_eq!(
                crate::sdl::renderer_name(renderer),
                "gpu",
                "Vulkan video needs the SDL GPU renderer"
            );
            Self { window, renderer }
        }
    }

    /// The renderer's SDL GPU device, which FFmpeg decodes on.
    fn device(&self) -> *mut std::ffi::c_void {
        crate::sdl::renderer_pointer(self.renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // SAFETY: Objects made in `new`.
        unsafe {
            SDL_DestroyRenderer(self.renderer);
            SDL_DestroyWindow(self.window);
            SDL_Quit();
        }
    }
}

struct Case {
    name: &'static str,
    codec: Codec,
    bin: &'static [u8],
    format: u32,
    size: i32,
    ten: bool,
    chroma444: bool,
}

/// The 4:2:0 fixtures, 8- and 10-bit (128x128), and the lossless 4:4:4 ones (64x64), which a
/// decoder without those profiles declines before FFmpeg opens.
fn cases() -> [Case; 4] {
    let c = |name, codec, bin, format, size, ten, chroma444| Case {
        name,
        codec,
        bin,
        format,
        size,
        ten,
        chroma444,
    };
    [
        c(
            "HEVC 4:2:0 8-bit",
            Codec::Hevc,
            &include_bytes!("../../../../app/src/main/assets/packed444/hevc-8.bin")[..],
            VIDEO_FORMAT_H265,
            256,
            false,
            false,
        ),
        c(
            "HEVC 4:2:0 10-bit",
            Codec::Hevc,
            &include_bytes!("../../../../app/src/main/assets/packed444/hevc-10.bin")[..],
            VIDEO_FORMAT_H265_MAIN10,
            256,
            true,
            false,
        ),
        c(
            "H.264 4:4:4 8-bit",
            Codec::H264,
            &include_bytes!("../../tests/fixtures/h264-444-8.bin")[..],
            VIDEO_FORMAT_H264_HIGH8_444,
            64,
            false,
            true,
        ),
        c(
            "HEVC 4:4:4 8-bit",
            Codec::Hevc,
            &include_bytes!("../../tests/fixtures/hevc-444-8.bin")[..],
            VIDEO_FORMAT_H265_REXT8_444,
            64,
            false,
            true,
        ),
    ]
}

/// The colour a picture is drawn in: its range, matrix and transfer (FFmpeg's values), set on the
/// decoded frame as a stream's VUI would, and whether the presenter shows HDR.
#[derive(Clone, Copy, Debug)]
struct Look {
    name: &'static str,
    range: i32,
    space: i32,
    trc: i32,
    hdr: bool,
    centred: bool,
}

const LIMITED: i32 = 1;
const FULL: i32 = 2;
const BT709: i32 = 1;
const BT2020: i32 = 9;
const HLG: i32 = 18;

/// SDR in both ranges for every fixture, and for 10-bit pictures also BT.2020 HLG shown in an HDR
/// stream. HDR10 (PQ) is not among them: the presenter refuses a PQ picture without an HDR
/// output, which SDL's offscreen driver never has.
fn looks(ten: bool) -> Vec<Look> {
    let l = |name, range, space, trc, hdr| Look {
        name,
        range,
        space,
        trc,
        hdr,
        centred: false,
    };
    let mut looks = vec![
        l("SDR limited", LIMITED, BT709, BT709, false),
        l("SDR full", FULL, BT709, BT709, false),
    ];
    if ten {
        looks.extend([
            l("HLG limited", LIMITED, BT2020, HLG, true),
            l("HLG full", FULL, BT2020, HLG, true),
        ]);
    }
    looks
}

/// A decoder of `case` with `hardware` (required, so a decoder that would fall back to software
/// says why instead) and its first picture, tagged with `look`. The decoder lives as long as the
/// picture.
fn decode(
    case: &Case,
    hardware: Hardware,
    look: Look,
) -> Result<(VideoDecoder, media::Frame), String> {
    let pictures = Pictures {
        ten_bit: case.ten,
        chroma444: case.chroma444,
        packed: false,
        waiting: 0,
        vaapi_node: media::VaapiNode::Default,
        width: case.size.max(0) as u32,
        height: case.size.max(0) as u32,
        probe_only: false,
    };
    let mut decoder = match hardware {
        Hardware::None => VideoDecoder::open(case.codec, hardware, 1, false)?,
        hardware => VideoDecoder::open_for(case.codec, pictures, hardware, 1, true)?,
    };
    let status = decoder.send(case.bin, 0);
    if status < 0 {
        return Err(format!("the decoder rejected the fixture ({status})"));
    }
    let frame = match decoder.receive() {
        Received::Frame(frame) => frame,
        Received::None => return Err("the decoder made no picture of the fixture".into()),
        Received::Error => return Err("the decoder failed on the fixture".into()),
    };
    tag(&frame, look);
    Ok((decoder, frame))
}

fn tag(frame: &media::Frame, look: Look) {
    // SAFETY: The live frame, owned by `frame`; only its colour fields change.
    unsafe {
        let raw = frame.raw_ptr().expect("test frame has AVFrame");
        (*raw).color_range = look.range as _;
        (*raw).colorspace = look.space as _;
        (*raw).color_trc = look.trc as _;
        if look.centred {
            (*raw).chroma_location = crate::media::ffi::AVCHROMA_LOC_CENTER;
        }
    }
}

fn decoded(frame: media::Frame, case: &Case) -> Decoded {
    let setup = VideoSetup {
        format: case.format,
        width: case.size,
        height: case.size,
        fps: 60,
        chroma_packing: 0,
        logical_width: case.size,
        logical_height: case.size,
        color_space: 1,
        color_range: 0,
    };
    frame_decoded(frame, setup)
}

fn frame_decoded(frame: media::Frame, setup: VideoSetup) -> Decoded {
    Decoded {
        picture: media::Picture::Frame(frame),
        setup,
        rtp: 0,
        number: 0,
        receive_us: 0,
        enqueue_us: 0,
        input_us: 0,
        ready_us: 0,
        host_latency: 0,
        capture_start_host_us: 0,
        early: 0,
        first_block_us: 0,
        visible: None,
    }
}

/// Uploads `decoded` the way the presenter does, materializes the texture the way the
/// presenter does (`sdl_texture`: a plane picture's planes are only copied/sampled at
/// upload and drawn into the video texture there — reading `texture.texture` directly
/// reads the never-drawn, black texture, which is what made every plane-path picture
/// here read all-zero while its copied planes hashed correct; a picture SDL draws at
/// upload, like a software NV12 one, is already in the texture and `sdl_texture` draws
/// no pending planes for it), draws its texture into an RGBA64F scRGB target of the
/// picture's size, as the presenter draws it into the window, and reads that back as
/// RGBA32F.
fn present(rig: &Rig, texture: &mut VideoTexture, decoded: &Decoded) -> Vec<f32> {
    // SDL's IYUV upload always samples centred chroma on this renderer. For a
    // left-sited 8-bit software reference, use our three-plane pass just as for
    // planar 10-bit samples. The mapped picture always takes the stream path.
    let uploaded = match decoded.picture.frame().map(media::Frame::info) {
        Some(info) if info.kind == media::FRAME_YUV420P && !info.centred_chroma => {
            let layout = media::PlanarLayout {
                width: info.width as u32,
                height: info.height as u32,
                chroma444: false,
                ten_bit: false,
            };
            texture.upload_planar(rig.renderer, &info, layout, 1.0)
        }
        _ => texture.upload(rig.renderer, decoded),
    };
    assert!(
        uploaded,
        "upload failed: {:?} {}",
        texture.failure,
        crate::sdl::error()
    );
    let drawn_texture = texture.sdl_texture(rig.renderer);
    assert!(
        !drawn_texture.is_null(),
        "upload made no texture to draw: {:?}",
        texture.failure
    );
    println!(
        "nightjar-diag2: present: materialized texture {drawn_texture:p} (field {:p}) {}x{}",
        texture.texture, decoded.setup.width, decoded.setup.height
    );
    let (width, height) = (decoded.setup.width, decoded.setup.height);
    // SAFETY: The textures belong to the live renderer; the target and the surfaces are destroyed here.
    unsafe {
        let props = SDL_CreateProperties();
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
            SDL_PIXELFORMAT_RGBA64_FLOAT.0 as i64,
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
            SDL_TEXTUREACCESS_TARGET.0 as i64,
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
            SDL_COLORSPACE_SRGB_LINEAR.0 as i64,
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
            i64::from(width),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
            i64::from(height),
        );
        let target = SDL_CreateTextureWithProperties(rig.renderer, props);
        SDL_DestroyProperties(props);
        assert!(!target.is_null(), "{}", crate::sdl::error());
        assert!(
            SDL_SetRenderTarget(rig.renderer, target),
            "{}",
            crate::sdl::error()
        );
        // Compare visible texels 1:1, without scaling allocation padding into the picture.
        let crop = decoded.visible.map(|(w, h)| {
            assert_eq!(texture.size(), (w, h));
            SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: w as f32,
                h: h as f32,
            }
        });
        assert!(
            SDL_RenderTexture(
                rig.renderer,
                drawn_texture,
                crop.as_ref().map_or(ptr::null(), ptr::from_ref),
                ptr::null(),
            ),
            "{}",
            crate::sdl::error()
        );
        let readback = SDL_RenderReadPixels(rig.renderer, ptr::null());
        assert!(!readback.is_null(), "{}", crate::sdl::error());
        let pixels = SDL_ConvertSurface(readback, SDL_PIXELFORMAT_RGBA128_FLOAT);
        SDL_DestroySurface(readback);
        assert!(!pixels.is_null());
        let mut out = Vec::new();
        for y in 0..(*pixels).h as usize {
            let row = std::slice::from_raw_parts(
                ((*pixels).pixels as *const u8)
                    .add(y * (*pixels).pitch as usize)
                    .cast::<f32>(),
                (*pixels).w as usize * 4,
            );
            out.extend_from_slice(row);
        }
        SDL_DestroySurface(pixels);
        SDL_SetRenderTarget(rig.renderer, ptr::null_mut());
        SDL_DestroyTexture(target);
        out
    }
}

/// The sRGB encoding of a linear value: what an 8-bit display code is made of.
fn encode_sdr(linear: f32) -> f32 {
    let v = linear.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// The PQ encoding of a linear scRGB value (1.0 = 80 nits), what an HDR10 display code is made of.
fn encode_pq(linear: f32) -> f32 {
    let (m1, m2, c1, c2, c3) = (0.159_301_76, 78.843_75, 0.835_937_5, 18.851_563, 18.6875);
    let y = (f64::from(linear) * 80.0 / 10_000.0)
        .clamp(0.0, 1.0)
        .powf(m1);
    ((c1 + c2 * y) / (1.0 + c3 * y)).powf(m2) as f32
}

/// The most the Vulkan picture may differ from the software one, as (largest, root-mean-square) of
/// encoded RGB: the PyroWave GPU path's bounds (`pyrowave/gpu_tests_unix.rs`).
fn bounds(ten: bool) -> (f32, f64) {
    if ten {
        (1.0 / 255.0, 0.001)
    } else {
        (2.5 / 255.0, 0.0025)
    }
}

/// The most the Vulkan picture may be brighter or darker than the software one on average.
const MEAN_LIMIT: f64 = 0.25 / 255.0;

/// Largest, root-mean-square and signed mean (Vulkan minus software) difference of the colour
/// channels, as encoded 0..1 values (PQ for an HDR picture, else sRGB).
fn compare(software: &[f32], vulkan: &[f32], hdr: bool) -> (f32, f64, f64) {
    assert_eq!(software.len(), vulkan.len());
    let encode = if hdr { encode_pq } else { encode_sdr };
    let (mut max, mut squares, mut sum, mut n) = (0.0f32, 0.0f64, 0.0f64, 0usize);
    for (s, v) in software.chunks(4).zip(vulkan.chunks(4)) {
        for k in 0..3 {
            let signed = encode(v[k]) - encode(s[k]);
            max = max.max(signed.abs());
            squares += f64::from(signed).powi(2);
            sum += f64::from(signed);
            n += 1;
        }
    }
    (max, (squares / n as f64).sqrt(), sum / n as f64)
}

/// The picture of `case` in `look`, decoded with `hardware` and drawn by a new texture.
fn picture(rig: &Rig, case: &Case, hardware: Hardware, look: Look) -> Result<Vec<f32>, String> {
    let (_decoder, frame) = decode(case, hardware, look)?;
    let kind = frame.info().kind;
    let vulkan = matches!(hardware, Hardware::Vulkan(_));
    assert!(
        !vulkan || matches!(kind, media::FRAME_VULKAN | media::FRAME_VULKAN444),
        "{}: FFmpeg decoded the fixture in software (frame kind {kind}), not with Vulkan video",
        case.name
    );
    if vulkan {
        use crate::media::ffi::*;
        let expected = match (case.ten, case.chroma444) {
            (false, false) => AV_PIX_FMT_NV12,
            (true, false) => AV_PIX_FMT_P010LE,
            (false, true) => AV_PIX_FMT_NV24,
            (true, true) => AV_PIX_FMT_P410LE,
        };
        // SAFETY: The live Vulkan frame.
        let format = unsafe {
            crate::vulkan_video::sw_format(frame.raw_ptr().expect("test frame has AVFrame"))
        };
        assert_eq!(
            format, expected,
            "{}: the frames context is not in the two-plane format the device was checked for",
            case.name
        );
    }
    let mut texture = VideoTexture::default();
    texture.set_hdr_mode(look.hdr, None);
    Ok(present(rig, &mut texture, &decoded(frame, case)))
}

/// Turns a 10-bit picture of the software decoder into what a hardware one is after it was read
/// into memory: P010, two planes with the samples in the high bits.
fn as_read_back(frame: &media::Frame) {
    use crate::media::ffi::*;
    // SAFETY: the live frame, which nobody else reads; both frames own their planes throughout.
    unsafe {
        let raw = frame
            .raw_ptr()
            .expect("test frame has AVFrame")
            .cast::<AVFrame>();
        let mut planar = av_frame_alloc();
        assert!(!planar.is_null());
        av_frame_move_ref(planar, raw);
        assert_eq!((*planar).format, AV_PIX_FMT_YUV420P10LE as i32);
        (*raw).format = AV_PIX_FMT_P010LE as i32;
        ((*raw).width, (*raw).height) = ((*planar).width, (*planar).height);
        assert!(av_frame_get_buffer(raw, 0) >= 0);
        assert!(av_frame_copy_props(raw, planar) >= 0);
        let (w, h) = ((*raw).width as usize, (*raw).height as usize);
        let at = |frame: *mut AVFrame, plane: usize, x: usize, y: usize| {
            (*frame).data[plane]
                .offset(y as isize * (*frame).linesize[plane] as isize)
                .cast::<u16>()
                .add(x)
        };
        for y in 0..h {
            for x in 0..w {
                *at(raw, 0, x, y) = *at(planar, 0, x, y) << 6;
            }
        }
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                *at(raw, 1, x * 2, y) = *at(planar, 1, x, y) << 6;
                *at(raw, 1, x * 2 + 1, y) = *at(planar, 2, x, y) << 6;
            }
        }
        av_frame_free(&mut planar);
    }
}

/// NVDEC and VAAPI pictures come through memory when they cannot be copied on the graphics card.
/// 10-bit SDR then looked like HDR, far too bright.
#[test]
#[ignore = "needs a Vulkan device and SDL's offscreen driver"]
fn a_ten_bit_picture_read_into_memory_is_the_software_picture() {
    let _lock = gpu_lock();
    let rig = Rig::new();
    let case = &cases()[1];
    assert!(case.ten && !case.chroma444);
    for look in looks(true) {
        let software = picture(&rig, case, Hardware::None, look).unwrap();
        let (_decoder, frame) = decode(case, Hardware::None, look).unwrap();
        as_read_back(&frame);
        assert_eq!(frame.info().kind, media::FRAME_P010);
        let mut texture = VideoTexture::default();
        texture.set_hdr_mode(look.hdr, None);
        let shown = present(&rig, &mut texture, &decoded(frame, case));
        let (max, rms, mean) = compare(&software, &shown, look.hdr);
        println!(
            "{}: max {max:.5}, rms {rms:.6}, mean {mean:+.2e}",
            look.name
        );
        let (limit, rms_limit) = bounds(true);
        assert!(
            max <= limit && rms <= rms_limit && mean.abs() <= MEAN_LIMIT,
            "{}: max {max}, rms {rms}, mean {mean}",
            look.name
        );
    }
}

/// Whether Vulkan video declined `case` before FFmpeg opened because the device lacks its profile
/// or picture format (`vulkan_video::check_profile`), the one reason a case may not run.
fn declined(error: &str) -> bool {
    error.contains("the renderer's Vulkan device does not decode")
        || error.contains("the renderer's Vulkan device lists no picture formats")
        || error.contains("the renderer's Vulkan device decodes")
}

#[test]
#[ignore = "needs a Vulkan device with video decoding and SDL's offscreen driver"]
fn the_vulkan_picture_matches_the_software_picture_on_the_fixtures() {
    let _lock = gpu_lock();
    let rig = Rig::new();
    let mut ran = Vec::new();
    for case in cases() {
        let mut previous: Option<Vec<f32>> = None;
        for look in looks(case.ten) {
            let vulkan = match picture(&rig, &case, Hardware::Vulkan(rig.device()), look) {
                Ok(vulkan) => vulkan,
                Err(error) if case.chroma444 && declined(&error) => {
                    println!(
                        "{}: not run, Vulkan video declines it on this device: {error}",
                        case.name
                    );
                    break;
                }
                Err(error) => panic!("{} {}: Vulkan video: {error}", case.name, look.name),
            };
            let software = picture(&rig, &case, Hardware::None, look)
                .unwrap_or_else(|e| panic!("{} {}: software: {e}", case.name, look.name));
            // Each look must draw the fixture differently, or the comparison would not test it.
            if let Some(previous) = &previous {
                let (change, _, _) = compare(previous, &software, false);
                assert!(
                    change > 4.0 / 255.0,
                    "{} {}: the software picture is the previous look's ({change})",
                    case.name,
                    look.name
                );
            }
            let (max, rms, mean) = compare(&software, &vulkan, look.hdr);
            println!(
                "{} {}: max {max:.5} ({:.2} codes), rms {rms:.6}, mean {mean:+.2e} (encoded RGB, Vulkan against software)",
                case.name,
                look.name,
                max * 255.0
            );
            let (limit, rms_limit) = bounds(case.ten);
            assert!(
                max < limit && rms < rms_limit,
                "{} {}: the Vulkan picture differs from the software picture: max {max} (limit {limit}), rms {rms} (limit {rms_limit})",
                case.name,
                look.name
            );
            assert!(
                mean.abs() < MEAN_LIMIT,
                "{} {}: the Vulkan picture is {mean:+.2e} off the software picture on average (limit {MEAN_LIMIT:.2e})",
                case.name,
                look.name
            );
            ran.push(format!("{} {}", case.name, look.name));
            previous = Some(software);
        }
    }
    println!("ran: {}", ran.join(", "));
    assert!(
        ran.iter().any(|run| run.starts_with("HEVC 4:2:0 8-bit"))
            && ran.iter().any(|run| run.starts_with("HEVC 4:2:0 10-bit")),
        "the 4:2:0 fixtures must run"
    );
}

/// The packed 8-bit HEVC fixture (256x256, 256x128 shown) decoded by VAAPI, mapped into the
/// renderer's Vulkan device when `map`, else in memory; the decoder lives as long as the picture.
fn packed_picture(rig: &Rig, map: bool) -> Result<(VideoDecoder, media::Frame), String> {
    let vaapi_node = if map {
        media::vaapi_node(Hardware::Auto(rig.device(), None))
    } else {
        media::VaapiNode::Default
    };
    let pictures = Pictures {
        ten_bit: false,
        chroma444: false,
        packed: true,
        waiting: 0,
        vaapi_node,
        width: 256,
        height: 256,
        probe_only: false,
    };
    let mut decoder = VideoDecoder::open_for(Codec::Hevc, pictures, Hardware::Vaapi, 1, true)?;
    if map && !decoder.map_to_vulkan(rig.device()) {
        return Err("VAAPI pictures are not mapped into Vulkan on this device".into());
    }
    let status = decoder.send(
        include_bytes!("../../../../app/src/main/assets/packed444/hevc-8.bin"),
        0,
    );
    if status < 0 {
        return Err(format!("the decoder rejected the fixture ({status})"));
    }
    match decoder.receive() {
        Received::Frame(frame) => Ok((decoder, frame)),
        _ => Err("the decoder made no picture of the fixture".into()),
    }
}

fn packed_decoded(frame: media::Frame) -> Decoded {
    let mut decoded = decoded(frame, &cases()[0]);
    decoded.setup = VideoSetup {
        format: VIDEO_FORMAT_H265,
        chroma_packing: 2,
        logical_width: 256,
        logical_height: 128,
        ..decoded.setup
    };
    decoded
}

/// #80: packed 4:4:4 pictures, mapped from VAAPI or decoded by Vulkan video, are rebuilt from
/// their planes, in the probe (which checks every pixel of the fixtures) and in the presenter
/// (which draws the memory path's picture from them).
#[test]
#[ignore = "needs a Vulkan device with video decoding and SDL's offscreen driver"]
fn packed_pictures_are_rebuilt_from_their_vulkan_planes() {
    let _lock = gpu_lock();
    let rig = Rig::new();
    // The probe's VAAPI pictures are mapped, so its pixel check is the planes path's.
    let (_decoder, mapped) =
        packed_picture(&rig, true).unwrap_or_else(|e| panic!("mapped VAAPI: {e}"));
    assert_eq!(
        mapped.info().kind,
        media::FRAME_VULKAN,
        "a mapped packed picture is a Vulkan image"
    );
    for hardware in [
        Hardware::Auto(rig.device(), None),
        Hardware::Vulkan(rig.device()),
    ] {
        let modes = crate::stream::packed444::probe(rig.renderer, hardware);
        println!("{hardware:?}: {modes:?}");
        let modes = match modes {
            Ok(modes) => modes,
            Err(error) if matches!(hardware, Hardware::Vulkan(_)) && declined(&error) => {
                println!("Vulkan video: not run, it declines the fixtures on this device: {error}");
                continue;
            }
            Err(error) => panic!("{hardware:?}: {error}"),
        };
        assert!(
            modes & 0b11 == 0b11,
            "{hardware:?}: HEVC 8- and 10-bit must rebuild ({modes:#06b})"
        );
    }
    let mut planes = VideoTexture::default();
    let from_planes = present(&rig, &mut planes, &packed_decoded(mapped));
    assert!(
        planes.packed_from_planes(),
        "the presenter rebuilt the mapped picture from its planes"
    );
    let (_memory_decoder, memory) =
        packed_picture(&rig, false).unwrap_or_else(|e| panic!("VAAPI in memory: {e}"));
    assert_ne!(memory.info().kind, media::FRAME_VULKAN);
    let mut copied = VideoTexture::default();
    let from_memory = present(&rig, &mut copied, &packed_decoded(memory));
    assert!(!copied.packed_from_planes());
    let (max, rms, _) = compare(&from_memory, &from_planes, false);
    println!("packed planes against memory: max {max:.5}, rms {rms:.6}");
    assert!(
        max < 1.0 / 255.0,
        "the planes picture differs from the memory one: max {max}, rms {rms}"
    );
}

/// More pictures than the planes' copy slots, from one decoder into one texture as in a stream:
/// each copy waits for its picture's decode and the slot it reuses, so every picture stays the
/// software one.
#[test]
#[ignore = "needs a Vulkan device with video decoding and SDL's offscreen driver"]
fn a_sequence_of_vulkan_pictures_reuses_the_copy_slots_and_stays_the_software_picture() {
    let _lock = gpu_lock();
    let rig = Rig::new();
    for case in &cases()[..2] {
        let look = looks(case.ten)[0];
        let software =
            picture(&rig, case, Hardware::None, look).unwrap_or_else(|e| panic!("software: {e}"));
        let (mut decoder, first) = decode(case, Hardware::Vulkan(rig.device()), look)
            .unwrap_or_else(|e| panic!("{}: Vulkan video: {e}", case.name));
        let mut texture = VideoTexture::default();
        texture.set_hdr_mode(look.hdr, None);
        let mut frame = Some(first);
        for round in 0..8 {
            let frame = match frame.take() {
                Some(frame) => frame,
                None => {
                    assert!(
                        decoder.send(case.bin, round) >= 0,
                        "{} picture {round}: the decoder rejected the fixture",
                        case.name
                    );
                    let Received::Frame(frame) = decoder.receive() else {
                        panic!("{} picture {round}: no picture", case.name)
                    };
                    tag(&frame, look);
                    frame
                }
            };
            let (max, rms, mean) = compare(
                &software,
                &present(&rig, &mut texture, &decoded(frame, case)),
                false,
            );
            let (limit, rms_limit) = bounds(case.ten);
            assert!(
                max < limit && rms < rms_limit && mean.abs() < MEAN_LIMIT,
                "{} picture {round}: max {max}, rms {rms}, mean {mean:+.2e}",
                case.name
            );
        }
        println!(
            "{}: 8 pictures in a row match the software picture",
            case.name
        );
    }
}

/// A VAAPI decoder of `case` whose pictures are mapped into the renderer's Vulkan device
/// (`vulkan_video::VaapiMap`), and its first picture, tagged with `look`.
#[cfg(target_os = "linux")]
fn mapped_vaapi(
    rig: &Rig,
    case: &Case,
    look: Look,
) -> Result<(VideoDecoder, media::Frame), String> {
    let vaapi_node = media::vaapi_node(Hardware::Auto(rig.device(), None));
    let pictures = Pictures {
        ten_bit: case.ten,
        chroma444: false,
        packed: false,
        waiting: 0,
        vaapi_node,
        width: case.size.max(0) as u32,
        height: case.size.max(0) as u32,
        probe_only: false,
    };
    let mut decoder = VideoDecoder::open_for(case.codec, pictures, Hardware::Vaapi, 1, true)?;
    if !decoder.map_to_vulkan(rig.device()) {
        return Err("VAAPI pictures are not mapped into Vulkan on this device".into());
    }
    let status = decoder.send(case.bin, 0);
    if status < 0 {
        return Err(format!("the decoder rejected the fixture ({status})"));
    }
    let Received::Frame(frame) = decoder.receive() else {
        return Err("the decoder made no picture of the fixture".into());
    };
    tag(&frame, look);
    Ok((decoder, frame))
}

/// Pack the software decoder's planar 4:2:0 samples in the VA surface layout:
/// interleaved CbCr and, for P010, the ten significant bits at the top of each word.
#[cfg(target_os = "linux")]
fn software_surface_rows(frame: &media::Frame, chroma: bool) -> Vec<Vec<u8>> {
    let info = frame.info();
    assert!(matches!(
        info.kind,
        media::FRAME_YUV420P | media::FRAME_YUV420P10
    ));
    let sample_bytes = if info.kind == media::FRAME_YUV420P10 {
        2
    } else {
        1
    };
    let (width, height) = (info.width as usize, info.height as usize);
    let (width, height, planes) = if chroma {
        (width.div_ceil(2), height.div_ceil(2), &[1, 2][..])
    } else {
        (width, height, &[0][..])
    };
    let row_bytes = width * sample_bytes;
    let mut rows = vec![vec![0; row_bytes * planes.len()]; height];
    for (channel, &plane) in planes.iter().enumerate() {
        let pitch = usize::try_from(info.linesize[plane]).unwrap();
        assert!(pitch >= row_bytes && !info.data[plane].is_null());
        for (y, row) in rows.iter_mut().enumerate() {
            // SAFETY: The live planar frame owns this row, including its validated active width.
            let source =
                unsafe { std::slice::from_raw_parts(info.data[plane].add(y * pitch), row_bytes) };
            for x in 0..width {
                let out = x * planes.len() + channel;
                if sample_bytes == 1 {
                    row[out] = source[x];
                } else {
                    let code = u16::from_le_bytes([source[2 * x], source[2 * x + 1]]);
                    row[2 * out..2 * out + 2].copy_from_slice(&(code << 6).to_le_bytes());
                }
            }
        }
    }
    rows
}

/// Diagnostic only (prints, no assert): copies plane 0 of `frame`'s imported VkImage straight to
/// host memory (`vulkan_video::diagnostic_plane0`, bypassing the presenter's copy and draw) and
/// compares its rows with the software decoder's plane 0 of the same fixture, so the next NUC run
/// can tell a wrong import layout (descriptor printed at import creation in
/// `vulkan_video::imports`) from wrong pixels made downstream of a correct one. Before the
/// acquire-path copy it also runs the barrier-free straight copy
/// (`vulkan_video::diagnostic_plane0_straight`, run first so no diagnostic barrier has touched
/// the fresh import yet): straight perfect with acquired black convicts the acquire barrier,
/// both black convicts contents already gone at import. It prints the import's image handles
/// (against the presenter copy/wrap lines in `vulkan_video::planes`/`sample`) and whole-plane
/// hashes with nonzero counts for mapped, straight and software plane 0.
#[cfg(target_os = "linux")]
fn diagnostic_mapped_plane0(rig: &Rig, frame: &media::Frame, case: &Case, look: Look) {
    fn hex(bytes: &[u8]) -> String {
        bytes
            .iter()
            .take(128)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
    fn row_hash(row: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &byte in row {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    let Some(raw) = frame.raw_ptr() else {
        println!(
            "{}: diagnostic: the mapped picture has no AVFrame",
            case.name
        );
        return;
    };
    // SAFETY: `raw` is the mapped test's live Vulkan picture, owned by `frame`.
    let Some(import) = (unsafe { crate::vulkan_video::import_of(raw) }) else {
        println!(
            "{}: diagnostic: the mapped picture is not one of the kept VAAPI imports",
            case.name
        );
        return;
    };
    {
        use ash::vk::Handle as _;
        println!(
            "{}: diagnostic: mapped import size={:?} sampled={} image={:#x} planes={} layouts={:?}",
            case.name,
            import.size(),
            import.sampled(),
            import.image().as_raw(),
            import.plane_count(),
            import.layouts(),
        );
    }
    let gpu: *mut SDL_GPUDevice = rig.device().cast();
    // The barrier-free straight copy first (see the doc): no diagnostic barrier has touched
    // the fresh import yet.
    let straight =
        match unsafe { crate::vulkan_video::diagnostic_plane0_straight(&import, gpu, case.ten, 0) }
        {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                println!(
                    "{}: diagnostic: straight plane 0 cannot be copied to host memory: {error}",
                    case.name
                );
                None
            }
        };
    // SAFETY: `gpu` is the rig's live renderer device; nothing else uses the picture here.
    let mapped = match unsafe { crate::vulkan_video::diagnostic_plane0(&import, gpu, case.ten, 0) }
    {
        Ok(bytes) => bytes,
        Err(error) => {
            println!(
                "{}: diagnostic: plane 0 cannot be copied to host memory: {error}",
                case.name
            );
            return;
        }
    };
    let (_decoder, software) = match decode(case, Hardware::None, look) {
        Ok(decoded) => decoded,
        Err(error) => {
            println!(
                "{}: diagnostic: the software picture cannot be decoded: {error}",
                case.name
            );
            return;
        }
    };
    let row_bytes = case.size as usize * if case.ten { 2 } else { 1 };
    let height = case.size as usize;
    assert!(mapped.len() >= row_bytes * height);
    let software_rows = software_surface_rows(&software, false);
    let mut matches = 0usize;
    let mut first_mismatch: Option<usize> = None;
    for (y, software_row) in software_rows.iter().enumerate() {
        let mapped_row = &mapped[y * row_bytes..(y + 1) * row_bytes];
        if mapped_row == software_row.as_slice() {
            matches += 1;
        } else if first_mismatch.is_none() {
            first_mismatch = Some(y);
        }
    }
    println!(
        "{}: diagnostic: imported plane 0 rows matching software plane 0: {matches}/{height} (first mismatch row {first_mismatch:?})",
        case.name
    );
    let software_flat: Vec<u8> = software_rows
        .iter()
        .flat_map(|row| row.iter().copied())
        .collect();
    let straight_matches = straight
        .as_ref()
        .filter(|bytes| bytes.len() >= row_bytes * height)
        .map(|bytes| {
            (0..height)
                .filter(|&y| {
                    &bytes[y * row_bytes..(y + 1) * row_bytes] == software_rows[y].as_slice()
                })
                .count()
        });
    println!(
        "{}: diagnostic: plane 0 whole-plane hash acquired {:#018x} software {:#018x} straight {:?} rows matching software {:?}/{height} nonzero acquired={} straight={:?}",
        case.name,
        row_hash(&mapped[..row_bytes * height]),
        row_hash(&software_flat),
        straight
            .as_ref()
            .map(|bytes| row_hash(&bytes[..row_bytes * height])),
        straight_matches,
        mapped[..row_bytes * height]
            .iter()
            .filter(|&&byte| byte != 0)
            .count(),
        straight.as_ref().map(|bytes| bytes[..row_bytes * height]
            .iter()
            .filter(|&&byte| byte != 0)
            .count()),
    );
    if height > 0 {
        let mapped_row = &mapped[..row_bytes];
        println!(
            "{}: diagnostic: plane 0 row 0 hash {:#018x} software {:#018x}",
            case.name,
            row_hash(mapped_row),
            row_hash(&software_rows[0])
        );
        println!(
            "{}: diagnostic: plane 0 row 0 first 128 bytes: {}",
            case.name,
            hex(mapped_row)
        );
        println!(
            "{}: diagnostic: software row 0 first 128 bytes: {}",
            case.name,
            hex(&software_rows[0])
        );
    }
    if let Some(y) = first_mismatch {
        let mapped_row = &mapped[y * row_bytes..(y + 1) * row_bytes];
        println!(
            "{}: diagnostic: plane 0 row {y} hash {:#018x} software {:#018x}",
            case.name,
            row_hash(mapped_row),
            row_hash(&software_rows[y])
        );
        println!(
            "{}: diagnostic: plane 0 row {y} first 128 bytes: {}",
            case.name,
            hex(mapped_row)
        );
        println!(
            "{}: diagnostic: software row {y} first 128 bytes: {}",
            case.name,
            hex(&software_rows[y])
        );
    }
}

/// How an imported plane's bytes relate to the software plane's, hypothesis by hypothesis:
/// byte-match counts against the software plane packed row by row (`row_bytes` a row, `height`
/// rows). `exact` is the copy as packed; `even` counts the software samples at the imported
/// plane's even positions (stride-2 samples: the NUC iHD pattern, imported
/// `11 ee 18 e7 1f e0 ...` against software `11 18 1f 26 2d 34 ...`); `low` and `high` read the
/// imported plane as little-endian 16-bit words (`word & 0xFF` — the even positions again — and
/// `word >> 8`); `byte_swapped` reads each imported pair swapped; `deinterleaved` reads the
/// imported plane at twice the row stride, its first `row_bytes` of each doubled row against
/// the software row.
struct StrideScores {
    exact: usize,
    even: usize,
    low: usize,
    high: usize,
    byte_swapped: usize,
    deinterleaved: usize,
}

fn score_plane_strides(
    imported: &[u8],
    software: &[u8],
    row_bytes: usize,
    height: usize,
) -> StrideScores {
    let total = software.len();
    let exact = imported
        .iter()
        .zip(software)
        .filter(|(a, b)| a == b)
        .count();
    let (mut even, mut low, mut high) = (0usize, 0usize, 0usize);
    for i in 0..(imported.len() / 2).min(total) {
        let word = u16::from_le_bytes([imported[2 * i], imported[2 * i + 1]]);
        let sample = u16::from(software[i]);
        even += usize::from(imported[2 * i] == software[i]);
        low += usize::from((word & 0xFF) == sample);
        high += usize::from((word >> 8) == sample);
    }
    let byte_swapped = (0..total)
        .filter(|&j| imported.get(j ^ 1).is_some_and(|byte| *byte == software[j]))
        .count();
    let mut deinterleaved = 0usize;
    for y in 0..height {
        for x in 0..row_bytes {
            let (src, dst) = (y * row_bytes + x, y * 2 * row_bytes + x);
            if src < total && dst < imported.len() && imported[dst] == software[src] {
                deinterleaved += 1;
            }
        }
    }
    StrideScores {
        exact,
        even,
        low,
        high,
        byte_swapped,
        deinterleaved,
    }
}

/// Diagnostic only (prints, no assert): the mapped picture's colour meta against the software
/// picture's, where each is shown exactly as the presenter draws it (`Frame::info`: matrix,
/// range, transfer and centred chroma, plus the AVFrame's primaries and raw chroma location the
/// info is read from), and plane 1 of the import copied straight to host memory
/// (`vulkan_video::diagnostic_plane0` with plane 1: the `PLANE_1` subresource of the one
/// combined image at its half-size extent, as the presenter's copy path reads it) against
/// the software decoder's plane 1. So the next NUC run can tell a mapped picture whose meta the presenter reads
/// differently from the software one's from one whose chroma pixels themselves are wrong,
/// while its plane 0 (above) is already known bit-perfect. It ends with a whole-object
/// scan (`diagnostic_mmap_object`/`diagnostic_find_subsequence`): where the software
/// plane 1 row 0's first 64 bytes sit tight in the exported object, if anywhere — at the
/// descriptor offset with a garbled copy-out the placement is right and the loss is
/// downstream, tight elsewhere the supplied plane-1 layout is wrong, nowhere tight (with
/// the plane 0 control read the same way) the memory itself carries no tight chroma row.
#[cfg(target_os = "linux")]
fn diagnostic_mapped_plane1_meta(rig: &Rig, frame: &media::Frame, case: &Case, look: Look) {
    fn hex(bytes: &[u8]) -> String {
        bytes
            .iter()
            .take(128)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
    fn row_hash(row: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &byte in row {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    // SAFETY: A plain field of the live AVFrame.
    fn meta(raw: *const media::ffi::AVFrame) -> (i32, i32, i32, i32, i32) {
        // SAFETY: Caller guarantees `raw` is the live picture being diagnosed.
        unsafe {
            (
                (*raw).color_primaries as i32,
                (*raw).color_trc as i32,
                (*raw).colorspace as i32,
                (*raw).color_range as i32,
                (*raw).chroma_location as i32,
            )
        }
    }
    let Some(raw) = frame.raw_ptr() else {
        println!(
            "nightjar-diag2: {}: meta/plane 1 diagnostic: the mapped picture has no AVFrame",
            case.name
        );
        return;
    };
    let (primaries, trc, matrix, range, chroma_location) = meta(raw);
    let info = frame.info();
    println!(
        "nightjar-diag2: {}: meta look={} range={} space={} trc={} hdr={}",
        case.name, look.name, look.range, look.space, look.trc, look.hdr
    );
    println!(
        "nightjar-diag2: {}: mapped meta primaries={primaries} trc={trc} matrix={matrix} range={range} chroma_location={chroma_location} info(color_space={} color_range={} color_trc={} centred_chroma={})",
        case.name, info.color_space, info.color_range, info.color_trc, info.centred_chroma
    );
    let (_decoder, software) = match decode(case, Hardware::None, look) {
        Ok(decoded) => decoded,
        Err(error) => {
            println!(
                "nightjar-diag2: {}: meta/plane 1 diagnostic: the software picture cannot be decoded: {error}",
                case.name
            );
            return;
        }
    };
    let Some(raw_software) = software.raw_ptr() else {
        println!(
            "nightjar-diag2: {}: meta/plane 1 diagnostic: the software picture has no AVFrame",
            case.name
        );
        return;
    };
    let (primaries, trc, matrix, range, chroma_location) = meta(raw_software);
    let info = software.info();
    println!(
        "nightjar-diag2: {}: software meta primaries={primaries} trc={trc} matrix={matrix} range={range} chroma_location={chroma_location} info(color_space={} color_range={} color_trc={} centred_chroma={})",
        case.name, info.color_space, info.color_range, info.color_trc, info.centred_chroma
    );
    // SAFETY: `raw` is the mapped test's live Vulkan picture, owned by `frame`.
    let Some(import) = (unsafe { crate::vulkan_video::import_of(raw) }) else {
        println!(
            "nightjar-diag2: {}: meta/plane 1 diagnostic: the mapped picture is not one of the kept VAAPI imports",
            case.name
        );
        return;
    };
    let gpu: *mut SDL_GPUDevice = rig.device().cast();
    // SAFETY: `gpu` is the rig's live renderer device; nothing else uses the picture here.
    let mapped = match unsafe { crate::vulkan_video::diagnostic_plane0(&import, gpu, case.ten, 1) }
    {
        Ok(bytes) => bytes,
        Err(error) => {
            println!(
                "nightjar-diag2: {}: meta/plane 1 diagnostic: plane 1 cannot be copied to host memory: {error}",
                case.name
            );
            return;
        }
    };
    let width = (case.size as usize).div_ceil(2);
    let height = (case.size as usize).div_ceil(2);
    let row_bytes = width * 2 * if case.ten { 2 } else { 1 };
    assert!(mapped.len() >= row_bytes * height);
    let software_rows = software_surface_rows(&software, true);
    let mut matches = 0usize;
    let mut first_mismatch: Option<usize> = None;
    for (y, software_row) in software_rows.iter().enumerate() {
        let mapped_row = &mapped[y * row_bytes..(y + 1) * row_bytes];
        if mapped_row == software_row.as_slice() {
            matches += 1;
        } else if first_mismatch.is_none() {
            first_mismatch = Some(y);
        }
    }
    println!(
        "nightjar-diag2: {}: imported plane 1 rows matching software plane 1: {matches}/{height} (first mismatch row {first_mismatch:?})",
        case.name
    );
    if height > 0 {
        let mapped_row = &mapped[..row_bytes];
        println!(
            "nightjar-diag2: {}: plane 1 row 0 hash {:#018x} software {:#018x}",
            case.name,
            row_hash(mapped_row),
            row_hash(&software_rows[0])
        );
        println!(
            "nightjar-diag2: {}: plane 1 row 0 first 128 bytes: {}",
            case.name,
            hex(mapped_row)
        );
        println!(
            "nightjar-diag2: {}: software plane 1 row 0 first 128 bytes: {}",
            case.name,
            hex(&software_rows[0])
        );
    }
    let software_flat: Vec<u8> = software_rows
        .iter()
        .flat_map(|row| row.iter().copied())
        .collect();
    let scores = score_plane_strides(&mapped, &software_flat, row_bytes, height);
    println!(
        "nightjar-diag2: {}: plane 1 stride hypotheses against software plane 1 ({} bytes): exact={} even_stride2={} u16_low={} u16_high={} byte_swapped={} row_stride{}_deinterleave={}",
        case.name,
        software_flat.len(),
        scores.exact,
        scores.even,
        scores.low,
        scores.high,
        scores.byte_swapped,
        row_bytes * 2,
        scores.deinterleaved
    );
    // Decisive layout experiment: ANV's own queried layouts for this image against the
    // supplied descriptor layouts, and the raw DMA-BUF bytes iHD wrote (through the
    // import's test-only dup fd), against both the software plane 1 and the ANV
    // copy-out above. Raw tight-correct with garbled copy-out convicts ANV's layout
    // computation; raw itself showing the garbled pattern convicts the memory (and
    // the copy-out is faithful). No assertion changes: prints only.
    for line in import.diagnostic_layout_report() {
        println!("nightjar-diag2: {}: anv-layout: {line}", case.name);
    }
    println!(
        "nightjar-diag2: {}: vaapi-map-readback: skipped (no vaMapBuffer/vaDeriveImage helper in-test: dmabuf loads vaSyncSurface/vaExportSurfaceHandle only, and the kept import retains neither VADisplay nor surface id)",
        case.name
    );
    match import.diagnostic_tight_plane(1, row_bytes, height) {
        Ok(raw_tight) => {
            let raw_scores = score_plane_strides(&raw_tight, &software_flat, row_bytes, height);
            let complement_odd = (0..(raw_tight.len() / 2).min(software_flat.len()))
                .filter(|&i| raw_tight[2 * i + 1] == !software_flat[i])
                .count();
            let raw_vs_anv = raw_tight
                .iter()
                .zip(mapped.iter())
                .filter(|(a, b)| a == b)
                .count();
            println!(
                "nightjar-diag2: {}: raw plane 1 (descriptor pitch, tight, {} bytes): first 128 bytes: {}",
                case.name,
                raw_tight.len(),
                hex(&raw_tight)
            );
            println!(
                "nightjar-diag2: {}: raw plane 1 against software plane 1 ({} bytes): exact={} even_stride2={} complement_at_odd={} byte_swapped={} row_stride{}_deinterleave={}; raw vs ANV copy-out equal={}/{} (ANV exact above was {})",
                case.name,
                software_flat.len(),
                raw_scores.exact,
                raw_scores.even,
                complement_odd,
                raw_scores.byte_swapped,
                row_bytes * 2,
                raw_scores.deinterleaved,
                raw_vs_anv,
                mapped.len().min(raw_tight.len()),
                scores.exact,
            );
        }
        Err(error) => println!(
            "nightjar-diag2: {}: raw plane 1 cannot be read: {error}",
            case.name
        ),
    }
    // mmap ground truth: the object mapped directly, independent of pread (which
    // fails ESPIPE on DMA-BUF fds) and of ANV's copy-out. Correct mmap bytes with a
    // black/garbled ANV copy-out convict ANV's layout handling; mmap bytes already
    // garbled convict the memory iHD wrote.
    match import.diagnostic_mmap_plane(1, row_bytes, height) {
        Ok(mmap_tight) => {
            let mmap_scores = score_plane_strides(&mmap_tight, &software_flat, row_bytes, height);
            let mmap_vs_anv = mmap_tight
                .iter()
                .zip(mapped.iter())
                .filter(|(a, b)| a == b)
                .count();
            println!(
                "nightjar-diag2: {}: mmap plane 1 ({} bytes): hash {:#018x} nonzero={} first 128 bytes: {}",
                case.name,
                mmap_tight.len(),
                row_hash(&mmap_tight),
                mmap_tight.iter().filter(|&&byte| byte != 0).count(),
                hex(&mmap_tight)
            );
            println!(
                "nightjar-diag2: {}: mmap plane 1 against software plane 1 ({} bytes): exact={} even_stride2={} byte_swapped={} row_stride{}_deinterleave={}; mmap vs ANV copy-out equal={}/{} (ANV exact above was {})",
                case.name,
                software_flat.len(),
                mmap_scores.exact,
                mmap_scores.even,
                mmap_scores.byte_swapped,
                row_bytes * 2,
                mmap_scores.deinterleaved,
                mmap_vs_anv,
                mapped.len().min(mmap_tight.len()),
                scores.exact,
            );
        }
        Err(error) => println!(
            "nightjar-diag2: {}: mmap plane 1 cannot be read: {error}",
            case.name
        ),
    }
    // Whole-object scan: where in the exported object does the software plane 1 row 0
    // (its first 64 bytes) sit tight, if anywhere (`diagnostic_mmap_object` covers the
    // object's 24576 bytes on the NUC export; `diagnostic_find_subsequence` searches it
    // whole)? Found at an offset other than the descriptor's plane-1 offset, tight-exact
    // there, convicts the supplied plane-1 layout (offset or pitch); found nowhere, with
    // the descriptor span above garbled `[s, ~s]`, convicts the memory iHD wrote (or its
    // tiled form, which no tight row survives — the plane 0 control below reads the same
    // way and may legitimately be absent under Y-tiling, ANV detiling luma on copy).
    let object = match import.diagnostic_mmap_object() {
        Ok(object) => Some(object),
        Err(error) => {
            println!(
                "nightjar-diag2: {}: mmap whole object cannot be read: {error}",
                case.name
            );
            None
        }
    };
    if let (Some(object), Some(row0)) = (&object, software_rows.first()) {
        let needle = &row0[..row0.len().min(64)];
        let found = crate::vulkan_video::diagnostic_find_subsequence(object, needle);
        let (descriptor_offset, descriptor_pitch) =
            import.layouts().get(1).copied().unwrap_or((0, 0));
        let at_descriptor = crate::vulkan_video::diagnostic_tight_at(
            object,
            descriptor_offset,
            descriptor_pitch,
            row_bytes,
            height,
        );
        let exact_at_descriptor = at_descriptor
            .iter()
            .zip(software_flat.iter())
            .filter(|(a, b)| a == b)
            .count();
        println!(
            "nightjar-diag2: {}: mmap object scan plane 1: {} bytes, software row 0 first 64 bytes found at {found:?} (descriptor offset {descriptor_offset} pitch {descriptor_pitch}: tight-at-descriptor exact {exact_at_descriptor}/{})",
            case.name,
            object.len(),
            software_flat.len()
        );
        if let Some(offset) = found {
            let at_found = crate::vulkan_video::diagnostic_tight_at(
                object,
                offset as u64,
                descriptor_pitch,
                row_bytes,
                height,
            );
            let exact_at_found = at_found
                .iter()
                .zip(software_flat.iter())
                .filter(|(a, b)| a == b)
                .count();
            println!(
                "nightjar-diag2: {}: mmap object scan plane 1: tight-at-found-offset {offset} exact {exact_at_found}/{} (found offset == descriptor offset: the tight row is where the descriptor puts it, and the garble is in the copy-out/draw, not the placement)",
                case.name,
                software_flat.len()
            );
        }
    }
    if let Some(&(plane1_offset, _)) = import.layouts().get(1) {
        match import.diagnostic_pread(plane1_offset, 256) {
            Ok(span) => println!(
                "nightjar-diag2: {}: raw plane 1 contiguous first {} bytes at offset {plane1_offset}: {}",
                case.name,
                span.len(),
                span.iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            ),
            Err(error) => println!(
                "nightjar-diag2: {}: raw plane 1 contiguous read failed: {error}",
                case.name
            ),
        }
    }
    // Plane 0 control, read the same raw way: bit-perfect here with a garbled raw
    // plane 1 isolates the chroma plane's memory/layout from the read path itself.
    let row0_bytes = case.size as usize * if case.ten { 2 } else { 1 };
    let height0 = case.size as usize;
    {
        let software0_rows = software_surface_rows(&software, false);
        let software0_flat: Vec<u8> = software0_rows
            .iter()
            .flat_map(|row| row.iter().copied())
            .collect();
        match import.diagnostic_tight_plane(0, row0_bytes, height0) {
            Ok(raw0) => println!(
                "nightjar-diag2: {}: raw plane 0 against software plane 0: exact={}/{} first 128 bytes: {}",
                case.name,
                raw0.iter()
                    .zip(software0_flat.iter())
                    .filter(|(a, b)| a == b)
                    .count(),
                software0_flat.len(),
                hex(&raw0)
            ),
            Err(error) => println!(
                "nightjar-diag2: {}: raw plane 0 cannot be read: {error}",
                case.name
            ),
        }
        // mmap control, same read as plane 1 above: bit-perfect here with a garbled
        // mmap plane 1 isolates the chroma plane's memory from the read path itself.
        match import.diagnostic_mmap_plane(0, row0_bytes, height0) {
            Ok(mmap0) => println!(
                "nightjar-diag2: {}: mmap plane 0 against software plane 0: exact={}/{} hash {:#018x} nonzero={} first 128 bytes: {}",
                case.name,
                mmap0
                    .iter()
                    .zip(software0_flat.iter())
                    .filter(|(a, b)| a == b)
                    .count(),
                software0_flat.len(),
                row_hash(&mmap0),
                mmap0.iter().filter(|&&byte| byte != 0).count(),
                hex(&mmap0)
            ),
            Err(error) => println!(
                "nightjar-diag2: {}: mmap plane 0 cannot be read: {error}",
                case.name
            ),
        }
        // Plane 0 control for the whole-object scan above, in the same object: software
        // plane 0 row 0's first 64 bytes searched whole. Found tight at the descriptor
        // offset with plane 1's row nowhere tight convicts the chroma placement alone;
        // not found convicts nothing by itself (iHD Y-tiling swizzles luma in the object
        // and ANV detiles it on copy, so no tight luma row need exist in memory).
        if let (Some(object), Some(row0)) = (&object, software0_rows.first()) {
            let needle = &row0[..row0.len().min(64)];
            let found = crate::vulkan_video::diagnostic_find_subsequence(object, needle);
            let (descriptor_offset, descriptor_pitch) =
                import.layouts().first().copied().unwrap_or((0, 0));
            let at_descriptor = crate::vulkan_video::diagnostic_tight_at(
                object,
                descriptor_offset,
                descriptor_pitch,
                row0_bytes,
                height0,
            );
            let exact_at_descriptor = at_descriptor
                .iter()
                .zip(software0_flat.iter())
                .filter(|(a, b)| a == b)
                .count();
            println!(
                "nightjar-diag2: {}: mmap object scan plane 0 control: {} bytes, software row 0 first 64 bytes found at {found:?} (descriptor offset {descriptor_offset} pitch {descriptor_pitch}: tight-at-descriptor exact {exact_at_descriptor}/{})",
                case.name,
                object.len(),
                software0_flat.len()
            );
            if let Some(offset) = found {
                let at_found = crate::vulkan_video::diagnostic_tight_at(
                    object,
                    offset as u64,
                    descriptor_pitch,
                    row0_bytes,
                    height0,
                );
                let exact_at_found = at_found
                    .iter()
                    .zip(software0_flat.iter())
                    .filter(|(a, b)| a == b)
                    .count();
                println!(
                    "nightjar-diag2: {}: mmap object scan plane 0 control: tight-at-found-offset {offset} exact {exact_at_found}/{}",
                    case.name,
                    software0_flat.len()
                );
            }
        }
    }
}

/// Diagnostic only (prints, no assert): the mapped picture's final presented pixels, read back
/// by `present` (linear scRGB floats), against the software picture presented the same way:
/// each one's mean RGB (black reads 0, garbage reads wild or non-finite), how many whole rows
/// encode to the software row's encoded RGB, and both row 0s encoded. So the next NUC run can
/// tell a presented picture that is black, garbage or shifted from one whose planes and meta
/// were already right or wrong upstream of the draw.
#[cfg(target_os = "linux")]
fn diagnostic_presenter_output(software: &[f32], mapped: &[f32], case: &Case) {
    fn hex(bytes: &[u8]) -> String {
        bytes
            .iter()
            .take(128)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
    fn mean_rgb(pixels: &[f32]) -> f64 {
        let (mut sum, mut count) = (0.0f64, 0usize);
        for pixel in pixels.chunks(4) {
            for value in pixel.iter().take(3) {
                sum += f64::from(*value);
                count += 1;
            }
        }
        if count == 0 { 0.0 } else { sum / count as f64 }
    }
    fn encode_row(row: &[f32]) -> Vec<u8> {
        let mut encoded = Vec::with_capacity(row.len());
        for pixel in row.chunks(4) {
            for value in pixel.iter().take(3) {
                encoded.push(if value.is_finite() {
                    (encode_sdr(*value) * 255.0).round().clamp(0.0, 255.0) as u8
                } else {
                    0
                });
            }
        }
        encoded
    }
    let height = case.size as usize;
    let row_floats = height * 4;
    if software.len() != mapped.len() || mapped.len() < row_floats * height || height == 0 {
        println!(
            "nightjar-diag2: {}: presenter diagnostic: unusable presented pixels (mapped {} floats, software {} floats, expected {})",
            case.name,
            mapped.len(),
            software.len(),
            row_floats * height
        );
        return;
    }
    let non_finite = mapped.iter().filter(|value| !value.is_finite()).count();
    println!(
        "nightjar-diag2: {}: presenter output mean(rgb) mapped {:.6} software {:.6} non_finite_mapped={non_finite}",
        case.name,
        mean_rgb(mapped),
        mean_rgb(software)
    );
    let mut matches = 0usize;
    let mut first_mismatch: Option<usize> = None;
    for y in 0..height {
        let start = y * row_floats;
        if encode_row(&mapped[start..start + row_floats])
            == encode_row(&software[start..start + row_floats])
        {
            matches += 1;
        } else if first_mismatch.is_none() {
            first_mismatch = Some(y);
        }
    }
    println!(
        "nightjar-diag2: {}: presenter encoded rows matching software rows: {matches}/{height} (first mismatch row {first_mismatch:?})",
        case.name
    );
    println!(
        "nightjar-diag2: {}: presenter mapped row 0 encoded first 128 bytes: {}",
        case.name,
        hex(&encode_row(&mapped[..row_floats]))
    );
    println!(
        "nightjar-diag2: {}: presenter software row 0 encoded first 128 bytes: {}",
        case.name,
        hex(&encode_row(&software[..row_floats]))
    );
}

/// Diagnostic only (prints, no assert): hash-copies the SOURCE plane 0 the presenter is
/// about to read — the import's one combined image at its `PLANE_0` aspect, acquired and
/// released as the presenter's copy acquires and releases it (`vulkan_video::diagnostic_plane0`),
/// immediately before the draw that follows in the test loop. Returns the image handle
/// (against the presenter copy/acquire/wrap lines printed during the draw) and the
/// whole-plane hash and nonzero count, for the trace table printed after the draw: a
/// correct bound-source hash with a black presenter output convicts the draw's binding
/// or the copy/sample read itself, a black bound-source hash convicts the state the
/// presenter inherits, not its draw.
#[cfg(target_os = "linux")]
fn diagnostic_bound_source_before_draw(
    rig: &Rig,
    frame: &media::Frame,
    case: &Case,
) -> Option<(usize, u64, usize)> {
    fn row_hash(row: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &byte in row {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    let raw = frame.raw_ptr()?;
    // SAFETY: `raw` is the mapped test's live Vulkan picture, owned by `frame`.
    let import = unsafe { crate::vulkan_video::import_of(raw) }?;
    let gpu: *mut SDL_GPUDevice = rig.device().cast();
    // SAFETY: `gpu` is the rig's live renderer device; nothing else uses the picture here.
    let bytes = match unsafe { crate::vulkan_video::diagnostic_plane0(&import, gpu, case.ten, 0) } {
        Ok(bytes) => bytes,
        Err(error) => {
            println!(
                "nightjar-diag2: {}: presenter trace: bound source plane 0 cannot be copied before the draw: {error}",
                case.name
            );
            return None;
        }
    };
    use ash::vk::Handle as _;
    let image = import.image().as_raw() as usize;
    let hash = row_hash(&bytes);
    let nonzero = bytes.iter().filter(|&&byte| byte != 0).count();
    println!(
        "nightjar-diag2: {}: presenter trace: bound source plane 0 immediately before draw: image {:#x} hash {:#018x} nonzero={}/{} sampled={}",
        case.name,
        image,
        hash,
        nonzero,
        bytes.len(),
        import.sampled(),
    );
    Some((image, hash, nonzero))
}

/// More mapped VAAPI pictures than the decoder's pool has surfaces, from one decoder through one
/// texture as in a stream: each surface's DMA-BUFs are imported into Vulkan once and kept, its
/// later pictures copied from the kept images (acquired from VA-API and released back to it each
/// time), and every picture stays the software one. Needs a VAAPI GPU that is the renderer's
/// Vulkan device (the NUC's Intel iHD, an AMD GPU with radeonsi) and SDL's offscreen driver, and
/// the cache on (no `NIGHTJAR_DMABUF_CACHE=0`):
/// `cargo test -p nightjar-desktop -- --ignored --test-threads=1 mapped_vaapi_pictures`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a VAAPI GPU that is the renderer's Vulkan device, and SDL's offscreen driver"]
fn a_sequence_of_mapped_vaapi_pictures_reuses_each_surfaces_import_and_stays_the_software_picture()
{
    const PICTURES: usize = 64;
    assert!(
        crate::dmabuf::caching(),
        "{}=0 switches the per-surface imports off",
        crate::dmabuf::CACHE_ENVIRONMENT
    );
    let _lock = gpu_lock();
    let rig = Rig::new();
    let mut left: Option<Vec<f32>> = None;
    for (case, centred) in cases()[..2]
        .iter()
        .flat_map(|case| [(case, false), (case, true)])
    {
        let look = Look {
            centred,
            ..looks(case.ten)[0]
        };
        let software =
            picture(&rig, case, Hardware::None, look).unwrap_or_else(|e| panic!("software: {e}"));
        if centred {
            let previous = left.take().unwrap();
            let (change, _, _) = compare(&previous, &software, false);
            assert!(
                change > 4.0 / 255.0,
                "{}: siting did not change the reference",
                case.name
            );
        }
        let (mapped_before, cached_before) = crate::vulkan_video::mapped_pictures();
        let (mut decoder, first) = mapped_vaapi(&rig, case, look)
            .unwrap_or_else(|e| panic!("{}: mapped VAAPI: {e}", case.name));
        let mut texture = VideoTexture::default();
        texture.set_hdr_mode(look.hdr, None);
        let mut frame = Some(first);
        for round in 0..PICTURES {
            let frame = match frame.take() {
                Some(frame) => frame,
                None => {
                    assert!(
                        decoder.send(case.bin, round as _) >= 0,
                        "{} picture {round}: the decoder rejected the fixture",
                        case.name
                    );
                    let Received::Frame(frame) = decoder.receive() else {
                        panic!("{} picture {round}: no picture", case.name)
                    };
                    tag(&frame, look);
                    frame
                }
            };
            assert_eq!(
                frame.info().kind,
                media::FRAME_VULKAN,
                "{} picture {round}: not a mapped Vulkan picture (the map failed and went through memory)",
                case.name
            );
            if round == 0 {
                diagnostic_mapped_plane0(&rig, &frame, case, look);
                diagnostic_mapped_plane1_meta(&rig, &frame, case, look);
            }
            // The bound source, hash-copied immediately before the draw below reads it.
            let bound = if round == 0 {
                diagnostic_bound_source_before_draw(&rig, &frame, case)
            } else {
                None
            };
            let presented = present(&rig, &mut texture, &decoded(frame, case));
            if round == 0 {
                diagnostic_presenter_output(&software, &presented, case);
                // Trace table, log-joined: the bound-source hash above and the presenter
                // lines printed during the draw (copy regions / sampled acquire / wrap,
                // and the presenter's destination-plane hashes copied to host memory
                // between its copy and this draw) against the presenter output stats
                // just printed: bound source and destination both equal to the software
                // planes with black output convicts the draw's binding, a black
                // destination convicts the copy itself.
                match bound {
                    Some((image, hash, nonzero)) => println!(
                        "nightjar-diag2: {}: presenter trace table: bound_source_image={image:#x} bound_plane0_hash={hash:#018x} bound_nonzero={nonzero} (presenter output: see presenter diagnostic above; bound images/regions: presenter copy/acquire/wrap lines during the draw)",
                        case.name
                    ),
                    None => println!(
                        "nightjar-diag2: {}: presenter trace table: no bound source hash (see above)",
                        case.name
                    ),
                }
            }
            let (max, rms, mean) = compare(&software, &presented, false);
            let (limit, rms_limit) = bounds(case.ten);
            assert!(
                max < limit && rms < rms_limit && mean.abs() < MEAN_LIMIT,
                "{} picture {round} (centred={centred}): max {max}, rms {rms}, mean {mean:+.2e}",
                case.name
            );
        }
        assert!(
            decoder.vulkan_mapped(),
            "{}: the decoder stopped mapping its pictures",
            case.name
        );
        let (mapped_after, cached_after) = crate::vulkan_video::mapped_pictures();
        let (mapped, cached) = (mapped_after - mapped_before, cached_after - cached_before);
        println!(
            "{} (centred={centred}): {PICTURES} mapped pictures match the software picture, {cached} of {mapped} from the per-surface cache",
            case.name
        );
        assert_eq!(
            mapped, PICTURES as u64,
            "{}: every picture was mapped",
            case.name
        );
        assert!(
            cached < mapped,
            "{}: the first picture of a surface is imported",
            case.name
        );
        assert!(
            cached * 2 > mapped,
            "{}: only {cached} of {mapped} pictures came from the per-surface cache (a fallback to FFmpeg's mapping is in the log)",
            case.name
        );
        if !centred {
            left = Some(software);
        }
    }
}

/// Decoding on its own thread while the presenter's thread waits for the whole device over and over,
/// as `SDL_WaitForGPUIdle` and swapchain rebuilds do, and rebuilds the presenter now and then (a
/// resize or display change; dropping `Planes` waits for the device too): `vkDeviceWaitIdle`
/// needs every queue left alone, so FFmpeg submits to its decode queue only under SDL's queue lock.
/// Run it under `VK_LAYER_KHRONOS_validation`: a THREADING ERROR there, a submit during the wait,
/// is the failure (the layer's limit of 10 with the decode queue under a lock of its own).
#[test]
#[ignore = "needs a Vulkan device with video decoding and SDL's offscreen driver"]
fn decoding_while_the_presenter_waits_for_the_device_keeps_every_queue_under_sdls_lock() {
    const PICTURES: i64 = 120;
    let _lock = gpu_lock();
    let rig = Rig::new();
    let case = &cases()[0];
    let look = looks(case.ten)[0];
    let software =
        picture(&rig, case, Hardware::None, look).unwrap_or_else(|e| panic!("software: {e}"));
    let gpu: *mut SDL_GPUDevice = rig.device().cast();
    // Opened before the waits start: the validation layer miscounts a queue FFmpeg fetches while a
    // device wait runs (`vkGetDeviceQueue` needs no lock) and then reports each later use of it.
    let (mut decoder, first) = decode(case, Hardware::Vulkan(rig.device()), look)
        .unwrap_or_else(|e| panic!("{}: Vulkan video: {e}", case.name));
    let (sender, pictures) = std::sync::mpsc::channel();
    let (decoded_count, shown, waits) = std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut frame = first;
            for number in 1..PICTURES {
                if sender.send(frame).is_err() {
                    return;
                }
                assert!(
                    decoder.send(case.bin, number) >= 0,
                    "picture {number}: the decoder rejected the fixture"
                );
                let Received::Frame(next) = decoder.receive() else {
                    panic!("picture {number}: no picture")
                };
                tag(&next, look);
                frame = next;
            }
            let _ = sender.send(frame);
        });
        let (mut decoded_count, mut shown, mut waits) = (0, 0, 0);
        loop {
            // SAFETY: The renderer's live device.
            assert!(
                unsafe { SDL_WaitForGPUIdle(gpu) },
                "{}",
                crate::sdl::error()
            );
            waits += 1;
            match pictures.try_recv() {
                Ok(frame) => {
                    let kind = frame.info().kind;
                    assert_eq!(
                        kind,
                        media::FRAME_VULKAN,
                        "picture {decoded_count} is not a Vulkan picture"
                    );
                    decoded_count += 1;
                    // Every eighth picture through a new texture, as a rebuilt presenter makes; the
                    // old one's planes wait for the device when it drops.
                    if decoded_count % 8 == 1 {
                        let mut texture = VideoTexture::default();
                        let (max, rms, _) = compare(
                            &software,
                            &present(&rig, &mut texture, &decoded(frame, case)),
                            false,
                        );
                        let (limit, rms_limit) = bounds(case.ten);
                        assert!(
                            max < limit && rms < rms_limit,
                            "picture {decoded_count}: max {max}, rms {rms}"
                        );
                        shown += 1;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        (decoded_count, shown, waits)
    });
    println!(
        "{}: {decoded_count} pictures decoded, {shown} shown by rebuilt presenters, {waits} device waits meanwhile",
        case.name
    );
    assert_eq!(
        decoded_count, PICTURES as usize,
        "the decoding thread stopped early"
    );
}

/// The stride scorer on the NUC pattern (software samples at the imported plane's even
/// positions, their complements at the odd ones): the even-position hypothesis wins outright
/// and no other reading of the same bytes comes close; an exact copy scores exact everywhere.
#[test]
fn plane_stride_scorer_reads_the_even_position_pattern() {
    let software: Vec<u8> = (0..8192)
        .map(|i| 17u8.wrapping_add((i as u8).wrapping_mul(7)))
        .collect();
    let mut imported = vec![0u8; 8192];
    for i in 0..4096 {
        imported[2 * i] = software[i];
        imported[2 * i + 1] = !software[i];
    }
    let scores = score_plane_strides(&imported, &software, 128, 64);
    assert_eq!(
        scores.even, 4096,
        "every software sample at an even imported position"
    );
    assert_eq!(
        scores.low, 4096,
        "the even positions are the LE words' low bytes"
    );
    assert_eq!(scores.high, 0, "no complement equals its sample");
    assert!(
        scores.exact < scores.even,
        "exact {} against even {}",
        scores.exact,
        scores.even
    );
    assert!(
        scores.byte_swapped < scores.even,
        "byte-swapped {} against even {}",
        scores.byte_swapped,
        scores.even
    );
    assert!(
        scores.deinterleaved < scores.even,
        "deinterleave {} against even {}",
        scores.deinterleaved,
        scores.even
    );
    let exact = score_plane_strides(&software, &software, 128, 64);
    assert_eq!(exact.exact, 8192, "an exact copy matches everywhere");
}

fn hevc_setup(clip: &crate::mp4::Clip) -> VideoSetup {
    VideoSetup {
        format: VIDEO_FORMAT_H265,
        width: clip.width.into(),
        height: clip.height.into(),
        fps: 60,
        chroma_packing: 0,
        logical_width: clip.width.into(),
        logical_height: clip.height.into(),
        color_space: 1,
        color_range: 0,
    }
}

fn hevc_decoder(setup: VideoSetup, hardware: Hardware) -> VideoDecoder {
    let pictures = Pictures {
        width: setup.width as u32,
        height: setup.height as u32,
        ..Pictures::default()
    };
    match hardware {
        Hardware::None => VideoDecoder::open(Codec::Hevc, hardware, 1, false)
            .expect("software HEVC decoder opens"),
        hw => VideoDecoder::open_for(Codec::Hevc, pictures, hw, 1, true)
            .expect("FFmpeg Vulkan HEVC decoder opens"),
    }
}

fn hevc_frame(decoder: &mut VideoDecoder, setup: VideoSetup, au: &[u8], pts: i64) -> Decoded {
    assert!(decoder.send(au, pts) >= 0, "HEVC rejected picture {pts}");
    let Received::Frame(frame) = decoder.receive() else {
        panic!("no HEVC picture {pts}");
    };
    tag(&frame, looks(false)[0]);
    frame_decoded(frame, setup)
}

/// A kept AVFrame per texture used to exhaust the wrapper cache twice and
/// permanently give up sampling on picture 193. Reopen at the same size while
/// the last image is still shown, so the presenter must retire the old pool.
#[test]
#[ignore = "needs HEVC Vulkan video with sampleable images and SDL's offscreen driver"]
fn sampled_vulkan_pictures_reuse_images_and_retire_the_previous_pool() {
    let _guard = gpu_lock();
    let rig = Rig::new();
    let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).unwrap();
    let setup = hevc_setup(&clip);
    let mut texture = VideoTexture::default();
    let mut reference = VideoTexture::default();
    for count in [200, 2] {
        let mut decoder = hevc_decoder(setup, Hardware::Vulkan(rig.device()));
        let mut software = hevc_decoder(setup, Hardware::None);
        for (index, au) in clip.samples.iter().cycle().take(count).enumerate() {
            let frame = hevc_frame(&mut decoder, setup, au, index as i64);
            let expected = hevc_frame(&mut software, setup, au, index as i64);
            if matches!(index, 0 | 1 | 64 | 128 | 192 | 199) {
                let actual = present(&rig, &mut texture, &frame);
                let expected = present(&rig, &mut reference, &expected);
                let (max, rms, mean) = compare(&expected, &actual, false);
                let (limit, rms_limit) = bounds(false);
                assert!(
                    max < limit && rms < rms_limit && mean.abs() < MEAN_LIMIT,
                    "picture {index}: max {max}, rms {rms}, mean {mean:+.2e}"
                );
            } else {
                assert!(texture.upload(rig.renderer, &frame));
                assert!(!texture.sdl_texture(rig.renderer).is_null());
                // SDL flushes draws into a command buffer. Submit it before the
                // next upload returns this image to the decoder.
                // SAFETY: The live renderer belongs to this thread.
                assert!(unsafe { SDL_RenderPresent(rig.renderer) });
            }
            let cached = texture
                .sampled_video_images()
                .expect("still sampling in place");
            assert!(cached < 64, "pinned {cached} images at {index}");
            if index == 0 {
                assert_eq!(cached, 1, "only the current pool should have cached views");
            }
        }
    }
}

/// Mapped VA-API and FFmpeg Vulkan use the same presenter. Changing the
/// decoder at a fixed size must release the old pool even on a mapped frame.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs sampleable Vulkan video and VA-API on the renderer's GPU"]
fn switching_to_mapped_vaapi_retires_the_vulkan_video_pool() {
    let _guard = gpu_lock();
    let rig = Rig::new();
    let case = &cases()[0];
    let look = looks(false)[0];
    let mut texture = VideoTexture::default();
    let reference = {
        let (_decoder, frame) = decode(case, Hardware::Vulkan(rig.device()), look).unwrap();
        present(&rig, &mut texture, &decoded(frame, case))
    };
    assert_eq!(texture.sampled_video_images(), Some(1));
    let (_decoder, frame) = mapped_vaapi(&rig, case, look).unwrap();
    let mapped = present(&rig, &mut texture, &decoded(frame, case));
    assert_eq!(texture.sampled_video_images(), None);
    let (max, rms, _) = compare(&reference, &mapped, false);
    let (limit, rms_limit) = bounds(false);
    assert!(max < limit && rms < rms_limit);
}

/// Regression: native Vulkan uses a sampled-only presenter (`PlanesMode::VulkanSampled`, no
/// copy-plane images allocated). Falling back to FFmpeg Vulkan at the exact same resolution and
/// color format must detect the mode mismatch, destroy the shader pass before the sampled-only
/// Vulkan backing, recreate full copy-capable planes, and render pixels matching software decode.
#[test]
#[ignore = "needs a Vulkan GPU with HEVC decode and SDL's offscreen driver"]
fn sampled_only_native_vulkan_fallback_recreates_copy_planes_for_ffmpeg() {
    native_hevc_then_ffmpeg(false);
}

/// The driver's allocation can exceed the bitstream's coded size. On RADV the
/// 1080-row clip gets 1088 rows and the last chroma tap used to read padding.
#[test]
#[ignore = "needs a Vulkan GPU with HEVC decode and SDL's offscreen driver"]
fn native_vulkan_excludes_padding_from_visible_chroma() {
    native_hevc_then_ffmpeg(true);
}

fn native_hevc_then_ffmpeg(use_allocation_extent: bool) {
    use crate::media::{Picture, VkMeta};
    use crate::native_decode::Codec as NativeCodec;
    use crate::native_decode::hevc::HevcParser;
    use crate::native_decode::vk_decode_hevc::Session as HevcSession;

    let _guard = gpu_lock();
    let rig = Rig::new();
    let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).expect("bundled HEVC clip");
    let au = &clip.samples[0];
    let mut parser = HevcParser::new();
    let parsed = parser.parse_access_unit(au).expect("HEVC clip AU parses");
    let setup = hevc_setup(&clip);
    let (width, height) = (setup.width, setup.height);
    let look = looks(false)[0];
    let software = {
        let mut decoder = hevc_decoder(setup, Hardware::None);
        let mut sw_tex = VideoTexture::default();
        present(&rig, &mut sw_tex, &hevc_frame(&mut decoder, setup, au, 0))
    };

    // 1) Decode and present a native Vulkan HEVC frame through `upload_native_vulkan`
    //    (allocates sampled-only `Planes` without copy-plane images).
    // SAFETY: `rig.device()` is a live SDL GPU device for the duration of this test.
    let shared =
        unsafe { crate::stream::pipeline::vk_shared_device(rig.device(), NativeCodec::Hevc, 6) }
            .expect("shared Vulkan device for native HEVC");
    let mut native_session =
        HevcSession::open_on_device(&parsed.params, 2 << 20, shared).expect("native HEVC session");
    let native_pic = native_session
        .decode_picture(au, &parsed)
        .expect("native HEVC decode")
        .expect("native HEVC clip outputs a picture");
    let (coded_w, coded_h) = if use_allocation_extent {
        let (w, h) = native_pic.lease.extent();
        (w as i32, h as i32)
    } else {
        // Keep the original same-size transition test independent of driver alignment.
        (
            parsed.params.coded_width as i32,
            parsed.params.coded_height as i32,
        )
    };
    let format = native_pic.lease.format();
    let session_generation = native_pic.lease.generation();
    let native_decoded = Decoded {
        picture: Picture::VkVideo {
            lease: native_pic.lease,
            meta: VkMeta {
                width,
                height,
                coded_width: coded_w,
                coded_height: coded_h,
                format,
                ten_bit: false,
                pts: 0,
                color_space: look.space,
                color_range: look.range,
                color_trc: look.trc,
                centred_chroma: false,
                hdr10_plus_peak: None,
                dolby_vision: None,
                session_generation,
            },
        },
        setup,
        rtp: 0,
        number: 1,
        receive_us: 0,
        enqueue_us: 0,
        input_us: 0,
        ready_us: 1,
        host_latency: 0,
        capture_start_host_us: 0,
        early: 0,
        first_block_us: 0,
        visible: ((width, height) != (coded_w, coded_h)).then_some((width, height)),
    };

    let mut texture = VideoTexture::default();
    let native_rgba = present(&rig, &mut texture, &native_decoded);
    assert_eq!(
        texture.vulkan_has_copy_planes(),
        Some(false),
        "native Vulkan must use sampled-only Planes without allocating copy-plane images"
    );
    let (max_n, rms_n, _) = compare(&software, &native_rgba, false);
    let (limit, rms_limit) = bounds(false);
    assert!(
        max_n < limit && rms_n < rms_limit,
        "native Vulkan frame mismatch: max {max_n}, rms {rms_n}"
    );
    // Drop native picture lease and session before FFmpeg fallback, as in production fallback.
    drop(native_decoded);
    drop(native_session);

    // 2) Same-format fallback to FFmpeg Vulkan on the EXACT SAME `VideoTexture`: must switch
    //    from `PlanesMode::VulkanSampled` to `PlanesMode::Vulkan`, recreate copy-capable planes,
    //    and present cleanly whether FFmpeg pictures are sampled or copied.
    let mut decoder = hevc_decoder(setup, Hardware::Vulkan(rig.device()));
    let ff_rgba = present(&rig, &mut texture, &hevc_frame(&mut decoder, setup, au, 0));
    assert_eq!(
        texture.vulkan_has_copy_planes(),
        Some(true),
        "same-format fallback to FFmpeg Vulkan must allocate copy-capable Planes"
    );
    let (max_f, rms_f, _) = compare(&software, &ff_rgba, false);
    assert!(
        max_f < limit && rms_f < rms_limit,
        "FFmpeg Vulkan fallback frame mismatch: max {max_f}, rms {rms_f}"
    );
}
