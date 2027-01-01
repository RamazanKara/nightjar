//! Rubylight's version text and the video packet size a host offers.

/// `MaxVideoPacket` and `a=x-rl-max-packet-size`: the largest video packet offered, rounded down
/// to a multiple of 16 and capped at [`rubylight_protocol::video_packet::MAX_VIDEO_PACKET`], or 0
/// when it is no more than stock Moonlight's 1400 bytes.
pub(crate) fn video_packet_offer(value: &str) -> u16 {
    rubylight_protocol::video_packet::parse_offer(value)
}

/// "2.2.21", "2.0.0-rc.19" or "3.0.0-beta.1" as [major, minor, patch, pre-release], a release
/// after its pre-releases, which rank alpha, beta, rc (the stage in the millions of the last part).
pub fn parse_rubylight_version(version: &str) -> Option<[u32; 4]> {
    let mut rest = version;
    let number = |rest: &mut &str| -> Option<u32> {
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 || (len > 1 && rest.starts_with('0')) {
            return None;
        }
        let value: u32 = rest[..len].parse().ok().filter(|&v| v <= 100_000)?;
        *rest = &rest[len..];
        Some(value)
    };
    let mut parts = [0, 0, 0, u32::MAX];
    for (i, part) in parts.iter_mut().take(3).enumerate() {
        *part = number(&mut rest)?;
        if i < 2 {
            rest = rest.strip_prefix('.')?;
        }
    }
    // The 3.0 hosts report "3.0.0-beta.N". The number stops at 100000, below one stage.
    const STAGE: u32 = 1_000_000;
    if let Some((stage, after)) =
        ["-alpha.", "-beta.", "-rc."]
            .iter()
            .enumerate()
            .find_map(|(stage, tag)| {
                rest.strip_prefix(tag)
                    .map(|after| (stage as u32 + 1, after))
            })
    {
        rest = after;
        parts[3] = stage * STAGE + number(&mut rest).filter(|&pre| pre > 0)?;
    }
    if let Some(build) = rest.strip_prefix('+') {
        let len = build
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'-')
            .count();
        if len == 0 {
            return None;
        }
        rest = &build[len..];
    }
    rest.is_empty().then_some(parts)
}
