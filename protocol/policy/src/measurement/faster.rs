//! Local output comparisons need no host or network estimate.
use super::*;

impl Sample {
    pub(super) fn valid(&self) -> bool {
        self.frames >= 60
            && self.decode_us > 0
            && self.output_p95_us > 0
            && self.missed_per_mille <= 1000
    }
    fn time(&self) -> u64 {
        u64::from(self.decode_us) + u64::from(self.spread_us) + u64::from(self.output_p95_us)
    }
}

pub(super) fn choose(q: &Request) -> Option<Decision> {
    let r = &q.record;
    let base = q.baseline;
    let m = base.path.mode;
    if !(1..=1000).contains(&m.fps)
        || m.fps * 999 > r.device.refresh_millihz
        || m.codec == Codec::Auto
        || m.width == 0
        || m.height == 0
    {
        return None;
    }
    let sample = |s: Stream| {
        r.device
            .samples
            .iter()
            .find(|x| x.path == s.path && x.valid())
    };
    let encode = |s: Stream| {
        r.pc.as_ref()?
            .iter()
            .find(|e| e.mode == s.path.mode && e.encode_p95_us > 0 && e.max_kbps >= s.kbps)
            .map(|e| e.encode_p95_us)
    };
    let old = sample(base)?;
    let before = old.time();
    let limit = (before * 3 / 4).min(before.saturating_sub(2000));
    q.candidates
        .iter()
        .filter_map(|&s| {
            let rows = changes(base, s);
            if rows.is_empty()
                || rows.iter().any(|row| {
                    q.fixed.contains(row) || !matches!(row, Row::Output | Row::Pacing | Row::Codec)
                })
            {
                return None;
            }
            let new = sample(s)?;
            let after = new.time();
            if after > limit
                || new.missed_per_mille > old.missed_per_mille
                || new.spread_us > old.spread_us
            {
                return None;
            }
            if rows.contains(&Row::Codec)
                && (!matches!(
                    (m.codec, s.path.mode.codec),
                    (Codec::Hevc, Codec::Av1) | (Codec::Av1, Codec::Hevc)
                ) || !fresh(q.now, r.pc_at, 86400)
                    || encode(s)? > encode(base)?)
            {
                return None;
            }
            Some((
                (new.missed_per_mille, after, rows.len()),
                Decision {
                    confidence: Confidence::High,
                    stream: Some(s),
                    rows,
                    reason: Some(Reason::Faster),
                    before,
                    after,
                    limit,
                },
            ))
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, d)| d)
}
