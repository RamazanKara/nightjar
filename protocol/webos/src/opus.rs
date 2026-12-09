//! Opus decoding (and 5.1 layout repacking) with libopus, opened at run time: the copy bundled
//! in the app's `lib/` folder when the package carries one, else the TV's own `libopus.so.0`.

use std::ffi::{c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;

use libloading::Library;
use nightjar_core::rtsp::OpusConfig;

/// `OPUS_APPLICATION_RESTRICTED_LOWDELAY` from `opus_defines.h`.
const OPUS_APPLICATION_RESTRICTED_LOWDELAY: c_int = 2051;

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
}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let mut candidates = Vec::new();
        if let Some(dir) = crate::paths::app_dir() {
            candidates.push(dir.join("lib/libopus.so.0"));
        }
        candidates.push(Path::new("libopus.so.0").to_path_buf());
        candidates.push(Path::new("libopus.so").to_path_buf());
        let mut last = String::from("not found");
        for candidate in candidates {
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
                let enc_create = lib.get(b"opus_multistream_encoder_create\0").ok().map(|f| *f);
                let enc_encode = lib.get(b"opus_multistream_encode\0").ok().map(|f| *f);
                let enc_destroy = lib.get(b"opus_multistream_encoder_destroy\0").ok().map(|f| *f);
                match (create, decode, destroy) {
                    (Ok(create), Ok(decode), Ok(destroy)) => {
                        Some((create, decode, destroy, enc_create, enc_encode, enc_destroy))
                    }
                    _ => None,
                }
            };
            if let Some((create, decode, destroy, enc_create, enc_encode, enc_destroy)) = bound {
                crate::log::line(&format!("audio: libopus from {}", candidate.display()));
                return Ok(Api {
                    _lib: lib,
                    create,
                    decode,
                    destroy,
                    enc_create,
                    enc_encode,
                    enc_destroy,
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
    if !matches!(config.sample_rate, 8_000 | 12_000 | 16_000 | 24_000 | 48_000) {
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
            Some(p) => (p.as_ptr(), p.len() as i32),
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
            out.iter_mut().for_each(|s| *s = 0);
            return self.samples_per_frame;
        }
        out.truncate(n as usize * self.channels);
        n as usize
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
        let (Some(enc_create), Some(_), Some(_)) = (api.enc_create, api.enc_encode, api.enc_destroy)
        else {
            return Err("libopus lacks multistream encoder symbols for 5.1 layout repacking".into());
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
        // SAFETY: `self.pcm` holds `samples * 6` samples and `self.encoded` is a live writable buffer.
        let written = unsafe {
            encode(
                self.encoder,
                self.pcm.as_ptr(),
                samples as c_int,
                self.encoded.as_mut_ptr(),
                self.encoded.len() as i32,
            )
        };
        if written > 0 {
            Some(&self.encoded[..written as usize])
        } else {
            None
        }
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

#[cfg(test)]
mod tests {
    use super::*;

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

        let uncoupled_hq = OpusConfig { streams: 6, coupled_streams: 0, ..standard };
        assert!(!is_ndl_51_passthrough(&uncoupled_hq));

        let stereo = OpusConfig {
            sample_rate: 48_000,
            channel_count: 2,
            streams: 1,
            coupled_streams: 1,
            mapping: [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        assert!(!is_ndl_51_passthrough(&stereo));

        let wrong_rate = OpusConfig { sample_rate: 44_100, ..standard };
        assert!(!is_ndl_51_passthrough(&wrong_rate));
        assert!(Repacker::new(&stereo, 240).is_err());
        assert!(Repacker::new(&wrong_rate, 240).is_err());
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

        assert!(validate_decoder_config(&OpusConfig { sample_rate: 44_100, ..stereo }).is_err());
        assert!(validate_decoder_config(&OpusConfig { channel_count: 0, ..stereo }).is_err());
        assert!(validate_decoder_config(&OpusConfig { coupled_streams: 2, ..stereo }).is_err());
    }
}
