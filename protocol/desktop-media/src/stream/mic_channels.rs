//! Input-channel classification, loopback exclusion, and mono extraction for multi-input
//! microphones (used on macOS via CoreAudio channel metadata).

/// Raw metadata reported by the OS for one input channel (1-based `index`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawChannel {
    pub index: u32,
    pub name: String,
    pub label: u32,
}

/// Classified input channel ready for selection and automatic-mix filtering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputChannel {
    pub index: u32,
    pub name: String,
    pub label: u32,
    pub is_loopback: bool,
}

/// CoreAudio `AudioChannelLabel` values used when an input has no custom element name.
pub const LABEL_LEFT: u32 = 1;
pub const LABEL_RIGHT: u32 = 2;
pub const LABEL_CENTER: u32 = 3;
pub const LABEL_MONO: u32 = 42;

/// How captured interleaved frames are reduced to the mono microphone stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelPlan {
    /// Extract one 0-based channel directly without mixing any other input.
    Single(usize),
    /// Average these 0-based non-loopback channels together.
    Mix(Vec<usize>),
    /// Every input is labelled as loopback and none was explicitly chosen; emit silence so game
    /// audio is never mixed in by itself.
    NoSafeInput,
}

/// Outcome of resolving the saved `mic_input_channel` setting (`0` = automatic, `1..` = 1-based).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPlan {
    pub plan: ChannelPlan,
    /// Set when the requested channel does not exist on the active device and automatic selection
    /// was used instead.
    pub fell_back_from: Option<u32>,
    /// True when the user explicitly selected a channel labelled as loopback.
    pub explicit_loopback: bool,
}

/// Returns whether a device or channel name clearly identifies a loopback or game-audio return.
pub fn is_loopback_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    const PHRASES: &[&str] = &[
        "loopback",
        "loop-back",
        "loop back",
        "monitor of ",
        "monitor l",
        "monitor r",
        "monitor 1",
        "monitor 2",
        "monitor left",
        "monitor right",
        "monitor out",
        "system audio",
        "desktop audio",
        "game audio",
        "game sound",
        "output loopback",
        "blackhole",
        "soundflower",
        "vb-cable",
        "virtual cable",
    ];
    if PHRASES.iter().any(|mark| lower.contains(mark)) {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word == "monitor")
}

/// Classifies raw input channels using both channel names and the parent device name.
pub fn classify_channels(device_name: &str, raw: Vec<RawChannel>) -> Vec<InputChannel> {
    let device_loopback = is_loopback_name(device_name);
    raw.into_iter()
        .map(|ch| {
            let name = ch.name.trim().to_owned();
            let is_loopback = device_loopback || is_loopback_name(&name);
            InputChannel {
                index: ch.index,
                name,
                label: ch.label,
                is_loopback,
            }
        })
        .collect()
}

/// Resolves which channel(s) to send for `requested` (`0` = automatic, `1..` = 1-based input).
/// Automatic mode never mixes in a channel marked as loopback.
pub fn resolve_plan(requested: u32, channels: &[InputChannel]) -> ResolvedPlan {
    if channels.is_empty() {
        return ResolvedPlan {
            plan: ChannelPlan::Single(0),
            fell_back_from: (requested > 0).then_some(requested),
            explicit_loopback: false,
        };
    }
    if requested > 0 {
        let idx = requested as usize - 1;
        if let Some(ch) = channels.get(idx) {
            return ResolvedPlan {
                plan: ChannelPlan::Single(idx),
                fell_back_from: None,
                explicit_loopback: ch.is_loopback,
            };
        }
        let auto = resolve_automatic(channels);
        return ResolvedPlan {
            plan: auto,
            fell_back_from: Some(requested),
            explicit_loopback: false,
        };
    }
    ResolvedPlan {
        plan: resolve_automatic(channels),
        fell_back_from: None,
        explicit_loopback: false,
    }
}

fn resolve_automatic(channels: &[InputChannel]) -> ChannelPlan {
    let safe: Vec<usize> = channels
        .iter()
        .enumerate()
        .filter_map(|(i, ch)| (!ch.is_loopback).then_some(i))
        .collect();
    match safe.as_slice() {
        [] => ChannelPlan::NoSafeInput,
        [only] => ChannelPlan::Single(*only),
        _ => ChannelPlan::Mix(safe),
    }
}

/// Extracts mono samples from `interleaved` audio with `channel_count` channels per frame into
/// `out`. Returns the number of mono frames written.
pub fn extract_mono(
    interleaved: &[f32],
    channel_count: usize,
    plan: &ChannelPlan,
    out: &mut [f32],
) -> usize {
    if channel_count == 0 || out.is_empty() {
        return 0;
    }
    let frames = (interleaved.len() / channel_count).min(out.len());
    match plan {
        ChannelPlan::NoSafeInput => {
            out[..frames].fill(0.0);
        }
        ChannelPlan::Single(idx) => {
            if *idx >= channel_count {
                out[..frames].fill(0.0);
            } else {
                for (dst, frame) in out[..frames]
                    .iter_mut()
                    .zip(interleaved.chunks_exact(channel_count))
                {
                    *dst = frame[*idx];
                }
            }
        }
        ChannelPlan::Mix(indices) => {
            let valid_count = indices.iter().filter(|&&i| i < channel_count).count();
            if valid_count == 0 {
                out[..frames].fill(0.0);
            } else {
                let scale = 1.0 / valid_count as f32;
                for (dst, frame) in out[..frames]
                    .iter_mut()
                    .zip(interleaved.chunks_exact(channel_count))
                {
                    let sum: f32 = indices
                        .iter()
                        .copied()
                        .filter_map(|i| frame.get(i).copied())
                        .sum();
                    *dst = sum * scale;
                }
            }
        }
    }
    frames
}

/// Returns the localization key suffix for a nameless input channel's CoreAudio label.
pub fn nameless_label_key(label: u32) -> &'static str {
    match label {
        LABEL_LEFT => "Input {} (left)",
        LABEL_RIGHT => "Input {} (right)",
        LABEL_CENTER => "Input {} (center)",
        LABEL_MONO => "Input {} (mono)",
        _ => "Input {}",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(index: u32, name: &str, label: u32) -> RawChannel {
        RawChannel {
            index,
            name: name.to_owned(),
            label,
        }
    }

    #[test]
    fn detects_loopback_names_without_false_positives() {
        for loopback in [
            "Loopback L",
            "Loopback R",
            "Game Audio Loopback",
            "loop-back 1",
            "Loop Back",
            "Monitor of Built-in Audio",
            "Monitor Out",
            "Monitor",
            "System Audio",
            "Desktop Audio",
            "BlackHole 2ch",
            "Soundflower (2ch)",
            "VB-Cable Output",
        ] {
            assert!(is_loopback_name(loopback), "expected loopback: {loopback}");
        }
        for mic in [
            "Mic 1",
            "Line In 2",
            "Headset Microphone",
            "Vocal",
            "Guitar",
            "USB Audio Codec",
            "Built-in Microphone",
            "",
        ] {
            assert!(!is_loopback_name(mic), "unexpected loopback: {mic}");
        }
    }

    #[test]
    fn automatic_mode_excludes_loopback_channels_and_never_mixes_all_loopback() {
        let iface = classify_channels(
            "USB Interface",
            vec![
                raw(1, "Mic 1", LABEL_LEFT),
                raw(2, "Mic 2", LABEL_RIGHT),
                raw(3, "Loopback L", 0),
                raw(4, "Loopback R", 0),
            ],
        );
        let resolved = resolve_plan(0, &iface);
        assert_eq!(resolved.plan, ChannelPlan::Mix(vec![0, 1]));
        assert_eq!(resolved.fell_back_from, None);
        assert!(!resolved.explicit_loopback);

        // Device with one mic and one loopback selects only the mic.
        let half = classify_channels(
            "Capture Box",
            vec![raw(1, "Voice", LABEL_MONO), raw(2, "Game Audio", 0)],
        );
        assert_eq!(resolve_plan(0, &half).plan, ChannelPlan::Single(0));

        // Loopback-only device yields silence instead of mixing game audio in automatically.
        let loopback_dev = classify_channels(
            "BlackHole 2ch",
            vec![raw(1, "", LABEL_LEFT), raw(2, "", LABEL_RIGHT)],
        );
        assert!(loopback_dev.iter().all(|c| c.is_loopback));
        assert_eq!(
            resolve_plan(0, &loopback_dev).plan,
            ChannelPlan::NoSafeInput
        );
    }

    #[test]
    fn explicit_channel_picks_exact_input_and_handles_device_change() {
        let iface = classify_channels(
            "USB Interface",
            vec![
                raw(1, "Mic 1", LABEL_LEFT),
                raw(2, "Mic 2", LABEL_RIGHT),
                raw(3, "Loopback", 0),
            ],
        );
        // Selecting Input 2 returns channel index 1 directly (no mixing from Input 1 or Loopback).
        let picked = resolve_plan(2, &iface);
        assert_eq!(picked.plan, ChannelPlan::Single(1));
        assert!(!picked.explicit_loopback);
        assert_eq!(picked.fell_back_from, None);

        // Explicit loopback choice is honoured and flagged for warning.
        let explicit_lb = resolve_plan(3, &iface);
        assert_eq!(explicit_lb.plan, ChannelPlan::Single(2));
        assert!(explicit_lb.explicit_loopback);

        // Switching to a 1-channel mic falls back safely without panicking.
        let laptop_mic = classify_channels("Built-in Mic", vec![raw(1, "", LABEL_MONO)]);
        let fallback = resolve_plan(3, &laptop_mic);
        assert_eq!(fallback.plan, ChannelPlan::Single(0));
        assert_eq!(fallback.fell_back_from, Some(3));
        assert!(!fallback.explicit_loopback);

        // Empty channel list (device vanished) falls back cleanly.
        let empty = resolve_plan(2, &[]);
        assert_eq!(empty.plan, ChannelPlan::Single(0));
        assert_eq!(empty.fell_back_from, Some(2));
    }

    #[test]
    fn extract_mono_isolates_selected_input_and_excludes_loopback() {
        // Two frames of 4-channel interleaved audio: [mic1, mic2, game_l, game_r]
        let interleaved = [
            0.25, 0.75, 1.0, -1.0, // frame 0
            0.50, -0.50, 0.9, -0.9, // frame 1
            0.10, // truncated tail ignored
        ];
        let mut out = [99.0f32; 4];

        // Input 2 only (no bleed from Input 1 or game loopback).
        let n = extract_mono(&interleaved, 4, &ChannelPlan::Single(1), &mut out);
        assert_eq!(n, 2);
        assert_eq!(&out[..n], &[0.75, -0.50]);

        // Automatic safe mix of Input 1 + Input 2 (game loopback excluded).
        let n = extract_mono(&interleaved, 4, &ChannelPlan::Mix(vec![0, 1]), &mut out);
        assert_eq!(n, 2);
        assert_eq!(&out[..n], &[0.50, 0.0]);

        // All-loopback emits silence.
        let n = extract_mono(&interleaved, 4, &ChannelPlan::NoSafeInput, &mut out);
        assert_eq!(n, 2);
        assert_eq!(&out[..n], &[0.0, 0.0]);

        // Bounds safety: zero channels and out-of-range index never panic.
        assert_eq!(extract_mono(&interleaved, 0, &ChannelPlan::Single(0), &mut out), 0);
        let n = extract_mono(&interleaved, 4, &ChannelPlan::Single(9), &mut out);
        assert_eq!(n, 2);
        assert_eq!(&out[..n], &[0.0, 0.0]);
    }

    #[test]
    fn nameless_label_keys_cover_known_positions_and_fallback() {
        assert_eq!(nameless_label_key(LABEL_LEFT), "Input {} (left)");
        assert_eq!(nameless_label_key(LABEL_RIGHT), "Input {} (right)");
        assert_eq!(nameless_label_key(LABEL_CENTER), "Input {} (center)");
        assert_eq!(nameless_label_key(LABEL_MONO), "Input {} (mono)");
        assert_eq!(nameless_label_key(0), "Input {}");
        assert_eq!(nameless_label_key(1 << 16), "Input {}");
    }
}
