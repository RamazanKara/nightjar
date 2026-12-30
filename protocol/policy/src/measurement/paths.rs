//! Legal paths in probe order. A cap is a limit, never proof of a measured mode.
use super::*;

impl Caps {
    pub(super) fn legal(&self, p: Path) -> bool {
        let m = p.mode;
        m.codec != Codec::Auto
            && (1..=16384).contains(&m.width)
            && (1..=16384).contains(&m.height)
            && (1..=1000).contains(&m.fps)
            && m.fps * 999 <= self.refresh_millihz
            && self.outputs.contains(&p.output)
            && self.pacings.contains(&p.pacing)
            && self.codecs.iter().any(|c| {
                c.codec == m.codec
                    && m.width <= c.max_width
                    && m.height <= c.max_height
                    && m.fps <= c.max_fps
            })
    }

    pub(super) fn paths(&self, b: Stream, fixed: &[Row]) -> Vec<Path> {
        let mut paths = vec![];
        if !self.legal(b.path) {
            return paths;
        }
        let m = b.path.mode;
        let mut modes = vec![m];
        if m.fps > 60 {
            modes.push(Mode { fps: 60, ..m });
        }
        for h in [1080, 720] {
            if h < m.height {
                let w = m.width * h / m.height;
                if w * m.height == m.width * h && w.is_multiple_of(2) {
                    modes.push(Mode {
                        width: w,
                        height: h,
                        fps: m.fps.min(60),
                        ..m
                    });
                }
            }
        }
        for mode in modes {
            for codec in [m.codec, Codec::Hevc, Codec::Av1] {
                for output in [
                    b.path.output,
                    Output::Direct,
                    Output::Vulkan,
                    Output::Native,
                    Output::OpenGl,
                ] {
                    for pacing in [
                        b.path.pacing,
                        Pacing::Balanced,
                        Pacing::Latency,
                        Pacing::Smoothest,
                    ] {
                        let p = Path {
                            mode: Mode { codec, ..mode },
                            output,
                            pacing,
                        };
                        if self.legal(p)
                            && !paths.contains(&p)
                            && !changes(b, Stream { path: p, ..b })
                                .iter()
                                .any(|row| fixed.contains(row))
                        {
                            paths.push(p);
                        }
                    }
                }
            }
        }
        paths.sort_by_key(|&path| {
            let rows = changes(b, Stream { path, ..b });
            (
                rows.contains(&Row::Size) || rows.contains(&Row::Fps),
                rows.len(),
                rows.contains(&Row::Pacing),
                rows.contains(&Row::Codec),
            )
        });
        paths
    }
}

pub(super) fn candidates(b: Stream, samples: &[Sample], link: Option<&Link>) -> Vec<Stream> {
    let mut list = vec![];
    for sample in samples {
        let path = sample.path;
        let m = path.mode;
        let original = Stream { path, ..b };
        list.push(original);
        if let Some(l) = link {
            let cap = u64::from(l.usable_kbps) * 8 / 10 * 100 / (100 + u64::from(b.fec_percent));
            let usual = crate::bitrate::default_kbps(m.width, m.height, m.fps);
            let kbps = u64::from(b.kbps.min(usual)).min(cap) as u32;
            if kbps < b.kbps {
                list.push(Stream { kbps, ..original });
            }
        }
    }
    list
}
