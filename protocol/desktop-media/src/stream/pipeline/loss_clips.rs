//! Closed GOPs for hardware checks. Frame numbers here start at zero.
use crate::media::Codec;

pub(super) const H264_X264: &[u8] =
    include_bytes!("../../../tests/fixtures/evidence/h264-x264.mp4");
pub(super) const HEVC_X265: &[u8] =
    include_bytes!("../../../tests/fixtures/evidence/hevc-x265.mp4");
pub(super) const H264_AMF: &[u8] = include_bytes!("../../../tests/fixtures/evidence/h264-amf.mp4");
pub(super) const H264_SLICES: &[u8] =
    include_bytes!("../../../tests/fixtures/evidence/h264-slices.mp4");
pub(super) const HEVC_AMF: &[u8] = include_bytes!("../../../tests/fixtures/evidence/hevc-amf.mp4");

pub(super) fn clips() -> [(&'static str, Codec, &'static [u8]); 5] {
    [
        ("h264-x264", Codec::H264, H264_X264),
        ("hevc-x265", Codec::Hevc, HEVC_X265),
        ("h264-slices", Codec::H264, H264_SLICES),
        ("h264-amf", Codec::H264, H264_AMF),
        ("hevc-amf", Codec::Hevc, HEVC_AMF),
    ]
}

/// Simulate the receiver withholding a broken GOP up to the next surviving IDR.
pub(super) fn patterns() -> impl Iterator<Item = (&'static str, Vec<usize>)> {
    [
        ("clean", 0..0, None),
        ("one P", 5..6, None),
        ("five", 3..8, None),
        ("thirty", 3..33, None),
        ("two bursts 100 ms apart", 3..6, Some(9..12)),
        ("before IDR", 19..20, None),
        ("lost IDR", 20..21, None),
        ("lost first", 0..1, None),
        ("lost recovery", 5..6, Some(20..21)),
    ]
    .into_iter()
    .map(|(name, gap, second)| {
        let mut waiting = false;
        let kept = (0..60)
            .filter(|index| {
                if gap.contains(index) || second.as_ref().is_some_and(|other| other.contains(index))
                {
                    waiting = true;
                } else if index % 20 == 0 {
                    waiting = false;
                }
                !waiting
            })
            .collect();
        (name, kept)
    })
}

/// Host AMF's unmodified decode order and the actual rewritten stream after two repairs.
pub(super) fn host_pairs() -> [(Codec, &'static [u8], &'static [u8]); 2] {
    [
        (
            Codec::H264,
            include_bytes!("../../../tests/fixtures/evidence/h264-host-full.mp4"),
            include_bytes!("../../../tests/fixtures/evidence/h264-host-wire.mp4"),
        ),
        (
            Codec::Hevc,
            include_bytes!("../../../tests/fixtures/evidence/hevc-host-full.mp4"),
            include_bytes!("../../../tests/fixtures/evidence/hevc-host-wire.mp4"),
        ),
    ]
}

pub(super) fn survivors() -> impl Iterator<Item = usize> {
    (0..64).filter(|index| !matches!(index, 5..=8 | 17..=20))
}
