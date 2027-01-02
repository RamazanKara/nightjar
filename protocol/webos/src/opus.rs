//! Opus decoding (and 5.1 layout repacking) with libopus, opened at run time: the TV's own
//! `libopus.so.0`, which webOS has from version 5 on, else the copy in the app's `lib/` folder.

use std::ffi::{c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use libloading::Library;
use nightjar_core::rtsp::OpusConfig;

/// `OPUS_APPLICATION_AUDIO` from `opus_defines.h` (used for DualSense Bluetooth speaker).
const OPUS_APPLICATION_AUDIO: c_int = 2049;
/// `OPUS_APPLICATION_RESTRICTED_LOWDELAY` from `opus_defines.h`.
const OPUS_APPLICATION_RESTRICTED_LOWDELAY: c_int = 2051;
/// Standard `opus_encoder_ctl` request constants from `opus_defines.h`.
const OPUS_SET_BITRATE_REQUEST: c_int = 4002;
const OPUS_SET_VBR_REQUEST: c_int = 4006;
const OPUS_SET_COMPLEXITY_REQUEST: c_int = 4010;

/// Standard 5.1 surround Opus multistream layout expected by webOS NDL's hardware Opus decoder
/// (`ss4s/modules/webos/ndl/webos5/ndl_audio.c`): 4 streams, 2 coupled `(FL,FR)` + `(RL,RR)`,
/// mono `C` + `LFE`.
pub const NDL_51_STREAMS: u8 = 4;
pub const NDL_51_COUPLED: u8 = 2;
pub const NDL_51_MAPPING: [u8; 6] = [0, 1, 4, 5, 2, 3];

/// Whether a host's 5.1 Opus stream already uses the exact coupled layout that webOS NDL decodes
/// natively without repacking.
pub fn is_ndl_51_passthrough(config: &OpusConfig) -> bool {
    config.sample_rate == 48_000
        && config.channel_count == 6
        && config.streams == NDL_51_STREAMS
        && config.coupled_streams == NDL_51_COUPLED
        && config.mapping[..6] == NDL_51_MAPPING
}

struct Api {
    _lib: Library,
    create: unsafe extern "C" fn(i32, c_int, c_int, c_int, *const u8, *mut c_int) -> *mut c_void,
    decode: unsafe extern "C" fn(*mut c_void, *const u8, i32, *mut i16, c_int, c_int) -> c_int,
    destroy: unsafe extern "C" fn(*mut c_void),
    enc_create: Option<
        unsafe extern "C" fn(i32, c_int, c_int, c_int, *const u8, c_int, *mut c_int) -> *mut c_void,
    >,
    enc_encode: Option<unsafe extern "C" fn(*mut c_void, *const i16, c_int, *mut u8, i32) -> i32>,
    enc_destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    stereo_enc_create: Option<unsafe extern "C" fn(i32, c_int, c_int, *mut c_int) -> *mut c_void>,
    stereo_enc_ctl: Option<unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int>,
    stereo_enc_encode:
        Option<unsafe extern "C" fn(*mut c_void, *const i16, c_int, *mut u8, i32) -> i32>,
    stereo_enc_destroy: Option<unsafe extern "C" fn(*mut c_void)>,
}

/// Where libopus is looked for. The TV's own comes first, tuned for its chip.
fn candidates(app_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::from("libopus.so.0"), PathBuf::from("libopus.so")];
    found.extend(app_dir.map(|dir| dir.join("lib/libopus.so.0")));
    found
}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let mut last = String::from("not found");
        for candidate in candidates(crate::paths::app_dir().as_deref()) {
            if candidate.is_absolute() && !candidate.exists() {
                continue;
            }
            // SAFETY: loading libopus runs no code beyond its initialisers.
            let lib = match unsafe { Library::new(&candidate) } {
                Ok(lib) => lib,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            // SAFETY: the libopus 1.x multistream decoder and optional encoder ABI.
            let bound = unsafe {
                let create = lib.get(b"opus_multistream_decoder_create\0").map(|f| *f);
                let decode = lib.get(b"opus_multistream_decode\0").map(|f| *f);
                let destroy = lib.get(b"opus_multistream_decoder_destroy\0").map(|f| *f);
                let enc_create = lib
                    .get(b"opus_multistream_encoder_create\0")
                    .ok()
                    .map(|f| *f);
                let enc_encode = lib.get(b"opus_multistream_encode\0").ok().map(|f| *f);
                let enc_destroy = lib
                    .get(b"opus_multistream_encoder_destroy\0")
                    .ok()
                    .map(|f| *f);
                let stereo_enc_create = lib.get(b"opus_encoder_create\0").ok().map(|f| *f);
                let stereo_enc_ctl = lib.get(b"opus_encoder_ctl\0").ok().map(|f| *f);
                let stereo_enc_encode = lib.get(b"opus_encode\0").ok().map(|f| *f);
                let stereo_enc_destroy = lib.get(b"opus_encoder_destroy\0").ok().map(|f| *f);
                match (create, decode, destroy) {
                    (Ok(create), Ok(decode), Ok(destroy)) => Some((
                        create,
                        decode,
                        destroy,
                        enc_create,
                        enc_encode,
                        enc_destroy,
                        stereo_enc_create,
                        stereo_enc_ctl,
                        stereo_enc_encode,
                        stereo_enc_destroy,
                    )),
                    _ => None,
                }
            };
            if let Some((
                create,
                decode,
                destroy,
                enc_create,
                enc_encode,
                enc_destroy,
                stereo_enc_create,
                stereo_enc_ctl,
                stereo_enc_encode,
                stereo_enc_destroy,
            )) = bound
            {
                crate::log::line(&format!("audio: libopus from {}", candidate.display()));
                return Ok(Api {
                    _lib: lib,
                    create,
                    decode,
                    destroy,
                    enc_create,
                    enc_encode,
                    enc_destroy,
                    stereo_enc_create,
                    stereo_enc_ctl,
                    stereo_enc_encode,
                    stereo_enc_destroy,
                });
            }
        }
        Err(format!("libopus could not be opened: {last}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// A multistream Opus decoder for one stream's layout.
pub struct Decoder {
    api: &'static Api,
    state: *mut c_void,
    pub channels: usize,
    pub samples_per_frame: usize,
}

// SAFETY: the decoder state is used from one thread at a time (the audio thread owns it).
unsafe impl Send for Decoder {}

fn validate_decoder_config(config: &OpusConfig) -> Result<(), String> {
    if !matches!(
        config.sample_rate,
        8_000 | 12_000 | 16_000 | 24_000 | 48_000
    ) {
        return Err(format!(
            "opus decoder requires a valid Opus sample rate (got {} Hz)",
            config.sample_rate
        ));
    }
    if config.channel_count == 0 || usize::from(config.channel_count) > config.mapping.len() {
        return Err(format!(
            "opus decoder requires 1..={} channels (got {}ch)",
            config.mapping.len(),
            config.channel_count
        ));
    }
    if config.streams == 0 || config.coupled_streams > config.streams {
        return Err(format!(
            "opus decoder got invalid stream layout ({} streams, {} coupled)",
            config.streams, config.coupled_streams
        ));
    }
    Ok(())
}

impl Decoder {
    pub fn new(config: &OpusConfig, samples_per_frame: usize) -> Result<Self, String> {
        validate_decoder_config(config)?;
        if samples_per_frame == 0
            || c_int::try_from(samples_per_frame).is_err()
            || samples_per_frame
                .checked_mul(usize::from(config.channel_count))
                .is_none()
        {
            return Err(format!(
                "opus decoder got invalid samples_per_frame ({samples_per_frame})"
            ));
        }
        let api = api()?;
        let mut error = 0;
        // SAFETY: the mapping array holds `channel_count` entries (MAX_CHANNELS is larger).
        let state = unsafe {
            (api.create)(
                config.sample_rate as i32,
                c_int::from(config.channel_count),
                c_int::from(config.streams),
                c_int::from(config.coupled_streams),
                config.mapping.as_ptr(),
                &mut error,
            )
        };
        if state.is_null() || error != 0 {
            if !state.is_null() {
                // SAFETY: `state` was allocated by `opus_multistream_decoder_create`.
                unsafe { (api.destroy)(state) };
            }
            return Err(format!("opus decoder: error {error}"));
        }
        Ok(Self {
            api,
            state,
            channels: usize::from(config.channel_count),
            samples_per_frame,
        })
    }

    /// Decodes one packet (or conceals a lost one) into interleaved s16 samples; returns the
    /// samples per channel written.
    pub fn decode(&mut self, packet: Option<&[u8]>, out: &mut Vec<i16>) -> usize {
        out.resize(self.samples_per_frame * self.channels, 0);
        let (data, len) = match packet {
            Some(p) => {
                let Ok(len) = i32::try_from(p.len()) else {
                    out.fill(0);
                    return self.samples_per_frame;
                };
                (p.as_ptr(), len)
            }
            None => (std::ptr::null(), 0),
        };
        // SAFETY: `out` holds samples_per_frame * channels samples; `data` is `len` bytes or null.
        let n = unsafe {
            (self.api.decode)(
                self.state,
                data,
                len,
                out.as_mut_ptr(),
                self.samples_per_frame as c_int,
                0,
            )
        };
        if n < 0 {
            out.fill(0);
            return self.samples_per_frame;
        }
        let frames = (n as usize).min(self.samples_per_frame);
        out.truncate(frames * self.channels);
        frames
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: created by opus_multistream_decoder_create, destroyed once.
        unsafe { (self.api.destroy)(self.state) };
    }
}

/// Transcodes a non-standard 5.1 Opus stream (for example, 6 uncoupled streams from high-quality
/// audio mode) into the standard 4-stream / 2-coupled layout that webOS NDL hardware Opus accepts.
pub struct Repacker {
    decoder: Decoder,
    api: &'static Api,
    encoder: *mut c_void,
    pcm: Vec<i16>,
    encoded: Vec<u8>,
}

// SAFETY: owned exclusively by the audio thread.
unsafe impl Send for Repacker {}

impl Repacker {
    pub fn new(config: &OpusConfig, samples_per_frame: usize) -> Result<Self, String> {
        if config.channel_count != 6 || config.sample_rate != 48_000 {
            return Err(format!(
                "opus 5.1 repacker requires 6 channels at 48 kHz (got {}ch at {} Hz)",
                config.channel_count, config.sample_rate
            ));
        }
        let api = api()?;
        let (Some(enc_create), Some(_), Some(_)) =
            (api.enc_create, api.enc_encode, api.enc_destroy)
        else {
            return Err(
                "libopus lacks multistream encoder symbols for 5.1 layout repacking".into(),
            );
        };
        let decoder = Decoder::new(config, samples_per_frame)?;
        let mut error = 0;
        // SAFETY: `NDL_51_MAPPING` has 6 valid entries matching 4 streams / 2 coupled.
        let encoder = unsafe {
            enc_create(
                config.sample_rate as i32,
                6,
                c_int::from(NDL_51_STREAMS),
                c_int::from(NDL_51_COUPLED),
                NDL_51_MAPPING.as_ptr(),
                OPUS_APPLICATION_RESTRICTED_LOWDELAY,
                &mut error,
            )
        };
        if encoder.is_null() || error != 0 {
            if !encoder.is_null()
                && let Some(destroy) = api.enc_destroy
            {
                // SAFETY: `encoder` was allocated by `opus_multistream_encoder_create`.
                unsafe { destroy(encoder) };
            }
            return Err(format!("opus 5.1 repacker encoder: error {error}"));
        }
        Ok(Self {
            decoder,
            api,
            encoder,
            pcm: Vec::with_capacity(samples_per_frame * 6),
            encoded: vec![0u8; 4096],
        })
    }

    pub fn repack(&mut self, packet: Option<&[u8]>) -> Option<&[u8]> {
        let samples = self.decoder.decode(packet, &mut self.pcm);
        let encode = self.api.enc_encode?;
        let frames = c_int::try_from(samples).ok()?;
        let cap = i32::try_from(self.encoded.len()).ok()?;
        // SAFETY: `self.pcm` holds `samples * 6` samples and `self.encoded` is a live writable buffer.
        let written = unsafe {
            encode(
                self.encoder,
                self.pcm.as_ptr(),
                frames,
                self.encoded.as_mut_ptr(),
                cap,
            )
        };
        let written = usize::try_from(written).ok()?;
        (written > 0 && written <= self.encoded.len()).then(|| &self.encoded[..written])
    }
}

impl Drop for Repacker {
    fn drop(&mut self) {
        if let Some(destroy) = self.api.enc_destroy {
            // SAFETY: created by opus_multistream_encoder_create, destroyed once.
            unsafe { destroy(self.encoder) };
        }
    }
}

/// Stereo Opus encoder for DualSense Bluetooth speaker packets: 48 kHz stereo, 160 kbps CBR,
/// VBR off, complexity 0 (480 stereo frames -> 200-byte packet).
pub struct StereoEncoder {
    api: &'static Api,
    state: *mut c_void,
}

// SAFETY: an Opus encoder is plain memory owned by one Bluetooth controller worker at a time.
unsafe impl Send for StereoEncoder {}

impl StereoEncoder {
    pub fn new_dualsense() -> Result<Self, String> {
        let api = api()?;
        let (Some(create), Some(ctl), Some(_), Some(destroy)) = (
            api.stereo_enc_create,
            api.stereo_enc_ctl,
            api.stereo_enc_encode,
            api.stereo_enc_destroy,
        ) else {
            return Err("libopus lacks stereo encoder symbols".into());
        };
        let mut error = 0;
        // SAFETY: valid 48 kHz stereo Opus parameters; error code checked below.
        let state = unsafe { create(48_000, 2, OPUS_APPLICATION_AUDIO, &mut error) };
        if state.is_null() || error != 0 {
            if !state.is_null() {
                // SAFETY: allocated by `opus_encoder_create`.
                unsafe { destroy(state) };
            }
            return Err(format!("opus stereo encoder create failed ({error})"));
        }
        let encoder = Self { api, state };
        for (req, value) in [
            (OPUS_SET_BITRATE_REQUEST, 160_000 as c_int),
            (OPUS_SET_VBR_REQUEST, 0 as c_int),
            (OPUS_SET_COMPLEXITY_REQUEST, 0 as c_int),
        ] {
            // SAFETY: live encoder; each request takes one `c_int`.
            let rc = unsafe { ctl(encoder.state, req, value) };
            if rc != 0 {
                return Err(format!("opus_encoder_ctl({req}) failed ({rc})"));
            }
        }
        Ok(encoder)
    }

    /// Encodes 480 interleaved stereo frames into a fixed 200-byte CBR Opus frame.
    pub fn encode_480(&mut self, pcm: &[i16; 960]) -> Option<[u8; 200]> {
        let encode = self.api.stereo_enc_encode?;
        let mut out = [0u8; 200];
        // SAFETY: `pcm` has 480 stereo frames (960 i16s), `out` has 200 bytes.
        let n = unsafe { encode(self.state, pcm.as_ptr(), 480, out.as_mut_ptr(), 200) };
        (n > 0).then_some(out)
    }
}

impl Drop for StereoEncoder {
    fn drop(&mut self) {
        if let Some(destroy) = self.api.stereo_enc_destroy {
            // SAFETY: allocated by `opus_encoder_create`, destroyed once.
            unsafe { destroy(self.state) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One package serves every TV: webOS 5 and later keep playing with their own libopus,
    /// and webOS 4, which has none, gets the packaged one.
    #[test]
    fn the_tvs_own_libopus_comes_before_the_packaged_one() {
        let found = candidates(Some(Path::new("/app")));
        assert_eq!(found[0], Path::new("libopus.so.0"));
        assert_eq!(found.last().unwrap(), Path::new("/app/lib/libopus.so.0"));
        assert!(candidates(None).iter().all(|path| path.is_relative()));
    }

    #[test]
    fn recognizes_standard_ndl_51_layout_and_flags_nonstandard_for_repacking() {
        let standard = OpusConfig {
            sample_rate: 48_000,
            channel_count: 6,
            streams: 4,
            coupled_streams: 2,
            mapping: [0, 1, 4, 5, 2, 3, 0, 0, 0, 0, 0, 0],
        };
        assert!(is_ndl_51_passthrough(&standard));

        let uncoupled_hq = OpusConfig {
            streams: 6,
            coupled_streams: 0,
            ..standard
        };
        assert!(!is_ndl_51_passthrough(&uncoupled_hq));

        let stereo = OpusConfig {
            sample_rate: 48_000,
            channel_count: 2,
            streams: 1,
            coupled_streams: 1,
            mapping: [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        assert!(!is_ndl_51_passthrough(&stereo));

        let wrong_rate = OpusConfig {
            sample_rate: 44_100,
            ..standard
        };
        assert!(!is_ndl_51_passthrough(&wrong_rate));
        assert!(Repacker::new(&stereo, 240).is_err());
        assert!(Repacker::new(&wrong_rate, 240).is_err());
    }

    /// High-quality 5.1 made by the same libopus, repacked for the TV and decoded as the TV does.
    #[test]
    fn repacked_surround_keeps_the_subwoofers_tone_on_its_channel() {
        const FRAMES: usize = 240;
        const TONES: [f64; 6] = [400.0, 500.0, 600.0, 40.0, 700.0, 800.0];
        let Ok(api) = api() else {
            eprintln!("skipped: no libopus here");
            return;
        };
        let (Some(create), Some(encode), Some(destroy)) =
            (api.enc_create, api.enc_encode, api.enc_destroy)
        else {
            eprintln!("skipped: libopus without an encoder");
            return;
        };
        let mut config = OpusConfig {
            sample_rate: 48_000,
            channel_count: 6,
            streams: 6,
            coupled_streams: 0,
            mapping: [0, 1, 4, 5, 2, 3, 0, 0, 0, 0, 0, 0],
        };
        let mut error = 0;
        // SAFETY: the mapping has an entry for each of the six channels.
        let host = unsafe {
            create(
                48_000,
                6,
                6,
                0,
                config.mapping.as_ptr(),
                OPUS_APPLICATION_RESTRICTED_LOWDELAY,
                &mut error,
            )
        };
        assert_eq!(error, 0);
        let mut repacker = Repacker::new(&config, FRAMES).unwrap();
        (config.streams, config.coupled_streams) = (NDL_51_STREAMS, NDL_51_COUPLED);
        let mut tv = Decoder::new(&config, FRAMES).unwrap();
        let (mut heard, mut pcm) = (vec![], vec![]);
        for packet in 0..220 {
            let sound: Vec<i16> = (0..FRAMES * 6)
                .map(|i| {
                    let at = (packet * FRAMES + i / 6) as f64 / 48_000.0;
                    (3_000.0 * (std::f64::consts::TAU * TONES[i % 6] * at).sin()) as i16
                })
                .collect();
            let mut data = [0u8; 4096];
            // SAFETY: `sound` holds FRAMES frames of six samples, `data` its own length.
            let length = unsafe {
                encode(
                    host,
                    sound.as_ptr(),
                    FRAMES as c_int,
                    data.as_mut_ptr(),
                    data.len() as i32,
                )
            };
            assert!(length > 0);
            let repacked = repacker.repack(Some(&data[..length as usize])).unwrap();
            assert_eq!(tv.decode(Some(repacked), &mut pcm), FRAMES);
            if packet >= 20 {
                heard.extend_from_slice(&pcm);
            }
        }
        // SAFETY: created above, destroyed once.
        unsafe { destroy(host) };
        for output in 0..6 {
            let (mut re, mut im) = (0.0, 0.0);
            for (at, frame) in heard.as_chunks::<6>().0.iter().enumerate() {
                let phase = std::f64::consts::TAU * 40.0 * at as f64 / 48_000.0;
                re += f64::from(frame[output]) * phase.cos();
                im += f64::from(frame[output]) * phase.sin();
            }
            let gain = 2.0 * re.hypot(im) / 48_000.0 / 3_000.0;
            let wanted = if output == 3 { 1.0 } else { 0.0 };
            assert!((gain - wanted).abs() < 0.03, "40 Hz on {output} is {gain}");
        }
    }

    #[test]
    fn decoder_config_accepts_mono_stereo_and_surround_and_rejects_invalid() {
        let stereo = OpusConfig {
            sample_rate: 48_000,
            channel_count: 2,
            streams: 1,
            coupled_streams: 1,
            mapping: [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        assert!(validate_decoder_config(&stereo).is_ok());

        let surround_51 = OpusConfig {
            sample_rate: 48_000,
            channel_count: 6,
            streams: 4,
            coupled_streams: 2,
            mapping: [0, 1, 4, 5, 2, 3, 0, 0, 0, 0, 0, 0],
        };
        assert!(validate_decoder_config(&surround_51).is_ok());

        let surround_71 = OpusConfig {
            sample_rate: 48_000,
            channel_count: 8,
            streams: 5,
            coupled_streams: 3,
            mapping: [0, 1, 4, 5, 2, 3, 6, 7, 0, 0, 0, 0],
        };
        assert!(validate_decoder_config(&surround_71).is_ok());

        assert!(
            validate_decoder_config(&OpusConfig {
                sample_rate: 44_100,
                ..stereo
            })
            .is_err()
        );
        assert!(
            validate_decoder_config(&OpusConfig {
                channel_count: 0,
                ..stereo
            })
            .is_err()
        );
        assert!(
            validate_decoder_config(&OpusConfig {
                coupled_streams: 2,
                ..stereo
            })
            .is_err()
        );
    }

    #[test]
    fn dualsense_stereo_encoder_produces_200_byte_cbr_packet() {
        let Ok(mut enc) = StereoEncoder::new_dualsense() else {
            eprintln!("skipped: no libopus stereo encoder here");
            return;
        };
        let mut pcm = [0i16; 960];
        for i in 0..480 {
            let v = (4_000.0 * (std::f64::consts::TAU * 440.0 * i as f64 / 48_000.0).sin()) as i16;
            pcm[i * 2] = v;
            pcm[i * 2 + 1] = v;
        }
        let packet = enc.encode_480(&pcm).expect("200-byte CBR Opus packet");
        assert!(packet.iter().any(|&b| b != 0));
    }
}
