//! Linux VA-API integration through the stream's real frame receiver, decoder and presentation
//! queue. Every picture is compared with what FFmpeg's software decoder makes of the same frames.

use super::*;
use crate::native_decode::vaapi_decode::read_nv12;
use nightjar_core::sdp::{
    COLORSPACE_REC_709, VIDEO_FORMAT_AV1_MAIN8, VIDEO_FORMAT_H264, VIDEO_FORMAT_H265,
};
use nightjar_core::video::{FrameType, VideoConfig, VideoEvent, VideoReceiver};
use sdl3_sys::everything::*;

use crate::stream::present::VideoTexture;

const GOP: usize = 24;
const FRAMES: usize = GOP * 2;

/// The bundled clip `bytes`, twice, as the frames of a stream.
fn clip_frames(format: u32, bytes: &[u8]) -> Vec<Frame> {
    let clip = crate::mp4::read(bytes).expect("bundled clip");
    assert_eq!(clip.samples.len(), GOP);
    let samples: Vec<_> = clip.samples.iter().cycle().take(FRAMES).collect();
    let frames = stream_frames(format, &samples, |index| index % GOP == 0);
    for gop in frames.as_chunks::<GOP>().0 {
        assert_eq!(gop[0].frame_type, FrameType::Idr);
        assert!(
            gop[1..]
                .iter()
                .all(|frame| frame.frame_type == FrameType::P)
        );
    }
    frames
}

/// Feeds `samples` as single-block host packets without parity. This builds genuine padded
/// Frames, with the same parameter-set handling as a live stream.
fn stream_frames(format: u32, samples: &[&Vec<u8>], is_idr: impl Fn(usize) -> bool) -> Vec<Frame> {
    // The bundled HEVC prefix SEI spans packets, so the IDR arrives in a later packet.
    const PAYLOAD: usize = 1024 - 16;
    let mut receiver = VideoReceiver::new(VideoConfig {
        format,
        packet_size: PAYLOAD + 16,
        app_version: [7, 1, 431, -1],
        rfi: false,
        pyrowave_records: false,
        colorspace: nightjar_core::video::COLORSPACE_REC_709,
        encryption_key: None,
        early_chunks: false,
        capture_timing: false,
    });
    let mut sequence = 0u32;
    let mut events = Vec::new();
    for (index, sample) in samples.iter().enumerate() {
        let number = index as u32 + 1;
        let mut data = vec![1, 0, 0, if is_idr(index) { 2 } else { 1 }];
        let last = (sample.len() + 7) % PAYLOAD + 1;
        data.extend_from_slice(&(last as u16).to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(sample);
        let count = data.len().div_ceil(PAYLOAD);
        for (i, chunk) in data.chunks(PAYLOAD).enumerate() {
            let mut packet = [0u8; PAYLOAD + 32];
            packet[0] = 0x90;
            packet[2..4].copy_from_slice(&(sequence as u16).to_be_bytes());
            packet[4..8].copy_from_slice(&(number * 1500).to_be_bytes());
            packet[16..20].copy_from_slice(&(sequence << 8).to_le_bytes());
            packet[20..24].copy_from_slice(&number.to_le_bytes());
            packet[24] = 1 | if i == 0 { 4 } else { 0 } | if i + 1 == count { 2 } else { 0 };
            packet[26] = 0x10;
            let fec = ((i as u32) << 12) | ((count as u32) << 22);
            packet[28..32].copy_from_slice(&fec.to_le_bytes());
            packet[32..32 + chunk.len()].copy_from_slice(chunk);
            receiver.receive(&packet, 1_000_000 + u64::from(number) * 16_667, &mut events);
            sequence += 1;
        }
    }
    let frames: Vec<_> = events
        .into_iter()
        .filter_map(|event| match event {
            VideoEvent::Frame(frame) => Some(frame),
            _ => None,
        })
        .collect();
    assert_eq!(frames.len(), samples.len());
    frames
}

#[test]
fn vaapi_submit_clips_include_an_idr_and_inter_frames() {
    clip_frames(VIDEO_FORMAT_H264, crate::latency_bench::H264_CLIP);
    clip_frames(VIDEO_FORMAT_H265, crate::latency_bench::HEVC_CLIP);
    clip_frames(VIDEO_FORMAT_AV1_MAIN8, crate::latency_bench::AV1_CLIP);
}

fn format_of(codec: media::Codec) -> u32 {
    match codec {
        media::Codec::H264 => VIDEO_FORMAT_H264,
        media::Codec::Hevc => VIDEO_FORMAT_H265,
        media::Codec::Av1 => VIDEO_FORMAT_AV1_MAIN8,
    }
}

/// The native decoder beside FFmpeg's software decoder, fed with the same frames.
struct Pair {
    native: Decoder,
    shared: Arc<Shared>,
    software: media::VideoDecoder,
    /// Software pictures as NV12, by frame number, until they are asked for.
    pictures: std::collections::HashMap<i64, Vec<u8>>,
    size: (usize, usize),
}

impl Pair {
    /// Only this rung is installed, independent of other devices and any process-wide overrides.
    /// None, said once, where the default device does not decode `codec`.
    fn new(codec: media::Codec, (width, height): (usize, usize)) -> Option<Self> {
        let setup = VideoSetup {
            format: format_of(codec),
            width: width as i32,
            height: height as i32,
            logical_width: width as i32,
            logical_height: height as i32,
            fps: 60,
            chroma_packing: 0,
            color_space: COLORSPACE_REC_709,
            color_range: 0,
        };
        if !vaapi_direct::device_decodes(None, native_common::native_codec_of(&setup)) {
            eprintln!("skipped: the default VA-API device does not decode {codec:?}");
            return None;
        }
        let shared = Shared::new(Arc::new(|| {}), 8);
        let mut native = Decoder::new(shared.clone(), Hardware::None)
            .with_native_decoding(crate::config::NativeDecoding::Automatic);
        native.setup = Some(setup);
        native.vaapi_direct = Some(vaapi_direct::VaapiDirect::new(
            setup,
            shared.clone(),
            None,
            3,
        ));
        Some(Self {
            native,
            shared,
            // One thread: with more, FFmpeg does not deblock across the slices of an H.264
            // picture (`AV_CODEC_FLAG2_FAST`).
            software: media::VideoDecoder::open(codec, Hardware::None, 1, false).unwrap(),
            pictures: Default::default(),
            size: (width, height),
        })
    }

    fn decode_in_software(&mut self, frame: &Frame) {
        let number = i64::from(frame.number);
        assert_eq!(self.software.send(frame.data(), number), 0);
        self.receive();
    }

    fn receive(&mut self) {
        let (width, height) = self.size;
        while let media::Received::Frame(picture) = self.software.receive() {
            let info = picture.info();
            assert_eq!(info.kind, media::FRAME_YUV420P);
            assert_eq!((info.width as usize, info.height as usize), (width, height));
            // SAFETY: a software picture's planes are its own memory, `linesize` bytes a row.
            let row = |plane: usize, row: usize, width: usize| unsafe {
                let start = info.data[plane].add(row * info.linesize[plane] as usize);
                std::slice::from_raw_parts(start, width)
            };
            let mut nv12 = Vec::with_capacity(width * height * 3 / 2);
            for y in 0..height {
                nv12.extend_from_slice(row(0, y, width));
            }
            for y in 0..height / 2 {
                for (&cb, &cr) in row(1, y, width / 2).iter().zip(row(2, y, width / 2)) {
                    nv12.extend([cb, cr]);
                }
            }
            self.pictures.insert(info.pts, nv12);
        }
    }

    /// Takes the one picture the native decoder made of frame `number` off its queue and
    /// compares every sample of it.
    fn compare_picture(
        &mut self,
        number: u32,
    ) -> Result<crate::native_decode::VaapiOutputLease, String> {
        let (width, height) = self.size;
        let decoded = lock(&self.shared.frames).pop_front().expect("a picture");
        assert_eq!((decoded.number, decoded.rtp), (number, number * 1500));
        assert!(lock(&self.shared.frames).is_empty(), "one for each frame");
        let media::Picture::VaapiVideo { lease, meta } = decoded.picture else {
            panic!("expected a leased VA-API surface for frame {number}");
        };
        assert_eq!((meta.width as usize, meta.height as usize), self.size);
        assert_eq!(meta.pts, (i64::from(number) << 32) | i64::from(decoded.rtp));
        let descriptor = lease.export().descriptor().expect("export the picture");
        crate::dmabuf::check_nv12_layers(descriptor).expect("NV12 layers");
        assert_eq!(descriptor.width, meta.coded_width as u32);
        assert_eq!(descriptor.height, meta.coded_height as u32);
        let Some(expected) = self.pictures.remove(&i64::from(number)) else {
            return Err(format!("frame {number}: software shows none"));
        };
        let native = read_nv12(&lease, width, height)?;
        if native != expected {
            let mut differing = (0..native.len()).filter(|&at| native[at] != expected[at]);
            let first = differing.next().unwrap_or_default();
            let (luma, more) = (first < width * height, differing.count());
            return Err(format!(
                "frame {number}: {} samples differ, the first at {}, {} of {}",
                more + 1,
                first % width,
                first / width % height,
                if luma { "luma" } else { "chroma" }
            ));
        }
        Ok(lease.clone_ref())
    }

    fn check_picture(&mut self, number: u32) -> crate::native_decode::VaapiOutputLease {
        self.compare_picture(number)
            .unwrap_or_else(|difference| panic!("{difference}"))
    }

    fn errors(&self) -> u64 {
        self.shared.counters.decode_errors.load(Ordering::Relaxed)
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        self.native.cleanup();
    }
}

fn check_pictures(codec: media::Codec, bytes: &[u8]) {
    let Some(mut pair) = Pair::new(codec, (1920, 1080)) else {
        return;
    };
    let mut held: Option<crate::native_decode::VaapiOutputLease> = None;
    for frame in &clip_frames(format_of(codec), bytes) {
        pair.decode_in_software(frame);
        assert_eq!(pair.native.submit(frame), DecodeStatus::Ok);
        let lease = pair.check_picture(frame.number);
        if let Some(previous) = &held {
            assert_eq!(
                lease.generation(),
                previous.generation(),
                "unexpected session restart"
            );
            assert_ne!(
                lease.surface(),
                previous.surface(),
                "overwrote a presenter lease"
            );
        }
        held = Some(lease);
    }
    assert_eq!(pair.errors(), 0);
    let decoded = pair.shared.counters.decoded.load(Ordering::Relaxed);
    assert_eq!(decoded, FRAMES as u64);
    eprintln!("{codec:?}: {FRAMES} VA-API pictures match software decoding");
}

/// Drops a frame of the first group of pictures: nothing may be shown until the next key frame,
/// from which on every picture is right again, still on this rung and in the same session.
fn check_recovery(codec: media::Codec, bytes: &[u8]) {
    const LOST: usize = 5;
    let Some(mut pair) = Pair::new(codec, (1920, 1080)) else {
        return;
    };
    let mut generation = None;
    for (index, frame) in clip_frames(format_of(codec), bytes).iter().enumerate() {
        if index == LOST {
            continue;
        }
        let shown = !(LOST..GOP).contains(&index);
        if shown {
            pair.decode_in_software(frame);
        }
        let status = pair.native.submit(frame);
        if !shown {
            assert_eq!(status, DecodeStatus::NeedIdr, "frame {}", frame.number);
            assert!(lock(&pair.shared.frames).is_empty(), "built on a lost one");
            continue;
        }
        assert_eq!(status, DecodeStatus::Ok, "frame {}", frame.number);
        let lease = pair.check_picture(frame.number);
        let first = *generation.get_or_insert(lease.generation());
        assert_eq!(first, lease.generation(), "the session stays open");
    }
    assert!(pair.native.vaapi_direct.is_some(), "and keeps the stream");
    assert_eq!(pair.errors(), 1);
}

#[test]
#[ignore = "requires a VA-API device and libva (Linux host/NUC)"]
fn vaapi_submit_h264_matches_software_on_real_hardware() {
    check_pictures(media::Codec::H264, crate::latency_bench::H264_CLIP);
}

#[test]
#[ignore = "requires a VA-API device and libva (Linux host/NUC)"]
fn vaapi_submit_hevc_matches_software_on_real_hardware() {
    check_pictures(media::Codec::Hevc, crate::latency_bench::HEVC_CLIP);
    check_recovery(media::Codec::Hevc, crate::latency_bench::HEVC_CLIP);
    // Two long-term references each, the nearer one first. Mesa reads their order from the slice.
    let clip = include_bytes!("../../../tests/fixtures/hevc-two-long-term.mp4");
    let clip = crate::mp4::read(clip).unwrap();
    let report = compare_stream(&clip, &clip).unwrap_or_else(|difference| panic!("{difference}"));
    eprintln!("two long-term references: {report}");
}

#[test]
#[ignore = "requires a VA-API device and libva (Linux host/NUC)"]
fn vaapi_submit_av1_matches_software_on_real_hardware() {
    check_pictures(media::Codec::Av1, crate::latency_bench::AV1_CLIP);
}

/// Decodes `clip` natively and `expected` in software, and says what came of it, as an error if a
/// picture differs.
fn compare_stream(clip: &crate::mp4::Clip, expected: &crate::mp4::Clip) -> Result<String, String> {
    let codec = crate::latency_bench::decoder_codec(clip.codec);
    let size = (usize::from(clip.width), usize::from(clip.height));
    let Some(mut pair) = Pair::new(codec, size) else {
        return Ok("skipped".into());
    };
    // The receiver takes a PPS away that comes first in a picture. Behind filler data it stays.
    let filler: &[u8] = match codec {
        media::Codec::H264 => &[0, 0, 0, 1, 12, 0xff, 0x80],
        media::Codec::Hevc => &[0, 0, 0, 1, 38 << 1, 1, 0xff, 0x80],
        media::Codec::Av1 => &[],
    };
    let frames = |clip: &crate::mp4::Clip| {
        let samples = clip.samples.iter().enumerate();
        let samples: Vec<_> = samples
            .map(|(index, sample)| match index {
                0 => sample.clone(),
                _ => [filler, sample.as_slice()].concat(),
            })
            .collect();
        let samples: Vec<_> = samples.iter().collect();
        stream_frames(format_of(codec), &samples, |index| index == 0)
    };
    for frame in &frames(expected) {
        pair.decode_in_software(frame);
    }
    // A stream that reorders its pictures leaves the last ones in the decoder.
    assert_eq!(pair.software.drain(), 0);
    pair.receive();
    let (mut same, mut held_back, mut unknown) = (0, 0, 0);
    let mut differences: Vec<String> = Vec::new();
    let frames = frames(clip);
    for frame in &frames {
        pair.native.submit(frame);
        if pair.native.vaapi_direct.is_none() {
            return match differences.first() {
                Some(difference) => Err(difference.clone()),
                None => Ok(format!("left to FFmpeg after {same} matching pictures")),
            };
        }
        if lock(&pair.shared.frames).is_empty() {
            held_back += 1;
            continue;
        }
        // FFmpeg's low delay drops some pictures of a stream that reorders them.
        let shown = pair.pictures.contains_key(&i64::from(frame.number));
        match pair.compare_picture(frame.number) {
            Ok(_) => same += 1,
            Err(_) if !shown => unknown += 1,
            Err(difference) => differences.push(difference),
        }
    }
    let report = format!(
        "{same} of {} pictures as in software, {unknown} it does not show, {held_back} held back, {} errors",
        frames.len(),
        pair.errors()
    );
    match differences.first() {
        Some(difference) => Err(format!(
            "{report}, {} different: {difference}",
            differences.len()
        )),
        None => Ok(report),
    }
}

/// Other streams, such as ones with frames left out.
#[test]
#[ignore = "requires a VA-API device, libva and a folder of streams"]
fn vaapi_submit_streams_match_software_on_real_hardware() {
    crate::native_decode::stream_tests::check_folder(compare_stream);
}

/// The OpenGL renderer a stream gets for VA-API pictures, on SDL's offscreen driver.
struct Screen {
    window: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
}

impl Screen {
    fn new() -> Self {
        // SAFETY: plain SDL calls on objects made here, on this thread.
        unsafe {
            SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"offscreen".as_ptr());
            assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
            let window = SDL_CreateWindow(c"VA-API".as_ptr(), 1920, 1080, SDL_WINDOW_HIDDEN);
            let renderer = crate::sdl::create_renderer_for(window, false, false, false);
            assert!(!renderer.is_null(), "{}", crate::sdl::error());
            assert!(crate::dmabuf::renderer_imports(renderer), "OpenGL on EGL");
            Self { window, renderer }
        }
    }

    /// The pixels of `decoded` as the presenter draws it, RGBA.
    fn show(&self, texture: &mut VideoTexture, decoded: &Decoded) -> Vec<u8> {
        let uploaded = texture.upload(self.renderer, decoded);
        let drawn = texture.sdl_texture(self.renderer);
        let error = crate::sdl::error();
        assert!(
            uploaded && !drawn.is_null(),
            "{:?} {error}",
            texture.failure
        );
        let source = decoded.visible.map(|(width, height)| SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: width as f32,
            h: height as f32,
        });
        let source = source.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        // SAFETY: the live renderer with its own textures and the surfaces made here.
        unsafe {
            let access = SDL_TEXTUREACCESS_TARGET;
            let target =
                SDL_CreateTexture(self.renderer, SDL_PIXELFORMAT_RGBA32, access, 1920, 1080);
            assert!(SDL_SetRenderTarget(self.renderer, target));
            assert!(SDL_RenderTexture(
                self.renderer,
                drawn,
                source,
                std::ptr::null()
            ));
            let read = SDL_RenderReadPixels(self.renderer, std::ptr::null());
            assert!(!read.is_null(), "{}", crate::sdl::error());
            let surface = SDL_ConvertSurface(read, SDL_PIXELFORMAT_RGBA32);
            assert!(!surface.is_null(), "{}", crate::sdl::error());
            let (start, pitch) = ((*surface).pixels.cast::<u8>(), (*surface).pitch as usize);
            let row = |y| std::slice::from_raw_parts(start.add(y * pitch), 1920 * 4);
            let pixels = (0..1080).flat_map(row).copied().collect();
            SDL_DestroySurface(surface);
            SDL_DestroySurface(read);
            SDL_SetRenderTarget(self.renderer, std::ptr::null_mut());
            SDL_DestroyTexture(target);
            pixels
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: the objects made in `new`.
        unsafe {
            SDL_DestroyRenderer(self.renderer);
            SDL_DestroyWindow(self.window);
            SDL_Quit();
        }
    }
}

/// What a stream shows does not depend on who decodes it.
#[test]
#[ignore = "requires a VA-API device that EGL renders on, and SDL's offscreen driver"]
fn native_pictures_are_shown_as_ffmpegs_vaapi_pictures() {
    let screen = Screen::new();
    for (codec, clip) in [
        (media::Codec::H264, crate::latency_bench::H264_CLIP),
        (media::Codec::Hevc, crate::latency_bench::HEVC_CLIP),
        (media::Codec::Av1, crate::latency_bench::AV1_CLIP),
    ] {
        let Some(mut pair) = Pair::new(codec, (1920, 1080)) else {
            continue;
        };
        let pictures = media::Pictures::default();
        let mut ffmpeg =
            media::VideoDecoder::open_first(codec, pictures, Hardware::Vaapi, true, |_, _| {})
                .unwrap();
        assert!(ffmpeg.export_dmabuf());
        let (mut ours, mut theirs) = (VideoTexture::default(), VideoTexture::default());
        for frame in clip_frames(format_of(codec), clip).iter().take(10) {
            assert_eq!(pair.native.submit(frame), DecodeStatus::Ok);
            let native = lock(&pair.shared.frames).pop_front().expect("a picture");
            assert_eq!(ffmpeg.send(frame.data(), i64::from(frame.number)), 0);
            let media::Received::Frame(picture) = ffmpeg.receive() else {
                panic!("FFmpeg made no picture of frame {}", frame.number);
            };
            let reference = Decoded {
                picture: media::Picture::Frame(picture),
                visible: None,
                ..native
            };
            // The pump shows as much of it as of FFmpeg's.
            assert_eq!(native.picture.size(), reference.picture.size());
            let native = screen.show(&mut ours, &native);
            let reference = screen.show(&mut theirs, &reference);
            assert!(
                native.iter().any(|&sample| sample != native[0]),
                "a picture"
            );
            // Below the last rows FFmpeg's texture ends and ours has the padding the codec adds,
            // which the chroma of those rows is blended with.
            let (native, last) = native.split_at(1920 * 4 * 1078);
            let (reference, last_reference) = reference.split_at(1920 * 4 * 1078);
            assert!(native == reference, "{codec:?} frame {}", frame.number);
            let close = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 8;
            assert!(last.iter().zip(last_reference).all(close), "last rows");
        }
        eprintln!("{codec:?}: shown as FFmpeg's VA-API pictures, pixel for pixel");
    }
}

// ---- Evidence clips and loss patterns ----

use super::loss_clips::*;

fn evidence_idrs(codec: media::Codec, clip: &crate::mp4::Clip) -> Vec<bool> {
    use crate::native_decode::{Codec as NativeCodec, HevcParser, Parser};
    match codec {
        media::Codec::H264 => {
            let mut parser = Parser::new();
            clip.samples
                .iter()
                .map(|sample| {
                    parser
                        .parse_access_unit(NativeCodec::H264, sample)
                        .unwrap()
                        .is_idr
                })
                .collect()
        }
        media::Codec::Hevc => {
            let mut parser = HevcParser::new();
            clip.samples
                .iter()
                .map(|sample| parser.parse_access_unit(sample).unwrap().is_idr)
                .collect()
        }
        media::Codec::Av1 => vec![false; clip.samples.len()],
    }
}

fn evidence_frames(codec: media::Codec, clip: &crate::mp4::Clip) -> Vec<Frame> {
    let idrs = evidence_idrs(codec, clip);
    let samples = clip.samples.iter().collect::<Vec<_>>();
    stream_frames(format_of(codec), &samples, |index| idrs[index])
}

struct LossRun {
    shown: Vec<u32>,
    need_idr: usize,
    errors: u64,
    fallback: bool,
    notices: Vec<Notice>,
}

/// Runs one loss pattern through the VA-API pipeline and checks every shown picture against
/// FFmpeg's software decode of the full stream. Panics on any wrong or unexpected picture.
fn run_loss_pattern(codec: media::Codec, bytes: &[u8], keep: impl Fn(usize) -> bool) -> LossRun {
    let clip = crate::mp4::read(bytes).unwrap();
    let size = (usize::from(clip.width), usize::from(clip.height));
    let mut pair = Pair::new(codec, size).expect("VA-API decode required");
    let full = evidence_frames(codec, &clip);
    for frame in &full {
        pair.decode_in_software(frame);
    }
    assert_eq!(pair.software.drain(), 0);
    pair.receive();
    assert!(!pair.pictures.is_empty());

    // Loss is applied after packet assembly. Otherwise the receiver flushes all the
    // previously queued frames, and the missing-reference case never reaches the decoder.
    let frames = full
        .into_iter()
        .filter(|frame| keep(frame.number as usize - 1));
    let mut shown = Vec::new();
    let mut need_idr = 0;
    let mut generation = None;
    for frame in frames {
        if pair.native.vaapi_direct.is_none() {
            break;
        }
        match pair.native.submit(&frame) {
            DecodeStatus::Ok => {}
            DecodeStatus::NeedIdr => need_idr += 1,
        }
        loop {
            let number = lock(&pair.shared.frames)
                .front()
                .map(|decoded| decoded.number);
            let Some(number) = number else { break };
            let lease = pair
                .compare_picture(number)
                .unwrap_or_else(|why| panic!("wrong picture shown for frame {number}: {why}"));
            let current = lease.generation();
            if let Some(first) = generation {
                assert_eq!(first, current, "the session restarted during a loss");
            } else {
                generation = Some(current);
            }
            shown.push(number);
        }
    }
    let errors = pair.errors();
    let fallback = pair.native.vaapi_direct.is_none();
    let notices = std::mem::take(&mut *lock(&pair.shared.notices));
    LossRun {
        shown,
        need_idr,
        errors,
        fallback,
        notices,
    }
}

#[test]
#[ignore = "requires a VA-API device and libva (Linux host/NUC)"]
fn vaapi_loss_patterns_h264_and_hevc_match_software() {
    for (name, codec, bytes) in clips() {
        for (case, expected) in patterns() {
            let run = run_loss_pattern(codec, bytes, |index| expected.contains(&index));
            let numbers: Vec<_> = expected.iter().map(|&index| index as u32 + 1).collect();
            assert_eq!(run.shown, numbers, "{name} {case}");
            assert_eq!((run.need_idr, run.errors), (0, 0), "{name} {case}");
            assert!(!run.fallback && run.notices.is_empty(), "{name} {case}");
        }
    }
}

/// Removes one of the four H.264 slices from an access unit.
fn without_h264_slice(au: &[u8], which: usize) -> Vec<u8> {
    use crate::native_decode::framing::nal_units;
    let mut slices = 0;
    let mut out = Vec::new();
    for unit in nal_units(au) {
        let kind = unit.payload.first().map(|byte| byte & 0x1f);
        let slice = matches!(kind, Some(1..=5));
        let start = unit.range.start - unit.start_code_len;
        let keep = if slice {
            let keep = slices != which;
            slices += 1;
            keep
        } else {
            true
        };
        if keep {
            out.extend_from_slice(&au[start..unit.range.end]);
        }
    }
    assert_eq!(slices, 4);
    assert!(which < slices);
    out
}

#[test]
fn vaapi_submit_rejects_a_picture_missing_its_initial_macroblocks() {
    use crate::native_decode::{Codec, ParseError, Parser};
    let clip = crate::mp4::read(H264_SLICES).unwrap();
    let mut parser = Parser::new();
    for sample in &clip.samples[..5] {
        assert_eq!(
            parser
                .parse_access_unit(Codec::H264, sample)
                .unwrap()
                .slices
                .len(),
            4
        );
    }
    let damaged = without_h264_slice(&clip.samples[5], 0);
    assert!(matches!(
        parser.parse_access_unit(Codec::H264, &damaged),
        Err(ParseError::Malformed(reason)) if reason.contains("missing initial")
    ));
}

#[test]
#[ignore = "requires a VA-API device and libva (Linux host/NUC)"]
fn vaapi_fallback_keeps_a_new_decoder_on_ffmpeg() {
    let run = run_loss_pattern(media::Codec::Hevc, HEVC_X265, |index| {
        index != 5 && index != 25 && index != 45
    });
    assert!(run.fallback, "the stream should have left VA-API");
    assert_eq!(run.errors, 3);
    assert_eq!(run.need_idr, 14 + 14 + 1);
    assert!(matches!(
        run.notices.as_slice(),
        [Notice::NativeFallback(_)]
    ));
    assert_eq!(
        run.shown,
        (1..=5).chain(21..=25).chain(41..=45).collect::<Vec<_>>()
    );
    let setup = VideoSetup {
        format: VIDEO_FORMAT_H265,
        width: 256,
        height: 144,
        logical_width: 256,
        logical_height: 144,
        fps: 60,
        chroma_packing: 0,
        color_space: COLORSPACE_REC_709,
        color_range: 0,
    };
    let shared = Shared::new(Arc::new(|| {}), 8);
    let mut fresh = Decoder::new(shared.clone(), Hardware::Vaapi)
        .with_native_decoding(NativeDecoding::Automatic);
    fresh.dmabuf = true;
    fresh
        .setup_with_notice(&setup, true)
        .expect("FFmpeg opens for the next stream");
    assert!(
        fresh.vaapi_direct.is_none(),
        "the refused decoder must not come back"
    );
    assert!(fresh.decoder.is_some(), "FFmpeg decodes the next stream");
    let notices = std::mem::take(&mut *lock(&shared.notices));
    assert!(
        !notices
            .iter()
            .any(|notice| matches!(notice, Notice::NativeFallback(_))),
        "the next stream should not repeat the fallback notice"
    );
}

/// FFmpeg VA-API with memory output so we can inspect the exact samples queued for display.
fn ffmpeg_picture(shared: &Shared, number: u32, size: (usize, usize)) -> Option<Vec<u8>> {
    let mut frames = lock(&shared.frames);
    let decoded = frames.pop_front()?;
    assert!(frames.is_empty());
    assert_eq!(decoded.number, number);
    let info = decoded.picture.frame().unwrap().info();
    assert_eq!(info.kind, media::FRAME_NV12);
    let (width, height) = size;
    assert_eq!((info.width as usize, info.height as usize), size);
    let mut pixels = Vec::with_capacity(width * height * 3 / 2);
    for (plane, rows) in [(0, height), (1, height / 2)] {
        let stride = usize::try_from(info.linesize[plane]).unwrap();
        assert!(stride >= width);
        for row in 0..rows {
            // SAFETY: decoded owns the mapped NV12 planes for all visible rows.
            pixels.extend_from_slice(unsafe {
                std::slice::from_raw_parts(info.data[plane].add(row * stride), width)
            });
        }
    }
    Some(pixels)
}

#[test]
#[ignore = "known failure on Mesa 26.3.2: native and FFmpeg VA-API silently show damaged pictures without recovery"]
fn vaapi_damaged_frames_do_not_panic_or_show_wrong_pictures() {
    damaged_frames(true);
}

#[test]
#[ignore = "requires VA-API H.264 and HEVC"]
fn vaapi_damaged_frames_compare_with_ffmpeg() {
    damaged_frames(false);
}

fn damaged_frames(strict: bool) {
    let mut failures = Vec::new();
    for (name, codec, bytes) in clips() {
        let clip = crate::mp4::read(bytes).unwrap();
        let size = (usize::from(clip.width), usize::from(clip.height));
        let variants = if name == "h264-slices" {
            &[None, Some(0), Some(2), Some(3)][..]
        } else {
            &[None][..]
        };
        for &slice in variants {
            let mut damaged = clip.clone();
            let au = &mut damaged.samples[5];
            if let Some(which) = slice {
                *au = without_h264_slice(au, which);
            } else {
                au.truncate(au.len() * 2 / 3);
            }
            let mut pair = Pair::new(codec, size).expect("VA-API decode required");
            for frame in evidence_frames(codec, &clip) {
                pair.decode_in_software(&frame);
            }
            assert_eq!(pair.software.drain(), 0);
            pair.receive();
            let samples = damaged.samples.iter().collect::<Vec<_>>();
            let frames = stream_frames(format_of(codec), &samples, |index| index % 20 == 0);
            assert_eq!(frames.len(), samples.len());
            if strict {
                let mut requested = false;
                for frame in frames {
                    requested |= pair.native.submit(&frame) == DecodeStatus::NeedIdr;
                    if pair.native.vaapi_direct.is_none() {
                        break;
                    }
                    if !lock(&pair.shared.frames).is_empty()
                        && let Err(why) = pair.compare_picture(frame.number)
                    {
                        failures.push(format!("{name} removed slice {slice:?}: {why}"));
                        break;
                    }
                }
                if !requested && pair.native.vaapi_direct.is_some() {
                    failures.push(format!("{name} removed slice {slice:?}: no recovery"));
                }
                continue;
            }
            let shared = Shared::new(Arc::new(|| {}), 8);
            let mut ffmpeg = Decoder::new(shared.clone(), Hardware::Vaapi)
                .with_native_decoding(NativeDecoding::Off);
            ffmpeg
                .setup_with_notice(&pair.native.setup.unwrap(), true)
                .unwrap();
            pair.native.hardware = Hardware::Vaapi;
            let mut requests = [0; 2];
            let mut wrong = [0; 2];
            for frame in frames {
                let number = frame.number;
                let label = format!("{name} removed slice {slice:?} frame {number}");
                let reference = ffmpeg.submit(&frame);
                let native = pair.native.submit(&frame);
                assert!(matches!(
                    ffmpeg.decoder.as_ref().unwrap().hardware,
                    Hardware::Vaapi
                ));
                requests[0] += usize::from(reference == DecodeStatus::NeedIdr);
                requests[1] += usize::from(native == DecodeStatus::NeedIdr);
                let baseline = ffmpeg_picture(&shared, number, size);
                let expected = &pair.pictures[&i64::from(number)];
                let clean = baseline.as_ref() == Some(expected);
                wrong[0] += usize::from(baseline.is_some() && !clean);
                if reference == DecodeStatus::NeedIdr && native != DecodeStatus::NeedIdr {
                    failures.push(format!("{label}: missed recovery request"));
                }
                if pair.native.vaapi_direct.is_none() {
                    // A missing first slice is provably malformed. The parser refuses it
                    // before submission and the replacement decoder must resume at the IDR.
                    assert_eq!(slice, Some(0), "{label}: unexpected fallback");
                    assert!(matches!(
                        pair.native.decoder.as_ref().unwrap().hardware,
                        Hardware::Vaapi
                    ));
                    let shown = ffmpeg_picture(&pair.shared, number, size);
                    if number == 6 {
                        assert!(
                            native == DecodeStatus::NeedIdr && shown.is_none(),
                            "{label}"
                        );
                    }
                    if number >= 21 || shown.is_some() {
                        assert!(shown.as_ref() == Some(expected), "{label}: failed recovery");
                    }
                    continue;
                }
                let mut queue = lock(&pair.shared.frames);
                let Some(decoded) = queue.pop_front() else {
                    if clean || (baseline.is_some() && native != DecodeStatus::NeedIdr) {
                        failures.push(format!("{label}: missing picture"));
                    }
                    continue;
                };
                assert!(queue.is_empty());
                drop(queue);
                assert_eq!(decoded.number, number);
                let lease = decoded.picture.vaapi_lease().unwrap();
                let pixels = read_nv12(lease, size.0, size.1).unwrap();
                // Report every mismatch, even when both hardware paths show identical damage.
                if &pixels != expected {
                    wrong[1] += 1;
                    eprintln!("{label}: wrong native picture");
                    if baseline.as_ref() != Some(&pixels) {
                        failures.push(format!("{label}: wrong picture differs from FFmpeg"));
                    }
                }
            }
            eprintln!("{name} {slice:?} [FFmpeg, native] wrong={wrong:?} requests={requests:?}");
            ffmpeg.cleanup();
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "requires a VA-API device and libva (Linux host/NUC)"]
fn vaapi_built_in_check_clips_match_software_on_real_hardware() {
    for codec in [
        crate::native_decode::Codec::H264,
        crate::native_decode::Codec::Hevc,
        crate::native_decode::Codec::Av1,
    ] {
        let supported = vaapi_direct::device_decodes(None, codec);
        assert!(
            supported || codec == crate::native_decode::Codec::Av1,
            "{codec:?}"
        );
        if supported {
            assert_eq!(
                vaapi_direct::device_decodes_right_fresh(None, codec),
                Ok(()),
                "{codec:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires VA-API H.264 and HEVC"]
fn vaapi_loss_patterns_resize_while_the_presenter_holds_old_pictures() {
    for (codec, small, large) in [
        (
            media::Codec::H264,
            H264_AMF,
            crate::latency_bench::H264_CLIP,
        ),
        (
            media::Codec::Hevc,
            HEVC_AMF,
            crate::latency_bench::HEVC_CLIP,
        ),
    ] {
        let mut pair = Pair::new(codec, (256, 144)).expect("VA-API decode required");
        let mut held = Vec::new();
        let mut number = 0;
        for bytes in [small, large, small] {
            let clip = crate::mp4::read(bytes).unwrap();
            pair.size = (clip.width.into(), clip.height.into());
            let mut frames = evidence_frames(codec, &clip);
            for frame in frames.iter_mut().take(5) {
                number += 1;
                frame.number = number;
                frame.rtp_timestamp = number * 1500;
                pair.decode_in_software(frame);
                assert_eq!(pair.native.submit(frame), DecodeStatus::Ok);
                let lease = pair.check_picture(number);
                if frame.frame_type == FrameType::Idr {
                    let generation = lease.generation();
                    let pixels = read_nv12(&lease, pair.size.0, pair.size.1).unwrap();
                    held.push((generation, lease, pair.size, pixels));
                }
            }
        }
        assert_eq!(held.len(), 3);
        assert!(held.windows(2).all(|pair| pair[0].0 != pair[1].0));
        for (_, lease, (width, height), expected) in held {
            assert!(read_nv12(&lease, width, height).unwrap() == expected);
        }
        assert_eq!(pair.errors(), 0);
        assert!(pair.native.vaapi_direct.is_some());
    }
}

#[test]
#[ignore = "requires VA-API HEVC"]
fn vaapi_loss_patterns_resize_after_missing_reference_and_lost_idr() {
    let codec = media::Codec::Hevc;
    let mut pair = Pair::new(codec, (256, 144)).expect("VA-API decode required");
    let small = crate::mp4::read(HEVC_X265).unwrap();
    let frames = evidence_frames(codec, &small);
    for frame in &frames[..5] {
        pair.decode_in_software(frame);
        assert_eq!(pair.native.submit(frame), DecodeStatus::Ok);
        pair.check_picture(frame.number);
    }
    // Picture 6 went missing. Picture 7 references it. The first large GOP also
    // lost its IDR, so the receiver holds that entire GOP back.
    assert_eq!(pair.native.submit(&frames[6]), DecodeStatus::NeedIdr);
    assert!(lock(&pair.shared.frames).is_empty());
    assert_eq!(pair.errors(), 1);
    let large = crate::mp4::read(crate::latency_bench::HEVC_CLIP).unwrap();
    pair.size = (large.width.into(), large.height.into());
    let mut number = 7 + large.samples.len() as u32;
    for mut frame in evidence_frames(codec, &large) {
        number += 1;
        frame.number = number;
        frame.rtp_timestamp = number * 1500;
        pair.decode_in_software(&frame);
        assert_eq!(pair.native.submit(&frame), DecodeStatus::Ok);
        pair.check_picture(number);
    }
    assert_eq!(pair.errors(), 1);
    assert!(pair.native.vaapi_direct.is_some());
}

#[test]
#[ignore = "requires VA-API H.264 and HEVC"]
fn vaapi_loss_patterns_exhausted_surfaces_resume_at_the_next_idr() {
    for (codec, bytes) in [
        (media::Codec::H264, H264_AMF),
        (media::Codec::Hevc, HEVC_AMF),
    ] {
        let mut pair = Pair::new(codec, (256, 144)).expect("VA-API decode required");
        let frames = evidence_frames(codec, &crate::mp4::read(bytes).unwrap());
        for frame in &frames {
            pair.decode_in_software(frame);
        }
        let mut held = Vec::new();
        let mut dropped = false;
        let mut resumed = false;
        for frame in &frames {
            if dropped && frame.frame_type != FrameType::Idr {
                continue;
            }
            let status = pair.native.submit(frame);
            if status == DecodeStatus::NeedIdr {
                assert!(!dropped && !held.is_empty());
                assert!(lock(&pair.shared.frames).is_empty());
                held.clear();
                dropped = true;
            } else {
                let lease = pair.check_picture(frame.number);
                if dropped {
                    resumed = true;
                    break;
                }
                held.push(lease);
            }
        }
        assert!(resumed && pair.native.vaapi_direct.is_some());
        assert_eq!(pair.shared.counters.replaced.load(Ordering::Relaxed), 1);
        assert_eq!(pair.errors(), 0);
    }
}

#[test]
#[ignore = "requires VA-API H.264 and HEVC"]
fn vaapi_loss_patterns_host_repairs_match_full_decode() {
    for (codec, full, wire) in host_pairs() {
        let mut pair = Pair::new(codec, (256, 144)).expect("VA-API decode required");
        let full = crate::mp4::read(full).unwrap();
        let wire = crate::mp4::read(wire).unwrap();
        assert_eq!((full.samples.len(), wire.samples.len()), (64, 56));
        for frame in evidence_frames(codec, &full) {
            pair.decode_in_software(&frame);
        }
        assert_eq!(pair.software.drain(), 0);
        pair.receive();
        let mut generation = None;
        for (mut frame, index) in evidence_frames(codec, &wire).into_iter().zip(survivors()) {
            frame.number = index as u32 + 1;
            frame.rtp_timestamp = frame.number * 1500;
            frame.after_invalidation = matches!(index, 9 | 21);
            assert_eq!(
                pair.native.submit(&frame),
                DecodeStatus::Ok,
                "{codec:?} {index}"
            );
            let lease = pair.check_picture(frame.number);
            assert_eq!(
                *generation.get_or_insert(lease.generation()),
                lease.generation()
            );
        }
        assert_eq!(pair.pictures.len(), 8);
        assert!(pair.native.vaapi_direct.is_some());
        assert_eq!(pair.errors(), 0);
    }
}
