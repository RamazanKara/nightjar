//! Wired DualSense USB audio playback (`hw:N,0`, 4 channels, 48 kHz, S16LE) via `libasound.so.2`
//! loaded at run time so the webOS `.ipk` has no link-time ALSA dependency.
//!
//! Only a verified Sony DualSense (`054C:0CE6` / `054C:0DF2`) UAC1 card is ever opened; the TV's
//! own sound output, PulseAudio and NDL audio sinks are never touched.
//!
//! Ported from Aurora TV (`dualsense_audio.c`, GuiDev1994/aurora-tv, GPL-3.0) and Punktfunk
//! `client-webos` (`src/platform/webos/usb_audio.rs`, Copyright (c) 2026 unom - Enrico Bühler,
//! MIT OR Apache-2.0), changed by Rubylight, 2027-01-02: combines `/proc/asound/cards` path
//! matching (including 80-byte truncated ALSA names inside jailed webOS) with `/proc/asound/cardN/usbid`
//! and sysfs fallback, loads `libasound` lazily via `libloading`, and exposes a [`PcmSink`] trait
//! for cross-platform unit tests.

use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use libloading::Library;

/// DualSense USB UAC1 hardware channel count: ch0/ch1 = speaker/headphone, ch2/ch3 = actuators.
pub const CHANNELS: usize = 4;
/// Fixed UAC1 sample rate of the DualSense audio interface.
pub const SAMPLE_RATE: u32 = 48_000;
/// Frames per ALSA write period (5 ms at 48 kHz, matching one host PCM block).
pub const PERIOD_FRAMES: usize = 240;

const SND_PCM_STREAM_PLAYBACK: c_int = 0;
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
/// Steady-state ALSA buffer target in microseconds (25 ms rides TV scheduling jitter cleanly).
const ALSA_LATENCY_US: u32 = 25_000;

type SndPcm = *mut c_void;

struct AlsaApi {
    _lib: Library,
    pcm_open: unsafe extern "C" fn(*mut SndPcm, *const c_char, c_int, c_int) -> c_int,
    pcm_set_params: unsafe extern "C" fn(SndPcm, c_int, c_int, u32, u32, c_int, u32) -> c_int,
    pcm_writei: unsafe extern "C" fn(SndPcm, *const c_void, c_ulong) -> isize,
    pcm_recover: unsafe extern "C" fn(SndPcm, c_int, c_int) -> c_int,
    pcm_prepare: unsafe extern "C" fn(SndPcm) -> c_int,
    pcm_drop: unsafe extern "C" fn(SndPcm) -> c_int,
    pcm_close: unsafe extern "C" fn(SndPcm) -> c_int,
    strerror: unsafe extern "C" fn(c_int) -> *const c_char,
}

// SAFETY: loaded once into a static `OnceLock`; ALSA function pointers are process-global.
unsafe impl Sync for AlsaApi {}
unsafe impl Send for AlsaApi {}

fn api() -> Result<&'static AlsaApi, String> {
    static API: OnceLock<Result<AlsaApi, String>> = OnceLock::new();
    API.get_or_init(|| {
        let mut last_err = String::from("not found");
        for name in ["libasound.so.2", "libasound.so"] {
            // SAFETY: loading libasound runs only its library initializers.
            let lib = match unsafe { Library::new(name) } {
                Ok(lib) => lib,
                Err(e) => {
                    last_err = e.to_string();
                    continue;
                }
            };
            // SAFETY: standard libasound2 PCM C ABI signatures.
            let bound = unsafe {
                let pcm_open = lib.get(b"snd_pcm_open\0").map(|f| *f);
                let pcm_set_params = lib.get(b"snd_pcm_set_params\0").map(|f| *f);
                let pcm_writei = lib.get(b"snd_pcm_writei\0").map(|f| *f);
                let pcm_recover = lib.get(b"snd_pcm_recover\0").map(|f| *f);
                let pcm_prepare = lib.get(b"snd_pcm_prepare\0").map(|f| *f);
                let pcm_drop = lib.get(b"snd_pcm_drop\0").map(|f| *f);
                let pcm_close = lib.get(b"snd_pcm_close\0").map(|f| *f);
                let strerror = lib.get(b"snd_strerror\0").map(|f| *f);
                match (
                    pcm_open,
                    pcm_set_params,
                    pcm_writei,
                    pcm_recover,
                    pcm_prepare,
                    pcm_drop,
                    pcm_close,
                    strerror,
                ) {
                    (
                        Ok(pcm_open),
                        Ok(pcm_set_params),
                        Ok(pcm_writei),
                        Ok(pcm_recover),
                        Ok(pcm_prepare),
                        Ok(pcm_drop),
                        Ok(pcm_close),
                        Ok(strerror),
                    ) => Some(AlsaApi {
                        _lib: lib,
                        pcm_open,
                        pcm_set_params,
                        pcm_writei,
                        pcm_recover,
                        pcm_prepare,
                        pcm_drop,
                        pcm_close,
                        strerror,
                    }),
                    _ => None,
                }
            };
            if let Some(bound) = bound {
                return Ok(bound);
            }
            last_err = format!("{name} lacks required snd_pcm_* symbols");
        }
        Err(format!("libasound unavailable: {last_err}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}

fn describe_alsa(alsa: &AlsaApi, err: c_int) -> String {
    // SAFETY: `snd_strerror` returns a static NUL-terminated string for any error code.
    let ptr = unsafe { (alsa.strerror)(err) };
    if ptr.is_null() {
        return format!("alsa error {err}");
    }
    // SAFETY: non-null static C string owned by libasound.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// Finds the ALSA card index for a wired DualSense controller matching `usb_path` (from
/// `HIDIOCGRAWPHYS`) or `hidraw_path` (`/dev/hidrawN`). Never returns another sound card or
/// guesses a lone card when `usb_path` was given and `/proc/asound/cards` did not match it.
pub fn find_card(usb_path: Option<&str>, hidraw_path: Option<&str>) -> Option<u32> {
    let proc_cards = std::fs::read_to_string("/proc/asound/cards").ok();
    find_card_with_sources(usb_path, proc_cards.as_deref(), |allow_lone_guess| {
        find_card_via_usbid(hidraw_path, allow_lone_guess)
    })
}

fn find_card_with_sources(
    usb_path: Option<&str>,
    proc_cards: Option<&str>,
    usbid_lookup: impl FnOnce(bool) -> Option<u32>,
) -> Option<u32> {
    if let Some(cards) = proc_cards
        && let Some(card) = card_in_proc_cards(cards, usb_path)
    {
        return Some(card);
    }
    // If `/proc/asound/cards` was readable and `usb_path` was known, it already proved no listed
    // card matches that USB port — never guess a lone unrelated DualSense card via usbid.
    let allow_lone_guess = usb_path.is_none() || proc_cards.is_none();
    usbid_lookup(allow_lone_guess)
}

/// Pure `/proc/asound/cards` parser matching DualSense cards against `usb_path` (including
/// 80-byte ALSA longname truncation behind long host-controller names).
pub fn card_in_proc_cards(cards: &str, usb_path: Option<&str>) -> Option<u32> {
    let is_dualsense = |line: &str| line.to_ascii_lowercase().contains("dualsense");
    let needle = usb_path.map(|path| format!(" at {path},"));
    let mut lines = cards.lines();
    let mut found = Vec::new();
    while let Some(head) = lines.next() {
        let detail = lines.next().unwrap_or_default();
        if !is_dualsense(head) && !is_dualsense(detail) {
            continue;
        }
        if let Some(index) = head
            .split_whitespace()
            .next()
            .and_then(|token| token.parse::<u32>().ok())
        {
            found.push((index, detail));
        }
    }
    match (needle, usb_path) {
        (Some(needle), Some(path)) => found
            .iter()
            .find(|(_, detail)| detail.contains(&needle))
            .map(|(index, _)| *index)
            .or_else(|| truncated_match(&found, path)),
        _ => (found.len() == 1).then(|| found[0].0),
    }
}

fn truncated_match(found: &[(u32, &str)], path: &str) -> Option<u32> {
    let mut fits = found.iter().filter(|(_, detail)| {
        let detail = detail.trim_end();
        match detail.rsplit_once(" at ") {
            Some((_, tail)) => !tail.contains(',') && tail.len() >= 3 && path.starts_with(tail),
            None => false,
        }
    });
    let first = fits.next()?;
    fits.next().is_none().then_some(first.0)
}

fn is_dualsense_usbid(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    lower.starts_with("054c:0ce6") || lower.starts_with("054c:0df2")
}

fn usb_device_ancestor(sys_link: &Path) -> Option<PathBuf> {
    let mut current = std::fs::canonicalize(sys_link).ok()?;
    loop {
        if current.join("idVendor").exists() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn find_card_via_usbid(hidraw_path: Option<&str>, allow_lone_guess: bool) -> Option<u32> {
    let pad_usb = hidraw_path
        .and_then(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
        .and_then(|node| {
            usb_device_ancestor(&PathBuf::from(format!("/sys/class/hidraw/{node}/device")))
        });

    let mut only_ds = None;
    let mut ds_count = 0u32;
    for card in 0..32u32 {
        let Ok(usbid) = std::fs::read_to_string(format!("/proc/asound/card{card}/usbid")) else {
            continue;
        };
        if !is_dualsense_usbid(&usbid) {
            continue;
        }
        ds_count += 1;
        only_ds = Some(card);
        if let Some(ref pad_usb) = pad_usb {
            let sound_link = PathBuf::from(format!("/sys/class/sound/card{card}/device"));
            if usb_device_ancestor(&sound_link).as_ref() == Some(pad_usb) {
                return Some(card);
            }
        }
    }
    if allow_lone_guess && ds_count == 1 && pad_usb.is_none() {
        return only_ds;
    }
    None
}

/// Result of writing one 4-channel interleaved period to the USB audio sink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    RecoveredXrun,
    Stopped,
}

/// Abstract 4-channel S16LE playback sink so the USB audio worker can be unit-tested without ALSA.
pub trait PcmSink: Send {
    fn write_period(
        &mut self,
        interleaved: &[i16],
        stop: &AtomicBool,
    ) -> Result<WriteOutcome, String>;
    fn drop_pending(&mut self);
}

/// Live ALSA playback handle bound to a single wired DualSense card (`hw:N,0`).
pub struct AlsaSink {
    pcm: SndPcm,
    alsa: &'static AlsaApi,
}

// SAFETY: an `AlsaSink` is owned by one USB audio writer thread at a time and never shared across
// threads concurrently.
unsafe impl Send for AlsaSink {}

impl AlsaSink {
    /// Opens `hw:{card},0` for 4-channel 48 kHz S16LE interleaved playback.
    pub fn open(card: u32) -> Result<Self, String> {
        let alsa = api()?;
        let device = CString::new(format!("hw:{card},0")).map_err(|e| e.to_string())?;
        let mut pcm: SndPcm = std::ptr::null_mut();
        // SAFETY: `device` is NUL-terminated and `pcm` is a live local pointer.
        let rc =
            unsafe { (alsa.pcm_open)(&raw mut pcm, device.as_ptr(), SND_PCM_STREAM_PLAYBACK, 0) };
        if rc < 0 || pcm.is_null() {
            return Err(format!(
                "snd_pcm_open(hw:{card},0): {}",
                describe_alsa(alsa, rc)
            ));
        }
        let sink = Self { pcm, alsa };
        // Try exact hardware rate first (`soft_resample = 0`), then allow resample if needed.
        // SAFETY: `sink.pcm` is live until dropped.
        let mut rc = unsafe {
            (alsa.pcm_set_params)(
                sink.pcm,
                SND_PCM_FORMAT_S16_LE,
                SND_PCM_ACCESS_RW_INTERLEAVED,
                CHANNELS as u32,
                SAMPLE_RATE,
                0,
                ALSA_LATENCY_US,
            )
        };
        if rc < 0 {
            // SAFETY: `sink.pcm` is live until dropped.
            rc = unsafe {
                (alsa.pcm_set_params)(
                    sink.pcm,
                    SND_PCM_FORMAT_S16_LE,
                    SND_PCM_ACCESS_RW_INTERLEAVED,
                    CHANNELS as u32,
                    SAMPLE_RATE,
                    1,
                    ALSA_LATENCY_US,
                )
            };
        }
        if rc < 0 {
            return Err(format!(
                "snd_pcm_set_params(hw:{card},0, 4ch 48kHz S16LE): {}",
                describe_alsa(alsa, rc)
            ));
        }
        Ok(sink)
    }

    /// Probes whether `hw:{card},0` can be opened and configured right now, then closes it so an
    /// idle pad holds no sound device open.
    pub fn probe(card: u32) -> Result<(), String> {
        let sink = Self::open(card)?;
        drop(sink);
        Ok(())
    }
}

impl PcmSink for AlsaSink {
    fn write_period(
        &mut self,
        interleaved: &[i16],
        stop: &AtomicBool,
    ) -> Result<WriteOutcome, String> {
        debug_assert_eq!(interleaved.len() % CHANNELS, 0);
        let mut offset_frames = 0usize;
        let total_frames = interleaved.len() / CHANNELS;
        let mut had_xrun = false;

        while offset_frames < total_frames {
            if stop.load(Ordering::Acquire) {
                return Ok(WriteOutcome::Stopped);
            }
            let tail = &interleaved[offset_frames * CHANNELS..];
            let frames = (total_frames - offset_frames) as c_ulong;
            // SAFETY: `tail` holds `frames * CHANNELS` valid `i16` samples.
            let n = unsafe { (self.alsa.pcm_writei)(self.pcm, tail.as_ptr().cast(), frames) };
            if n > 0 {
                offset_frames += n as usize;
                continue;
            }
            if n == 0 {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            let err = n as c_int;
            match -err {
                libc::EINTR => continue,
                libc::EAGAIN => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                libc::EPIPE => {
                    had_xrun = true;
                    // SAFETY: live handle; prepare/recover restores underrun state.
                    let rc = unsafe { (self.alsa.pcm_prepare)(self.pcm) };
                    if rc < 0 {
                        return Err(format!("snd_pcm_prepare: {}", describe_alsa(self.alsa, rc)));
                    }
                }
                _ => {
                    // SAFETY: live handle; let ALSA attempt recovery (e.g. ESTRPIPE).
                    let rc = unsafe { (self.alsa.pcm_recover)(self.pcm, err, 1) };
                    if rc < 0 {
                        return Err(format!("snd_pcm_writei: {}", describe_alsa(self.alsa, err)));
                    }
                    had_xrun = true;
                }
            }
        }
        Ok(if had_xrun {
            WriteOutcome::RecoveredXrun
        } else {
            WriteOutcome::Written
        })
    }

    fn drop_pending(&mut self) {
        // SAFETY: live handle.
        unsafe {
            (self.alsa.pcm_drop)(self.pcm);
        }
    }
}

impl Drop for AlsaSink {
    fn drop(&mut self) {
        // SAFETY: opened by `snd_pcm_open`, closed once.
        unsafe {
            (self.alsa.pcm_close)(self.pcm);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_dualsense_card_by_usb_path_and_rejects_ambiguity() {
        const CARDS: &str = "\
 0 [lg115x         ]: lg115x - lg115x
                      lg115x
 1 [Controller     ]: USB-Audio - DualSense Wireless Controller
                      Sony Interactive Entertainment DualSense Wireless Controller at usb-xhci-hcd.1.auto-1, high speed
 2 [Controller_1   ]: USB-Audio - DualSense Wireless Controller
                      Sony Interactive Entertainment DualSense Wireless Controller at usb-xhci-hcd.1.auto-2, high speed
";
        assert_eq!(
            card_in_proc_cards(CARDS, Some("usb-xhci-hcd.1.auto-1")),
            Some(1)
        );
        assert_eq!(
            card_in_proc_cards(CARDS, Some("usb-xhci-hcd.1.auto-2")),
            Some(2)
        );
        assert_eq!(
            card_in_proc_cards(CARDS, Some("usb-xhci-hcd.1.auto-3")),
            None
        );
        assert_eq!(card_in_proc_cards(CARDS, None), None);
    }

    #[test]
    fn matches_80_byte_truncated_alsa_card_name_when_unique() {
        const CUT: &str = "\
 0 [lg115x    ]: lg115x - lg115x
                 lg115x
 2 [Controller]: USB-Audio - DualSense Wireless Controller
                 Sony Interactive Entertainment DualSense Wireless Controller at usb-generic-ehc
";
        const TWO_CUT: &str = "\
 0 [Controller]: USB-Audio - DualSense Wireless Controller
                 Sony Interactive Entertainment DualSense Wireless Controller at usb-generic-ehc
 1 [Controller_1]: USB-Audio - DualSense Wireless Controller
                   Sony Interactive Entertainment DualSense Wireless Controller at usb-generic-ehc
";
        assert_eq!(
            card_in_proc_cards(CUT, Some("usb-generic-ehci.0-1")),
            Some(2)
        );
        assert_eq!(card_in_proc_cards(CUT, Some("usb-xhci-hcd.1.auto-1")), None);
        assert_eq!(
            card_in_proc_cards(TWO_CUT, Some("usb-generic-ehci.0-1")),
            None
        );
    }

    #[test]
    fn lone_dualsense_card_matches_without_usb_path_but_tv_audio_never_does() {
        const TV_ONLY: &str = "\
 0 [lg115x    ]: lg115x - lg115x
                 lg115x
 1 [LGSIC     ]: LGSIC - LGSIC
                 LGSIC
";
        const ONE_DS: &str = "\
 0 [lg115x    ]: lg115x - lg115x
                 lg115x
 3 [Controller]: USB-Audio - DualSense Edge Wireless Controller
                 Sony Interactive Entertainment DualSense Edge Wireless Controller at usb-xhci-1, high speed
";
        assert_eq!(card_in_proc_cards(TV_ONLY, None), None);
        assert_eq!(card_in_proc_cards(ONE_DS, None), Some(3));
        assert!(is_dualsense_usbid("054c:0ce6\n"));
        assert!(is_dualsense_usbid("054C:0DF2"));
        assert!(!is_dualsense_usbid("045e:0b12"));
    }

    #[test]
    fn find_card_refuses_lone_usbid_guess_when_proc_cards_proved_usb_path_mismatch() {
        const OTHER_PORT_CARD: &str = "\
 1 [Controller]: USB-Audio - DualSense Wireless Controller
                 Sony Interactive Entertainment DualSense Wireless Controller at usb-xhci-hcd.1.auto-1, high speed
";
        let mut saw_allow_guess = None;
        let card = find_card_with_sources(
            Some("usb-xhci-hcd.1.auto-2"),
            Some(OTHER_PORT_CARD),
            |allow_lone_guess| {
                saw_allow_guess = Some(allow_lone_guess);
                allow_lone_guess.then_some(1)
            },
        );
        assert_eq!(saw_allow_guess, Some(false));
        assert_eq!(card, None);

        // When `/proc/asound/cards` was unreadable, lone usbid fallback stays allowed.
        let card_no_proc =
            find_card_with_sources(Some("usb-xhci-hcd.1.auto-2"), None, |allow_lone_guess| {
                assert!(allow_lone_guess);
                Some(1)
            });
        assert_eq!(card_no_proc, Some(1));
    }
}
