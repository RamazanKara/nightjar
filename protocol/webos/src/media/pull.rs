//! Stereo S16 for older LG TVs. SDL consumes one period at a time. If the
//! network stops, only the callback knows when to ask Opus for more sound.

use std::collections::VecDeque;
use std::ffi::{c_int, c_void};
use std::sync::Mutex;

use super::{opus, to_stereo};
use nightjar_policy::audio_reserve::TV_RECOVERY_US;

pub(super) struct Pull {
    // The producer decodes outside the queue lock. The callback only tries
    // this lock while starved, so it never waits on the decoder.
    pub decoder: Mutex<opus::Decoder>,
    pub queue: Mutex<Queue>,
}

pub(super) struct Queue {
    pub samples: VecDeque<i16>,
    pub period_frames: usize,
    /// Frames generated since the last packet. Keep the unused tail queued.
    concealed: usize,
    pub silent: usize,
    /// Consecutive Opus replacement frames (including losses declared by the receiver).
    run: usize,
    rate: usize,
    pcm: Vec<i16>,
    stereo: Vec<i16>,
}

impl Pull {
    pub fn new(decoder: opus::Decoder, rate: u32) -> Self {
        let packet = decoder.samples_per_frame;
        let rate = rate as usize;
        Self {
            queue: Mutex::new(Queue {
                samples: VecDeque::with_capacity(rate / 4),
                period_frames: 0,
                concealed: 0,
                silent: 0,
                run: 0,
                rate,
                pcm: Vec::with_capacity(packet * decoder.channels),
                stereo: Vec::with_capacity(packet * 2),
            }),
            decoder: Mutex::new(decoder),
        }
    }

    fn fill(&self, out: &mut [i16]) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.fill(out, |pcm, stereo| {
            let Ok(mut decoder) = self.decoder.try_lock() else {
                return;
            };
            decoder.decode(None, pcm);
            to_stereo(pcm, decoder.channels, stereo);
        });
    }
}

impl Queue {
    fn fill(&mut self, out: &mut [i16], mut conceal: impl FnMut(&mut Vec<i16>, &mut Vec<i16>)) {
        self.period_frames = out.len() / 2;
        let end = self.rate / 25;
        // A single short period leaves the TV starving again on the next
        // burst. Keep some of the replacement ready, only once we ran dry.
        let mut target = out.len();
        if self.samples.len() < target || self.concealed > 0 {
            target += (self.rate * TV_RECOVERY_US as usize / 1_000_000) * 2;
        }
        while self.samples.len() < target && self.silent == 0 && self.run < end {
            self.stereo.clear();
            conceal(&mut self.pcm, &mut self.stereo);
            if self.stereo.is_empty() {
                break;
            }
            self.stereo.truncate((end - self.run) * 2);
            fade(&mut self.stereo, &mut self.run, self.rate);
            self.concealed += self.stereo.len() / 2;
            self.samples.extend(&self.stereo);
        }
        let take = out.len().min(self.samples.len());
        let (first, second) = self.samples.as_slices();
        let split = first.len().min(take);
        out[..split].copy_from_slice(&first[..split]);
        out[split..take].copy_from_slice(&second[..take - split]);
        self.samples.drain(..take);
        out[take..].fill(0);
        self.silent = self.silent.saturating_add((out.len() - take) / 2);
    }
}

/// Fade both receiver losses and underruns on the same timeline.
fn fade(pcm: &mut [i16], run: &mut usize, rate: usize) {
    let full = rate / 100;
    let end = rate / 25;
    for frame in pcm.chunks_exact_mut(2) {
        if *run > full {
            for sample in frame {
                *sample = (i32::from(*sample) * end.saturating_sub(*run) as i32
                    / (end - full) as i32) as i16;
            }
        }
        *run = run.saturating_add(1);
    }
}

impl Queue {
    /// Acknowledge one underrun before the receiver queues the next packet.
    pub fn take_gap(&mut self) -> (usize, usize) {
        (
            std::mem::take(&mut self.concealed),
            std::mem::take(&mut self.silent),
        )
    }

    pub fn append(&mut self, pcm: &mut [i16], lost: bool, silence: bool) {
        if lost {
            fade(pcm, &mut self.run, self.rate);
        } else {
            // Recover from the last gain over one millisecond.
            let full = self.rate / 100;
            let end = self.rate / 25;
            let previous = if silence { end } else { self.run.min(end) };
            if previous > full {
                let ramp = (self.rate / 1000).min(pcm.len() / 2);
                for (i, frame) in pcm.chunks_exact_mut(2).take(ramp).enumerate() {
                    let missing = (previous - full) * (ramp - i - 1) / ramp;
                    for sample in frame {
                        *sample = (i32::from(*sample) * (end - full - missing) as i32
                            / (end - full) as i32) as i16;
                    }
                }
            }
            self.run = 0;
        }
        self.samples.extend(pcm.iter().copied());
    }
}

/// SDL2 audio callback. SDL closes the device and joins this thread before
/// the boxed Pull is released, including at process-wide SDL_Quit.
pub(super) unsafe extern "C" fn callback(data: *mut c_void, dst: *mut u8, bytes: c_int) {
    if bytes <= 0 {
        return;
    }
    // SAFETY: the device was opened with this stable Pull address and no
    // allowed format changes. SDL owns a writable, aligned stereo S16 buffer.
    let pull = unsafe { &*data.cast::<Pull>() };
    let out = unsafe { std::slice::from_raw_parts_mut(dst.cast::<i16>(), bytes as usize / 2) };
    pull.fill(out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdl_uses_the_opus_tail_and_never_waits_on_a_busy_decoder() {
        let config = nightjar_core::rtsp::OpusConfig {
            sample_rate: 48_000,
            channel_count: 2,
            streams: 1,
            coupled_streams: 1,
            mapping: [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        let Ok(decoder) = opus::Decoder::new(&config, 240) else {
            eprintln!("skipped: no libopus here");
            return;
        };
        let pull = Box::new(Pull::new(decoder, config.sample_rate));
        let render = |data: &mut [i16]| {
            // SAFETY: same boxed state and stereo S16 format used by the SDL device.
            unsafe {
                callback(
                    std::ptr::from_ref(&*pull).cast_mut().cast(),
                    data.as_mut_ptr().cast(),
                    std::mem::size_of_val(data) as c_int,
                )
            }
        };
        let mut out = [1i16; 1024];
        render(&mut out);
        assert_eq!(pull.queue.lock().unwrap().concealed, 1440);
        let _busy = pull.decoder.lock().unwrap();
        out.fill(1);
        render(&mut out);
        assert_eq!(pull.queue.lock().unwrap().silent, 0);
        out.fill(1);
        render(&mut out);
        assert_eq!(pull.queue.lock().unwrap().silent, 512 * 3 - 1440);
        assert_eq!(out[832..], [0; 192]);
    }

    #[test]
    fn short_periods_share_opus_tail_then_fade_to_silence() {
        let mut queue = Queue {
            samples: VecDeque::from([123, -123]),
            period_frames: 0,
            concealed: 0,
            silent: 0,
            run: 0,
            rate: 48000,
            pcm: vec![],
            stereo: vec![],
        };
        let mut out = [0; 512 * 2 * 5];
        let mut calls = 0;
        for period in out.chunks_exact_mut(512 * 2) {
            queue.fill(period, |_, pcm| {
                calls += 1;
                pcm.resize(240 * 2, 1440);
            });
        }
        assert_eq!(&out[..2], &[123, -123]);
        for (f, frame) in out[2..].chunks_exact(2).enumerate() {
            assert_eq!(frame, [1920usize.saturating_sub(f).min(1440) as i16; 2]);
        }
        assert_eq!(calls, 8);
        assert_eq!(queue.take_gap(), (1920, 639));
        let mut real = [1440; 480];
        queue.append(&mut real, false, true);
        assert_eq!(&real[..4], &[30, 30, 60, 60]);
        assert_eq!(real[94..], [1440; 386]);
        assert_eq!(queue.run, 0);
        queue.samples.clear();
        // Receiver loss and a late callback still share one 40 ms limit.
        queue.append(&mut real, true, false);
        queue.fill(&mut out, |_, pcm| pcm.resize(480, 1440));
        assert_eq!(queue.run, 1920);
        assert_eq!(queue.take_gap(), (1680, 640));
        assert_eq!(out[1920 * 2..], [0; 1280]);
    }
}
