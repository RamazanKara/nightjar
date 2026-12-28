//! Decodes built-in clips with a native decoder and compares them with checksums made from
//! FFmpeg's software decoder before a stream relies on it, once for each GPU, driver version and
//! codec. A driver can accept a codec and still get pictures wrong; such a GPU stays with FFmpeg.
//!
//! The check runs on a thread of its own, which a launch starts while it connects. A panicking
//! check answers with an error so that later streams never wait for it, and a finished answer is
//! remembered for this GPU and driver version in `decoder_checks.json` in the config folder.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use nightjar_core::session;

use crate::latency_bench::{AV1_CLIP, H264_CLIP, HEVC_CLIP};
use crate::mp4::Clip;
use crate::native_decode::Codec;

/// How long a stream's start waits for the answer, which takes about a tenth of a second. A driver
/// that hangs in the check must not keep the stream from starting: FFmpeg takes it then.
pub(super) const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 2 });

/// Bump when the clips, their checksums or the checksum itself change, so old results do not count.
const CHECK_VERSION: u32 = 1;

/// The checksum of the pictures in a clip, sorted so that picture order does not decide it:
/// FNV-1a over each tight NV12 picture, then over the sorted checksums with size and count.
pub(super) fn checksum(width: usize, height: usize, frames: &[Vec<u8>]) -> Result<u64, String> {
    let size = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(3))
        .map(|bytes| bytes / 2)
        .ok_or("picture size overflows")?;
    for frame in frames {
        if frame.len() != size {
            return Err(format!(
                "a picture has {} bytes, not the {} of {width}x{height} NV12",
                frame.len(),
                size
            ));
        }
    }
    let mut hash = FNV_OFFSET;
    hash = mix(hash, width as u64);
    hash = mix(hash, height as u64);
    hash = mix(hash, frames.len() as u64);
    let mut pictures: Vec<u64> = frames.iter().map(|frame| fnv(frame)).collect();
    pictures.sort_unstable();
    for picture in pictures {
        hash = mix(hash, picture);
    }
    Ok(hash)
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}

fn mix(mut hash: u64, value: u64) -> u64 {
    for byte in value.to_le_bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
    }
    hash
}

/// One built-in clip of a check: its MP4 bytes, the number of leading pictures to decode (0 for
/// all), and the checksum [`checksum`] makes of the pictures FFmpeg's software decoder shows.
#[derive(Clone, Copy)]
pub(super) struct CheckClip {
    pub name: &'static str,
    pub bytes: &'static [u8],
    pub pictures: usize,
    pub expected: u64,
}

const H264_CHECK: &[u8] = include_bytes!("../../../tests/fixtures/h264-check.mp4");
const HEVC_CHECK: &[u8] = include_bytes!("../../../tests/fixtures/hevc-check.mp4");
const HEVC_LONG_TERM: &[u8] = include_bytes!("../../../tests/fixtures/hevc-two-long-term.mp4");

static H264_CLIPS: [CheckClip; 2] = [
    CheckClip {
        name: "h264-benchmark",
        bytes: H264_CLIP,
        pictures: 6,
        expected: 0xf4b3_359a_2dbf_9c62,
    },
    CheckClip {
        name: "h264-types-crop",
        bytes: H264_CHECK,
        pictures: 0,
        expected: 0x8006_d4dd_10bc_6af2,
    },
];

static HEVC_CLIPS: [CheckClip; 3] = [
    CheckClip {
        name: "hevc-benchmark",
        bytes: HEVC_CLIP,
        pictures: 6,
        expected: 0x063c_b4a6_2ab2_d08e,
    },
    CheckClip {
        name: "hevc-types-crop",
        bytes: HEVC_CHECK,
        pictures: 0,
        expected: 0x963f_4cf1_2255_62ed,
    },
    CheckClip {
        name: "hevc-long-term",
        bytes: HEVC_LONG_TERM,
        pictures: 0,
        expected: 0x85e0_6c4c_9814_75fb,
    },
];

static AV1_CLIPS: [CheckClip; 1] = [CheckClip {
    name: "av1-benchmark",
    bytes: AV1_CLIP,
    pictures: 6,
    expected: 0x1a15_2f82_65b6_8dd1,
}];

/// The clips checked for `codec`.
pub(super) fn clips_of(codec: Codec) -> &'static [CheckClip] {
    match codec {
        Codec::H264 => &H264_CLIPS,
        Codec::Hevc => &HEVC_CLIPS,
        Codec::Av1 => &AV1_CLIPS,
    }
}

/// A native decoder by its rung, the GPU and driver it runs on, and the codec.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Key {
    pub label: &'static str,
    pub device: String,
    pub codec: Codec,
}

impl Key {
    pub(super) fn new(label: &'static str, device: impl Into<String>, codec: Codec) -> Self {
        Self {
            label,
            device: device.into(),
            codec,
        }
    }

    fn persistable(&self) -> bool {
        !matches!(self.device.as_str(), "none" | "adapter0" | "vulkan")
            && !self.device.contains("unknown")
            && !self.device.contains("unavailable:")
    }

    fn cache_key(&self) -> String {
        let codec = match self.codec {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
            Codec::Av1 => "av1",
        };
        format!("{CHECK_VERSION}|{}|{}|{codec}", self.label, self.device)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Cached {
    ok: bool,
    reason: String,
}

impl Cached {
    fn answer(&self) -> Result<(), String> {
        if self.ok {
            Ok(())
        } else {
            Err(self.reason.clone())
        }
    }
}

fn cache_path() -> Option<PathBuf> {
    crate::config::config_dir()
        .ok()
        .map(|dir| dir.join("decoder_checks.json"))
}

fn read_cache(path: &Path) -> BTreeMap<String, Cached> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// A second Nightjar process may be checking a different codec. Merge under a stable lock
/// file, since write_private replaces the data file atomically.
fn write_cache(path: &Path, key: String, entry: Cached) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let guard = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    guard.lock()?;
    let mut cache = read_cache(path);
    cache.insert(key, entry);
    crate::config::write_private(path, &serde_json::to_vec_pretty(&cache)?)
}

/// The remembered answer of `key` for this GPU and driver version, when the check has run before
/// and the file may be used.
fn remembered(key: &Key) -> Option<Result<(), String>> {
    if cfg!(test) || !key.persistable() {
        return None;
    }
    read_cache(&cache_path()?)
        .get(&key.cache_key())
        .map(Cached::answer)
}

/// Remembers the check's answer for `key`'s GPU and driver version.
fn remember(key: &Key, answer: &Result<(), String>) {
    if cfg!(test) || !key.persistable() {
        return;
    }
    let entry = match answer {
        Ok(()) => Cached {
            ok: true,
            reason: String::new(),
        },
        Err(reason) => Cached {
            ok: false,
            reason: reason.clone(),
        },
    };
    if let Some(path) = cache_path()
        && let Err(error) = write_cache(&path, key.cache_key(), entry)
    {
        eprintln!("nightjar: cannot keep decoder check results: {error}");
    }
}

/// The answers so far, none for a check that is still running.
type Answers = Vec<(Key, Option<Result<(), String>>)>;

static ANSWERS: Mutex<Answers> = Mutex::new(Vec::new());
static ANSWERED: Condvar = Condvar::new();

fn answers() -> MutexGuard<'static, Answers> {
    ANSWERS.lock().unwrap_or_else(|error| error.into_inner())
}

/// What a stream said of the decoder in the meantime ([`refuse`]) stands.
fn settle(key: Key, answer: Result<(), String>, cache: Option<Key>) {
    let mut answers = answers();
    let newly = match answers.iter_mut().find(|(asked, _)| *asked == key) {
        Some((_, known)) => {
            let open = known.is_none();
            known.get_or_insert(answer.clone());
            open
        }
        None => {
            answers.push((key.clone(), Some(answer.clone())));
            true
        }
    };
    drop(answers);
    ANSWERED.notify_all();
    if newly && let Some(cache) = cache {
        remember(&cache, &answer);
    }
}

/// Whether `key` is the first failure to be told to the player in this process.
pub(super) fn first_told(key: &Key) -> bool {
    static TOLD: Mutex<Vec<Key>> = Mutex::new(Vec::new());
    let mut told = TOLD.lock().unwrap_or_else(|error| error.into_inner());
    if told.iter().any(|seen| seen == key) {
        return false;
    }
    told.push(key.clone());
    true
}

/// Takes back what the check said of `key`'s decoder: a stream had to leave it because of `reason`.
/// It stays out for the rest of this process, for this GPU and codec.
pub(super) fn refuse(key: Key, reason: &str) {
    let answer = Some(Err(format!("a stream had to leave it: {reason}")));
    let mut answers = answers();
    match answers.iter_mut().find(|(asked, _)| *asked == key) {
        Some((_, known)) => *known = answer,
        None => answers.push((key, answer)),
    }
    drop(answers);
    ANSWERED.notify_all();
}

/// Deduplicate by the process-local device (render node on Linux). Only the worker
/// probes eligibility and resolves the full GPU/driver key used on disk.
pub(super) fn start(
    key: Key,
    identify: impl FnOnce() -> Result<Key, String> + Send + 'static,
    mut decode: impl FnMut(&Clip, usize) -> Result<Vec<Vec<u8>>, String> + Send + 'static,
) {
    {
        let mut entries = answers();
        if entries.iter().any(|(asked, _)| *asked == key) {
            return;
        }
        entries.push((key.clone(), None));
    }
    let thread_key = key.clone();
    let thread = std::thread::Builder::new().name("decoder-check".into());
    if let Err(error) = thread.spawn(move || {
        let mut cache = None;
        let answer = catch_unwind(AssertUnwindSafe(|| {
            let device = identify()?;
            if let Some(answer) = remembered(&device) {
                return answer;
            }
            let answer = check(&device, &mut decode);
            cache = Some(device);
            answer
        }))
        .unwrap_or_else(|_| Err("the check panicked before it could answer".into()));
        settle(thread_key, answer, cache);
    }) {
        settle(key, Err(format!("no thread for the check: {error}")), None);
    }
}

/// Whether `key`'s decoder gets the clips right, or why not. Waits `patience` for a check that is
/// running.
pub(super) fn answer(key: Key, patience: Duration) -> Result<(), String> {
    let known = |answers: &Answers| {
        let known = answers.iter().find(|(asked, _)| *asked == key);
        known.and_then(|(_, answer)| answer.clone())
    };
    let (mut answers, _) = ANSWERED
        .wait_timeout_while(answers(), patience, |answers| known(answers).is_none())
        .unwrap_or_else(|error| error.into_inner());
    if let Some(result) = known(&answers) {
        return result;
    }
    // A hung worker must not cost another timeout on every reconnect. Late success cannot
    // replace this process-local refusal, and a future launch can try the check again.
    let result = Err("the driver has not answered yet".to_owned());
    if let Some((_, entry)) = answers.iter_mut().find(|(asked, _)| *asked == key) {
        *entry = Some(result.clone());
    }
    ANSWERED.notify_all();
    result
}

/// [`start`] and its answer. Streams after the first get the same one.
#[cfg(test)]
pub(super) fn passed(
    key: Key,
    decode: impl FnMut(&Clip, usize) -> Result<Vec<Vec<u8>>, String> + Send + 'static,
) -> Result<(), String> {
    let device = key.clone();
    start(key.clone(), move || Ok(device), decode);
    answer(key, PATIENCE)
}

/// Runs the check now, without the remembered answer and without logging its raw details: for
/// `--check-decoders`, whose output must be safe to post, and tests.
#[cfg(any(target_os = "linux", test))]
pub(super) fn check_now(
    key: &Key,
    mut decode: impl FnMut(&Clip, usize) -> Result<Vec<Vec<u8>>, String>,
) -> Result<(), String> {
    evaluate(key, &mut decode)
}

fn evaluate(
    key: &Key,
    decode: &mut impl FnMut(&Clip, usize) -> Result<Vec<Vec<u8>>, String>,
) -> Result<(), String> {
    for clip in clips_of(key.codec) {
        let parsed =
            crate::mp4::read(clip.bytes).map_err(|error| format!("{}: {error}", clip.name))?;
        let pictures = if clip.pictures == 0 {
            parsed.samples.len()
        } else {
            clip.pictures.min(parsed.samples.len())
        };
        let frames =
            decode(&parsed, pictures).map_err(|error| format!("{}: {error}", clip.name))?;
        let got = checksum(parsed.width as usize, parsed.height as usize, &frames)
            .map_err(|error| format!("{}: {error}", clip.name))?;
        if got != clip.expected {
            return Err(format!("{}: it decoded a wrong picture", clip.name));
        }
    }
    Ok(())
}

fn check(
    key: &Key,
    decode: &mut impl FnMut(&Clip, usize) -> Result<Vec<Vec<u8>>, String>,
) -> Result<(), String> {
    let started = session::now_us();
    let outcome = evaluate(key, decode);
    match &outcome {
        Ok(()) => eprintln!(
            "nightjar: {}: decodes {:?} right, checked in {} ms",
            key.label,
            key.codec,
            (session::now_us() - started) / 1000
        ),
        Err(why) => {
            eprintln!(
                "nightjar: {}: FFmpeg decodes {:?} here, the check failed: {why}",
                key.label, key.codec
            );
        }
    }
    outcome
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::media::{self, Hardware, Received, VideoDecoder};

    /// Every picture of `samples` as tight NV12, as FFmpeg's software decoder shows them.
    pub(in crate::stream::pipeline) fn software(
        codec: media::Codec,
        clip: &Clip,
        pictures: usize,
    ) -> Vec<Vec<u8>> {
        let (width, height) = (usize::from(clip.width), usize::from(clip.height));
        let mut decoder = VideoDecoder::open(codec, Hardware::None, 1, false).unwrap();
        let mut frames = Vec::new();
        let samples: Vec<Option<&[u8]>> = clip.samples[..pictures]
            .iter()
            .map(|sample| Some(sample.as_slice()))
            .chain([None])
            .collect();
        for sample in samples {
            let status = match sample {
                Some(sample) => decoder.send(sample, 0),
                None => decoder.drain(),
            };
            assert_eq!(status, 0);
            while let Received::Frame(picture) = decoder.receive() {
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
                frames.push(nv12);
            }
        }
        frames
    }

    /// The planned output size and picture count of a software decode, to catch a check clip that
    /// decodes differently than its recorded checksum.
    fn decode_software(codec: Codec, clip: &Clip, pictures: usize) -> Result<Vec<Vec<u8>>, String> {
        let media_codec = match codec {
            Codec::H264 => media::Codec::H264,
            Codec::Hevc => media::Codec::Hevc,
            Codec::Av1 => media::Codec::Av1,
        };
        let frames = software(media_codec, clip, pictures);
        if frames.is_empty() {
            return Err("no picture came out".into());
        }
        Ok(frames)
    }

    #[test]
    fn evidence_clip_checksums_match_software_decode() {
        let expected: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/evidence/checksums.json"
        ))
        .unwrap();
        use super::super::loss_clips;
        let verify = |name: &str, codec, bytes: &[u8], count| {
            let clip = crate::mp4::read(bytes).unwrap();
            let entry = &expected[format!("{name}.mp4")];
            assert_eq!(entry["width"], clip.width);
            assert_eq!(entry["height"], clip.height);
            assert_eq!(entry["frames"], clip.samples.len());
            assert_eq!(clip.samples.len(), count);
            let frames = software(codec, &clip, count);
            assert_eq!(frames.len(), count);
            let got = checksum(clip.width.into(), clip.height.into(), &frames).unwrap();
            assert_eq!(entry["checksum"], format!("0x{got:016x}"), "{name}");
            frames
        };
        for (name, codec, bytes) in loss_clips::clips() {
            verify(name, codec, bytes, 60);
        }
        for (codec, full, wire) in loss_clips::host_pairs() {
            let name = if codec == media::Codec::H264 {
                "h264"
            } else {
                "hevc"
            };
            let full = verify(&format!("{name}-host-full"), codec, full, 64);
            let wire = verify(&format!("{name}-host-wire"), codec, wire, 56);
            for (picture, index) in wire.iter().zip(loss_clips::survivors()) {
                assert!(picture == &full[index], "{name} frame {index}");
            }
        }
    }

    #[test]
    fn the_built_in_clips_hold_what_software_decodes_and_nothing_else() {
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            for clip in clips_of(codec) {
                let parsed = crate::mp4::read(clip.bytes).unwrap();
                let pictures = if clip.pictures == 0 {
                    parsed.samples.len()
                } else {
                    clip.pictures
                };
                let frames = decode_software(codec, &parsed, pictures).unwrap();
                let got = checksum(parsed.width as usize, parsed.height as usize, &frames).unwrap();
                assert_eq!(got, clip.expected, "{}", clip.name);
            }
        }
    }

    #[test]
    fn a_wrong_picture_fails_and_the_check_can_be_run_again() {
        let key = Key::new("test", "gpu", Codec::H264);
        let right = |clip: &Clip, pictures: usize| decode_software(Codec::H264, clip, pictures);
        assert_eq!(check_now(&key, right), Ok(()));
        let wrong = |clip: &Clip, pictures: usize| {
            let mut frames = decode_software(Codec::H264, clip, pictures)?;
            frames[0][0] ^= 1;
            Ok(frames)
        };
        let why = check_now(&key, wrong).unwrap_err();
        assert!(why.contains("wrong picture"), "{why}");
    }

    #[test]
    fn a_decoder_a_stream_had_to_leave_stays_out() {
        let key = Key::new("left", "gpu", Codec::Hevc);
        let right = |clip: &Clip, pictures: usize| decode_software(Codec::Hevc, clip, pictures);
        assert_eq!(passed(key.clone(), right), Ok(()));
        refuse(key.clone(), "it kept failing frames");
        let why = passed(key.clone(), right).unwrap_err();
        assert!(why.contains("it kept failing frames"), "{why}");
        // Another codec of the device is not touched, and one never checked can be refused.
        let av1 = Key::new("left", "gpu", Codec::Av1);
        refuse(av1.clone(), "no picture");
        assert!(passed(av1, right).is_err());
    }

    #[test]
    fn stalled_identity_lookup_times_out_before_decoding() {
        let key = Key::new("identity", "node", Codec::Hevc);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        start(
            key.clone(),
            move || {
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                Err("late identity failure".into())
            },
            |_, _| unreachable!(),
        );
        let early = answer(key.clone(), Duration::from_millis(10));
        assert_eq!(early, Err("the driver has not answered yet".into()));
        go.send(()).unwrap();
        assert_eq!(answer(key, Duration::ZERO), early);
    }

    #[test]
    fn a_stream_does_not_wait_for_a_driver_that_hangs() {
        let key = Key::new("slow", "gpu", Codec::H264);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let device = key.clone();
        start(
            key.clone(),
            move || Ok(device),
            move |_, _| {
                wait.recv().unwrap();
                Err("an answer after all".into())
            },
        );
        let early = answer(key.clone(), Duration::from_millis(10));
        assert_eq!(early, Err("the driver has not answered yet".into()));
        go.send(()).unwrap();
        let late = answer(key, PATIENCE);
        assert_eq!(late, early);
    }

    #[test]
    fn a_panicking_check_answers_instead_of_leaving_streams_waiting() {
        let key = Key::new("panic", "gpu", Codec::H264);
        let device = key.clone();
        start(
            key.clone(),
            move || Ok(device),
            |_, _| panic!("the driver's answer blew up"),
        );
        let began = std::time::Instant::now();
        let answer = answer(key.clone(), PATIENCE);
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(
            answer.as_ref().is_err_and(|why| why.contains("panicked")),
            "{answer:?}"
        );
        // And a later stream reads it at once.
        assert!(passed(key, |_, _| unreachable!()).is_err());
    }

    #[test]
    fn a_check_failure_is_told_once_per_key() {
        let key = Key::new("told", "gpu", Codec::H264);
        assert!(first_told(&key));
        assert!(!first_told(&key));
        assert!(first_told(&Key::new("told", "gpu", Codec::Hevc)));
        assert!(first_told(&Key::new("told", "other gpu", Codec::H264)));
    }

    #[test]
    fn check_results_are_keyed_by_rung_gpu_driver_and_codec() {
        let dir =
            std::env::temp_dir().join(format!("nightjar-decoder-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("decoder_checks.json");
        let key = Key::new(
            "native VA-API",
            "node=Some(128)|Mesa 26.3.2 GPU",
            Codec::H264,
        );
        let other_driver = Key::new(
            "native VA-API",
            "node=Some(128)|Mesa 26.4.0 GPU",
            Codec::H264,
        );
        let other_codec = Key::new(
            "native VA-API",
            "node=Some(128)|Mesa 26.3.2 GPU",
            Codec::Hevc,
        );
        write_cache(
            &path,
            key.cache_key(),
            Cached {
                ok: true,
                reason: String::new(),
            },
        )
        .unwrap();
        write_cache(
            &path,
            "other".into(),
            Cached {
                ok: false,
                reason: "refused".into(),
            },
        )
        .unwrap();
        let loaded = read_cache(&path);
        assert_eq!(loaded["other"].answer(), Err("refused".into()));
        assert_eq!(
            loaded.get(&key.cache_key()).map(Cached::answer),
            Some(Ok(()))
        );
        assert!(!loaded.contains_key(&other_driver.cache_key()));
        assert!(!loaded.contains_key(&other_codec.cache_key()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
