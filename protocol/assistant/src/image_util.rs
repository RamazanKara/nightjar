//! Frame crop, downscale, encoding, and pixel-delta diffing helpers for
//! `screen_capture` and `wait_for_visual_change`.

use std::borrow::Cow;
use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{ColorType, ImageEncoder, ImageReader, Limits, RgbaImage};
use rubylight_native_api::mcp_ipc::{
    CaptureCrop, CaptureFormat, FrameCaptureResult, crop_and_scale_rgba,
};
use sha2::{Digest, Sha256};

/// Explicit decode bounds guarding against PNG/WebP decompression bombs.
const MAX_DECODE_DIMENSION: u32 = 16_384;
const MAX_DECODE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

/// Per-channel absolute difference threshold above which a pixel counts as
/// changed (suppresses single-bit encoder/dither noise).
const PIXEL_DELTA_CHANNEL_THRESHOLD: u8 = 4;

/// Decoded RGBA frame paired with metadata and coordinate-space provenance.
#[derive(Clone)]
pub struct DecodedFrame {
    pub image: RgbaImage,
    pub frame_hash: u64,
    pub seq: u64,
    pub timestamp_ms: u64,
    pub crop: Option<CaptureCrop>,
    pub max_width: Option<u32>,
}

/// Returns current Unix epoch time in milliseconds.
pub fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Computes lowercase hex FIPS 180-4 SHA-256 digest.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Returns `true` when every pixel in `img` is uniform (within a small
/// channel tolerance of the first pixel), indicating a blank/solid frame.
pub fn is_blank_frame(img: &RgbaImage) -> bool {
    let raw = img.as_raw();
    if raw.len() < 4 {
        return true;
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 detected at runtime; `raw.len() >= 4`.
        return unsafe { is_blank_frame_avx2(raw) };
    }
    is_blank_frame_scalar(raw)
}

fn is_blank_frame_scalar(raw: &[u8]) -> bool {
    let first = [raw[0], raw[1], raw[2], raw[3]];
    let [r0, g0, b0, _] = first;
    let mut first_block = [0u8; 64];
    for px in first_block.as_chunks_mut::<4>().0 {
        *px = first;
    }
    let (blocks, rem) = raw.as_chunks::<64>();
    for block in blocks {
        if block == &first_block {
            continue;
        }
        let mut any_diff = false;
        for px in block.as_chunks::<4>().0 {
            any_diff |= (px[0].abs_diff(r0) > PIXEL_DELTA_CHANNEL_THRESHOLD)
                | (px[1].abs_diff(g0) > PIXEL_DELTA_CHANNEL_THRESHOLD)
                | (px[2].abs_diff(b0) > PIXEL_DELTA_CHANNEL_THRESHOLD);
        }
        if any_diff {
            return false;
        }
    }
    for px in rem.as_chunks::<4>().0 {
        if px[0].abs_diff(r0) > PIXEL_DELTA_CHANNEL_THRESHOLD
            || px[1].abs_diff(g0) > PIXEL_DELTA_CHANNEL_THRESHOLD
            || px[2].abs_diff(b0) > PIXEL_DELTA_CHANNEL_THRESHOLD
        {
            return false;
        }
    }
    true
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn is_blank_frame_avx2(raw: &[u8]) -> bool {
    use std::arch::x86_64::*;
    let [r0, g0, b0] = [raw[0], raw[1], raw[2]];
    let first_px = i32::from_ne_bytes([r0, g0, b0, 0]);
    let rgb_mask_val = i32::from_ne_bytes([0xff, 0xff, 0xff, 0]);
    let ptr = raw.as_ptr();
    let len = raw.len();
    let mut i = 0usize;
    unsafe {
        let first_v = _mm256_set1_epi32(first_px);
        let rgb_mask = _mm256_set1_epi32(rgb_mask_val);
        let thresh = _mm256_set1_epi8(PIXEL_DELTA_CHANNEL_THRESHOLD as i8);
        while i + 64 <= len {
            let v0 = _mm256_loadu_si256(ptr.add(i).cast());
            let v1 = _mm256_loadu_si256(ptr.add(i + 32).cast());
            let d0 = _mm256_and_si256(
                _mm256_or_si256(_mm256_subs_epu8(v0, first_v), _mm256_subs_epu8(first_v, v0)),
                rgb_mask,
            );
            let d1 = _mm256_and_si256(
                _mm256_or_si256(_mm256_subs_epu8(v1, first_v), _mm256_subs_epu8(first_v, v1)),
                rgb_mask,
            );
            let over = _mm256_subs_epu8(_mm256_max_epu8(d0, d1), thresh);
            if _mm256_testz_si256(over, over) == 0 {
                return false;
            }
            i += 64;
        }
        if i + 32 <= len {
            let v0 = _mm256_loadu_si256(ptr.add(i).cast());
            let d0 = _mm256_and_si256(
                _mm256_or_si256(_mm256_subs_epu8(v0, first_v), _mm256_subs_epu8(first_v, v0)),
                rgb_mask,
            );
            let over = _mm256_subs_epu8(d0, thresh);
            if _mm256_testz_si256(over, over) == 0 {
                return false;
            }
            i += 32;
        }
    }
    for px in raw[i..].as_chunks::<4>().0 {
        if px[0].abs_diff(r0) > PIXEL_DELTA_CHANNEL_THRESHOLD
            || px[1].abs_diff(g0) > PIXEL_DELTA_CHANNEL_THRESHOLD
            || px[2].abs_diff(b0) > PIXEL_DELTA_CHANNEL_THRESHOLD
        {
            return false;
        }
    }
    true
}

/// Moves the pre-encoded compressed payload out of `capture` when its format
/// matches `expected_format` and base64 decoding succeeds, avoiding clones.
pub fn take_capture_encoded_payload(
    capture: &mut FrameCaptureResult,
    expected_format: CaptureFormat,
) -> Option<(EncodedImage, Vec<u8>)> {
    let format = capture.format?;
    if format != expected_format {
        return None;
    }
    let bytes = BASE64_STANDARD
        .decode(capture.encoded_base64.as_deref()?)
        .ok()?;
    let base64_data = capture.encoded_base64.take()?;
    let sha256_hash = sha256_hex(&bytes);
    Some((
        EncodedImage {
            width: capture.width,
            height: capture.height,
            format,
            mime_type: mime_type_for(format),
            base64_data,
            sha256_hash,
        },
        bytes,
    ))
}

/// Encoded image ready for MCP `ImageContent`.
pub struct EncodedImage {
    pub width: u32,
    pub height: u32,
    pub format: CaptureFormat,
    pub mime_type: &'static str,
    pub base64_data: String,
    pub sha256_hash: String,
}

/// Decodes already-decoded compressed image bytes into a [`DecodedFrame`] using
/// explicit dimension and allocation limits.
pub fn decode_encoded_bytes_to_rgba_with_ts(
    bytes: &[u8],
    frame_hash: u64,
    seq: u64,
    timestamp_ms: u64,
    crop: Option<CaptureCrop>,
    max_width: Option<u32>,
) -> Result<DecodedFrame, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| format!("failed to detect encoded frame format: {err}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);
    let dyn_img = reader
        .decode()
        .map_err(|err| format!("failed to decode encoded frame: {err}"))?;
    Ok(DecodedFrame {
        image: dyn_img.into_rgba8(),
        frame_hash,
        seq,
        timestamp_ms,
        crop,
        max_width,
    })
}

/// Returns the MIME type for a [`CaptureFormat`].
pub fn mime_type_for(format: CaptureFormat) -> &'static str {
    match format {
        CaptureFormat::Webp => "image/webp",
        CaptureFormat::Jpeg => "image/jpeg",
        CaptureFormat::Png => "image/png",
    }
}

/// Decodes a bridge [`FrameCaptureResult`] into an [`RgbaImage`] with its capture timestamp and
/// provenance metadata.
///
/// Prefers `rgba_base64` when present and falls back to decoding
/// `encoded_base64` via `image`.
pub fn decode_capture_to_rgba_with_meta(
    capture: &FrameCaptureResult,
    timestamp_ms: u64,
    crop: Option<CaptureCrop>,
    max_width: Option<u32>,
) -> Result<DecodedFrame, String> {
    if let Some(rgba_b64) = &capture.rgba_base64 {
        let bytes = BASE64_STANDARD
            .decode(rgba_b64)
            .map_err(|err| format!("invalid rgba_base64 payload: {err}"))?;
        let expected = (capture.width as usize)
            .checked_mul(capture.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "frame dimensions overflow RGBA buffer size".to_owned())?;
        if bytes.len() != expected {
            return Err(format!(
                "RGBA byte length mismatch (expected {expected}, got {})",
                bytes.len()
            ));
        }
        let image = RgbaImage::from_raw(capture.width, capture.height, bytes)
            .ok_or_else(|| "failed to construct RgbaImage from raw pixels".to_owned())?;
        return Ok(DecodedFrame {
            image,
            frame_hash: capture.frame_hash,
            seq: capture.seq,
            timestamp_ms,
            crop,
            max_width,
        });
    }

    if let Some(encoded_b64) = &capture.encoded_base64 {
        let bytes = BASE64_STANDARD
            .decode(encoded_b64)
            .map_err(|err| format!("invalid encoded_base64 payload: {err}"))?;
        return decode_encoded_bytes_to_rgba_with_ts(
            &bytes,
            capture.frame_hash,
            capture.seq,
            timestamp_ms,
            crop,
            max_width,
        );
    }

    Err("bridge returned neither rgba_base64 nor encoded_base64 frame data".to_owned())
}

/// Applies optional crop and aspect-preserving downscale (`max_width`) to an
/// [`RgbaImage`] using the exact same nearest-neighbor [`crop_and_scale_rgba`]
/// implementation as the capture bridges so baseline alignment matches
/// bridge-scaled frames bit-for-bit. Rejects zero-size or out-of-bounds crops.
pub fn crop_and_resize(
    img: &RgbaImage,
    crop: Option<CaptureCrop>,
    max_width: Option<u32>,
) -> Result<RgbaImage, String> {
    let src_w = img.width();
    let src_h = img.height();
    let (bytes, dst_w, dst_h) =
        crop_and_scale_rgba(img.as_raw(), src_w, src_h, crop, max_width, None)
            .map_err(str::to_owned)?;
    let expected = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "destination dimensions overflow RGBA buffer size".to_owned())?;
    if bytes.len() != expected {
        return Err(format!(
            "crop/resize returned {} bytes for {dst_w}x{dst_h}x4 (expected {expected})",
            bytes.len()
        ));
    }
    RgbaImage::from_raw(dst_w, dst_h, bytes)
        .ok_or_else(|| "failed to construct resized RgbaImage from raw pixels".to_owned())
}

/// Zero-copy fast path over [`crop_and_resize`]: borrows `img` directly when
/// neither cropping nor downscaling is required.
pub fn crop_and_resize_cow<'a>(
    img: &'a RgbaImage,
    crop: Option<CaptureCrop>,
    max_width: Option<u32>,
) -> Result<Cow<'a, RgbaImage>, String> {
    if max_width == Some(0) {
        return Err("max_width must be nonzero".to_owned());
    }
    if crop.is_none() && !max_width.is_some_and(|mw| img.width() > mw) {
        return Ok(Cow::Borrowed(img));
    }
    crop_and_resize(img, crop, max_width).map(Cow::Owned)
}

/// Encodes an [`RgbaImage`] into `format` (`webp`, `jpeg`, or `png`) and returns
/// base64-encoded bytes plus MIME metadata.
pub fn encode_image(img: &RgbaImage, format: CaptureFormat) -> Result<EncodedImage, String> {
    let bytes = encode_image_bytes(img, format)?;
    Ok(EncodedImage {
        width: img.width(),
        height: img.height(),
        format,
        mime_type: mime_type_for(format),
        base64_data: BASE64_STANDARD.encode(&bytes),
        sha256_hash: sha256_hex(&bytes),
    })
}

/// Assertions report the exact same encoded-byte digest as an image response
/// without allocating the Base64 string that only ImageContent needs.
pub(crate) fn encoded_image_hash(img: &RgbaImage, format: CaptureFormat) -> Result<String, String> {
    Ok(sha256_hex(&encode_image_bytes(img, format)?))
}

fn encode_image_bytes(img: &RgbaImage, format: CaptureFormat) -> Result<Vec<u8>, String> {
    let width = img.width();
    let height = img.height();
    let est_cap = ((width as usize) * (height as usize) / 4).clamp(16 * 1024, 2 * 1024 * 1024);
    let mut bytes = Vec::with_capacity(est_cap);

    match format {
        CaptureFormat::Png => {
            let mut cursor = Cursor::new(&mut bytes);
            let encoder = PngEncoder::new(&mut cursor);
            encoder
                .write_image(img.as_raw(), width, height, ColorType::Rgba8.into())
                .map_err(|err| format!("PNG encode failed: {err}"))?;
        }
        CaptureFormat::Jpeg => {
            encode_jpeg_rgba_q85(img.as_raw(), width, height, &mut bytes)?;
        }
        CaptureFormat::Webp => {
            let mut cursor = Cursor::new(&mut bytes);
            let encoder = WebPEncoder::new_lossless(&mut cursor);
            encoder
                .encode(img.as_raw(), width, height, ColorType::Rgba8.into())
                .map_err(|err| format!("WebP encode failed: {err}"))?;
        }
    }

    Ok(bytes)
}

/// Self-contained Baseline 4:2:0 JFIF JPEG encoder (Q85) operating directly on RGBA8
/// pixels using fixed-point BT.601 conversion, Loeffler integer FDCT, exact fixed-point
/// reciprocal quantization (no `roundf` or float divisions), and a 64-bit bit buffer.
mod fast_jpeg {
    #[rustfmt::skip]
    pub(super) const ZIGZAG: [usize; 64] = [
         0,  1,  8, 16,  9,  2,  3, 10,
        17, 24, 32, 25, 18, 11,  4,  5,
        12, 19, 26, 33, 40, 48, 41, 34,
        27, 20, 13,  6,  7, 14, 21, 28,
        35, 42, 49, 56, 57, 50, 43, 36,
        29, 22, 15, 23, 30, 37, 44, 51,
        58, 59, 52, 45, 38, 31, 39, 46,
        53, 60, 61, 54, 47, 55, 62, 63,
    ];

    // ITU-T T.81 Table K.1 (luminance) and K.2 (chrominance) base quantization tables.
    #[rustfmt::skip]
    const STD_LUMA_QTABLE: [u8; 64] = [
        16, 11, 10, 16,  24,  40,  51,  61,
        12, 12, 14, 19,  26,  58,  60,  55,
        14, 13, 16, 24,  40,  57,  69,  56,
        14, 17, 22, 29,  51,  87,  80,  62,
        18, 22, 37, 56,  68, 109, 103,  77,
        24, 35, 55, 64,  81, 104, 113,  92,
        49, 64, 78, 87, 103, 121, 120, 101,
        72, 92, 95, 98, 112, 100, 103,  99,
    ];

    #[rustfmt::skip]
    const STD_CHROMA_QTABLE: [u8; 64] = [
        17, 18, 24, 47, 99, 99, 99, 99,
        18, 21, 26, 66, 99, 99, 99, 99,
        24, 26, 56, 99, 99, 99, 99, 99,
        47, 66, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99,
    ];

    // ITU-T T.81 Annex K standard Huffman tables K.3–K.6.
    const LUMA_DC_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    const LUMA_DC_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const CHROMA_DC_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
    const CHROMA_DC_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const LUMA_AC_BITS: [u8; 16] = [
        0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04, 0x00, 0x00, 0x01,
        0x7D,
    ];
    #[rustfmt::skip]
    const LUMA_AC_VALS: [u8; 162] = [
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
        0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
        0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
        0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
        0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
        0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
        0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
        0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
        0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
        0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
        0xF9, 0xFA,
    ];
    const CHROMA_AC_BITS: [u8; 16] = [
        0x00, 0x02, 0x01, 0x02, 0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02,
        0x77,
    ];
    #[rustfmt::skip]
    const CHROMA_AC_VALS: [u8; 162] = [
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
        0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
        0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
        0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
        0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
        0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
        0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
        0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
        0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
        0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
        0xF9, 0xFA,
    ];

    const fn build_huff_lut(bits: &[u8; 16], vals: &[u8]) -> [(u8, u16); 256] {
        let mut lut = [(0u8, 0u16); 256];
        let mut code = 0u32;
        let mut idx = 0usize;
        let mut len = 0usize;
        while len < 16 {
            let count = bits[len] as usize;
            let mut j = 0usize;
            while j < count {
                lut[vals[idx] as usize] = ((len + 1) as u8, code as u16);
                code += 1;
                idx += 1;
                j += 1;
            }
            code <<= 1;
            len += 1;
        }
        lut
    }

    const LUMA_DC_LUT: [(u8, u16); 256] = build_huff_lut(&LUMA_DC_BITS, &LUMA_DC_VALS);
    const CHROMA_DC_LUT: [(u8, u16); 256] = build_huff_lut(&CHROMA_DC_BITS, &CHROMA_DC_VALS);
    const LUMA_AC_LUT: [(u8, u16); 256] = build_huff_lut(&LUMA_AC_BITS, &LUMA_AC_VALS);
    const CHROMA_AC_LUT: [(u8, u16); 256] = build_huff_lut(&CHROMA_AC_BITS, &CHROMA_AC_VALS);

    pub(super) const QUANT_SHIFT: u32 = 22;

    /// Quality-85 quantization values and exact 32-bit reciprocal multipliers for
    /// `round(coeff / (8 * q))` over all `|coeff| <= 14000` (`(a * recip) >> 22 == a / (8 * q)`).
    pub(super) struct QuantTable {
        pub(super) zz_q: [u8; 64],
        pub(super) nat_half_div: [i32; 64],
        pub(super) nat_recip: [i32; 64],
    }

    const fn build_q85_table(base: &[u8; 64]) -> QuantTable {
        // IJG scale factor for quality 85: `200 - 2 * 85 = 30`.
        let mut zz_q = [0u8; 64];
        let mut nat_half_div = [0i32; 64];
        let mut nat_recip = [0i32; 64];
        let mut k = 0usize;
        while k < 64 {
            let nat = ZIGZAG[k];
            let v = base[nat] as u32;
            let scaled = (v * 30 + 50) / 100;
            let q = if scaled < 1 {
                1
            } else if scaled > 255 {
                255
            } else {
                scaled
            };
            zz_q[k] = q as u8;
            let div = 8 * q;
            let h = div >> 1;
            let r = (1u64 << QUANT_SHIFT).div_ceil(div as u64) as u32;
            nat_half_div[nat] = h as i32;
            nat_recip[nat] = r as i32;
            k += 1;
        }
        QuantTable {
            zz_q,
            nat_half_div,
            nat_recip,
        }
    }

    pub(super) const LUMA_Q85: QuantTable = build_q85_table(&STD_LUMA_QTABLE);
    pub(super) const CHROMA_Q85: QuantTable = build_q85_table(&STD_CHROMA_QTABLE);

    #[inline(always)]
    fn descale(x: i32, n: u32) -> i32 {
        (x + (1 << (n - 1))) >> n
    }

    /// 8x8 Loeffler integer forward DCT (output scaled by 8x orthonormal DCT, exact
    /// match for `div = 8 * q`). Input values are already level-shifted (`-128..=127`).
    fn fdct_8x8(block: &mut [i32; 64]) {
        const CONST_BITS: u32 = 13;
        const PASS1_BITS: u32 = 2;
        const FIX_0_298631336: i32 = 2446;
        const FIX_0_390180644: i32 = 3196;
        const FIX_0_541196100: i32 = 4433;
        const FIX_0_765366865: i32 = 6270;
        const FIX_0_899976223: i32 = 7373;
        const FIX_1_175875602: i32 = 9633;
        const FIX_1_501321110: i32 = 12299;
        const FIX_1_847759065: i32 = 15137;
        const FIX_1_961570560: i32 = 16069;
        const FIX_2_053119869: i32 = 16819;
        const FIX_2_562915447: i32 = 20995;
        const FIX_3_072711026: i32 = 25172;

        // Pass 1: rows
        for row in 0..8 {
            let base = row * 8;
            let d0 = block[base];
            let d1 = block[base + 1];
            let d2 = block[base + 2];
            let d3 = block[base + 3];
            let d4 = block[base + 4];
            let d5 = block[base + 5];
            let d6 = block[base + 6];
            let d7 = block[base + 7];

            let tmp0 = d0 + d7;
            let tmp7 = d0 - d7;
            let tmp1 = d1 + d6;
            let tmp6 = d1 - d6;
            let tmp2 = d2 + d5;
            let tmp5 = d2 - d5;
            let tmp3 = d3 + d4;
            let tmp4 = d3 - d4;

            let tmp10 = tmp0 + tmp3;
            let tmp13 = tmp0 - tmp3;
            let tmp11 = tmp1 + tmp2;
            let tmp12 = tmp1 - tmp2;

            block[base] = (tmp10 + tmp11) << PASS1_BITS;
            block[base + 4] = (tmp10 - tmp11) << PASS1_BITS;

            let z1 = (tmp12 + tmp13) * FIX_0_541196100;
            block[base + 2] = descale(z1 + tmp13 * FIX_0_765366865, CONST_BITS - PASS1_BITS);
            block[base + 6] = descale(z1 + tmp12 * (-FIX_1_847759065), CONST_BITS - PASS1_BITS);

            let z1 = tmp4 + tmp7;
            let z2 = tmp5 + tmp6;
            let mut z3 = tmp4 + tmp6;
            let mut z4 = tmp5 + tmp7;
            let z5 = (z3 + z4) * FIX_1_175875602;

            let t4 = tmp4 * FIX_0_298631336;
            let t5 = tmp5 * FIX_2_053119869;
            let t6 = tmp6 * FIX_3_072711026;
            let t7 = tmp7 * FIX_1_501321110;
            let z1 = z1 * (-FIX_0_899976223);
            let z2 = z2 * (-FIX_2_562915447);
            z3 = z3 * (-FIX_1_961570560) + z5;
            z4 = z4 * (-FIX_0_390180644) + z5;

            block[base + 7] = descale(t4 + z1 + z3, CONST_BITS - PASS1_BITS);
            block[base + 5] = descale(t5 + z2 + z4, CONST_BITS - PASS1_BITS);
            block[base + 3] = descale(t6 + z2 + z3, CONST_BITS - PASS1_BITS);
            block[base + 1] = descale(t7 + z1 + z4, CONST_BITS - PASS1_BITS);
        }

        // Pass 2: columns
        for col in 0..8 {
            let d0 = block[col];
            let d1 = block[col + 8];
            let d2 = block[col + 16];
            let d3 = block[col + 24];
            let d4 = block[col + 32];
            let d5 = block[col + 40];
            let d6 = block[col + 48];
            let d7 = block[col + 56];

            let tmp0 = d0 + d7;
            let tmp7 = d0 - d7;
            let tmp1 = d1 + d6;
            let tmp6 = d1 - d6;
            let tmp2 = d2 + d5;
            let tmp5 = d2 - d5;
            let tmp3 = d3 + d4;
            let tmp4 = d3 - d4;

            let tmp10 = tmp0 + tmp3;
            let tmp13 = tmp0 - tmp3;
            let tmp11 = tmp1 + tmp2;
            let tmp12 = tmp1 - tmp2;

            block[col] = descale(tmp10 + tmp11, PASS1_BITS);
            block[col + 32] = descale(tmp10 - tmp11, PASS1_BITS);

            let z1 = (tmp12 + tmp13) * FIX_0_541196100;
            block[col + 16] = descale(z1 + tmp13 * FIX_0_765366865, CONST_BITS + PASS1_BITS);
            block[col + 48] = descale(z1 + tmp12 * (-FIX_1_847759065), CONST_BITS + PASS1_BITS);

            let z1 = tmp4 + tmp7;
            let z2 = tmp5 + tmp6;
            let mut z3 = tmp4 + tmp6;
            let mut z4 = tmp5 + tmp7;
            let z5 = (z3 + z4) * FIX_1_175875602;

            let t4 = tmp4 * FIX_0_298631336;
            let t5 = tmp5 * FIX_2_053119869;
            let t6 = tmp6 * FIX_3_072711026;
            let t7 = tmp7 * FIX_1_501321110;
            let z1 = z1 * (-FIX_0_899976223);
            let z2 = z2 * (-FIX_2_562915447);
            z3 = z3 * (-FIX_1_961570560) + z5;
            z4 = z4 * (-FIX_0_390180644) + z5;

            block[col + 56] = descale(t4 + z1 + z3, CONST_BITS + PASS1_BITS);
            block[col + 40] = descale(t5 + z2 + z4, CONST_BITS + PASS1_BITS);
            block[col + 24] = descale(t6 + z2 + z3, CONST_BITS + PASS1_BITS);
            block[col + 8] = descale(t7 + z1 + z4, CONST_BITS + PASS1_BITS);
        }
    }

    struct BitWriter<'a> {
        out: &'a mut Vec<u8>,
        buf: u64,
        bits: u32,
    }

    impl<'a> BitWriter<'a> {
        fn new(out: &'a mut Vec<u8>) -> Self {
            Self {
                out,
                buf: 0,
                bits: 0,
            }
        }

        #[inline(always)]
        fn put_bits(&mut self, val: u64, nbits: u32) {
            self.buf = (self.buf << nbits) | val;
            self.bits += nbits;
            if self.bits >= 32 {
                self.flush_u32();
            }
        }

        #[inline]
        fn flush_u32(&mut self) {
            self.bits -= 32;
            let word = (self.buf >> self.bits) as u32;
            let inv = !word;
            // Fast check: true iff none of the 4 bytes in `word` is 0xFF (no byte stuffing).
            if (inv.wrapping_sub(0x0101_0101) & !inv & 0x8080_8080) == 0 {
                self.out.extend_from_slice(&word.to_be_bytes());
            } else {
                for b in word.to_be_bytes() {
                    self.out.push(b);
                    if b == 0xff {
                        self.out.push(0);
                    }
                }
            }
        }

        fn finish(mut self) {
            while self.bits >= 8 {
                self.bits -= 8;
                let b = ((self.buf >> self.bits) & 0xff) as u8;
                self.out.push(b);
                if b == 0xff {
                    self.out.push(0);
                }
            }
            if self.bits > 0 {
                let pad = 8 - self.bits;
                let mask = (1u64 << self.bits) - 1;
                let b = (((self.buf & mask) << pad) | ((1u64 << pad) - 1)) as u8;
                self.out.push(b);
                if b == 0xff {
                    self.out.push(0);
                }
            }
        }

        #[inline(always)]
        fn encode_quantized_natural(
            &mut self,
            q_nat: &[i32; 64],
            has_ac: bool,
            prev_dc: i32,
            dc_lut: &[(u8, u16); 256],
            ac_lut: &[(u8, u16); 256],
        ) -> i32 {
            let dc = q_nat[0];
            let diff = dc - prev_dc;
            if diff == 0 {
                let (hlen, hcode) = dc_lut[0];
                self.put_bits(u64::from(hcode), u32::from(hlen));
            } else {
                let sign = diff >> 31;
                let abs = ((diff ^ sign) - sign) as u32;
                let nbits = 32 - abs.leading_zeros();
                let (hlen, hcode) = dc_lut[nbits as usize];
                let val_bits = u64::from(((diff + sign) as u32) & ((1u32 << nbits) - 1));
                self.put_bits(
                    (u64::from(hcode) << nbits) | val_bits,
                    u32::from(hlen) + nbits,
                );
            }

            if !has_ac {
                let (hlen, hcode) = ac_lut[0x00];
                self.put_bits(u64::from(hcode), u32::from(hlen));
                return dc;
            }

            // Build a 64-bit nonzero mask in zigzag order branchlessly so Huffman encoding
            // iterates only over nonzero AC coefficients (~5–10 per block on UI screenshots).
            let mut nz_mask = 0u64;
            for k in 1..64 {
                nz_mask |= u64::from(q_nat[ZIGZAG[k]] != 0) << k;
            }
            let mut prev = 0u32;
            while nz_mask != 0 {
                let k = nz_mask.trailing_zeros();
                nz_mask &= nz_mask - 1;
                let mut zero_run = (k - prev - 1) as usize;
                prev = k;
                while zero_run >= 16 {
                    let (hlen, hcode) = ac_lut[0xF0];
                    self.put_bits(u64::from(hcode), u32::from(hlen));
                    zero_run -= 16;
                }
                let coeff = q_nat[ZIGZAG[k as usize]];
                let sign = coeff >> 31;
                let abs = ((coeff ^ sign) - sign) as u32;
                let nbits = 32 - abs.leading_zeros();
                let sym = (zero_run << 4) | (nbits as usize);
                let (hlen, hcode) = ac_lut[sym];
                let val_bits = u64::from(((coeff + sign) as u32) & ((1u32 << nbits) - 1));
                self.put_bits(
                    (u64::from(hcode) << nbits) | val_bits,
                    u32::from(hlen) + nbits,
                );
            }
            if prev < 63 {
                let (hlen, hcode) = ac_lut[0x00];
                self.put_bits(u64::from(hcode), u32::from(hlen));
            }
            dc
        }

        #[inline]
        fn encode_block_scalar(
            &mut self,
            block: &mut [i32; 64],
            prev_dc: i32,
            qt: &QuantTable,
            dc_lut: &[(u8, u16); 256],
            ac_lut: &[(u8, u16); 256],
        ) -> i32 {
            fdct_8x8(block);
            let mut q_nat = [0i32; 64];
            let mut ac_or = 0i32;
            for i in 0..64 {
                let raw = block[i];
                let sign = raw >> 31;
                let abs = ((raw ^ sign) - sign) as u32;
                let mag = (((abs + qt.nat_half_div[i] as u32) * qt.nat_recip[i] as u32)
                    >> QUANT_SHIFT) as i32;
                let coeff = (mag ^ sign) - sign;
                q_nat[i] = coeff;
                if i > 0 {
                    ac_or |= coeff;
                }
            }
            self.encode_quantized_natural(&q_nat, ac_or != 0, prev_dc, dc_lut, ac_lut)
        }
    }

    #[inline(always)]
    fn rgb_y(r: i32, g: i32, b: i32) -> i32 {
        // BT.601 full-range Y level-shifted by -128.
        ((19595 * r + 38469 * g + 7471 * b + 32768) >> 16) - 128
    }

    #[inline(always)]
    fn rgb_cb_cr(r: i32, g: i32, b: i32) -> (i32, i32) {
        // BT.601 full-range Cb/Cr already centered around 0 (level-shifted by -128).
        let cb = (-11059 * r - 21709 * g + 32768 * b + 32768) >> 16;
        let cr = (32768 * r - 27439 * g - 5329 * b + 32768) >> 16;
        (cb.clamp(-128, 127), cr.clamp(-128, 127))
    }

    fn write_dqt(out: &mut Vec<u8>, id: u8, zz_q: &[u8; 64]) {
        out.extend_from_slice(&[0xff, 0xdb, 0x00, 67, id]);
        out.extend_from_slice(zz_q);
    }

    fn write_dht(out: &mut Vec<u8>, class_id: u8, bits: &[u8; 16], vals: &[u8]) {
        let len = (2 + 1 + 16 + vals.len()) as u16;
        out.extend_from_slice(&[0xff, 0xc4]);
        out.extend_from_slice(&len.to_be_bytes());
        out.push(class_id);
        out.extend_from_slice(bits);
        out.extend_from_slice(vals);
    }

    fn write_jfif_headers(out: &mut Vec<u8>, w16: u16, h16: u16) {
        // SOI + APP0 (JFIF 1.01)
        out.extend_from_slice(&[
            0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00,
            0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
        ]);
        // DQT (tables 0 and 1)
        write_dqt(out, 0, &LUMA_Q85.zz_q);
        write_dqt(out, 1, &CHROMA_Q85.zz_q);
        // SOF0 (Baseline DCT, 4:2:0)
        out.extend_from_slice(&[0xff, 0xc0, 0x00, 17, 8]);
        out.extend_from_slice(&h16.to_be_bytes());
        out.extend_from_slice(&w16.to_be_bytes());
        out.extend_from_slice(&[
            3, // 3 components
            1, 0x22, 0, // Y: 2x2 sampling, Q0
            2, 0x11, 1, // Cb: 1x1 sampling, Q1
            3, 0x11, 1, // Cr: 1x1 sampling, Q1
        ]);
        // DHT (standard Annex K DC/AC tables)
        write_dht(out, 0x00, &LUMA_DC_BITS, &LUMA_DC_VALS);
        write_dht(out, 0x10, &LUMA_AC_BITS, &LUMA_AC_VALS);
        write_dht(out, 0x01, &CHROMA_DC_BITS, &CHROMA_DC_VALS);
        write_dht(out, 0x11, &CHROMA_AC_BITS, &CHROMA_AC_VALS);
        // SOS
        out.extend_from_slice(&[
            0xff, 0xda, 0x00, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0x00, 0x3f, 0x00,
        ]);
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn extract_edge_mcu(
        raw: &[u8],
        w: usize,
        h: usize,
        stride: usize,
        mx: usize,
        my: usize,
        y_blocks: &mut [[i32; 64]; 4],
        cb_block: &mut [i32; 64],
        cr_block: &mut [i32; 64],
    ) {
        let px_rgb = |x: usize, y: usize| -> (i32, i32, i32) {
            let at = y.min(h - 1) * stride + x.min(w - 1) * 4;
            (
                i32::from(raw[at]),
                i32::from(raw[at + 1]),
                i32::from(raw[at + 2]),
            )
        };
        for cy in 0..8 {
            let y0 = my + cy * 2;
            let y1 = y0 + 1;
            let y_block_row = (cy >> 2) * 2;
            let local_y = (cy & 3) * 2;
            for cx in 0..8 {
                let x0 = mx + cx * 2;
                let x1 = x0 + 1;
                let (r00, g00, b00) = px_rgb(x0, y0);
                let (r01, g01, b01) = px_rgb(x1, y0);
                let (r10, g10, b10) = px_rgb(x0, y1);
                let (r11, g11, b11) = px_rgb(x1, y1);
                let bi = y_block_row + (cx >> 2);
                let lx = (cx & 3) * 2;
                let y_idx = local_y * 8 + lx;
                y_blocks[bi][y_idx] = rgb_y(r00, g00, b00);
                y_blocks[bi][y_idx + 1] = rgb_y(r01, g01, b01);
                y_blocks[bi][y_idx + 8] = rgb_y(r10, g10, b10);
                y_blocks[bi][y_idx + 9] = rgb_y(r11, g11, b11);
                let ra = (r00 + r01 + r10 + r11 + 2) >> 2;
                let ga = (g00 + g01 + g10 + g11 + 2) >> 2;
                let ba = (b00 + b01 + b10 + b11 + 2) >> 2;
                let (cb, cr) = rgb_cb_cr(ra, ga, ba);
                cb_block[cy * 8 + cx] = cb;
                cr_block[cy * 8 + cx] = cr;
            }
        }
    }

    pub(super) fn encode_rgba_q85_scalar(raw: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
        let stride = w * 4;
        write_jfif_headers(out, w as u16, h as u16);

        let mut writer = BitWriter::new(out);
        let (mut prev_y, mut prev_cb, mut prev_cr) = (0i32, 0i32, 0i32);
        let mut y_blocks = [[0i32; 64]; 4];
        let mut cb_block = [0i32; 64];
        let mut cr_block = [0i32; 64];

        for my in (0..h).step_by(16) {
            let full_h = my + 16 <= h;
            for mx in (0..w).step_by(16) {
                if full_h && mx + 16 <= w {
                    for cy in 0..8 {
                        let y_top = my + cy * 2;
                        let r0 = &raw[y_top * stride + mx * 4..y_top * stride + (mx + 16) * 4];
                        let r1 = &raw
                            [(y_top + 1) * stride + mx * 4..(y_top + 1) * stride + (mx + 16) * 4];
                        let y_block_row = (cy >> 2) * 2;
                        let local_y = (cy & 3) * 2;
                        for cx in 0..8 {
                            let bi = y_block_row + (cx >> 2);
                            let lx = (cx & 3) * 2;
                            let o0 = cx * 8;
                            let o1 = o0 + 4;
                            let (r00, g00, b00) = (
                                i32::from(r0[o0]),
                                i32::from(r0[o0 + 1]),
                                i32::from(r0[o0 + 2]),
                            );
                            let (r01, g01, b01) = (
                                i32::from(r0[o1]),
                                i32::from(r0[o1 + 1]),
                                i32::from(r0[o1 + 2]),
                            );
                            let (r10, g10, b10) = (
                                i32::from(r1[o0]),
                                i32::from(r1[o0 + 1]),
                                i32::from(r1[o0 + 2]),
                            );
                            let (r11, g11, b11) = (
                                i32::from(r1[o1]),
                                i32::from(r1[o1 + 1]),
                                i32::from(r1[o1 + 2]),
                            );
                            let y_idx = local_y * 8 + lx;
                            y_blocks[bi][y_idx] = rgb_y(r00, g00, b00);
                            y_blocks[bi][y_idx + 1] = rgb_y(r01, g01, b01);
                            y_blocks[bi][y_idx + 8] = rgb_y(r10, g10, b10);
                            y_blocks[bi][y_idx + 9] = rgb_y(r11, g11, b11);
                            let ra = (r00 + r01 + r10 + r11 + 2) >> 2;
                            let ga = (g00 + g01 + g10 + g11 + 2) >> 2;
                            let ba = (b00 + b01 + b10 + b11 + 2) >> 2;
                            let (cb, cr) = rgb_cb_cr(ra, ga, ba);
                            cb_block[cy * 8 + cx] = cb;
                            cr_block[cy * 8 + cx] = cr;
                        }
                    }
                } else {
                    extract_edge_mcu(
                        raw,
                        w,
                        h,
                        stride,
                        mx,
                        my,
                        &mut y_blocks,
                        &mut cb_block,
                        &mut cr_block,
                    );
                }
                for yb in &mut y_blocks {
                    prev_y = writer.encode_block_scalar(
                        yb,
                        prev_y,
                        &LUMA_Q85,
                        &LUMA_DC_LUT,
                        &LUMA_AC_LUT,
                    );
                }
                prev_cb = writer.encode_block_scalar(
                    &mut cb_block,
                    prev_cb,
                    &CHROMA_Q85,
                    &CHROMA_DC_LUT,
                    &CHROMA_AC_LUT,
                );
                prev_cr = writer.encode_block_scalar(
                    &mut cr_block,
                    prev_cr,
                    &CHROMA_Q85,
                    &CHROMA_DC_LUT,
                    &CHROMA_AC_LUT,
                );
            }
        }
        writer.finish();
        out.extend_from_slice(&[0xff, 0xd9]);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn transpose_8x8_i32_avx2(r: &mut [std::arch::x86_64::__m256i; 8]) {
        use std::arch::x86_64::*;
        let t0 = _mm256_unpacklo_epi32(r[0], r[1]);
        let t1 = _mm256_unpackhi_epi32(r[0], r[1]);
        let t2 = _mm256_unpacklo_epi32(r[2], r[3]);
        let t3 = _mm256_unpackhi_epi32(r[2], r[3]);
        let t4 = _mm256_unpacklo_epi32(r[4], r[5]);
        let t5 = _mm256_unpackhi_epi32(r[4], r[5]);
        let t6 = _mm256_unpacklo_epi32(r[6], r[7]);
        let t7 = _mm256_unpackhi_epi32(r[6], r[7]);

        let s0 = _mm256_unpacklo_epi64(t0, t2);
        let s1 = _mm256_unpackhi_epi64(t0, t2);
        let s2 = _mm256_unpacklo_epi64(t1, t3);
        let s3 = _mm256_unpackhi_epi64(t1, t3);
        let s4 = _mm256_unpacklo_epi64(t4, t6);
        let s5 = _mm256_unpackhi_epi64(t4, t6);
        let s6 = _mm256_unpacklo_epi64(t5, t7);
        let s7 = _mm256_unpackhi_epi64(t5, t7);

        r[0] = _mm256_permute2x128_si256::<0x20>(s0, s4);
        r[1] = _mm256_permute2x128_si256::<0x20>(s1, s5);
        r[2] = _mm256_permute2x128_si256::<0x20>(s2, s6);
        r[3] = _mm256_permute2x128_si256::<0x20>(s3, s7);
        r[4] = _mm256_permute2x128_si256::<0x31>(s0, s4);
        r[5] = _mm256_permute2x128_si256::<0x31>(s1, s5);
        r[6] = _mm256_permute2x128_si256::<0x31>(s2, s6);
        r[7] = _mm256_permute2x128_si256::<0x31>(s3, s7);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn fdct_1d_avx2<const SHIFT_EVEN: i32, const SHIFT_ODD: i32, const LEFT_EVEN: bool>(
        r: &mut [std::arch::x86_64::__m256i; 8],
    ) {
        use std::arch::x86_64::*;
        let tmp0 = _mm256_add_epi32(r[0], r[7]);
        let tmp7 = _mm256_sub_epi32(r[0], r[7]);
        let tmp1 = _mm256_add_epi32(r[1], r[6]);
        let tmp6 = _mm256_sub_epi32(r[1], r[6]);
        let tmp2 = _mm256_add_epi32(r[2], r[5]);
        let tmp5 = _mm256_sub_epi32(r[2], r[5]);
        let tmp3 = _mm256_add_epi32(r[3], r[4]);
        let tmp4 = _mm256_sub_epi32(r[3], r[4]);

        let tmp10 = _mm256_add_epi32(tmp0, tmp3);
        let tmp13 = _mm256_sub_epi32(tmp0, tmp3);
        let tmp11 = _mm256_add_epi32(tmp1, tmp2);
        let tmp12 = _mm256_sub_epi32(tmp1, tmp2);

        let sum04 = _mm256_add_epi32(tmp10, tmp11);
        let dif04 = _mm256_sub_epi32(tmp10, tmp11);
        if LEFT_EVEN {
            r[0] = _mm256_slli_epi32::<SHIFT_EVEN>(sum04);
            r[4] = _mm256_slli_epi32::<SHIFT_EVEN>(dif04);
        } else {
            let round_e = _mm256_set1_epi32(1 << (SHIFT_EVEN - 1));
            r[0] = _mm256_srai_epi32::<SHIFT_EVEN>(_mm256_add_epi32(sum04, round_e));
            r[4] = _mm256_srai_epi32::<SHIFT_EVEN>(_mm256_add_epi32(dif04, round_e));
        }

        let round_o = _mm256_set1_epi32(1 << (SHIFT_ODD - 1));
        let z1 = _mm256_mullo_epi32(_mm256_add_epi32(tmp12, tmp13), _mm256_set1_epi32(4433));
        r[2] = _mm256_srai_epi32::<SHIFT_ODD>(_mm256_add_epi32(
            _mm256_add_epi32(z1, _mm256_mullo_epi32(tmp13, _mm256_set1_epi32(6270))),
            round_o,
        ));
        r[6] = _mm256_srai_epi32::<SHIFT_ODD>(_mm256_add_epi32(
            _mm256_add_epi32(z1, _mm256_mullo_epi32(tmp12, _mm256_set1_epi32(-15137))),
            round_o,
        ));

        let oz1 = _mm256_add_epi32(tmp4, tmp7);
        let oz2 = _mm256_add_epi32(tmp5, tmp6);
        let oz3 = _mm256_add_epi32(tmp4, tmp6);
        let oz4 = _mm256_add_epi32(tmp5, tmp7);
        let oz5 = _mm256_mullo_epi32(_mm256_add_epi32(oz3, oz4), _mm256_set1_epi32(9633));

        let t4 = _mm256_mullo_epi32(tmp4, _mm256_set1_epi32(2446));
        let t5 = _mm256_mullo_epi32(tmp5, _mm256_set1_epi32(16819));
        let t6 = _mm256_mullo_epi32(tmp6, _mm256_set1_epi32(25172));
        let t7 = _mm256_mullo_epi32(tmp7, _mm256_set1_epi32(12299));
        let oz1 = _mm256_mullo_epi32(oz1, _mm256_set1_epi32(-7373));
        let oz2 = _mm256_mullo_epi32(oz2, _mm256_set1_epi32(-20995));
        let oz3 = _mm256_add_epi32(_mm256_mullo_epi32(oz3, _mm256_set1_epi32(-16069)), oz5);
        let oz4 = _mm256_add_epi32(_mm256_mullo_epi32(oz4, _mm256_set1_epi32(-3196)), oz5);

        r[7] = _mm256_srai_epi32::<SHIFT_ODD>(_mm256_add_epi32(
            _mm256_add_epi32(_mm256_add_epi32(t4, oz1), oz3),
            round_o,
        ));
        r[5] = _mm256_srai_epi32::<SHIFT_ODD>(_mm256_add_epi32(
            _mm256_add_epi32(_mm256_add_epi32(t5, oz2), oz4),
            round_o,
        ));
        r[3] = _mm256_srai_epi32::<SHIFT_ODD>(_mm256_add_epi32(
            _mm256_add_epi32(_mm256_add_epi32(t6, oz2), oz3),
            round_o,
        ));
        r[1] = _mm256_srai_epi32::<SHIFT_ODD>(_mm256_add_epi32(
            _mm256_add_epi32(_mm256_add_epi32(t7, oz1), oz4),
            round_o,
        ));
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn fdct_and_quantize_avx2(
        block: &[i32; 64],
        qt: &QuantTable,
        q_nat: &mut [i32; 64],
    ) -> bool {
        use std::arch::x86_64::*;
        unsafe {
            let bp = block.as_ptr();
            let mut r = [
                _mm256_loadu_si256(bp.cast()),
                _mm256_loadu_si256(bp.add(8).cast()),
                _mm256_loadu_si256(bp.add(16).cast()),
                _mm256_loadu_si256(bp.add(24).cast()),
                _mm256_loadu_si256(bp.add(32).cast()),
                _mm256_loadu_si256(bp.add(40).cast()),
                _mm256_loadu_si256(bp.add(48).cast()),
                _mm256_loadu_si256(bp.add(56).cast()),
            ];
            // Pass 1 (rows): transpose -> 8-wide 1D DCT -> transpose back.
            transpose_8x8_i32_avx2(&mut r);
            fdct_1d_avx2::<2, 11, true>(&mut r);
            transpose_8x8_i32_avx2(&mut r);
            // Pass 2 (columns): 8-wide 1D DCT directly on rows.
            fdct_1d_avx2::<2, 15, false>(&mut r);

            let hp = qt.nat_half_div.as_ptr();
            let rp = qt.nat_recip.as_ptr();
            let qp = q_nat.as_mut_ptr();
            let mut ac_or = _mm256_setzero_si256();
            let mask_ac0 = _mm256_setr_epi32(0, -1, -1, -1, -1, -1, -1, -1);
            for (row, &raw) in r.iter().enumerate() {
                let abs = _mm256_abs_epi32(raw);
                let half = _mm256_loadu_si256(hp.add(row * 8).cast());
                let recip = _mm256_loadu_si256(rp.add(row * 8).cast());
                let mag =
                    _mm256_srli_epi32::<22>(_mm256_mullo_epi32(_mm256_add_epi32(abs, half), recip));
                let coeff = _mm256_sign_epi32(mag, raw);
                _mm256_storeu_si256(qp.add(row * 8).cast(), coeff);
                let ac_part = if row == 0 {
                    _mm256_and_si256(coeff, mask_ac0)
                } else {
                    coeff
                };
                ac_or = _mm256_or_si256(ac_or, ac_part);
            }
            _mm256_testz_si256(ac_or, ac_or) == 0
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn encode_rgba_q85_avx2(raw: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
        use std::arch::x86_64::*;
        let stride = w * 4;
        write_jfif_headers(out, w as u16, h as u16);

        let mut writer = BitWriter::new(out);
        let (mut prev_y, mut prev_cb, mut prev_cr) = (0i32, 0i32, 0i32);
        let mut y_blocks = [[0i32; 64]; 4];
        let mut cb_block = [0i32; 64];
        let mut cr_block = [0i32; 64];
        let mut q_nat = [0i32; 64];

        unsafe {
            let mask_ff = _mm256_set1_epi32(0xff);
            let cy_r = _mm256_set1_epi32(19595);
            let cy_g = _mm256_set1_epi32(38469);
            let cy_b = _mm256_set1_epi32(7471);
            let ccb_r = _mm256_set1_epi32(-11059);
            let ccb_g = _mm256_set1_epi32(-21709);
            let ccr_g = _mm256_set1_epi32(-27439);
            let ccr_b = _mm256_set1_epi32(-5329);
            let c_32768 = _mm256_set1_epi32(32768);
            let c_128 = _mm256_set1_epi32(128);
            let c_neg128 = _mm256_set1_epi32(-128);
            let c_127 = _mm256_set1_epi32(127);
            let c_two = _mm256_set1_epi32(2);
            let raw_ptr = raw.as_ptr();

            for my in (0..h).step_by(16) {
                let full_h = my + 16 <= h;
                for mx in (0..w).step_by(16) {
                    if full_h && mx + 16 <= w {
                        // Interior 16x16 MCU: 8-wide AVX2 RGBA -> 4 Y blocks + 2x2 averaged Cb/Cr.
                        for cy in 0..8 {
                            let y_top = my + cy * 2;
                            let p0 = raw_ptr.add(y_top * stride + mx * 4);
                            let p1 = raw_ptr.add((y_top + 1) * stride + mx * 4);

                            let px0l = _mm256_loadu_si256(p0.cast());
                            let px0r = _mm256_loadu_si256(p0.add(32).cast());
                            let px1l = _mm256_loadu_si256(p1.cast());
                            let px1r = _mm256_loadu_si256(p1.add(32).cast());

                            let r0l = _mm256_and_si256(px0l, mask_ff);
                            let g0l = _mm256_and_si256(_mm256_srli_epi32::<8>(px0l), mask_ff);
                            let b0l = _mm256_and_si256(_mm256_srli_epi32::<16>(px0l), mask_ff);

                            let r0r = _mm256_and_si256(px0r, mask_ff);
                            let g0r = _mm256_and_si256(_mm256_srli_epi32::<8>(px0r), mask_ff);
                            let b0r = _mm256_and_si256(_mm256_srli_epi32::<16>(px0r), mask_ff);

                            let r1l = _mm256_and_si256(px1l, mask_ff);
                            let g1l = _mm256_and_si256(_mm256_srli_epi32::<8>(px1l), mask_ff);
                            let b1l = _mm256_and_si256(_mm256_srli_epi32::<16>(px1l), mask_ff);

                            let r1r = _mm256_and_si256(px1r, mask_ff);
                            let g1r = _mm256_and_si256(_mm256_srli_epi32::<8>(px1r), mask_ff);
                            let b1r = _mm256_and_si256(_mm256_srli_epi32::<16>(px1r), mask_ff);

                            let y0l = _mm256_sub_epi32(
                                _mm256_srai_epi32::<16>(_mm256_add_epi32(
                                    _mm256_add_epi32(
                                        _mm256_mullo_epi32(r0l, cy_r),
                                        _mm256_mullo_epi32(g0l, cy_g),
                                    ),
                                    _mm256_add_epi32(_mm256_mullo_epi32(b0l, cy_b), c_32768),
                                )),
                                c_128,
                            );
                            let y0r = _mm256_sub_epi32(
                                _mm256_srai_epi32::<16>(_mm256_add_epi32(
                                    _mm256_add_epi32(
                                        _mm256_mullo_epi32(r0r, cy_r),
                                        _mm256_mullo_epi32(g0r, cy_g),
                                    ),
                                    _mm256_add_epi32(_mm256_mullo_epi32(b0r, cy_b), c_32768),
                                )),
                                c_128,
                            );
                            let y1l = _mm256_sub_epi32(
                                _mm256_srai_epi32::<16>(_mm256_add_epi32(
                                    _mm256_add_epi32(
                                        _mm256_mullo_epi32(r1l, cy_r),
                                        _mm256_mullo_epi32(g1l, cy_g),
                                    ),
                                    _mm256_add_epi32(_mm256_mullo_epi32(b1l, cy_b), c_32768),
                                )),
                                c_128,
                            );
                            let y1r = _mm256_sub_epi32(
                                _mm256_srai_epi32::<16>(_mm256_add_epi32(
                                    _mm256_add_epi32(
                                        _mm256_mullo_epi32(r1r, cy_r),
                                        _mm256_mullo_epi32(g1r, cy_g),
                                    ),
                                    _mm256_add_epi32(_mm256_mullo_epi32(b1r, cy_b), c_32768),
                                )),
                                c_128,
                            );

                            let yb_base = (cy >> 2) * 2;
                            let local_row = (cy & 3) * 16;
                            _mm256_storeu_si256(
                                y_blocks[yb_base].as_mut_ptr().add(local_row).cast(),
                                y0l,
                            );
                            _mm256_storeu_si256(
                                y_blocks[yb_base].as_mut_ptr().add(local_row + 8).cast(),
                                y1l,
                            );
                            _mm256_storeu_si256(
                                y_blocks[yb_base + 1].as_mut_ptr().add(local_row).cast(),
                                y0r,
                            );
                            _mm256_storeu_si256(
                                y_blocks[yb_base + 1].as_mut_ptr().add(local_row + 8).cast(),
                                y1r,
                            );

                            let ra = _mm256_srli_epi32::<2>(_mm256_add_epi32(
                                _mm256_permute4x64_epi64::<0xD8>(_mm256_hadd_epi32(
                                    _mm256_add_epi32(r0l, r1l),
                                    _mm256_add_epi32(r0r, r1r),
                                )),
                                c_two,
                            ));
                            let ga = _mm256_srli_epi32::<2>(_mm256_add_epi32(
                                _mm256_permute4x64_epi64::<0xD8>(_mm256_hadd_epi32(
                                    _mm256_add_epi32(g0l, g1l),
                                    _mm256_add_epi32(g0r, g1r),
                                )),
                                c_two,
                            ));
                            let ba = _mm256_srli_epi32::<2>(_mm256_add_epi32(
                                _mm256_permute4x64_epi64::<0xD8>(_mm256_hadd_epi32(
                                    _mm256_add_epi32(b0l, b1l),
                                    _mm256_add_epi32(b0r, b1r),
                                )),
                                c_two,
                            ));

                            let cb = _mm256_srai_epi32::<16>(_mm256_add_epi32(
                                _mm256_add_epi32(
                                    _mm256_mullo_epi32(ra, ccb_r),
                                    _mm256_mullo_epi32(ga, ccb_g),
                                ),
                                _mm256_add_epi32(_mm256_slli_epi32::<15>(ba), c_32768),
                            ));
                            let cr = _mm256_srai_epi32::<16>(_mm256_add_epi32(
                                _mm256_add_epi32(
                                    _mm256_slli_epi32::<15>(ra),
                                    _mm256_mullo_epi32(ga, ccr_g),
                                ),
                                _mm256_add_epi32(_mm256_mullo_epi32(ba, ccr_b), c_32768),
                            ));
                            let cb = _mm256_max_epi32(_mm256_min_epi32(cb, c_127), c_neg128);
                            let cr = _mm256_max_epi32(_mm256_min_epi32(cr, c_127), c_neg128);
                            _mm256_storeu_si256(cb_block.as_mut_ptr().add(cy * 8).cast(), cb);
                            _mm256_storeu_si256(cr_block.as_mut_ptr().add(cy * 8).cast(), cr);
                        }
                    } else {
                        extract_edge_mcu(
                            raw,
                            w,
                            h,
                            stride,
                            mx,
                            my,
                            &mut y_blocks,
                            &mut cb_block,
                            &mut cr_block,
                        );
                    }
                    for yb in &y_blocks {
                        let has_ac = fdct_and_quantize_avx2(yb, &LUMA_Q85, &mut q_nat);
                        prev_y = writer.encode_quantized_natural(
                            &q_nat,
                            has_ac,
                            prev_y,
                            &LUMA_DC_LUT,
                            &LUMA_AC_LUT,
                        );
                    }
                    let has_cb = fdct_and_quantize_avx2(&cb_block, &CHROMA_Q85, &mut q_nat);
                    prev_cb = writer.encode_quantized_natural(
                        &q_nat,
                        has_cb,
                        prev_cb,
                        &CHROMA_DC_LUT,
                        &CHROMA_AC_LUT,
                    );
                    let has_cr = fdct_and_quantize_avx2(&cr_block, &CHROMA_Q85, &mut q_nat);
                    prev_cr = writer.encode_quantized_natural(
                        &q_nat,
                        has_cr,
                        prev_cr,
                        &CHROMA_DC_LUT,
                        &CHROMA_AC_LUT,
                    );
                }
            }
        }
        writer.finish();
        out.extend_from_slice(&[0xff, 0xd9]);
    }

    pub(super) fn encode_rgba_q85(
        raw: &[u8],
        width: u32,
        height: u32,
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let (Ok(w16), Ok(h16)) = (u16::try_from(width), u16::try_from(height)) else {
            return Err(format!("JPEG dimensions out of range: {width}x{height}"));
        };
        if w16 == 0 || h16 == 0 {
            return Err(format!("JPEG dimensions must be nonzero: {width}x{height}"));
        }
        let w = width as usize;
        let h = height as usize;
        let stride = w * 4;
        if raw.len() != stride * h {
            return Err(format!(
                "JPEG RGBA buffer length mismatch: got {}, expected {}",
                raw.len(),
                stride * h
            ));
        }
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 detected at runtime and `raw.len() == w * h * 4`.
            unsafe { encode_rgba_q85_avx2(raw, w, h, out) };
            return Ok(());
        }
        encode_rgba_q85_scalar(raw, w, h, out);
        Ok(())
    }
}

fn encode_jpeg_rgba_q85(
    raw: &[u8],
    width: u32,
    height: u32,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    fast_jpeg::encode_rgba_q85(raw, width, height, out)
}

fn count_changed_row_scalar(base_row: &[u8], curr_row: &[u8]) -> u64 {
    let mut changed = 0u64;
    let (base_blocks, base_rem) = base_row.as_chunks::<64>();
    let (curr_blocks, curr_rem) = curr_row.as_chunks::<64>();
    for (bb, cb) in base_blocks.iter().zip(curr_blocks) {
        if bb == cb {
            continue;
        }
        for (a, b) in bb.as_chunks::<4>().0.iter().zip(cb.as_chunks::<4>().0) {
            let diff = (a[0].abs_diff(b[0]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
                | (a[1].abs_diff(b[1]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
                | (a[2].abs_diff(b[2]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
                | (a[3].abs_diff(b[3]) > PIXEL_DELTA_CHANNEL_THRESHOLD);
            changed += u64::from(diff);
        }
    }
    for (a, b) in base_rem
        .as_chunks::<4>()
        .0
        .iter()
        .zip(curr_rem.as_chunks::<4>().0)
    {
        let diff = (a[0].abs_diff(b[0]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
            | (a[1].abs_diff(b[1]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
            | (a[2].abs_diff(b[2]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
            | (a[3].abs_diff(b[3]) > PIXEL_DELTA_CHANNEL_THRESHOLD);
        changed += u64::from(diff);
    }
    changed
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn count_changed_row_avx2(base_row: &[u8], curr_row: &[u8]) -> u64 {
    use std::arch::x86_64::*;
    debug_assert_eq!(base_row.len(), curr_row.len());
    let len = base_row.len();
    let ap = base_row.as_ptr();
    let bp = curr_row.as_ptr();
    let mut i = 0usize;
    let mut changed = 0u64;
    unsafe {
        let thresh = _mm256_set1_epi8(PIXEL_DELTA_CHANNEL_THRESHOLD as i8);
        let zero = _mm256_setzero_si256();
        let ones = _mm256_set1_epi32(1);
        let mut acc0 = zero;
        let mut acc1 = zero;
        while i + 64 <= len {
            let a0 = _mm256_loadu_si256(ap.add(i).cast());
            let b0 = _mm256_loadu_si256(bp.add(i).cast());
            let d0 = _mm256_or_si256(_mm256_subs_epu8(a0, b0), _mm256_subs_epu8(b0, a0));
            let over0 = _mm256_subs_epu8(d0, thresh);
            let eq0 = _mm256_cmpeq_epi32(over0, zero);
            acc0 = _mm256_add_epi32(acc0, _mm256_andnot_si256(eq0, ones));

            let a1 = _mm256_loadu_si256(ap.add(i + 32).cast());
            let b1 = _mm256_loadu_si256(bp.add(i + 32).cast());
            let d1 = _mm256_or_si256(_mm256_subs_epu8(a1, b1), _mm256_subs_epu8(b1, a1));
            let over1 = _mm256_subs_epu8(d1, thresh);
            let eq1 = _mm256_cmpeq_epi32(over1, zero);
            acc1 = _mm256_add_epi32(acc1, _mm256_andnot_si256(eq1, ones));
            i += 64;
        }
        if i + 32 <= len {
            let a0 = _mm256_loadu_si256(ap.add(i).cast());
            let b0 = _mm256_loadu_si256(bp.add(i).cast());
            let d0 = _mm256_or_si256(_mm256_subs_epu8(a0, b0), _mm256_subs_epu8(b0, a0));
            let over0 = _mm256_subs_epu8(d0, thresh);
            let eq0 = _mm256_cmpeq_epi32(over0, zero);
            acc0 = _mm256_add_epi32(acc0, _mm256_andnot_si256(eq0, ones));
            i += 32;
        }
        let sum = _mm256_add_epi32(acc0, acc1);
        let mut lanes = [0u32; 8];
        _mm256_storeu_si256(lanes.as_mut_ptr().cast(), sum);
        for lane in lanes {
            changed += u64::from(lane);
        }
    }
    for (a, b) in base_row[i..]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(curr_row[i..].as_chunks::<4>().0)
    {
        let diff = (a[0].abs_diff(b[0]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
            | (a[1].abs_diff(b[1]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
            | (a[2].abs_diff(b[2]) > PIXEL_DELTA_CHANNEL_THRESHOLD)
            | (a[3].abs_diff(b[3]) > PIXEL_DELTA_CHANNEL_THRESHOLD);
        changed += u64::from(diff);
    }
    changed
}

/// Computes the percentage (`0.0..=100.0`) of changed pixels between `baseline`
/// and `current` inside optional `region`.
///
/// If dimensions differ, returns `100.0`.
pub fn pixel_diff_pct(
    baseline: &RgbaImage,
    current: &RgbaImage,
    region: Option<CaptureCrop>,
) -> Result<f64, String> {
    if baseline.dimensions() != current.dimensions() {
        return Ok(100.0);
    }

    let (x0, y0, w, h) = match region {
        Some(rect) => {
            if rect.width == 0 || rect.height == 0 {
                return Err("region width and height must be nonzero".to_owned());
            }
            let end_x = rect
                .x
                .checked_add(rect.width)
                .ok_or_else(|| "region x + width overflow".to_owned())?;
            let end_y = rect
                .y
                .checked_add(rect.height)
                .ok_or_else(|| "region y + height overflow".to_owned())?;
            if end_x > current.width() || end_y > current.height() {
                return Err(format!(
                    "region ({}, {}, {}x{}) exceeds frame bounds ({}x{})",
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    current.width(),
                    current.height()
                ));
            }
            (rect.x, rect.y, rect.width, rect.height)
        }
        None => (0, 0, current.width(), current.height()),
    };

    let total = u64::from(w) * u64::from(h);
    if total == 0 {
        return Ok(0.0);
    }

    let base_raw = baseline.as_raw();
    let curr_raw = current.as_raw();
    if region.is_none() && base_raw == curr_raw {
        return Ok(0.0);
    }

    let mut changed: u64 = 0;
    let stride = (current.width() as usize) * 4;
    let row_x0 = (x0 as usize) * 4;
    let row_bytes = (w as usize) * 4;
    #[cfg(target_arch = "x86_64")]
    let use_avx2 = std::is_x86_feature_detected!("avx2");

    for y in y0..(y0 + h) {
        let start = (y as usize) * stride + row_x0;
        let base_row = &base_raw[start..start + row_bytes];
        let curr_row = &curr_raw[start..start + row_bytes];
        if base_row == curr_row {
            continue;
        }
        #[cfg(target_arch = "x86_64")]
        if use_avx2 {
            // SAFETY: AVX2 detected at runtime; `base_row.len() == curr_row.len()`.
            changed += unsafe { count_changed_row_avx2(base_row, curr_row) };
            continue;
        }
        changed += count_changed_row_scalar(base_row, curr_row);
    }

    Ok((changed as f64 / total as f64) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn capture_bridges_emit_standard_base64_for_every_tail_and_byte_value() {
        use rubylight_native_api::mcp_ipc::encode_capture_base64;

        let mut bytes: Vec<u8> = (0..=255).collect();
        let mut seed = 0x0684_d52b_u32;
        for _ in 0..16_384 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            bytes.push((seed >> 24) as u8);
        }
        for len in (0..=256)
            .chain((257..bytes.len()).step_by(101))
            .chain([bytes.len()])
        {
            assert_eq!(
                encode_capture_base64(&bytes[..len]),
                BASE64_STANDARD.encode(&bytes[..len])
            );
        }
    }

    #[test]
    fn assertions_keep_the_encoded_image_digest_for_every_format() {
        let image = RgbaImage::from_fn(11, 13, |x, y| Rgba([x as u8, y as u8, (x * y) as u8, 255]));
        for format in [CaptureFormat::Png, CaptureFormat::Webp, CaptureFormat::Jpeg] {
            let encoded = encode_image(&image, format).unwrap();
            let bytes = BASE64_STANDARD.decode(&encoded.base64_data).unwrap();
            assert_eq!(
                encoded_image_hash(&image, format).unwrap(),
                sha256_hex(&bytes)
            );
        }
    }

    #[test]
    fn crop_resize_and_encode_all_formats() {
        let mut img = RgbaImage::from_pixel(64, 32, Rgba([20, 120, 220, 255]));
        for x in 0..16 {
            img.put_pixel(x, 0, Rgba([255, 0, 0, 255]));
        }

        let out = crop_and_resize(
            &img,
            Some(CaptureCrop {
                x: 0,
                y: 0,
                width: 32,
                height: 16,
            }),
            Some(16),
        )
        .expect("crop and resize");
        assert_eq!(out.dimensions(), (16, 8));

        for fmt in [CaptureFormat::Png, CaptureFormat::Jpeg, CaptureFormat::Webp] {
            let enc = encode_image(&out, fmt).expect("encode");
            assert_eq!(enc.width, 16);
            assert_eq!(enc.height, 8);
            assert!(!enc.base64_data.is_empty());
            let decoded = BASE64_STANDARD.decode(&enc.base64_data).expect("b64");
            let back = image::load_from_memory(&decoded).expect("round-trip decode");
            assert_eq!((back.width(), back.height()), (16, 8));
        }
    }

    #[test]
    fn pixel_diff_pct_respects_region_and_threshold() {
        let a = RgbaImage::from_pixel(10, 10, Rgba([100, 100, 100, 255]));
        let mut b = a.clone();
        // Sub-threshold noise ignored.
        b.put_pixel(0, 0, Rgba([102, 100, 100, 255]));
        assert_eq!(pixel_diff_pct(&a, &b, None).expect("diff"), 0.0);

        // Change 4 pixels in top-left 2x2 quadrant.
        for y in 0..2 {
            for x in 0..2 {
                b.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        let full = pixel_diff_pct(&a, &b, None).expect("full diff");
        assert!((full - 4.0).abs() < 0.001);

        let inside = pixel_diff_pct(
            &a,
            &b,
            Some(CaptureCrop {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            }),
        )
        .expect("inside diff");
        assert!((inside - 100.0).abs() < 0.001);

        let outside = pixel_diff_pct(
            &a,
            &b,
            Some(CaptureCrop {
                x: 5,
                y: 5,
                width: 5,
                height: 5,
            }),
        )
        .expect("outside diff");
        assert_eq!(outside, 0.0);
    }

    #[test]
    fn sha256_vectors_and_blank_frame_check() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let blank = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 255]));
        assert!(is_blank_frame(&blank));

        let mut non_blank = blank;
        non_blank.put_pixel(3, 4, Rgba([200, 200, 200, 255]));
        assert!(!is_blank_frame(&non_blank));
    }

    #[test]
    fn crop_and_resize_matches_bridge_nearest_neighbor_on_checkerboard_and_crisp_text() {
        // High-frequency 1px checkerboard on left half + crisp 1px-stroke bitmap glyphs on right half.
        // Triangle filtering smears alternating black/white pixels to ~128 grey, causing massive
        // false-positive diffs against the bridge's nearest-neighbor `crop_and_scale_rgba`.
        let (w, h) = (128u32, 64u32);
        let mut img = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255]));
        for y in 0..h {
            for x in 0..(w / 2) {
                let c = if (x + y) % 2 == 0 { 0 } else { 255 };
                img.put_pixel(x, y, Rgba([c, c, c, 255]));
            }
        }
        // Crisp 1-pixel vertical/horizontal strokes simulating sharp text glyphs ("H I E").
        for y in 8..56 {
            for &x in &[70u32, 78, 86, 94, 102, 110] {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        for x in 70..112 {
            for &y in &[12u32, 30, 50] {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }

        let crop = Some(CaptureCrop {
            x: 4,
            y: 4,
            width: 120,
            height: 56,
        });
        let max_width = Some(60);

        let (bridge_bytes, bw, bh) =
            crop_and_scale_rgba(img.as_raw(), w, h, crop, max_width, None).expect("bridge scale");
        let bridge_img = RgbaImage::from_raw(bw, bh, bridge_bytes).expect("bridge RgbaImage");

        let aligned = crop_and_resize(&img, crop, max_width).expect("aligned scale");
        assert_eq!(aligned.dimensions(), (bw, bh));
        assert_eq!(
            pixel_diff_pct(&aligned, &bridge_img, None).expect("diff"),
            0.0,
            "aligned baseline must match bridge nearest-neighbor output with 0.0% diff"
        );
        assert_eq!(aligned.as_raw(), bridge_img.as_raw());

        // Zero-copy fast path borrows untouched image without reallocating.
        let borrowed = crop_and_resize_cow(&img, None, Some(128)).expect("cow no-op");
        assert!(matches!(borrowed, Cow::Borrowed(_)));
    }

    #[test]
    fn sha256_hex_matches_block_boundary_vectors() {
        let cases: &[(usize, &str)] = &[
            (
                0,
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                55,
                "463eb28e72f82e0a96c0a4cc53690c571281131f672aa229e0d45ae59b598b59",
            ),
            (
                56,
                "da2ae4d6b36748f2a318f23e7ab1dfdf45acdc9d049bd80e59de82a60895f562",
            ),
            (
                63,
                "29af2686fd53374a36b0846694cc342177e428d1647515f078784d69cdb9e488",
            ),
            (
                64,
                "fdeab9acf3710362bd2658cdc9a29e8f9c757fcf9811603a8c447cd1d9151108",
            ),
            (
                65,
                "4bfd2c8b6f1eec7a2afeb48b934ee4b2694182027e6d0fc075074f2fabb31781",
            ),
            (
                119,
                "da18797ed7c3a777f0847f429724a2d8cd5138e6ed2895c3fa1a6d39d18f7ec6",
            ),
            (
                120,
                "f52b23db1fbb6ded89ef42a23ce0c8922c45f25c50b568a93bf1c075420bbb7c",
            ),
            (
                128,
                "471fb943aa23c511f6f72f8d1652d9c880cfa392ad80503120547703e56a2be5",
            ),
        ];
        for &(len, expected) in cases {
            let input: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(sha256_hex(&input), expected, "len={len}");
        }
    }

    #[test]
    fn encode_image_jpeg_returns_matching_sha256_and_decodes_cleanly() {
        let mut img = RgbaImage::new(8, 8);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgba([(x * 32) as u8, (y * 32) as u8, 128, 255]);
        }
        let encoded = encode_image(&img, CaptureFormat::Jpeg).expect("jpeg encode");
        let raw = BASE64_STANDARD
            .decode(&encoded.base64_data)
            .expect("decode b64");
        assert_eq!(encoded.sha256_hash, sha256_hex(&raw));
        let decoded = decode_encoded_bytes_to_rgba_with_ts(&raw, 42, 7, 1000, None, None)
            .expect("decode jpeg");
        assert_eq!(decoded.image.dimensions(), (8, 8));
    }

    #[test]
    fn decode_encoded_bytes_rejects_oversized_dimensions() {
        // Minimal PNG header claiming 20000x20000 pixels (exceeds MAX_DECODE_DIMENSION).
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&20_000u32.to_be_bytes());
        png.extend_from_slice(&20_000u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&0u32.to_be_bytes());
        assert!(decode_encoded_bytes_to_rgba_with_ts(&png, 1, 1, 0, None, None).is_err());
    }

    #[test]
    fn crop_and_resize_top_left_unscaled_crop_returns_tight_buffer_and_encodes_png() {
        let mut img = RgbaImage::from_pixel(64, 36, Rgba([10, 20, 30, 255]));
        for y in 0..18 {
            for x in 0..32 {
                img.put_pixel(x, y, Rgba([200, (x * 4) as u8, (y * 8) as u8, 255]));
            }
        }
        let crop = Some(CaptureCrop {
            x: 0,
            y: 0,
            width: 32,
            height: 18,
        });
        let cropped = crop_and_resize(&img, crop, None).expect("top-left unscaled crop");
        assert_eq!(cropped.dimensions(), (32, 18));
        assert_eq!(cropped.as_raw().len(), 32 * 18 * 4);
        assert_eq!(*cropped.get_pixel(31, 17), Rgba([200, 124, 136, 255]));
        let encoded = encode_image(&cropped, CaptureFormat::Png).expect("encode tight png");
        assert_eq!((encoded.width, encoded.height), (32, 18));
    }

    #[test]
    fn fast_jpeg_q85_roundtrips_edge_dimensions_and_preserves_quality() {
        for (w, h) in [
            (1u32, 1u32),
            (7, 9),
            (15, 17),
            (16, 16),
            (17, 15),
            (64, 36),
            (128, 72),
            (131, 77),
        ] {
            let mut img = RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let r = ((x * 255) / w.max(1)) as u8;
                    let g = ((y * 255) / h.max(1)) as u8;
                    let b = (r / 2) + (g / 2);
                    img.put_pixel(x, y, Rgba([r, g, b, 255]));
                }
            }
            let encoded = encode_image(&img, CaptureFormat::Jpeg).expect("jpeg encode");
            let raw = BASE64_STANDARD
                .decode(&encoded.base64_data)
                .expect("decode b64");
            // Verify AVX2 path produces bit-identical JFIF bytes to the portable scalar path.
            let mut scalar_raw = Vec::new();
            fast_jpeg::encode_rgba_q85_scalar(
                img.as_raw(),
                w as usize,
                h as usize,
                &mut scalar_raw,
            );
            assert_eq!(raw, scalar_raw, "{w}x{h} AVX2 vs scalar JPEG mismatch");
            assert_eq!(encoded.sha256_hash, sha256_hex(&raw));
            let decoded =
                decode_encoded_bytes_to_rgba_with_ts(&raw, 1, 1, 0, None, None).expect("decode");
            assert_eq!(decoded.image.dimensions(), (w, h));
            if w >= 16 && h >= 16 {
                let mut mse = 0.0f64;
                for (a, b) in img
                    .as_raw()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(decoded.image.as_raw().as_chunks::<4>().0)
                {
                    for c in 0..3 {
                        let d = f64::from(a[c]) - f64::from(b[c]);
                        mse += d * d;
                    }
                }
                mse /= f64::from(w * h * 3);
                let psnr = if mse == 0.0 {
                    99.0
                } else {
                    10.0 * (255.0 * 255.0 / mse).log10()
                };
                assert!(psnr > 34.0, "{w}x{h} PSNR too low: {psnr:.2} dB");
            }
        }
        // Verify exact fixed-point reciprocal quantization across the full DCT coefficient range.
        for qt in [&fast_jpeg::LUMA_Q85, &fast_jpeg::CHROMA_Q85] {
            for k in 0..64 {
                let nat = fast_jpeg::ZIGZAG[k];
                let div = 8u32 * u32::from(qt.zz_q[k]);
                let half = qt.nat_half_div[nat] as u32;
                let recip = qt.nat_recip[nat] as u32;
                assert_eq!(half, div >> 1);
                for mag in 0u32..=10_000 {
                    assert_eq!(
                        ((mag + half) * recip) >> fast_jpeg::QUANT_SHIFT,
                        (mag + half) / div,
                        "quant mismatch k={k} div={div} mag={mag}"
                    );
                }
            }
        }
        // Extreme solid white/black images stress 0xFF byte stuffing in entropy coding.
        for solid in [Rgba([255, 255, 255, 255]), Rgba([0, 0, 0, 255])] {
            let img = RgbaImage::from_pixel(64, 64, solid);
            let encoded = encode_image(&img, CaptureFormat::Jpeg).expect("solid jpeg");
            let raw = BASE64_STANDARD
                .decode(&encoded.base64_data)
                .expect("decode b64");
            let decoded =
                decode_encoded_bytes_to_rgba_with_ts(&raw, 1, 1, 0, None, None).expect("decode");
            assert_eq!(decoded.image.dimensions(), (64, 64));
            assert!(is_blank_frame(&decoded.image));
        }
    }

    #[test]
    fn simd_pixel_diff_and_blank_frame_match_scalar_exactly() {
        for w in [1u32, 3, 7, 8, 15, 16, 17, 31, 32, 33, 64, 129] {
            let mut a = RgbaImage::from_pixel(w, 5, Rgba([100, 120, 140, 255]));
            let mut b = a.clone();
            // Sub-threshold noise across every pixel (diff <= 4)
            for (i, px) in b.as_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px[0] = px[0].wrapping_add((i % 5) as u8);
                px[1] = px[1].wrapping_sub((i % 5) as u8);
            }
            assert!(is_blank_frame(&b), "w={w} sub-threshold noise is blank");
            assert_eq!(
                is_blank_frame(&b),
                is_blank_frame_scalar(b.as_raw()),
                "w={w} blank parity"
            );
            assert_eq!(
                pixel_diff_pct(&a, &b, None).unwrap(),
                0.0,
                "w={w} sub-threshold diff is 0"
            );

            // Cross threshold (+5) on a single channel at various alignments including alpha
            for ch in 0..4 {
                let mut c = b.clone();
                let x = (w - 1).min(ch as u32 * 7);
                c.get_pixel_mut(x, 2)[ch] = a.get_pixel(x, 2)[ch].wrapping_add(5);
                let got_row = count_changed_row_scalar(
                    &a.as_raw()[(2 * w * 4) as usize..(3 * w * 4) as usize],
                    &c.as_raw()[(2 * w * 4) as usize..(3 * w * 4) as usize],
                );
                let pct = pixel_diff_pct(&a, &c, None).unwrap();
                let expected_pct = (got_row as f64 / f64::from(w * 5)) * 100.0;
                assert!(
                    (pct - expected_pct).abs() < 1e-9,
                    "w={w} ch={ch} got={pct} expected={expected_pct}"
                );
                // Alpha change does not make a blank frame non-blank; RGB change does.
                assert_eq!(
                    is_blank_frame(&c),
                    is_blank_frame_scalar(c.as_raw()),
                    "w={w} ch={ch} blank parity"
                );
                assert_eq!(is_blank_frame(&c), ch == 3, "w={w} ch={ch} blank check");
            }
            // Also vary pixel 0 alpha to confirm alpha is ignored in blank detection.
            a.get_pixel_mut(0, 0)[3] = 0;
            assert!(is_blank_frame(&a));
        }
    }
}
