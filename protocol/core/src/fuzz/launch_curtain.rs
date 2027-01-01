//! Property tests for the Launch Curtain state (0x5548).

use super::*;
use crate::launch_curtain::{
    CurtainState, Download, DownloadState, MAX_LAUNCHER_BYTES, MAX_REASON_BYTES, MAX_TITLE_BYTES,
    Phase, PromptKind,
};

fn text(max: usize) -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        "[a-z]{1,12}",
        ".{0,40}",
        Just("ä".repeat(max / 2)),
    ]
    .prop_map(move |text: String| crate::launch_curtain::clip(&text, max).into())
}

fn seeds() -> impl Strategy<Value = Vec<u8>> {
    (
        (any::<u8>(), any::<u8>(), any::<u8>()),
        (any::<u32>(), any::<u32>()),
        proptest::option::of((
            prop_oneof![
                Just(DownloadState::Updating),
                Just(DownloadState::Waiting),
                Just(DownloadState::Paused)
            ],
            prop_oneof![
                Just((0, 0)),
                Just((u64::MAX, u64::MAX)),
                (any::<u64>(), any::<u64>())
            ],
        )),
        (
            text(MAX_LAUNCHER_BYTES),
            text(MAX_TITLE_BYTES),
            text(MAX_REASON_BYTES),
        ),
    )
        .prop_map(
            |(
                (phase, flags, prompt),
                (sequence, elapsed_ms),
                progress,
                (launcher, title, reason),
            )| {
                CurtainState {
                    phase: Phase::from_u8(phase),
                    flags,
                    prompt: PromptKind::from_u8(prompt),
                    sequence,
                    elapsed_ms,
                    launcher,
                    title,
                    reason: if progress.is_some() {
                        String::new()
                    } else {
                        reason
                    },
                    download: progress.map(|(state, (a, b))| Download {
                        state,
                        done: a.min(b),
                        total: a.max(b),
                    }),
                }
                .encode()
                .unwrap()
            },
        )
}

round_trip!(launch_curtain, seeds(), |b| CurtainState::decode(b), |v| v
    .encode());
