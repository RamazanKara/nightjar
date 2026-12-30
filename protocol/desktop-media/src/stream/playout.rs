//! What the audio device plays between packets. A lost packet, and a device that asks for more
//! than is queued, are both filled with Opus packet loss concealment, one packet's length at a
//! time, instead of silence, fading quickly out to silence past [`PLC_FULL_MS`] so sustained
//! outages never warble. Silence is played only before the first packet and after an outage longer
//! than concealment covers. PCM has no concealment: what it lacks is filled with silence on the
//! same terms.
//!
//! How much sound waits is learned from the arrivals ([`Reserve`]): concealment that rode out a
//! single late burst is given back by leaving out as many packets, jitter that keeps coming keeps
//! them, and what a slow device clock or a quiet network leaves over goes a packet at a time. A
//! packet left out is still decoded, so stateful codecs (Opus) stay in sync with the encoder, and
//! the sound fades from it into the next one played.

use super::pipeline::AudioDecoder;
use nightjar_policy::audio_memory::Settled;
use nightjar_policy::audio_reserve::{Reserve, Splice, Step};

/// Silence led with on an empty queue at the start, in ms, or the device's own buffer when that
/// is longer: enough that the next packet's jitter does not starve the device again.
const LEAD_MS: usize = 10;
/// The longest lead and packet put out at once: the largest "Sound buffer" with room for the device.
const BUFFER_MS: usize = 200;
/// Concealment duration played at full gain before fading out, in ms: keeps single-packet loss
/// seamless while preventing multi-packet Opus pitch-repetition warble.
const PLC_FULL_MS: usize = 10;
/// The longest outage concealed, in ms. Concealment fades linearly from full gain at
/// [`PLC_FULL_MS`] to silence here; past it the device plays silence and the next packet starts
/// again with the reserve.
const CONCEAL_MS: usize = 40;
/// The fade from a packet left out into the next, in ms.
const FADE_MS: usize = 5;
/// A change of what the reserve holds sound for that is worth a line in the log.
const LOG_CHANGE_US: u32 = 5_000;

/// What one packet did.
#[derive(Debug, PartialEq, Eq)]
pub enum Fed {
    /// `pcm()` holds `lead` samples per channel of silence, then the packet. `underrun` says the
    /// device ran dry before it.
    Play { lead: usize, underrun: bool },
    /// Left out: more sound waits than recent jitter needs. The next one fades in from it.
    Skipped,
    /// A lost packet whose time concealment or silence already filled. Nothing to play.
    Passed,
    /// The decoder refused it.
    Failed,
}

pub struct Playout {
    decoder: AudioDecoder,
    pcm: Vec<f32>,
    /// Samples (per channel) `pcm` holds.
    len: usize,
    /// Audio sample rate in Hz (48000 for Opus / standard PCM, up to 192000 for Hi-Res PCM).
    sample_rate: usize,
    /// Per-channel capacity of `pcm` ([`BUFFER_MS`] at `sample_rate`).
    buf_frames: usize,
    /// Samples per channel in one packet.
    frame: usize,
    /// Samples per channel the device takes at once.
    device_frames: usize,
    /// How much sound waits, learned from the arrivals.
    reserve: Reserve,
    /// When the device last took a period; None before the first.
    taken_us: Option<u64>,
    /// Samples concealed since a packet last played.
    run: usize,
    /// A packet played, so there is something to conceal from.
    primed: bool,
    /// Since when the device plays silence with nothing concealed for it.
    dry_since: Option<u64>,
    /// When what was put out last runs out; only for a device that does not ask.
    runs_out_us: u64,
    /// The device asks for what it lacks (`starve`) and says when it takes sound (`taken`);
    /// without that, an empty queue means it ran dry.
    asks: bool,
    concealed: u64,
    /// The packets left out last, which the next sound fades in from.
    splice: Splice<f32>,
    /// The lateness the reserve held sound for when it was last logged.
    logged_us: u32,
    /// "Mute in background" while the window is not focused: what is put out is silence, while
    /// decoding, timing and concealment go on, so the sound comes back in step.
    muted: bool,
    /// Audio is currently routed to an external sink (such as DualSense USB headphones) instead of
    /// the main SDL/WASAPI output: suppress `starve()` and empty-queue silence lead while
    /// preserving `self.run` so consecutive lost packets still fade smoothly to silence via PLC.
    external_routed: bool,
}

fn ms_to_frames(sample_rate: usize, ms: usize) -> usize {
    (sample_rate.saturating_mul(ms)).div_ceil(1000).max(1)
}

fn frames_to_us(sample_rate: usize, frames: usize) -> u32 {
    u32::try_from(frames as u64 * 1_000_000 / sample_rate as u64).unwrap_or(u32::MAX)
}

impl Playout {
    /// `device_frames` is how much the device takes at once (0 when unknown), at 48 kHz.
    #[cfg(test)]
    pub fn new(decoder: AudioDecoder, packet_ms: u32, device_frames: usize) -> Self {
        Self::with_sample_rate(
            decoder,
            48_000,
            48 * packet_ms.max(1) as usize,
            device_frames,
        )
    }

    /// Like [`Self::new`], parameterized by `sample_rate` in Hz and exact `frame_samples` per
    /// wire packet (e.g. `setup.samples_per_frame` for Hi-Res PCM).
    pub fn with_sample_rate(
        decoder: AudioDecoder,
        sample_rate: u32,
        frame_samples: usize,
        device_frames: usize,
    ) -> Self {
        let sample_rate = (sample_rate as usize).max(1000);
        let buf_frames = ms_to_frames(sample_rate, BUFFER_MS);
        let frame = frame_samples.clamp(1, buf_frames.saturating_sub(1).max(1));
        let reserve = Reserve::new(
            frames_to_us(sample_rate, frame),
            frames_to_us(sample_rate, device_frames),
        );
        Self {
            pcm: vec![0.0; buf_frames * decoder.channels()],
            decoder,
            len: 0,
            sample_rate,
            buf_frames,
            frame,
            device_frames,
            logged_us: reserve.lateness_us(),
            reserve,
            taken_us: None,
            run: 0,
            primed: false,
            dry_since: None,
            runs_out_us: 0,
            asks: true,
            concealed: 0,
            splice: Splice::default(),
            muted: false,
            external_routed: false,
        }
    }

    pub fn channels(&self) -> usize {
        self.decoder.channels()
    }

    /// The output reopened with a new period size.
    pub fn set_device_frames(&mut self, device_frames: usize) {
        self.device_frames = device_frames;
        self.reserve
            .set_device(frames_to_us(self.sample_rate, device_frames));
    }

    /// "Sound buffer": sound waits at least `floor_us`, from the first packet on, before the
    /// network asks for more.
    pub fn set_floor_us(&mut self, floor_us: u32) {
        self.reserve.set_floor_us(floor_us);
        self.logged_us = self.reserve.lateness_us();
    }

    /// The sound now comes out where it settled on `level_us` before (0: nothing is known).
    pub fn start_at(&mut self, level_us: u32) {
        self.reserve.start_at(level_us);
        self.logged_us = self.reserve.lateness_us();
    }

    /// What the reserve settled on since the last call.
    pub fn take_settled(&mut self) -> Option<Settled> {
        self.reserve.take_settled()
    }

    /// Silences what is put out from the next call on, or stops silencing it.
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    /// Marks audio as routed to an external sink (e.g. DualSense USB headphones) instead of the
    /// main SDL/WASAPI output. Clears main-sink buffering state on entry while preserving
    /// `self.run` so sustained packet loss still fades Opus PLC smoothly to silence.
    pub fn set_external_routed(&mut self, routed: bool) {
        if self.external_routed == routed {
            return;
        }
        self.external_routed = routed;
        if routed {
            self.dry_since = None;
            self.splice.clear();
            self.reserve.restart();
        }
    }

    /// Whether audio is currently routed to an external sink.
    pub fn is_external_routed(&self) -> bool {
        self.external_routed
    }

    /// What the last call put out, interleaved.
    pub fn pcm(&self) -> &[f32] {
        &self.pcm[..self.len * self.decoder.channels()]
    }

    /// The silence that brings a packet with nothing before it to the reserve's level.
    fn level_lead(&self, now_us: u64) -> usize {
        let level = u64::from(self.reserve.level_us(now_us)) * self.sample_rate as u64 / 1_000_000;
        (level as usize)
            .saturating_sub(self.frame)
            .max(self.device_frames)
    }

    /// Silence in front of the next packet, in samples per channel: at the start, and after an
    /// outage the reserve as it was learned.
    fn lead(&mut self, queued: usize, now_us: u64) -> usize {
        let lead = if self.external_routed {
            0
        } else if !self.primed {
            if queued > 0 {
                0
            } else if self.reserve.starts_at_level() {
                self.level_lead(now_us)
            } else {
                ms_to_frames(self.sample_rate, LEAD_MS).max(self.device_frames)
            }
        } else if let Some(since) = self.dry_since.take() {
            let lead = self
                .level_lead(now_us)
                .saturating_sub(queued)
                .min(self.buf_frames - self.frame);
            let silence = u32::try_from(now_us.saturating_sub(since)).unwrap_or(u32::MAX);
            self.reserve
                .filled(silence.saturating_add(frames_to_us(self.sample_rate, lead)));
            lead
        } else {
            0
        };
        lead.min(self.buf_frames - self.frame)
    }

    /// One packet from the stream, or `None` for a lost one, with `queued` samples per channel
    /// waiting in the device, at `now_us` on the clock `taken` and `starve` use.
    pub fn packet(&mut self, packet: Option<&[u8]>, queued: usize, now_us: u64) -> Fed {
        self.len = 0;
        if !self.external_routed && !self.asks && self.primed && queued == 0 {
            self.dry_since.get_or_insert(self.runs_out_us.min(now_us));
        }
        let underrun = self.dry_since.is_some();
        if packet.is_none() && underrun {
            // Silence plays already, and what comes next starts with the reserve again.
            self.reserve.passed();
            return Fed::Passed;
        }
        let lead = self.lead(queued, now_us);
        if self.primed && !self.external_routed {
            let step = if packet.is_some() {
                // Behind a lead the device's phase says nothing yet, and nothing is left out.
                let since_take = self
                    .taken_us
                    .filter(|_| self.asks && lead == 0)
                    .map(|at| now_us.saturating_sub(at));
                let waiting = frames_to_us(self.sample_rate, queued + lead);
                self.reserve.arrived(now_us, waiting, since_take)
            } else {
                self.reserve.lost(now_us)
            };
            if step == Step::Skip {
                return self.skip(packet);
            }
        }
        let channels = self.decoder.channels();
        // A lost packet is concealed for exactly its own length: given the whole buffer, Opus
        // would conceal 120 ms.
        let frame = if packet.is_some() {
            self.buf_frames - lead
        } else {
            self.frame
        };
        let out = &mut self.pcm[lead * channels..(lead + frame) * channels];
        let samples = self.decoder.decode(packet, out);
        if samples <= 0 {
            return Fed::Failed;
        }
        let samples = samples as usize;
        self.pcm[..lead * channels].fill(0.0);
        self.finish(lead, samples, packet.is_none());
        if packet.is_some() {
            self.run = 0;
            self.primed = true;
        } else {
            self.concealed += 1;
        }
        self.runs_out_us = now_us + u64::from(frames_to_us(self.sample_rate, queued + self.len));
        Fed::Play { lead, underrun }
    }

    /// Leaves a packet out. It is decoded all the same: the decoder goes on from it without a
    /// gap, and the next packet fades in from its start, which continues what already played.
    fn skip(&mut self, packet: Option<&[u8]>) -> Fed {
        let Some(bytes) = packet else {
            return Fed::Passed;
        };
        let channels = self.decoder.channels();
        let samples = self
            .decoder
            .decode(Some(bytes), &mut self.pcm[..self.buf_frames * channels]);
        if samples <= 0 {
            return Fed::Failed;
        }
        let head = (samples as usize).min(ms_to_frames(self.sample_rate, FADE_MS)) * channels;
        self.splice.skipped(&self.pcm[..head]);
        self.run = 0;
        Fed::Skipped
    }

    /// What every sound put out gets, `samples` of it after `lead` of silence: concealment fades
    /// out, a packet left out before it fades in, and muting silences it.
    fn finish(&mut self, lead: usize, samples: usize, concealment: bool) {
        let channels = self.decoder.channels();
        let sound = &mut self.pcm[lead * channels..(lead + samples) * channels];
        if concealment {
            fade_plc(sound, channels, self.run, self.sample_rate);
            self.run = self.run.saturating_add(samples);
        }
        if lead == 0 {
            self.splice.join(sound, channels);
        } else {
            self.splice.clear();
        }
        self.len = lead + samples;
        if self.muted {
            self.pcm[..self.len * channels].fill(0.0);
        }
    }

    /// The device takes a period at `now_us`.
    pub fn taken(&mut self, now_us: u64) {
        self.taken_us = Some(now_us);
    }

    /// The device needs `needed` samples per channel beyond what is queued. Returns the
    /// concealment for them, in whole packets, or nothing before the first packet and past the
    /// longest outage concealed.
    pub fn starve(&mut self, needed: usize, now_us: u64) -> &[f32] {
        if self.external_routed {
            return &[];
        }
        self.len = 0;
        if needed == 0 || !self.primed {
            return &[];
        }
        let room = ms_to_frames(self.sample_rate, CONCEAL_MS).saturating_sub(self.run) / self.frame;
        let frames = needed.div_ceil(self.frame).min(room);
        if frames == 0 {
            self.dry_since.get_or_insert(now_us);
            return &[];
        }
        let channels = self.decoder.channels();
        let samples = self
            .decoder
            .decode(None, &mut self.pcm[..frames * self.frame * channels]);
        if samples <= 0 {
            self.dry_since.get_or_insert(now_us);
            return &[];
        }
        let samples = samples as usize;
        self.finish(0, samples, true);
        self.reserve.filled(frames_to_us(self.sample_rate, samples));
        self.concealed += (samples / self.frame) as u64;
        self.pcm()
    }

    /// Playback moved elsewhere (or stopped): nothing is concealed until a packet plays again.
    pub fn stop(&mut self) {
        self.primed = false;
        self.dry_since = None;
        self.taken_us = None;
        self.run = 0;
        self.reserve.restart();
        self.splice.clear();
        self.external_routed = false;
    }

    /// The device never calls `starve` or `taken`: only lost packets are concealed.
    pub fn without_requests(&mut self) {
        self.asks = false;
    }

    /// The lateness sound is held for in ms, when it changed enough since the last call to say so.
    pub fn take_reserve_change(&mut self) -> Option<f64> {
        let now = self.reserve.lateness_us();
        if now.abs_diff(self.logged_us) < LOG_CHANGE_US {
            return None;
        }
        self.logged_us = now;
        Some(f64::from(now) / 1000.0)
    }

    /// Packets concealed since the last call.
    pub fn take_concealed(&mut self) -> u64 {
        std::mem::take(&mut self.concealed)
    }
}

/// Fades Opus packet-loss concealment linearly from full gain at [`PLC_FULL_MS`] down to
/// silence at [`CONCEAL_MS`] so sustained outages never warble.
fn fade_plc(pcm: &mut [f32], channels: usize, run_before: usize, sample_rate: usize) {
    let full = ms_to_frames(sample_rate, PLC_FULL_MS);
    let end = ms_to_frames(sample_rate, CONCEAL_MS);
    let span = end.saturating_sub(full).max(1) as f32;
    let frames = pcm.len() / channels;
    for frame in 0..frames {
        let pos = run_before.saturating_add(frame);
        if pos < full {
            continue;
        }
        let gain = if pos >= end {
            0.0
        } else {
            1.0 - (pos - full) as f32 / span
        };
        let base = frame * channels;
        for sample in &mut pcm[base..base + channels] {
            *sample *= gain;
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod external_route_tests {
    use super::*;
    use std::ffi::c_void;

    unsafe extern "C" {
        fn opus_encoder_create(
            rate: i32,
            channels: i32,
            application: i32,
            error: *mut i32,
        ) -> *mut c_void;
        fn opus_encoder_destroy(encoder: *mut c_void);
        fn opus_encode_float(
            encoder: *mut c_void,
            pcm: *const f32,
            samples: i32,
            data: *mut u8,
            length: i32,
        ) -> i32;
    }

    fn opus_tone_packets(count: usize) -> Vec<Vec<u8>> {
        let mut error = 0;
        let encoder = unsafe { opus_encoder_create(48_000, 2, 2051, &mut error) };
        assert!(!encoder.is_null(), "Opus encoder failed ({error})");
        let packets = (0..count)
            .map(|n| {
                let pcm: Vec<f32> = (0..240)
                    .flat_map(|i| {
                        let t = (n * 240 + i) as f32 / 48_000.0;
                        let v = (t * 440.0 * std::f32::consts::TAU).sin() * 0.5;
                        [v, v]
                    })
                    .collect();
                let mut packet = vec![0u8; 1275];
                let length = unsafe {
                    opus_encode_float(encoder, pcm.as_ptr(), 240, packet.as_mut_ptr(), 1275)
                };
                assert!(length > 0);
                packet.truncate(length as usize);
                packet
            })
            .collect();
        unsafe { opus_encoder_destroy(encoder) };
        packets
    }

    /// A stream that knows its network waits for the level from its first packet on. Unknown, or
    /// with a chosen "Sound buffer", it starts as it always did.
    #[test]
    fn a_known_level_leads_the_first_packet() {
        let lead = |floor_us: u32, level_us: u32| {
            let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 480);
            playout.set_floor_us(floor_us);
            playout.start_at(level_us);
            // What opening the output does to a playout that was told before.
            playout.reserve.restart();
            match playout.packet(Some(&[0; 960]), 0, 0) {
                Fed::Play { lead, .. } => lead,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(lead(0, 0), 480);
        assert_eq!(lead(0, 30_000), 480, "below the usual limit");
        // 75 ms, the reserve's own 2.5 ms and the device's 10 ms, less the packet's 5 ms.
        assert_eq!(lead(0, 75_000), 48 * 82 + 24);
        assert_eq!(lead(20_000, 75_000), lead(20_000, 0));
    }

    #[test]
    fn external_routed_suppresses_starve_and_fades_sustained_opus_plc_to_silence() {
        let source = opus_tone_packets(24);
        let mut playout = Playout::new(
            AudioDecoder::Opus(
                crate::media::OpusDecoder::new(2, 1, 1, &[0, 1]).expect("Opus decoder"),
            ),
            5,
            480,
        );
        // Also cover the `without_requests()` path so `queued == 0` never triggers false underruns.
        playout.without_requests();

        // Transition into external routing after priming.
        assert!(matches!(
            playout.packet(Some(&source[0]), 0, 0),
            Fed::Play { lead: 480, .. }
        ));
        playout.set_external_routed(true);
        assert!(playout.is_external_routed());

        for pkt in &source[1..6] {
            assert_eq!(
                playout.packet(Some(pkt), 0, 0),
                Fed::Play {
                    lead: 0,
                    underrun: false,
                },
                "externally routed packets must omit speaker lead and never report underrun"
            );
            assert_eq!(playout.pcm().len(), 240 * 2);
            assert!(
                playout.starve(480, 0).is_empty(),
                "SDL/WASAPI starve callbacks must be suppressed while externally routed"
            );
        }
        assert_eq!(playout.take_concealed(), 0);

        let rms = |s: &[f32]| -> f32 {
            (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
        };

        // Sustained packet loss (10 x 5 ms = 50 ms > CONCEAL_MS = 40 ms): `self.run` must
        // accumulate across lost packets so `fade_plc` fades smoothly to exact silence.
        let mut lost_rms = Vec::new();
        for _ in 0..10 {
            assert_eq!(
                playout.packet(None, 0, 0),
                Fed::Play {
                    lead: 0,
                    underrun: false,
                }
            );
            assert_eq!(playout.pcm().len(), 240 * 2);
            lost_rms.push(rms(playout.pcm()));
            assert!(playout.starve(480, 0).is_empty());
        }
        assert!(
            lost_rms[0] > 0.1,
            "first lost packet keeps full-gain Opus PLC ({})",
            lost_rms[0]
        );
        assert!(
            lost_rms[7] < lost_rms[0] * 0.25,
            "PLC must fade down across CONCEAL_MS (first={}, block7={})",
            lost_rms[0],
            lost_rms[7]
        );
        assert_eq!(
            lost_rms[8], 0.0,
            "PLC past CONCEAL_MS must be exact silence"
        );
        assert_eq!(lost_rms[9], 0.0, "sustained PLC must stay silent");
        assert_eq!(playout.take_concealed(), 10);

        // Next real packets reset `run` immediately and converge CELT energy prediction back to
        // full tone without prepending speaker lead.
        for pkt in &source[6..23] {
            assert_eq!(
                playout.packet(Some(pkt), 0, 0),
                Fed::Play {
                    lead: 0,
                    underrun: false,
                }
            );
            assert_eq!(playout.run, 0);
        }
        let recovered_rms = rms(playout.pcm());
        assert!(
            recovered_rms > 0.1,
            "recovered tone must return to full amplitude ({recovered_rms})"
        );

        // Transition back to the main sink (`true -> false`): `stop()` resets speaker lead and
        // re-enables `starve()`.
        playout.set_external_routed(false);
        playout.stop();
        assert!(!playout.is_external_routed());
        assert_eq!(
            playout.packet(Some(&source[23]), 0, 0),
            Fed::Play {
                lead: 480,
                underrun: false,
            }
        );
        assert!(!playout.starve(240, 0).is_empty());
    }
}
