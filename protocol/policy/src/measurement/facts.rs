//! Convert observations into measured launch evidence without filling gaps.
use super::{Codec, Encoder, Link, Mode};
use rubylight_native_api::measurement as api;

pub fn encoders(rows: Vec<api::Encoder>) -> Option<Vec<Encoder>> {
    if rows.len() > api::MODES {
        return None;
    }
    let mut result = Vec::new();
    for row in rows {
        let codec = match row.codec {
            api::Codec::H264 => Codec::H264,
            api::Codec::Hevc => Codec::Hevc,
            api::Codec::Av1 => Codec::Av1,
            api::Codec::Unknown => continue,
        };
        let mode = Mode {
            codec,
            width: row.width,
            height: row.height,
            fps: row.fps,
        };
        if !(1..=16384).contains(&mode.width)
            || !(1..=16384).contains(&mode.height)
            || !(1..=1000).contains(&mode.fps)
            || row.encode_p95_us == 0
            || row.max_kbps == 0
            || result.iter().any(|e: &Encoder| e.mode == mode)
        {
            return None;
        }
        result.push(Encoder {
            mode,
            encode_p95_us: row.encode_p95_us,
            max_kbps: row.max_kbps,
        });
    }
    Some(result)
}

/// Only combine observations from the same route and time window. A mean delay
/// variation, configured bitrate or requested MTU cannot replace a measured value.
#[derive(Default, Debug)]
pub struct Observations {
    pub usable_kbps: Option<u32>,
    pub burst_bytes: Option<u32>,
    pub jitter_p95_us: Option<u32>,
    pub loss_per_mille: Option<u16>,
    pub packet_bytes: Option<u16>,
    pub metered: Option<bool>,
}

impl Observations {
    pub fn link(self) -> Option<Link> {
        Some(Link {
            usable_kbps: self.usable_kbps.filter(|&v| v > 0)?,
            burst_bytes: self.burst_bytes.filter(|&v| v > 0)?,
            jitter_p95_us: self.jitter_p95_us?,
            loss_per_mille: self.loss_per_mille.filter(|&v| v <= 1000)?,
            packet_bytes: self.packet_bytes.filter(|&v| v >= 512)?,
            metered: self.metered?,
        })
    }

    pub fn bandwidth(&mut self, mbps: f64) {
        self.usable_kbps = (mbps.is_finite() && mbps > 0. && mbps <= u32::MAX as f64 / 1000.)
            .then_some((mbps * 1000.) as u32);
    }

    pub fn loss(&mut self, percent: f64) {
        self.loss_per_mille = (0.0..=100.)
            .contains(&percent)
            .then_some((percent * 10.).ceil() as u16);
    }

    pub fn stream(&mut self, stats: &crate::stats::Stats, large_kbps: Option<u32>) {
        if stats.recent_video {
            self.usable_kbps = large_kbps;
            if let Some(loss) = stats.loss_percent {
                self.loss(f64::from(loss));
            }
        }
    }

    pub fn packet_check(&mut self, status: crate::doctor_v2::packets::Status) {
        use crate::doctor_v2::packets::{SMALL, Status};
        if matches!(status, Status::Helped | Status::Saved) {
            self.packet_bytes = Some(SMALL as u16);
        }
    }
}

/// Delivered UDP payload, complete bursts and variation of successive burst
/// first-packet round trips. The probe header allowance matches the pace check.
pub fn short(
    received: &[usize; api::BURSTS],
    rtt_us: &[u32; api::BURSTS],
    elapsed_us: u64,
) -> Option<Link> {
    if elapsed_us == 0
        || elapsed_us > api::LIMIT_MS * 1000
        || received.iter().any(|&v| v == 0 || v > api::PACKETS)
    {
        return None;
    }
    let mut variation: Vec<_> = rtt_us.windows(2).map(|p| p[1].abs_diff(p[0])).collect();
    variation.sort_unstable();
    let packets = received.iter().sum::<usize>();
    let expected = api::BURSTS * api::PACKETS;
    let payload = api::BYTES - 48;
    let complete = received.iter().filter(|&&v| v == api::PACKETS).count();
    Observations {
        usable_kbps: u32::try_from((packets * payload) as u64 * 8000 / elapsed_us).ok(),
        burst_bytes: (complete * 100 >= 95 * api::BURSTS)
            .then_some((api::PACKETS * payload) as u32),
        jitter_p95_us: Some(variation[(95 * variation.len()).div_ceil(100) - 1]),
        loss_per_mille: Some(((expected - packets) * 1000).div_ceil(expected) as u16),
        packet_bytes: Some(payload as u16),
        metered: Some(false),
    }
    .link()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connection_test::{Speed, observations},
        http::ConnectionTestStats,
    };

    #[test]
    fn measurement_partial_sources_never_fill_missing_values() {
        let mut stats = ConnectionTestStats::default();
        stats.add(10.);
        stats.add(13.);
        stats.add_failure();
        let mut o = observations(
            &stats,
            Speed::Measured {
                mbps: 31.5,
                link_mbps: 1000,
            },
        );
        assert_eq!(o.usable_kbps, Some(31500));
        assert_eq!(o.loss_per_mille, Some(334));
        assert!(o.jitter_p95_us.is_none());
        o.packet_check(crate::doctor_v2::packets::Status::Helped);
        assert_eq!(o.packet_bytes, Some(1200));
        o.stream(
            &crate::stats::Stats {
                recent_video: true,
                loss_percent: Some(0.5),
                jitter_ms: Some(3.),
                ..Default::default()
            },
            Some(29000),
        );
        assert_eq!(o.loss_per_mille, Some(5));
        assert_eq!(o.usable_kbps, Some(29000));
        assert!(o.link().is_none());
    }

    #[test]
    fn measurement_delivered_bytes_loss_and_nearest_rank() {
        let mut received = [api::PACKETS; api::BURSTS];
        received[1] -= 1;
        let mut rtt = [1000; api::BURSTS];
        rtt[3] = 3200;
        let link = short(&received, &rtt, 300000).unwrap();
        assert_eq!(link.jitter_p95_us, 2200);
        assert_eq!(link.loss_per_mille, 1);
        assert_eq!(link.burst_bytes, 66816);
        assert_eq!(link.usable_kbps, 42725);
        assert!(short(&received, &rtt, 500001).is_none());
        received[3] -= 1;
        assert!(short(&received, &rtt, 300000).is_none());
    }

    #[test]
    fn measurement_unsupported_codec_and_damaged_values_are_absent() {
        let mut f: api::Facts = serde_json::from_str(include_str!(
            "../../../native-api/tests/fixtures/measurement.json"
        ))
        .unwrap();
        assert_eq!(
            encoders(f.encoders.clone()).unwrap()[0].mode.codec,
            Codec::Hevc
        );
        f.encoders[0].codec = api::Codec::Unknown;
        assert!(encoders(f.encoders.clone()).unwrap().is_empty());
        f.encoders[0].codec = api::Codec::Hevc;
        f.encoders[0].encode_p95_us = 0;
        assert!(encoders(f.encoders).is_none());
    }
}
