//! DualSense HID output reports, CRC-32 sealing, and Bluetooth audio/haptics packet builders
//! shared between the desktop and LG webOS apps without pulling SDL3 or platform I/O.
//!
//! The Bluetooth 0x36 report layout, 512-to-480 resampling and Opus packet size originate in
//! `desktop-media/src/dualsense_bt_audio.rs` (ported from Nonary's moonlight-qt fork,
//! GPL-3.0-or-later, Chase Payne, `app/streaming/input/dualsensebtaudio.h` at commit b72d0c2,
//! protocol research by mrFunkill's decky-dualsense-wired `research/FINDINGS.md`). The CRC-32
//! checksum, 16:15 resampler, 3 kHz decimator, paired 0x32 haptics report, trigger effect block
//! and USB 0x02 / Bluetooth 0x31 state framing are Rubylight's own implementation.

use std::time::Duration;

/// Sony Interactive Entertainment USB/Bluetooth HID vendor ID.
pub const SONY_VENDOR_ID: u16 = 0x054C;
/// DualSense wireless controller product ID.
pub const DUALSENSE_PRODUCT_ID: u16 = 0x0CE6;
/// DualSense Edge wireless controller product ID.
pub const DUALSENSE_EDGE_PRODUCT_ID: u16 = 0x0DF2;

/// USB output report 0x02 length in bytes (report ID + 47-byte common block + padding).
pub const USB_REPORT_BYTES: usize = 63;
/// Bluetooth output report 0x31 length in bytes (ID, seq, tag, 47-byte common, 24 reserved, CRC-32).
pub const BT_REPORT_BYTES: usize = 78;
/// Bluetooth output report 0x36 length in bytes (speaker Opus + optional haptics).
pub const REPORT_BYTES: usize = 398;
/// Bluetooth output report 0x32 length in bytes (single or paired haptics blocks).
pub const PAIR_BYTES: usize = 142;

/// DualSense Bluetooth calibration feature report ID; reading it switches a Bluetooth DualSense
/// from basic report 0x01 into enhanced report mode (0x31..0x39).
pub const FEATURE_REPORT_CALIBRATION: u8 = 0x05;
/// Full size of DualSense Bluetooth feature report 0x05 (ID + 36-byte calibration + CRC-32).
pub const FEATURE_REPORT_CALIBRATION_BYTES: usize = 41;

/// Host frames (48 kHz stereo) per Bluetooth audio/haptics report (10.667 ms).
pub const REPORT_FRAMES: usize = 512;
/// Stereo frames in one Bluetooth Opus speaker packet (10 ms at 48 kHz).
pub const OPUS_FRAMES: usize = 480;
/// Fixed CBR Opus packet size expected by the DualSense Bluetooth decoder.
pub const OPUS_BYTES: usize = 200;
/// Signed 8-bit stereo actuator frames at 3 kHz per Bluetooth haptics block.
pub const HAPTICS_FRAMES: usize = 32;
/// How often a Bluetooth audio/haptics report goes: 512 frames at 48 kHz.
pub const PERIOD: Duration = Duration::from_nanos(10_666_667);

/// Default audio buffer configuration byte used by desktop Bluetooth 0x36 reports.
pub const BT_AUDIO_CONFIG_DESKTOP: u8 = 0x30;
/// Maximum DualSense internal speaker hardware volume register value (100%).
pub const SPEAKER_VOLUME_MAX: u8 = 0x64;
/// Minimum non-zero speaker volume register value honoured by DualSense Bluetooth firmware.
pub const SPEAKER_VOLUME_BT_MIN: u8 = 0x3D;

const BT_COMMON_OFFSET: usize = 3;
const BT_OUTPUT_TAG: u8 = 0x10;
const USB_COMMON_OFFSET: usize = 1;

const FLAG0_RIGHT_TRIGGER: u8 = 0x04;
const FLAG0_LEFT_TRIGGER: u8 = 0x08;
const FLAG0_SPEAKER_VOLUME: u8 = 0x20;
const FLAG0_AUDIO_CONTROL: u8 = 0x80;

const FLAG1_MIC_LED: u8 = 0x01;
const FLAG1_AUDIO_MUTE: u8 = 0x02;
const FLAG1_LIGHTBAR: u8 = 0x04;
const FLAG1_PLAYER_LEDS: u8 = 0x10;
const FLAG1_AUDIO_CONTROL2: u8 = 0x80;

const OFF_SPEAKER_VOLUME: usize = 5;
const OFF_AUDIO_CONTROL: usize = 7;
const OFF_MIC_LED: usize = 8;
const OFF_AUDIO_MUTE: usize = 9;
const OFF_RIGHT_TRIGGER: usize = 10;
const OFF_LEFT_TRIGGER: usize = 21;
const OFF_AUDIO_CONTROL2: usize = 37;
const OFF_PLAYER_LEDS: usize = 43;
const OFF_LIGHTBAR_RED: usize = 44;

/// Whether `pid` is a known Sony DualSense or DualSense Edge product ID.
pub fn is_dualsense_pid(pid: u16) -> bool {
    matches!(pid, DUALSENSE_PRODUCT_ID | DUALSENSE_EDGE_PRODUCT_ID)
}

/// Normalizes a controller serial/MAC string for cross-driver matching (strips `:`, `-`, and
/// whitespace; lowercases ASCII characters).
pub fn normalize_serial(serial: &str) -> String {
    serial
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | ' ' | '\t'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Formats a 12-hex-digit MAC string (with or without `:`/`-` separators) as lowercase
/// `aa:bb:cc:dd:ee:ff`, or `None` when `raw` does not contain exactly 12 hex digits.
pub fn format_mac_colon(raw: &str) -> Option<String> {
    let hex: String = raw
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | ' ' | '\t' | '\r' | '\n'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if hex.len() != 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let b = hex.as_bytes();
    Some(format!(
        "{}{}:{}{}:{}{}:{}{}:{}{}:{}{}",
        b[0] as char,
        b[1] as char,
        b[2] as char,
        b[3] as char,
        b[4] as char,
        b[5] as char,
        b[6] as char,
        b[7] as char,
        b[8] as char,
        b[9] as char,
        b[10] as char,
        b[11] as char,
    ))
}

/// Precomputed slice-by-4 IEEE 802.3 CRC-32 lookup tables (reflected polynomial `0xEDB8_8320`).
const CRC32_TABLES: [[u32; 256]; 4] = {
    let mut tables = [[0u32; 256]; 4];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1));
            bit += 1;
        }
        tables[0][i] = c;
        i += 1;
    }
    let mut t = 1usize;
    while t < 4 {
        let mut j = 0usize;
        while j < 256 {
            let prev = tables[t - 1][j];
            tables[t][j] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            j += 1;
        }
        t += 1;
    }
    tables
};

/// The standard CRC-32 (IEEE 802.3, reflected) of `bytes`, continuing from `crc`.
pub fn crc32(mut crc: u32, bytes: &[u8]) -> u32 {
    crc = !crc;
    let (chunks, tail) = bytes.as_chunks::<4>();
    let [t0, t1, t2, t3] = &CRC32_TABLES;
    for &chunk in chunks {
        crc ^= u32::from_le_bytes(chunk);
        crc = t3[(crc & 0xFF) as usize]
            ^ t2[((crc >> 8) & 0xFF) as usize]
            ^ t1[((crc >> 16) & 0xFF) as usize]
            ^ t0[(crc >> 24) as usize];
    }
    for &byte in tail {
        crc = (crc >> 8) ^ t0[((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    !crc
}

/// Precomputed CRC-32 of the single-byte Bluetooth output report seed `[0xA2]`.
const BT_OUTPUT_SEED_CRC: u32 = !(0xFFFF_FFFFu32 >> 8 ^ CRC32_TABLES[0][(0xFF ^ 0xA2) as usize]);

/// Writes the report's checksum into its last four bytes: CRC-32 of the Bluetooth output seed
/// 0xA2 and everything before them, little-endian.
pub fn seal(report: &mut [u8]) {
    let body = report.len() - 4;
    let crc = crc32(BT_OUTPUT_SEED_CRC, &report[..body]);
    report[body..].copy_from_slice(&crc.to_le_bytes());
}

/// SDL's `DS5EffectsState_t` common trigger block (47 bytes, excluding USB/BT framing and CRC).
pub fn trigger_effect(
    flags: u8,
    type_left: u8,
    type_right: u8,
    left: &[u8; 10],
    right: &[u8; 10],
) -> [u8; 47] {
    let mut effect = [0; 47];
    effect[0] = flags & (FLAG0_RIGHT_TRIGGER | FLAG0_LEFT_TRIGGER);
    effect[OFF_RIGHT_TRIGGER] = type_right;
    effect[OFF_RIGHT_TRIGGER + 1..OFF_RIGHT_TRIGGER + 11].copy_from_slice(right);
    effect[OFF_LEFT_TRIGGER] = type_left;
    effect[OFF_LEFT_TRIGGER + 1..OFF_LEFT_TRIGGER + 11].copy_from_slice(left);
    effect
}

/// Audio routing and speaker volume settings carried in a USB `0x02` DualSense output report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbAudioState {
    /// Internal speaker volume register (`0x00..=0x64`).
    pub speaker_volume: u8,
    /// Audio path routing register (`0x30` = internal speaker; headphone bits stay cleared).
    pub audio_control: u8,
    /// Speaker pre-amp gain (`audio_control2`, typically `0x02`).
    pub preamp_gain: u8,
    /// Whether the internal speaker is muted.
    pub muted: bool,
    /// When true, clears compatible-vibration flags so USB actuator PCM owns the voice coils.
    pub waveform_active: bool,
}

impl Default for UsbAudioState {
    fn default() -> Self {
        Self {
            speaker_volume: SPEAKER_VOLUME_MAX,
            audio_control: 0x30,
            preamp_gain: 0x02,
            muted: false,
            waveform_active: false,
        }
    }
}

/// Absolute DualSense output state (adaptive triggers, lightbar, player LEDs, optional USB audio
/// routing) compiled into USB `0x02` or Bluetooth `0x31` HID output reports.
///
/// Compatible-vibration flags (`0x01`/`0x02`) are never set here so ordinary SDL/evdev rumble
/// stays intact unless USB waveform haptics take over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputState {
    pub triggers_owned: bool,
    pub right_trigger: [u8; 11],
    pub left_trigger: [u8; 11],
    pub lightbar: Option<[u8; 3]>,
    pub player_leds: Option<u8>,
    pub mic_led: Option<u8>,
    pub usb_audio: Option<UsbAudioState>,
}

impl OutputState {
    /// Applies a Moonlight `AdaptiveTriggers` update (`event_flags` bits `0x04` right / `0x08` left).
    pub fn apply_triggers(
        &mut self,
        event_flags: u8,
        type_left: u8,
        type_right: u8,
        left: &[u8; 10],
        right: &[u8; 10],
    ) {
        if event_flags & FLAG0_RIGHT_TRIGGER != 0 {
            self.right_trigger[0] = type_right;
            self.right_trigger[1..].copy_from_slice(right);
            self.triggers_owned = true;
        }
        if event_flags & FLAG0_LEFT_TRIGGER != 0 {
            self.left_trigger[0] = type_left;
            self.left_trigger[1..].copy_from_slice(left);
            self.triggers_owned = true;
        }
    }

    /// Sets both triggers back to mode `0x00` (no resistance) while keeping `triggers_owned` true
    /// so the release report is explicitly transmitted.
    pub fn release_triggers(&mut self) {
        self.triggers_owned = true;
        self.left_trigger = [0; 11];
        self.right_trigger = [0; 11];
    }

    /// Populates the 47-byte DualSense common output block.
    pub fn fill_common(&self, common: &mut [u8; 47]) {
        common.fill(0);
        if self.triggers_owned {
            let trig = trigger_effect(
                FLAG0_RIGHT_TRIGGER | FLAG0_LEFT_TRIGGER,
                self.left_trigger[0],
                self.right_trigger[0],
                self.left_trigger[1..].try_into().unwrap_or(&[0; 10]),
                self.right_trigger[1..].try_into().unwrap_or(&[0; 10]),
            );
            *common = trig;
        }
        if let Some(audio) = self.usb_audio {
            common[0] |= FLAG0_SPEAKER_VOLUME | FLAG0_AUDIO_CONTROL;
            common[1] |= FLAG1_AUDIO_MUTE | FLAG1_AUDIO_CONTROL2;
            common[OFF_SPEAKER_VOLUME] = if audio.muted {
                0
            } else {
                audio.speaker_volume.min(SPEAKER_VOLUME_MAX)
            };
            // Keep bits 4..5 set to 0x30 (internal speaker) so TV/headset routing is untouched.
            common[OFF_AUDIO_CONTROL] = (audio.audio_control & 0xCF) | 0x30;
            // Mute microphone capture (bit 0x10) while keeping speaker active unless muted.
            common[OFF_AUDIO_MUTE] = 0x10 | if audio.muted { 0x40 } else { 0 };
            common[OFF_AUDIO_CONTROL2] = audio.preamp_gain;
        }
        if let Some(mic_led) = self.mic_led {
            common[1] |= FLAG1_MIC_LED;
            common[OFF_MIC_LED] = mic_led;
        }
        if let Some([r, g, b]) = self.lightbar {
            common[1] |= FLAG1_LIGHTBAR;
            common[OFF_LIGHTBAR_RED] = r;
            common[OFF_LIGHTBAR_RED + 1] = g;
            common[OFF_LIGHTBAR_RED + 2] = b;
        }
        if let Some(leds) = self.player_leds {
            common[1] |= FLAG1_PLAYER_LEDS;
            common[OFF_PLAYER_LEDS] = leds & 0x1F;
        }
    }

    /// Builds a 63-byte USB output report (`0x02`).
    pub fn usb_report(&self) -> [u8; USB_REPORT_BYTES] {
        let mut out = [0u8; USB_REPORT_BYTES];
        out[0] = 0x02;
        let mut common = [0u8; 47];
        self.fill_common(&mut common);
        out[USB_COMMON_OFFSET..USB_COMMON_OFFSET + 47].copy_from_slice(&common);
        out
    }

    /// Builds a 78-byte CRC-32 sealed Bluetooth output report (`0x31`).
    pub fn bt_report(&self, seq: u8) -> [u8; BT_REPORT_BYTES] {
        let mut out = [0u8; BT_REPORT_BYTES];
        out[0] = 0x31;
        out[1] = (seq & 0x0F) << 4;
        out[2] = BT_OUTPUT_TAG;
        let mut common = [0u8; 47];
        self.fill_common(&mut common);
        out[BT_COMMON_OFFSET..BT_COMMON_OFFSET + 47].copy_from_slice(&common);
        seal(&mut out);
        out
    }
}

/// Report 0x36 with `opus` as its speaker packet and `haptics`, if any, as its actuator frames,
/// using desktop's default audio config (`0x30`) and full speaker volume (`0x64`).
/// `report` counts reports (its low four bits are sent), `audio` counts audio packets.
pub fn report(
    report: u8,
    audio: u8,
    opus: &[u8; OPUS_BYTES],
    haptics: Option<&[u8; 64]>,
) -> [u8; REPORT_BYTES] {
    report_with_config(
        report,
        audio,
        BT_AUDIO_CONFIG_DESKTOP,
        SPEAKER_VOLUME_MAX,
        opus,
        haptics,
    )
}

/// Report 0x36 with explicit `audio_config` byte and hardware `speaker_volume` (`0x00..=0x64`).
pub fn report_with_config(
    report: u8,
    audio: u8,
    audio_config: u8,
    speaker_volume: u8,
    opus: &[u8; OPUS_BYTES],
    haptics: Option<&[u8; 64]>,
) -> [u8; REPORT_BYTES] {
    let mut out = [0u8; REPORT_BYTES];
    out[0] = 0x36;
    out[1] = (report & 15) << 4;
    // Audio configuration: speaker on, microphone capture off.
    out[2..5].copy_from_slice(&[0x91, 7, 0xFE]);
    out[5..10].fill(audio_config);
    out[10] = audio;
    // Output state: only the speaker volume and audio routing; triggers and lights stay with 0x31.
    out[11..15].copy_from_slice(&[0x90, 63, 0xA0, 0x80]);
    out[18] = speaker_volume.min(SPEAKER_VOLUME_MAX);
    out[20] = 0x30;
    out[50] = 0x02;
    let mut at = 76;
    if let Some(haptics) = haptics {
        out[at..at + 2].copy_from_slice(&[0x92, 64]);
        out[at + 2..at + 66].copy_from_slice(haptics);
        at += 66;
    }
    out[at..at + 2].copy_from_slice(&[0x93, OPUS_BYTES as u8]);
    out[at + 2..at + 2 + OPUS_BYTES].copy_from_slice(opus);
    seal(&mut out);
    out
}

/// Maps a requested DualSense speaker volume (`0..=0x64`) onto the Bluetooth hardware register
/// (`0x00`, or `0x3D..=0x64`) and a linear PCM gain (`0.0..=1.0`) for levels below `0x3D` where
/// DualSense Bluetooth firmware stops scaling the hardware register.
pub fn bt_speaker_volume_and_gain(volume: u8, muted: bool) -> (u8, f32) {
    if muted || volume == 0 {
        return (0, 0.0);
    }
    let clamped = volume.min(SPEAKER_VOLUME_MAX);
    if clamped >= SPEAKER_VOLUME_BT_MIN {
        (clamped, 1.0)
    } else {
        (
            SPEAKER_VOLUME_BT_MIN,
            f32::from(clamped) / f32::from(SPEAKER_VOLUME_BT_MIN),
        )
    }
}

/// Report 0x32 with two consecutive blocks of actuator frames behind a short audio control
/// (microphone off, the same buffer as report 0x36 asks for). `audio` counts blocks, so it goes
/// up by two. It carries no output state: speaker, lights and triggers stay as they are.
pub fn pair_report(report: u8, audio: u8, blocks: [&[u8; 64]; 2]) -> [u8; PAIR_BYTES] {
    let mut out = [0u8; PAIR_BYTES];
    out[0] = 0x32;
    out[1] = (report & 15) << 4;
    out[2..8].copy_from_slice(&[0x91, 4, 0x66, 0x30, 0x30, audio]);
    // Bit 0x40 says two blocks follow; the length stays that of one.
    out[8..10].copy_from_slice(&[0xD2, 64]);
    out[10..74].copy_from_slice(blocks[0]);
    out[74..138].copy_from_slice(blocks[1]);
    seal(&mut out);
    out
}

/// 512 stereo frames resampled onto the 480 one Opus packet holds at exact
/// continuous `16:15` phase (`512 / 480 = 16 / 15`), so consecutive 512-frame
/// blocks advance by exact `16/15` input frames across block boundaries without
/// an endpoint-pinned phase reset.
pub fn resample(frames: &[[i16; 2]; REPORT_FRAMES]) -> [i16; OPUS_FRAMES * 2] {
    #[inline(always)]
    fn interp(a: i16, b: i16, num: i32) -> i16 {
        let sum = i32::from(a) * (15 - num) + i32::from(b) * num;
        // Exact for every `sum` in `-491_520..=491_505` (15 * i16::MIN..=15 * i16::MAX):
        // shifting by `32768 * 15 + 7` turns signed round-half-away-from-zero division by 15 into
        // branchless unsigned 32-bit exact reciprocal division (`4369 * 15 == 65535`).
        let x = ((sum + 491_527) as u32).wrapping_mul(4369);
        let q = x.wrapping_add(x >> 16).wrapping_add(1) >> 16;
        (q as i32 - 32768) as i16
    }

    let mut out = [std::mem::MaybeUninit::<i16>::uninit(); OPUS_FRAMES * 2];
    // 512 = 32 * 16 input frames -> 480 = 32 * 15 output frames. Within each 16->15 block,
    // `k * 16 = k * 15 + k` for `k in 0..15`, so index is `k` and fractional weight is `k / 15`
    // with zero runtime division/remainder.
    for (src, dst) in frames
        .as_chunks::<16>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<30>().0.iter_mut())
    {
        dst[0].write(src[0][0]);
        dst[1].write(src[0][1]);
        for k in 1..15 {
            let weight = k as i32;
            dst[k * 2].write(interp(src[k][0], src[k + 1][0], weight));
            dst[k * 2 + 1].write(interp(src[k][1], src[k + 1][1], weight));
        }
    }
    // SAFETY: all 32 * 30 = 960 elements of `out` were written above.
    unsafe {
        std::mem::transmute::<[std::mem::MaybeUninit<i16>; OPUS_FRAMES * 2], [i16; OPUS_FRAMES * 2]>(
            out,
        )
    }
}

/// 512 actuator frames at 48 kHz as the 32 signed 8-bit stereo frames at 3 kHz a report
/// carries: each the mean of its 16.
pub fn decimate(frames: &[[i16; 2]; REPORT_FRAMES]) -> [u8; HAPTICS_FRAMES * 2] {
    let mut out = [0u8; HAPTICS_FRAMES * 2];
    let step = REPORT_FRAMES / HAPTICS_FRAMES;
    for (i, group) in frames.chunks_exact(step).enumerate() {
        for channel in 0..2 {
            let sum: i32 = group.iter().map(|frame| i32::from(frame[channel])).sum();
            out[i * 2 + channel] = ((sum / step as i32) >> 8) as i8 as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_and_seed_match_standard_vectors() {
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(0, &[0xA2]), 0xEADA_2D49);
        assert_eq!(BT_OUTPUT_SEED_CRC, 0xEADA_2D49);
    }

    #[test]
    fn format_mac_colon_normalizes_separators_and_rejects_junk() {
        assert_eq!(
            format_mac_colon("AA-BB-CC-DD-EE-FF").as_deref(),
            Some("aa:bb:cc:dd:ee:ff")
        );
        assert_eq!(
            format_mac_colon("aabbccddeeff").as_deref(),
            Some("aa:bb:cc:dd:ee:ff")
        );
        assert_eq!(format_mac_colon("11:22:33:44:55"), None);
        assert_eq!(format_mac_colon("zz:bb:cc:dd:ee:ff"), None);
    }

    #[test]
    fn usb_and_bt_output_reports_carry_triggers_and_lightbar_without_rumble_flags() {
        let mut state = OutputState::default();
        state.apply_triggers(0x0C, 0x02, 0x06, &[1; 10], &[2; 10]);
        state.lightbar = Some([0x10, 0x20, 0x30]);
        state.player_leds = Some(0x04);

        let usb = state.usb_report();
        assert_eq!(usb[0], 0x02);
        // Right + left trigger valid flags; compatible-vibration flags (0x01/0x02) stay 0.
        assert_eq!(usb[1], 0x0C);
        assert_eq!(usb[2], FLAG1_LIGHTBAR | FLAG1_PLAYER_LEDS);
        assert_eq!(usb[1 + OFF_RIGHT_TRIGGER], 0x06);
        assert_eq!(
            &usb[1 + OFF_RIGHT_TRIGGER + 1..1 + OFF_RIGHT_TRIGGER + 11],
            &[2; 10]
        );
        assert_eq!(usb[1 + OFF_LEFT_TRIGGER], 0x02);
        assert_eq!(
            &usb[1 + OFF_LEFT_TRIGGER + 1..1 + OFF_LEFT_TRIGGER + 11],
            &[1; 10]
        );
        assert_eq!(usb[1 + OFF_PLAYER_LEDS], 0x04);
        assert_eq!(
            &usb[1 + OFF_LIGHTBAR_RED..1 + OFF_LIGHTBAR_RED + 3],
            &[0x10, 0x20, 0x30]
        );

        let bt = state.bt_report(5);
        assert_eq!(&bt[..3], &[0x31, 0x50, 0x10]);
        assert_eq!(&bt[3..50], &usb[1..48]);
        let expected_crc = crc32(BT_OUTPUT_SEED_CRC, &bt[..74]);
        assert_eq!(
            u32::from_le_bytes(bt[74..78].try_into().unwrap()),
            expected_crc
        );

        state.release_triggers();
        let released = state.bt_report(6);
        assert_eq!(released[3] & 0x0C, 0x0C);
        assert_eq!(
            &released[3 + OFF_RIGHT_TRIGGER..3 + OFF_RIGHT_TRIGGER + 11],
            &[0; 11]
        );
        assert_eq!(
            &released[3 + OFF_LEFT_TRIGGER..3 + OFF_LEFT_TRIGGER + 11],
            &[0; 11]
        );
    }

    #[test]
    fn bt_speaker_volume_maps_full_range_without_dropping_low_levels() {
        assert_eq!(bt_speaker_volume_and_gain(0, false), (0, 0.0));
        assert_eq!(bt_speaker_volume_and_gain(0x64, true), (0, 0.0));
        assert_eq!(bt_speaker_volume_and_gain(0x64, false), (0x64, 1.0));
        assert_eq!(bt_speaker_volume_and_gain(0xFF, false), (0x64, 1.0));
        assert_eq!(bt_speaker_volume_and_gain(0x3D, false), (0x3D, 1.0));
        let (reg, gain) = bt_speaker_volume_and_gain(0x1E, false);
        assert_eq!(reg, SPEAKER_VOLUME_BT_MIN);
        assert!(gain > 0.45 && gain < 0.55, "gain={gain}");
    }
}
