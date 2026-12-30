//! Local output comparisons need no host or network estimate.
use super::*;

impl Sample {
    pub(super) fn valid(&self) -> bool {
        self.frames >= 60
            && self.decode_us > 0
            && self.output_p95_us > 0
            && self.missed_per_mille <= 1000
    }
    pub(super) fn time(&self) -> u64 {
        u64::from(self.decode_us) + u64::from(self.spread_us) + u64::from(self.output_p95_us)
    }
}

pub(super) fn choose<'a>(
    q: &'a Request,
    paired: Option<(&'a [Sample], &'a [Sample])>,
) -> Option<Decision> {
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
    // A standalone request is a single cohort. Store supplies each cohort separately.
    let pair = |s: Stream| {
        let both = |samples: &'a [Sample]| {
            let get = |path| samples.iter().find(|x| x.path == path && x.valid());
            Some((get(base.path)?, get(s.path)?))
        };
        match paired {
            Some((streams, probes)) => both(streams).or_else(|| both(probes)),
            None => both(&r.device.samples),
        }
    };
    let encode = |s: Stream| {
        r.pc.as_ref()?
            .iter()
            .find(|e| e.mode == s.path.mode && e.encode_p95_us > 0 && e.max_kbps >= s.kbps)
            .map(|e| e.encode_p95_us)
    };
    q.candidates
        .iter()
        .filter_map(|&s| {
            let rows = changes(base, s);
            if rows.is_empty()
                || rows
                    .iter()
                    .any(|row| q.fixed.contains(row) || !matches!(row, Row::Output | Row::Codec))
            {
                return None;
            }
            let (old, new) = pair(s)?;
            let before = old.time();
            let limit = (before * 3 / 4).min(before.saturating_sub(2000));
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
