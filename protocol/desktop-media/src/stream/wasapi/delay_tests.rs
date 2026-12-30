//! How much later Windows' spatial sound plays than the plain output, on this PC's own default
//! output: a click almost too quiet to hear goes in, and the output's loopback says when it came
//! out. Both ways end at the same point, so the driver and the headphones after it cancel out.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient,
};
use windows::Win32::System::Com::CoTaskMemFree;

use super::{Com, Output, SoundPeriod, client_for, lock, probe};

const CLICKS: usize = 40;
const CLICK: f32 = 0.004;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(per_second: *mut i64) -> i32;
}

/// The performance counter in units of 100 ns, as the capture client stamps its packets.
fn now_100ns() -> i64 {
    let (mut count, mut per_second) = (0i64, 0i64);
    // SAFETY: valid out-pointers.
    unsafe {
        assert_ne!(QueryPerformanceCounter(&mut count), 0);
        assert_ne!(QueryPerformanceFrequency(&mut per_second), 0);
    }
    (i128::from(count) * 10_000_000 / i128::from(per_second)) as i64
}

struct Loopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    rate: i64,
}

impl Loopback {
    fn open() -> windows::core::Result<Self> {
        let (client, _) = client_for("")?;
        // SAFETY: COM is initialised on this thread; the mix format, 32-bit float in shared mode,
        // is read before it is freed.
        unsafe {
            let mix = client.GetMixFormat()?;
            let (channels, rate) = ((*mix).nChannels, (*mix).nSamplesPerSec);
            let opened = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                2_000_000,
                0,
                mix,
                None,
            );
            CoTaskMemFree(Some(mix.cast_const().cast()));
            opened?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                capture,
                channels: usize::from(channels),
                rate: i64::from(rate),
            })
        }
    }

    /// The loudest sample heard until `until`, and when it was at the output.
    fn loudest(&self, until: Instant) -> (f32, i64) {
        let mut loudest = (0.0f32, 0);
        while Instant::now() < until {
            // SAFETY: valid out-pointers; the packet is read before it is released.
            unsafe {
                while self.capture.GetNextPacketSize().unwrap() > 0 {
                    let (mut data, mut frames, mut flags, mut at) =
                        (std::ptr::null_mut(), 0, 0, 0u64);
                    self.capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))
                        .unwrap();
                    let pcm = std::slice::from_raw_parts(
                        data.cast::<f32>(),
                        frames as usize * self.channels,
                    );
                    for (i, sample) in pcm.iter().enumerate() {
                        if sample.abs() > loudest.0 {
                            let frame = (i / self.channels) as i64;
                            loudest = (sample.abs(), at as i64 + frame * 10_000_000 / self.rate);
                        }
                    }
                    self.capture.ReleaseBuffer(frames).unwrap();
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        loudest
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        // SAFETY: started in `open`.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Milliseconds from the output taking a click to the click leaving the mixer: the median and the
/// spread of the middle eight tenths. None when `place` was asked for and Windows doesn't.
fn delay_ms(channels: usize, place: bool) -> Option<(f64, f64, f64)> {
    let placed = Arc::new(AtomicBool::new(false));
    let output = Output::open_named(
        "",
        channels,
        place.then(|| placed.clone()),
        SoundPeriod::Automatic,
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(700));
    if place && !placed.load(Ordering::Acquire) {
        return None;
    }
    let loopback = Loopback::open().unwrap();
    loopback.loudest(Instant::now() + Duration::from_millis(300));
    let mut delays = Vec::new();
    for _ in 0..CLICKS {
        let mut click = vec![0.0; channels];
        click[..2].fill(CLICK);
        lock(&output.queue).pcm.extend(click);
        while !lock(&output.queue).pcm.is_empty() {
            std::hint::spin_loop();
        }
        let taken = now_100ns();
        let (loudness, at) = loopback.loudest(Instant::now() + Duration::from_millis(120));
        if loudness > CLICK / 40.0 {
            delays.push((at - taken) as f64 / 10_000.0);
        }
    }
    delays.sort_by(f64::total_cmp);
    assert!(delays.len() > CLICKS / 2, "only {} clicks", delays.len());
    let at = |tenths: usize| delays[(delays.len() - 1) * tenths / 10];
    Some((at(5), at(1), at(9)))
}

#[test]
#[ignore = "needs an audio output, and Windows' spatial sound on for the second half"]
fn windows_spatial_sound_adds_this_much_delay() {
    let _com = Com::init();
    eprintln!("default output: {:?}", probe(""));
    for (channels, place) in [
        (8, false),
        (8, true),
        (12, true),
        (12, true),
        (8, true),
        (8, false),
    ] {
        match delay_ms(channels, place) {
            Some((median, low, high)) => eprintln!(
                "{channels} channels, placed {place}: {median:.1} ms ({low:.1} to {high:.1})"
            ),
            None => eprintln!("{channels} channels: Windows' spatial sound is off here"),
        }
    }
}
