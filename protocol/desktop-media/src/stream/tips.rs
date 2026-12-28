//! What a stream leaves for the stream tips (`nightjar_policy::advice`): the Stream Doctor's tick
//! once a second, with the usual time from a picture's arrival to the screen and the speed of its
//! large pictures. Nothing is written here and nothing shows during the stream; the app adds the
//! finished record to its book.

use nightjar_core::video::VideoStats;
use nightjar_policy::advice::{Extra, LargePictures, Meter};
use rubylight_native_api::advice::{Codec, Pacing, Record, Setup, ShownAt};

use super::*;
use crate::config::FramePacing;

/// Pictures of one second that are kept to find the usual one: more than any stream has.
const MAX_PICTURES: usize = 1_000;

/// See the [module](self).
#[derive(Default)]
pub struct Tips {
    meter: Meter,
    large: LargePictures,
    /// This second's pictures, in microseconds: arrival to decoded, and decoded to shown.
    decoded: Vec<u32>,
    shown: Vec<u32>,
    /// The compositor says when a picture is on the glass; else `shown` ends at the present call.
    to_glass: bool,
    /// The bitrate the stream started with: what was set, while an automatic moves it.
    start_kbps: u32,
    /// A temporary bitrate or a cap hid the saved choice. Known from the first tick on.
    temporary: Option<bool>,
    /// The message after this stream names the router already: one hint for one cause.
    pub(super) router_told: bool,
}

/// The middle one, leaving `values` empty for the next second.
fn take_middle(values: &mut Vec<u32>) -> Option<u32> {
    let half = values.len() / 2;
    let middle = (!values.is_empty()).then(|| *values.select_nth_unstable(half).1);
    values.clear();
    middle
}

fn push(values: &mut Vec<u32>, from_us: u64, to_us: u64) {
    if from_us != 0 && to_us >= from_us && values.len() < MAX_PICTURES {
        values.push(u32::try_from(to_us - from_us).unwrap_or(u32::MAX));
    }
}

impl Tips {
    /// A picture that arrived whole at `arrived_us` and came out of the decoder at `ready_us` was
    /// presented at `presented_us`, or `None` when the glass time comes later ([`Self::on_glass`]).
    pub fn picture(&mut self, arrived_us: u64, ready_us: u64, presented_us: Option<u64>) {
        push(&mut self.decoded, arrived_us, ready_us);
        self.to_glass = presented_us.is_none();
        if let Some(presented_us) = presented_us {
            push(&mut self.shown, ready_us, presented_us);
        }
    }

    pub fn on_glass(&mut self, ready_us: u64, glass_us: u64) {
        push(&mut self.shown, ready_us, glass_us);
    }

    /// The second's usual time from arrival to the screen, and where it ends.
    fn take_shown(&mut self) -> (Option<f32>, ShownAt) {
        let decoded = take_middle(&mut self.decoded);
        let shown = take_middle(&mut self.shown);
        let at = if self.to_glass {
            ShownAt::Screen
        } else {
            ShownAt::HandOff
        };
        let ms = decoded
            .zip(shown)
            .map(|(decoded, shown)| (f64::from(decoded) + f64::from(shown)) as f32 / 1_000.0);
        (ms, at)
    }

    fn tick(&mut self, stats: &Stats, video: &VideoStats, setup: Setup) {
        let (shown_ms, shown_at) = self.take_shown();
        let extra = Extra {
            shown_ms,
            shown_at,
            large_kbps: self
                .large
                .tick(video.large_frame_bytes, video.large_frame_us),
            // A system that does not tell its heat never says hot, and only that makes a tip.
            thermal: true,
            router_scan_ms: stats.channel_scan.map(|beat| beat.returns_ms),
        };
        self.meter.tick(stats, &extra, setup);
    }

    fn finish(self) -> Option<Record> {
        let mut record = self.meter.finish()?;
        record.own_settings |= self.temporary == Some(true);
        if self.router_told {
            record.router_scan_ms = None;
        }
        Some(record)
    }
}

fn codec(format: u32) -> Codec {
    if format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
        Codec::Pyrowave
    } else if format & VIDEO_FORMAT_MASK_AV1 != 0 {
        Codec::Av1
    } else if format & VIDEO_FORMAT_MASK_H265 != 0 {
        Codec::Hevc
    } else {
        Codec::H264
    }
}

/// The pacing setting as the tips know it; variable refresh leaves no pacing to choose.
pub fn pacing(setting: FramePacing, vrr: bool) -> Pacing {
    match setting {
        _ if vrr => Pacing::Other,
        // Whoever picks it has decided about delay already.
        FramePacing::Ultra => Pacing::Other,
        FramePacing::Latency => Pacing::Latency,
        FramePacing::Balanced => Pacing::Balanced,
        FramePacing::CapFps => Pacing::Capped,
        FramePacing::Smoothness => Pacing::Smoothest,
    }
}

impl LaunchPlan {
    /// The fixed bitrate that could actually run, or zero when the launch chose one automatically.
    pub fn trial_bitrate_kbps(&self) -> u32 {
        let rate = capped_bitrate(self.settings.bitrate_kbps, self.bitrate_limit_kbps)
            .min(nightjar_policy::bitrate::MAX_BITRATE_KBPS);
        self.resume_bitrate_kbps.map_or(rate, |cut| rate.min(cut))
    }
}

impl Streaming {
    /// What the stream runs with now.
    fn tips_setup(&mut self) -> Setup {
        let current = self.facts.bitrate_kbps.max(0) as u32;
        if self.tips.start_kbps == 0 || !self.automatic_bitrate() {
            self.tips.start_kbps = current;
        }
        Setup {
            codec: codec(self.facts.format),
            width: self.facts.width.max(0) as u32,
            height: self.facts.height.max(0) as u32,
            fps: self.facts.fps.max(0) as u32,
            hdr: present::hdr_negotiated(self.settings.hdr, self.facts.format),
            bitrate_kbps: self.tips.start_kbps,
            pacing: pacing(self.settings.frame_pacing, self.plan.vrr),
        }
    }

    /// The Stream Doctor's tick, once a second.
    pub(super) fn tips_tick(&mut self, stats: &Stats, video: &VideoStats) {
        if !self.settings.stream_tips || self.facts.role != AppRole::Stream {
            return;
        }
        let setup = self.tips_setup();
        let requested = self.settings.bitrate_kbps;
        self.tips.temporary.get_or_insert(
            self.plan
                .bitrate_before_manual
                .is_some_and(|kbps| kbps != requested)
                || (requested != 0 && setup.bitrate_kbps != requested),
        );
        self.tips.tick(stats, video, setup);
    }

    /// The stream's numbers as it ends, with the name of the decoder that ran. `None` for a stream
    /// too short to tell anything, or with the tips off.
    pub fn take_tips_record(&mut self) -> Option<(Record, String)> {
        let record = std::mem::take(&mut self.tips).finish()?;
        let decoder = lock(&self.shared.decoder).name.clone();
        Some((record, decoder))
    }
}

#[cfg(test)]
mod tests {
    use nightjar_policy::channel_scan::Beat;

    use super::*;

    #[test]
    fn the_time_to_the_screen_is_the_usual_pictures() {
        let mut tips = Tips::default();
        for (n, late) in [0, 0, 30_000, 0, 0].into_iter().enumerate() {
            let arrived = 1_000_000 + n as u64 * 16_667;
            tips.picture(arrived, arrived + 5_000, Some(arrived + 9_000 + late));
        }
        assert_eq!(tips.take_shown(), (Some(9.0), ShownAt::HandOff));
        assert_eq!(tips.take_shown().0, None, "a second without pictures");
    }

    #[test]
    fn the_glass_time_counts_where_the_compositor_gives_it() {
        let mut tips = Tips::default();
        for n in 1..4u64 {
            let arrived = n * 16_667;
            tips.picture(arrived, arrived + 5_000, None);
            tips.on_glass(arrived + 5_000, arrived + 17_000);
        }
        assert_eq!(tips.take_shown(), (Some(17.0), ShownAt::Screen));
        // A picture decoded but not shown yet says nothing.
        tips.picture(90_000, 95_000, None);
        assert_eq!(tips.take_shown(), (None, ShownAt::Screen));
    }

    /// The Stream Doctor's finding reaches the tips, unless the message after the stream said it.
    #[test]
    fn a_router_is_named_by_the_message_or_by_the_tip_never_by_both() {
        let seen = |router_told: bool| {
            let mut tips = Tips {
                router_told,
                ..Tips::default()
            };
            for second in 1..=400u64 {
                let stats = Stats {
                    now_ms: second * 1_000,
                    recent_video: true,
                    fps: 60,
                    loss_percent: Some(0.0),
                    received_fps: Some(60.0),
                    shown_fps: Some(60.0),
                    channel_scan: Some(Beat {
                        apart_ms: 225,
                        returns_ms: 5_013,
                        pause_ms: 28,
                    }),
                    ..Stats::default()
                };
                let setup = Setup {
                    codec: Codec::Hevc,
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    hdr: false,
                    bitrate_kbps: 20_000,
                    pacing: Pacing::Balanced,
                };
                tips.tick(&stats, &VideoStats::default(), setup);
            }
            tips.finish().unwrap().router_scan_ms
        };
        assert_eq!(seen(false), Some(5_013));
        assert_eq!(seen(true), None);
    }

    #[test]
    fn each_format_and_pacing_has_its_name() {
        assert_eq!(codec(VIDEO_FORMAT_AV1_MAIN8), Codec::Av1);
        assert_eq!(codec(VIDEO_FORMAT_H265_MAIN10), Codec::Hevc);
        assert_eq!(codec(VIDEO_FORMAT_H264), Codec::H264);
        assert_eq!(pacing(FramePacing::CapFps, false), Pacing::Capped);
        assert_eq!(pacing(FramePacing::Smoothness, true), Pacing::Other);
    }
}
