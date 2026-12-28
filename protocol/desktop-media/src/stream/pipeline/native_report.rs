//! `nightjar --check-decoders <report file>` (Linux): whether the native VA-API decoder gets the
//! bundled clips right on this device, and how long it and FFmpeg's take for a picture, without a
//! window or a PC. Native decoding has to be at least as good as FFmpeg on two devices before it
//! becomes a platform's default (gate M4 in `docs/designs/30-r71-parity.md`).

use std::path::Path;
use std::time::{Duration, Instant};

use super::vaapi_direct;
use crate::media::{self, Hardware, Pictures, Received, VideoDecoder};
use crate::native_decode::Codec;

/// The pace of a 60 FPS stream. Without the pauses the GPU's clocks would stay up.
const INTERVAL: Duration = Duration::from_micros(16_667);

/// Rounds that count, after one that does not. In each the decoders pass over a clip in [`ORDER`].
const ROUNDS: usize = 10;

/// A device that warms up or slows down does so for both decoders.
const ORDER: [usize; 4] = [0, 1, 1, 0];

/// Decodes an access unit until the GPU has finished its picture.
type Decode = Box<dyn FnMut(&[u8]) -> Result<(), String>>;

fn ffmpeg(codec: media::Codec) -> Result<Decode, String> {
    let pictures = Pictures::default();
    let mut decoder = VideoDecoder::open_first(codec, pictures, Hardware::Vaapi, true, |_, _| {})?;
    // As in a stream, which waits for the GPU here and hands the picture on without a copy.
    decoder.export_dmabuf();
    Ok(Box::new(move |data| {
        let status = decoder.send(data, 0);
        let picture = decoder.receive();
        if status == 0 && matches!(picture, Received::Frame(_)) && !decoder.refused() {
            Ok(())
        } else {
            Err(format!("it made no picture, status {status}"))
        }
    }))
}

fn native(codec: Codec) -> Decode {
    let mut decoder = vaapi_direct::Standalone::new(None, codec);
    Box::new(move |data| {
        if decoder.decode(data)?.is_empty() {
            return Err("it showed no picture".into());
        }
        Ok(())
    })
}

/// Decodes a clip once and adds the microseconds each picture took to `times`. The key frame is
/// left out, as a stream rarely has one.
fn pass(
    samples: &[Vec<u8>],
    interval: Duration,
    decode: &mut Decode,
    times: &mut Vec<u64>,
) -> Result<(), String> {
    let mut due = Instant::now();
    for (index, data) in samples.iter().enumerate() {
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        due += interval;
        let started = Instant::now();
        decode(data)?;
        if index > 0 {
            times.push(started.elapsed().as_micros() as u64);
        }
    }
    Ok(())
}

/// The times of both decoders, taken in turn. One that cannot start or fails drops out with its
/// reason, and the other one goes on.
fn time_in_turn(
    samples: &[Vec<u8>],
    interval: Duration,
    decoders: [Result<Decode, String>; 2],
) -> [Result<Vec<u64>, String>; 2] {
    let mut runs = decoders.map(|decoder| decoder.map(|decode| (decode, Vec::new())));
    for round in 0..=ROUNDS {
        for which in ORDER {
            let run = &mut runs[which];
            let Ok((decode, times)) = run else { continue };
            if let Err(why) = pass(samples, interval, decode, times) {
                *run = Err(why);
            }
        }
        if round == 0 {
            for (_, times) in runs.iter_mut().flatten() {
                times.clear();
            }
        }
    }
    runs.map(|run| run.map(|(_, times)| times))
}

fn summary(times: Result<Vec<u64>, String>) -> String {
    let mut times = match times {
        Ok(times) => times,
        Err(_) => return "failed".into(),
    };
    times.sort_unstable();
    let count = times.len();
    let at = |percent: usize| times[(count * percent).div_ceil(100) - 1] as f64 / 1000.0;
    let (p50, p95, p99) = (at(50), at(95), at(99));
    format!("p50 {p50:.2}, p95 {p95:.2}, p99 {p99:.2} ms over {count} pictures")
}

/// How both decoders do with `codec`, and whether the native one is right.
fn check(codec: Codec) -> (String, bool) {
    let bytes = match codec {
        Codec::H264 => crate::latency_bench::H264_CLIP,
        Codec::Hevc => crate::latency_bench::HEVC_CLIP,
        Codec::Av1 => crate::latency_bench::AV1_CLIP,
    };
    let clip = crate::mp4::read(bytes).expect("bundled clip");
    let checked = vaapi_direct::device_decodes_right_fresh(None, codec);
    let native = checked.map(|()| native(codec));
    let ffmpeg = ffmpeg(crate::latency_bench::decoder_codec(clip.codec));
    let [ffmpeg, native] = time_in_turn(&clip.samples, INTERVAL, [ffmpeg, native]);
    let right = native.is_ok();
    let line = format!("native {}; FFmpeg {}", summary(native), summary(ffmpeg));
    (line, right)
}

/// Never copy driver strings or errors into a report. Even a plausible version can be an
/// address, and a single word in a driver diagnostic can be a machine or user name.
fn public_driver(vendor: &str) -> &'static str {
    if vendor.contains("radeonsi") || vendor.contains("Mesa") {
        "Mesa"
    } else if vendor.contains("iHD") {
        "Intel iHD"
    } else if vendor.contains("i965") {
        "Intel i965"
    } else {
        "VA-API"
    }
}

/// Checks `codecs` and adds a line for each to `text`, which is saved before and after each one:
/// where a driver crashes or hangs, the report ends with the codec it was at. Returns the exit code
/// and the whole text, which is all there is where the file cannot be written.
fn report(
    codecs: impl IntoIterator<Item = Codec>,
    mut text: String,
    save: impl Fn(&str),
    mut check: impl FnMut(Codec) -> (String, bool),
) -> (i32, String) {
    let mut code = 2;
    for codec in codecs {
        save(&format!("{text}{codec:?}: started\n"));
        let (line, right) = check(codec);
        text += &format!("{codec:?}: {line}\n");
        code = if code == 1 || !right { 1 } else { 0 };
    }
    if code == 2 {
        text += "nothing to check: no VA-API decoder of the device's own\n";
    }
    save(&text);
    (code, text)
}

/// Writes the driver and a line for each codec to `path`. Returns the exit code: 0 if the native
/// decoder gets every codec right that the device decodes, 1 if not, 2 if there was none to check.
pub fn check_decoders(path: &Path) -> (i32, String) {
    let text = match media::vaapi_device_quiet(None) {
        Ok(device) => format!("driver: {}\n", public_driver(&device.vendor)),
        Err(_) => "driver: none\n".to_owned(),
    };
    let codecs = [Codec::H264, Codec::Hevc, Codec::Av1];
    let codecs = codecs.into_iter();
    let codecs = codecs.filter(|&codec| vaapi_direct::device_decodes_quiet(None, codec));
    let saved = std::cell::Cell::new(false);
    let save = |text: &str| saved.set(std::fs::write(path, text).is_ok());
    let (code, mut text) = report(codecs, text, save, check);
    if !saved.get() {
        text.push_str("nightjar: cannot write the decoder report\n");
    }
    (code, text)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    fn decoder(mut decode: impl FnMut(&[u8]) -> Result<(), String> + 'static) -> Decode {
        Box::new(move |data| decode(data))
    }

    #[test]
    fn a_decoder_that_fails_drops_out_and_the_other_is_timed() {
        let samples = [vec![0], vec![1], vec![2]];
        let ffmpeg = decoder(|data| {
            if data[0] == 1 {
                Err("lost".into())
            } else {
                Ok(())
            }
        });
        let native = decoder(|_| Ok(()));
        let [ffmpeg, native] = time_in_turn(&samples, Duration::ZERO, [Ok(ffmpeg), Ok(native)]);
        assert_eq!(ffmpeg, Err("lost".into()));
        // Two passes in each round that counts, without the key frame.
        assert_eq!(native.unwrap().len(), ROUNDS * 2 * 2);
    }

    #[test]
    fn the_summary_names_percentiles_that_were_measured() {
        let times = (1..=100).rev().map(|ms| ms * 1000).collect();
        assert_eq!(
            summary(Ok(times)),
            "p50 50.00, p95 95.00, p99 99.00 ms over 100 pictures"
        );
        assert_eq!(summary(Err("no device".into())), "failed");
    }

    #[test]
    fn the_report_tells_how_it_ended_and_at_which_codec() {
        let saved = RefCell::new(String::new());
        let run = |codecs: &[Codec], check: &mut dyn FnMut(Codec) -> (String, bool)| {
            let save = |text: &str| *saved.borrow_mut() = text.to_owned();
            report(codecs.iter().copied(), "driver: x\n".into(), save, check).0
        };
        let all = [Codec::H264, Codec::Hevc, Codec::Av1];
        assert_eq!(run(&all, &mut |_| ("fine".into(), true)), 0);
        assert!(saved.borrow().ends_with("Av1: fine\n"));
        let wrong = &mut |codec: Codec| ("done".to_owned(), codec != Codec::Hevc);
        assert_eq!(run(&all, wrong), 1);
        assert_eq!(run(&[], &mut |_| unreachable!()), 2);
        assert!(saved.borrow().contains("nothing to check"));
        let crash = &mut |codec: Codec| {
            assert_eq!(codec, Codec::H264, "a driver that crashes");
            ("fine".to_owned(), true)
        };
        assert!(catch_unwind(AssertUnwindSafe(|| run(&all, crash))).is_err());
        assert_eq!(*saved.borrow(), "driver: x\nH264: fine\nHevc: started\n");
    }

    #[test]
    fn a_report_that_cannot_be_saved_is_still_told() {
        let codecs = [Codec::H264, Codec::Hevc];
        let unsaved = report(
            codecs,
            "driver: x\n".into(),
            |_| {},
            |_| ("fine".into(), true),
        );
        assert_eq!(unsaved, (0, "driver: x\nH264: fine\nHevc: fine\n".into()));
    }

    #[test]
    fn the_public_report_redacts_device_machine_and_serial_details() {
        assert_eq!(
            public_driver(
                "Mesa Gallium driver 26.3.2-arch3.3 for AMD Radeon 780M Graphics \
                 (radeonsi, phoenix, ACO, DRM 3.64, 7.3.10-1-cachyos)"
            ),
            "Mesa"
        );
        assert_eq!(
            public_driver("Intel iHD driver for Intel(R) Gen Graphics - 25.2.3 ()"),
            "Intel iHD"
        );
        assert_eq!(public_driver("AMD Radeon 780M Graphics"), "VA-API");
        for private in [
            "Ada",
            "host42",
            "/private",
            "192.0.2.1",
            "fe80::1",
            "ABC123",
        ] {
            assert_eq!(public_driver(&format!("Mesa driver {private}")), "Mesa");
            assert_eq!(summary(Err(private.into())), "failed");
        }
    }
}
