//! The performance overlay: the Compact line's health mark and when to ask the host for its
//! hardware readings.
//!
//! Android calls [`health`] and [`unshown_ticks`] over JNI. The rest follows its
//! `PerformanceOverlay.healthGlyph`, `NvConnection.pollHardwareMetrics` and
//! `Game.receiveHardwareMetrics`.

/// The stream's health as the Compact line's mark shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// Nothing measured yet.
    Unknown,
    Good,
    Fair,
    Poor,
}

impl Health {
    /// A dot while the stream is fine, a triangle or a cross when not, so the shape says it too.
    pub fn glyph(self) -> &'static str {
        match self {
            Health::Fair => "▲",
            Health::Poor => "✕",
            Health::Unknown | Health::Good => "●",
        }
    }
}

fn known(value: Option<f32>) -> Option<f32> {
    value.filter(|v| v.is_finite() && *v >= 0.0)
}

/// Whether the stream brings clearly more frames than the panel refreshes (over 5 % more, so a
/// 60 fps stream on a 59.94 Hz panel is not). The frames beyond the refresh rate cannot all be
/// shown, which is not a fault, so the overlay says the screen's rate instead of flagging it.
/// Android's `PerformanceOverlay.fasterThanScreen`.
pub fn faster_than_screen(received_fps: Option<f32>, refresh_hz: Option<f32>) -> bool {
    known(received_fps)
        .zip(known(refresh_hz).filter(|hz| *hz > 0.0))
        .is_some_and(|(fps, hz)| fps > hz * 1.05)
}

/// Below this many received frames a second the picture stands still, or nearly.
const STILL_FPS: f32 = 5.0;
/// Ticks in a row that brought frames and showed none, from which on the mark is poor.
const UNSHOWN_TICKS: u32 = 3;

/// How many ticks in a row, this one included, brought frames and showed none, for [`health`].
/// `before` is the count at the last tick. A tick without frames, or without a reading of the
/// shown ones, leaves it as it is.
pub fn unshown_ticks(before: u32, shown_fps: Option<f32>, received_fps: Option<f32>) -> u32 {
    match (known(shown_fps), known(received_fps)) {
        (Some(shown), _) if shown > 0.0 => 0,
        (Some(_), Some(received)) if received > 0.0 => before.saturating_add(1),
        _ => before,
    }
}

/// Poor for loss of 5 % or more, a round trip of 80 ms or more, or a quarter of the frames the
/// screen can show not shown; Fair from 1 % loss, 40 ms, a tenth of those frames not shown, or
/// decoding slower than a received frame; Good otherwise. Unknown until the frame rate, the round
/// trip or the loss is measured. `shown_fps` is the rate the screen confirmed, else the rendered
/// one. The frames the screen can show are the received ones, but at most `refresh_hz`, the
/// panel's refresh rate when known: a stream faster than the screen is not a fault.
///
/// A host may send a picture that stands still only twice a second. Below 5 received frames a
/// second a low shown rate is no fault. Only frames that come and are not shown for three ticks
/// ([`unshown_ticks`]) are, at any rate. `loss_percent` is the loss that may be judged
/// ([`LossWindow`](crate::stats::LossWindow)).
pub fn health(
    shown_fps: Option<f32>,
    received_fps: Option<f32>,
    refresh_hz: Option<f32>,
    network_ms: Option<f32>,
    loss_percent: Option<f32>,
    decode_ms: Option<f32>,
    unshown_ticks: u32,
) -> Health {
    let (shown, received, network, loss, decode) = (
        known(shown_fps),
        known(received_fps).filter(|fps| *fps > 0.0),
        known(network_ms),
        known(loss_percent),
        known(decode_ms),
    );
    if shown.is_none() && network.is_none() && loss.is_none() {
        return Health::Unknown;
    }
    let showable = match known(refresh_hz).filter(|hz| *hz > 0.0) {
        Some(hz) => received.map(|fps| fps.min(hz)),
        None => received,
    };
    // One frame that is not on the screen yet is no fault either. From 10 a second on this changes
    // nothing: a tenth of them is a frame or more.
    let frames = shown
        .zip(showable)
        .filter(|(s, r)| *r >= STILL_FPS && r - s > 1.0);
    if loss.is_some_and(|l| l >= 5.0)
        || network.is_some_and(|n| n >= 80.0)
        || frames.is_some_and(|(s, r)| s < r * 0.75)
        || unshown_ticks >= UNSHOWN_TICKS
    {
        return Health::Poor;
    }
    if loss.is_some_and(|l| l >= 1.0)
        || network.is_some_and(|n| n >= 40.0)
        || frames.is_some_and(|(s, r)| s < r * 0.9)
        || decode.zip(received).is_some_and(|(d, r)| d > 1000.0 / r)
    {
        return Health::Fair;
    }
    Health::Good
}

/// When to ask the host for its hardware readings (`/api/hardware-metrics`) and how long the
/// last answer stays on screen. Polls only while the overlay shows them (Statistics or Debug):
/// the first request at once, then after the host's sample interval but at least 2 s, or 10 s
/// after a failed one. A host that does not offer the readings (404, 403, 409 or another
/// schema version) is not asked again this stream. A reading shows until twice the host's
/// interval, at least 5 s, after its sample time first arrived, so a host that stops sampling
/// does not leave old values up.
#[derive(Clone, Copy, Debug, Default)]
pub struct HardwarePoll {
    generation: u32,
    active: bool,
    in_flight: bool,
    unavailable: bool,
    next_ms: u64,
    sampled_at: Option<i64>,
    fresh_until_ms: u64,
}

/// A host answer for [`HardwarePoll::answered`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareAnswer {
    /// A sample: its time (Unix ms) and the host's sample interval.
    Sample {
        sampled_at_unix_ms: i64,
        interval_ms: u32,
    },
    /// The request failed; the next one may work.
    Failed,
    /// The host does not offer the readings.
    Unavailable,
}

impl HardwarePoll {
    pub const MIN_INTERVAL_MS: u64 = 2_000;
    pub const RETRY_MS: u64 = 10_000;
    pub const MIN_FRESH_MS: u64 = 5_000;

    /// The request to send now, as its generation, if one is due. `wanted`: the overlay shows
    /// the readings and the stream is not input-only. Not wanted stops the poll and drops the
    /// reading; a later want starts again at once.
    pub fn due(&mut self, now_ms: u64, wanted: bool) -> Option<u32> {
        if !wanted || self.unavailable {
            self.stop();
            return None;
        }
        if !self.active {
            self.active = true;
            self.next_ms = now_ms;
        }
        if self.in_flight || now_ms < self.next_ms {
            return None;
        }
        self.in_flight = true;
        Some(self.generation)
    }

    /// Drops the reading; answers to requests already sent are ignored.
    pub fn stop(&mut self) {
        if self.active {
            self.generation = self.generation.wrapping_add(1);
        }
        self.active = false;
        self.in_flight = false;
        self.sampled_at = None;
        self.fresh_until_ms = 0;
    }

    /// The answer to the request of `generation`. Returns whether to show its sample; what
    /// shows stays only while [`fresh`](Self::fresh).
    pub fn answered(&mut self, generation: u32, now_ms: u64, answer: HardwareAnswer) -> bool {
        if !self.active || generation != self.generation {
            return false;
        }
        self.in_flight = false;
        match answer {
            HardwareAnswer::Sample {
                sampled_at_unix_ms,
                interval_ms,
            } => {
                let interval = u64::from(interval_ms);
                self.next_ms = now_ms + interval.max(Self::MIN_INTERVAL_MS);
                if self.sampled_at != Some(sampled_at_unix_ms) {
                    self.sampled_at = Some(sampled_at_unix_ms);
                    self.fresh_until_ms = now_ms + (2 * interval).max(Self::MIN_FRESH_MS);
                }
                now_ms < self.fresh_until_ms
            }
            HardwareAnswer::Failed => {
                self.next_ms = now_ms + Self::RETRY_MS;
                false
            }
            HardwareAnswer::Unavailable => {
                self.unavailable = true;
                self.stop();
                false
            }
        }
    }

    /// Whether the last sample may still show.
    pub fn fresh(&self, now_ms: u64) -> bool {
        self.active && now_ms < self.fresh_until_ms
    }

    /// The host does not offer the readings to this stream.
    pub fn unavailable(&self) -> bool {
        self.unavailable
    }
}

/// What a one-line overlay can show, as bits of a saved choice. Android's `PerformanceHudConfig`, whose
/// third bit is retired.
pub const METRIC_FPS: u32 = 1;
pub const METRIC_DECODE: u32 = 1 << 1;
pub const METRIC_BITRATE: u32 = 1 << 3;
pub const METRIC_RTT_LOSS: u32 = 1 << 4;
pub const METRIC_HOST_HW: u32 = 1 << 5;
/// Every value there is, in the line's order.
pub const METRICS: [u32; 5] = [
    METRIC_FPS,
    METRIC_DECODE,
    METRIC_BITRATE,
    METRIC_RTT_LOSS,
    METRIC_HOST_HW,
];
/// What Compact shows on a new install.
pub const COMPACT_METRICS: u32 = METRIC_FPS | METRIC_RTT_LOSS;

/// The values a saved choice stands for. At least one stays, the frame rate, as an overlay that is on
/// and shows nothing looks broken. Android's `sanitizeMask`.
pub fn shown_metrics(saved: u32) -> u32 {
    match METRICS.iter().sum::<u32>() & saved {
        0 => METRIC_FPS,
        shown => shown,
    }
}

/// The overlay opacity's range, in percent: 100 is a solid panel nothing shines through, and below 20
/// it would leave the numbers on their own over the game. Android's `PerformanceOverlay.OPACITY_MIN`.
pub const OPACITY: std::ops::RangeInclusive<u32> = 20..=100;
/// The opacity a new install starts with, and the panel's up to 8.1.1 at its 100 %.
pub const OPACITY_DEFAULT: u32 = 80;

/// The opacity that looks like `percent` of the setting up to 8.1.1, which was a share of the panel's
/// own 80 %: 100 becomes 80 and 50 becomes 40, on the slider's 5 % steps.
pub fn opacity_from_share(percent: u32) -> u32 {
    let shown = percent.min(100) * OPACITY_DEFAULT / 100;
    ((shown + 2) / 5 * 5).clamp(*OPACITY.start(), *OPACITY.end())
}

pub use crate::settings_catalog_gen::{
    CONTROL_CENTER_AUTOMATIC, CONTROL_CENTER_SCALE_STEPS, OVERLAY_SIZE_AUTOMATIC,
    OVERLAY_SIZE_AUTOMATIC_DENSE, OVERLAY_SIZE_STEPS,
};

/// The text of Statistics, Debug and Micro at an Overlay size of 100 %, in points (Android's sp).
pub const TEXT_POINTS: f32 = 12.0;
/// The smallest that text gets, in pixels of the screen: under this, figures such as 6, 8 and 9 run
/// together.
pub const SMALLEST_TEXT_PX: f32 = 9.0;
/// The smallest text Automatic makes of a small Interface scale, in points.
const SMALLEST_AUTOMATIC_POINTS: f32 = 7.5;
/// The least height in pixels of the Control Center's smallest words at Automatic in Chinese, Japanese
/// and Korean, unless Interface scale itself makes them smaller.
const STROKES_TEXT_PX: f32 = 12.0;
/// From this many pixels to a point on, small text is drawn finely enough for
/// [`OVERLAY_SIZE_AUTOMATIC_DENSE`]: 4K at 175 % and up, or unscaled where the interface is at 200 %.
const DENSE: f32 = 1.75;

/// The step a stored Overlay size stands for: the nearest one, so a hand-written file still works. 0
/// is Automatic and stays 0.
pub fn nearest_size(percent: u32) -> u32 {
    if percent == 0 {
        return 0;
    }
    OVERLAY_SIZE_STEPS
        .into_iter()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(100)
}

/// The smallest text on Android, in sp: still read from a sofa. `OverlayFit.SMALLEST_SP`.
pub const SMALLEST_SP: f32 = 9.0;

/// Text of `sp` at an Overlay size of `size` on a phone, a tablet or a TV, where the system and
/// Interface scale have already made an sp as large as it should be there. Text that is as small as
/// [`SMALLEST_SP`] at 100 % grows with the size and stays as it is below.
pub fn text_sp(sp: f32, size: u32) -> f32 {
    let percent = match nearest_size(size) {
        0 => OVERLAY_SIZE_AUTOMATIC,
        step => step,
    };
    (sp * percent as f32 / 100.0).max(SMALLEST_SP.min(sp))
}

/// Where the screen is, which decides how small Automatic makes the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Viewed {
    /// A computer's screen, or one docked to it.
    Desk,
    /// A phone or tablet: many pixels to a point, but small.
    Hand,
    /// A handheld PC's small, unscaled screen: the text stays as it is.
    Handheld,
    /// A TV across the room: the text stays as it is, and nothing makes it smaller.
    Couch,
}

/// What the overlay's size follows besides its own setting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SizeOn {
    /// The interface's zoom in percent: Interface scale as it shows here.
    pub interface: f32,
    /// What Interface scale's Auto is on this screen, in percent.
    pub screen: f32,
    /// The pixels drawn in one point of the system's.
    pub pixels_per_point: f32,
    pub viewed: Viewed,
    /// The words are Chinese, Japanese or Korean, whose characters need more pixels than letters.
    pub many_strokes: bool,
}

impl SizeOn {
    /// The smallest zoom that can still be read: text [`SMALLEST_TEXT_PX`] high, and on a TV the
    /// size the interface has there.
    fn smallest(&self) -> f32 {
        if self.viewed == Viewed::Couch {
            return self.screen.min(self.interface);
        }
        SMALLEST_TEXT_PX / (TEXT_POINTS * self.pixels_per_point.max(0.1)) * 100.0
    }

    /// `wanted`, but a small Interface scale alone never takes an automatic size below
    /// [`SMALLEST_AUTOMATIC_POINTS`] on this screen.
    fn kept_readable(&self, wanted: f32) -> f32 {
        let least = self.screen * SMALLEST_AUTOMATIC_POINTS / TEXT_POINTS;
        wanted.max(least.min(self.interface)).max(self.smallest())
    }

    /// Automatic's share of the interface's text size, 0 to 1.
    fn automatic(&self) -> f32 {
        let percent = match self.viewed {
            Viewed::Handheld | Viewed::Couch => 100,
            Viewed::Desk if self.pixels_per_point * self.screen / 100.0 >= DENSE => {
                OVERLAY_SIZE_AUTOMATIC_DENSE
            }
            Viewed::Desk | Viewed::Hand => OVERLAY_SIZE_AUTOMATIC,
        };
        percent as f32 / 100.0
    }

    /// The overlay's zoom in percent at an Overlay size of `size`. Every size is a share of Interface
    /// scale, Automatic's too: a larger interface has a larger overlay and a smaller one a smaller
    /// overlay. But a small Interface scale alone never takes Automatic below
    /// [`SMALLEST_AUTOMATIC_POINTS`] on this screen, and no size makes the text unreadable.
    pub fn zoom_percent(&self, size: u32) -> f32 {
        match nearest_size(size) {
            0 => self.kept_readable(self.interface * self.automatic()),
            step => (self.interface * step as f32 / 100.0).max(self.smallest()),
        }
    }

    /// Whether `step` shows as it says here: the steps whose text would be too small to read are not
    /// offered.
    pub fn offers(&self, step: u32) -> bool {
        self.interface * step as f32 / 100.0 >= self.smallest() - 0.01
    }
}

/// How the open Control Center is drawn on a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Center {
    /// Its zoom in percent, over the stream, which keeps its own size.
    pub zoom: f32,
    /// Its rows and tiles stand closer and it is only as high as it needs: on a computer, where a
    /// mouse or a controller chooses. A finger keeps targets of 48 points and a TV its roomy rows.
    pub close: bool,
}

impl Center {
    /// The Control Center at the size `scale` of its setting, a step of
    /// [`CONTROL_CENTER_SCALE_STEPS`] or 0 for Auto. `touch`: a finger opened it. Auto is Interface
    /// scale, and on a computer [`CONTROL_CENTER_AUTOMATIC`] percent of it; the steps are sizes of
    /// their own, whatever Interface scale is.
    pub fn on(on: &SizeOn, scale: u32, touch: bool) -> Self {
        let close = on.viewed == Viewed::Desk && !touch;
        let zoom = match scale {
            0 if close => {
                let wanted =
                    on.kept_readable(on.interface * CONTROL_CENTER_AUTOMATIC as f32 / 100.0);
                if on.many_strokes {
                    let least =
                        STROKES_TEXT_PX / (TEXT_POINTS * on.pixels_per_point.max(0.1)) * 100.0;
                    wanted.max(least.min(on.interface))
                } else {
                    wanted
                }
            }
            0 => on.interface,
            step if on.viewed == Viewed::Couch => step as f32,
            step => (step as f32).max(on.smallest()),
        };
        Self { zoom, close }
    }

    /// Whether the Control Center's size is offered as `step`: its smallest text, as high as the
    /// overlay's, stays readable.
    pub fn offers(on: &SizeOn, step: u32) -> bool {
        on.viewed == Viewed::Couch || step as f32 >= on.smallest() - 0.01
    }
}

/// How opaque the overlay's panel is at an overlay opacity in percent, clamped to [`OPACITY`].
pub fn panel_alpha(opacity_percent: u32) -> f32 {
    opacity_percent.clamp(*OPACITY.start(), *OPACITY.end()) as f32 / 100.0
}

/// How opaque the panel's rim is: whole from [`OPACITY_DEFAULT`] on, and fading with the panel below.
pub fn rim_alpha(opacity_percent: u32) -> f32 {
    (panel_alpha(opacity_percent) * 100.0 / OPACITY_DEFAULT as f32).min(1.0)
}

/// How opaque the overlay's text is at an overlay opacity in percent: whole from [`OPACITY_DEFAULT`]
/// on, and below it fades less than the panel, to 70 % at the lowest setting, so the numbers stay
/// readable while the panel lets the game through. Android's `PerformanceOverlay.textAlpha`.
pub fn text_alpha(opacity_percent: u32) -> f32 {
    0.6 + 0.4 * rim_alpha(opacity_percent)
}

/// Short GPU labels for Statistics. An empty label asks the UI for its localized,
/// one-based fallback. Debug still shows the original name and host device ID.
pub fn gpu_labels<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let labels: Vec<_> = names.map(short_gpu_name).collect();
    let mut counts = std::collections::HashMap::new();
    for label in &labels {
        counts.entry(label).or_insert((0, 0)).0 += 1;
    }
    labels
        .iter()
        .map(|label| {
            let (total, seen) = counts.get_mut(label).expect("counted every GPU");
            if *total > 1 && !label.is_empty() {
                *seen += 1;
                format!("{label} #{seen}")
            } else {
                label.clone()
            }
        })
        .collect()
}

fn short_gpu_name(raw: &str) -> String {
    let clean = raw
        .replace(['™', '®'], "")
        .replace("(TM)", "")
        .replace("(tm)", "")
        .replace("(R)", "")
        .replace("(r)", "");
    let name = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = name.to_ascii_lowercase();
    let model = if lower.starts_with("nvidia geforce ") {
        &name["nvidia geforce ".len()..]
    } else if lower.starts_with("nvidia ") {
        &name["nvidia ".len()..]
    } else if lower.starts_with("amd radeon ") {
        &name["amd ".len()..]
    } else if lower.starts_with("intel arc ") {
        &name["intel ".len()..]
    } else {
        &name
    };
    if let Some((prefix, last)) = model.rsplit_once(' ')
        && last.eq_ignore_ascii_case("graphics")
        && prefix.contains(' ')
    {
        return prefix.to_owned();
    }
    model.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mark of a stream whose frames are shown.
    fn health(
        shown_fps: Option<f32>,
        received_fps: Option<f32>,
        refresh_hz: Option<f32>,
        network_ms: Option<f32>,
        loss_percent: Option<f32>,
        decode_ms: Option<f32>,
    ) -> Health {
        super::health(
            shown_fps,
            received_fps,
            refresh_hz,
            network_ms,
            loss_percent,
            decode_ms,
            0,
        )
    }

    #[test]
    fn at_least_the_frame_rate_stays_of_a_choice_of_values() {
        assert_eq!(shown_metrics(COMPACT_METRICS), COMPACT_METRICS);
        assert_eq!(shown_metrics(0), METRIC_FPS);
        assert_eq!(shown_metrics(1 << 2), METRIC_FPS, "Android's retired bit");
        assert_eq!(shown_metrics(u32::MAX).count_ones() as usize, METRICS.len());
    }

    #[test]
    fn statistics_distinguish_duplicates_after_shortening_without_exposing_host_ids() {
        let labels = gpu_labels(
            [
                "AMD Radeon(TM) 780M Graphics",
                "NVIDIA GeForce RTX 4070 Laptop GPU",
                "Intel(R) Arc(TM) A770 Graphics",
                "AMD Radeon RX 7900 XT",
                "AMD Radeon",
                "Radeon Graphics",
                "Intel® UHD Graphics 770",
                "RTX 4070 Laptop GPU",
                "",
                "  ",
            ]
            .into_iter(),
        );
        assert_eq!(
            labels,
            [
                "Radeon 780M",
                "RTX 4070 Laptop GPU #1",
                "Arc A770",
                "Radeon RX 7900 XT",
                "AMD Radeon",
                "Radeon Graphics",
                "Intel UHD Graphics 770",
                "RTX 4070 Laptop GPU #2",
                "",
                ""
            ]
        );
    }

    fn size_on(interface: f32, screen: f32, pixels_per_point: f32) -> SizeOn {
        SizeOn {
            interface,
            screen,
            pixels_per_point,
            viewed: Viewed::Desk,
            many_strokes: false,
        }
    }

    /// The text's height in the screen's pixels.
    fn text_px(on: SizeOn, size: u32) -> f32 {
        on.zoom_percent(size) / 100.0 * TEXT_POINTS * on.pixels_per_point
    }

    fn near(a: f32, b: f32, what: &str) {
        assert!((a - b).abs() < 0.01, "{what}: {a} is not {b}");
    }

    #[test]
    fn automatic_is_smaller_and_a_size_of_its_own_is_exact() {
        for (what, on, automatic, full) in [
            ("1080p and 1440p", size_on(100.0, 100.0, 1.0), 10.2, 12.0),
            ("4K at 150 %", size_on(100.0, 100.0, 1.5), 15.3, 18.0),
            ("4K at 100 %", size_on(200.0, 200.0, 1.0), 18.0, 24.0),
            ("4K at 200 %", size_on(100.0, 100.0, 2.0), 18.0, 24.0),
        ] {
            near(text_px(on, 0), automatic, what);
            near(text_px(on, 100), full, "100 % is the size it had");
            near(text_px(on, 150), full * 1.5, what);
            assert_eq!(on.zoom_percent(86), on.zoom_percent(85), "the nearest step");
        }
    }

    /// Interface scale moves the overlay along, but choosing a small one doesn't make it tiny.
    #[test]
    fn automatic_follows_interface_scale_down_to_a_readable_size() {
        let zoom = |interface, screen, points| size_on(interface, screen, points).zoom_percent(0);
        near(zoom(150.0, 100.0, 1.0), 127.5, "a larger interface");
        near(zoom(85.0, 100.0, 1.0), 75.0, "85 % at 1080p: 9 pixels");
        near(zoom(85.0, 100.0, 2.0), 63.75, "85 % on 4K at 200 %");
        near(
            zoom(75.0, 100.0, 2.0),
            62.5,
            "never under 7.5 points by Interface scale alone",
        );
        // 100 % on an unscaled 4K screen, where Auto is 200 %: as small as the interface, no smaller.
        near(zoom(100.0, 200.0, 1.0), 100.0, "100 % on unscaled 4K");
        near(zoom(400.0, 200.0, 1.0), 300.0, "400 % on unscaled 4K");
    }

    #[test]
    fn no_size_makes_the_text_unreadable() {
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            for interface in [85.0, 100.0, 150.0] {
                let on = size_on(interface, 100.0, scale);
                for size in OVERLAY_SIZE_STEPS.into_iter().chain([0]) {
                    let px = text_px(on, size);
                    assert!(
                        px >= SMALLEST_TEXT_PX - 0.01,
                        "{size} % at {interface} %, {scale}"
                    );
                    let shown = on.interface * size as f32 / 100.0;
                    if size != 0 {
                        assert_eq!(
                            on.offers(size),
                            (on.zoom_percent(size) - shown).abs() < 0.01
                        );
                    }
                }
            }
        }
        let offered = |on: SizeOn| {
            OVERLAY_SIZE_STEPS
                .into_iter()
                .filter(|s| on.offers(*s))
                .min()
        };
        assert_eq!(offered(size_on(100.0, 100.0, 1.0)), Some(75), "1080p");
        assert_eq!(offered(size_on(100.0, 100.0, 2.0)), Some(50), "4K at 200 %");
        assert_eq!(offered(size_on(200.0, 200.0, 1.0)), Some(50), "4K at 100 %");
    }

    #[test]
    fn a_tv_and_a_handhelds_small_screen_keep_their_text_and_a_phone_its_readable_size() {
        let on = |viewed, interface, pixels_per_point| SizeOn {
            viewed,
            ..size_on(interface, interface, pixels_per_point)
        };
        let tv = on(Viewed::Couch, 150.0, 1.0);
        assert_eq!((tv.zoom_percent(0), tv.zoom_percent(130)), (150.0, 195.0));
        assert_eq!(
            tv.zoom_percent(75),
            150.0,
            "nobody can read less from a sofa"
        );
        assert!(!tv.offers(85) && tv.offers(100) && tv.offers(115));
        let deck = on(Viewed::Handheld, 100.0, 1.0);
        assert_eq!(deck.zoom_percent(0), 100.0);
        near(deck.zoom_percent(85), 85.0, "a chosen size is exact");
        near(
            on(Viewed::Hand, 100.0, 3.0).zoom_percent(0),
            85.0,
            "a phone",
        );
    }

    /// Android's text: Automatic is smaller everywhere, and nothing goes under what can be read.
    #[test]
    fn androids_text_gets_smaller_down_to_nine() {
        let statistics = [0, 75, 100, 150].map(|size| text_sp(12.0, size));
        for (sp, expected) in statistics.into_iter().zip([10.2, 9.0, 12.0, 18.0]) {
            near(sp, expected, "Statistics");
        }
        near(text_sp(13.0, 0), 11.05, "Compact");
        near(text_sp(11.0, 0), 9.35, "Debug");
        for (size, micro) in [(0, 9.0), (50, 9.0), (100, 9.0), (150, 13.5)] {
            near(text_sp(9.0, size), micro, "Micro");
        }
        near(text_sp(10.0, 0), 9.0, "Mini");
    }

    /// The Control Center is smaller on a computer only: a finger, a phone, a handheld's small screen and
    /// a TV keep the size of the interface, and a chosen size is one of its own everywhere.
    #[test]
    fn the_control_center_is_smaller_on_a_computer_and_for_nobody_else() {
        let center = |on: SizeOn, scale, touch| {
            let center = Center::on(&on, scale, touch);
            (center.zoom, center.close)
        };
        let desk = size_on(100.0, 100.0, 2.0);
        assert_eq!(center(desk, 0, false), (80.0, true));
        assert_eq!(center(desk, 0, true), (100.0, false), "opened by a finger");
        assert_eq!(center(desk, 100, false), (100.0, true), "a chosen size");
        assert_eq!(center(desk, 65, false), (65.0, true), "the smallest");
        // A smaller Interface scale, and one so small that Auto stops at what can be read.
        assert_eq!(center(size_on(85.0, 100.0, 2.0), 0, false).0, 68.0);
        assert_eq!(center(size_on(130.0, 100.0, 1.0), 0, false).0, 104.0);
        assert_eq!(center(size_on(85.0, 100.0, 1.0), 0, false).0, 75.0);
        for viewed in [Viewed::Hand, Viewed::Handheld, Viewed::Couch] {
            let on = SizeOn {
                viewed,
                ..size_on(150.0, 150.0, 1.0)
            };
            assert_eq!(center(on, 0, false), (150.0, false), "{viewed:?}");
            assert_eq!(center(on, 100, false), (100.0, false), "{viewed:?}");
        }
        let smallest = |on: SizeOn| {
            let mut steps = CONTROL_CENTER_SCALE_STEPS.into_iter();
            steps.find(|step| Center::offers(&on, *step))
        };
        assert_eq!(smallest(size_on(100.0, 100.0, 1.0)), Some(75), "1080p");
        assert_eq!(smallest(desk), Some(65), "4K at 200 %");
        for (on, step) in [(size_on(100.0, 100.0, 1.0), 65), (desk, 65)] {
            assert!(Center::on(&on, step, false).zoom * on.pixels_per_point >= 75.0);
        }
    }

    /// 100 % hides the game, 80 % is how the overlay looked at its 100 % up to 8.1.1, and what a
    /// person had chosen then looks the same under its new number.
    #[test]
    fn a_hundred_percent_is_solid_and_older_choices_look_as_they_did() {
        assert_eq!(
            (panel_alpha(100), text_alpha(100), rim_alpha(100)),
            (1.0, 1.0, 1.0)
        );
        assert_eq!((text_alpha(80), rim_alpha(80)), (1.0, 1.0));
        near(panel_alpha(80), 0.8, "the default");
        for (old, new) in [
            (100, 80),
            (95, 75),
            (75, 60),
            (50, 40),
            (30, 25),
            (25, 20),
            (20, 20),
        ] {
            assert_eq!(opacity_from_share(old), new, "{old} %");
        }
        for old in [100, 75, 50, 25] {
            let share = old as f32 / 100.0;
            let new = opacity_from_share(old);
            near(panel_alpha(new), 0.8 * share, "the panel");
            near(rim_alpha(new), share, "the rim");
            near(text_alpha(new), 0.6 + 0.4 * share, "the text");
        }
        near(text_alpha(20), 0.7, "the text fades less than the panel");
        assert_eq!(
            panel_alpha(0),
            panel_alpha(20),
            "below the range counts as its lowest"
        );
        assert_eq!(panel_alpha(250), 1.0);
        assert_eq!(opacity_from_share(250), 80);
    }

    #[test]
    fn the_mark_follows_android_thresholds() {
        assert_eq!(health(None, None, None, None, None, None), Health::Unknown);
        assert_eq!(
            health(
                Some(f32::NAN),
                Some(60.0),
                None,
                Some(-1.0),
                None,
                Some(2.0)
            ),
            Health::Unknown
        );
        assert_eq!(
            health(
                Some(60.0),
                Some(60.0),
                None,
                Some(8.0),
                Some(0.1),
                Some(2.0)
            ),
            Health::Good
        );
        // Loss, round trip and frames not shown, each at its Fair and Poor edge.
        assert_eq!(
            health(None, None, None, None, Some(1.0), None),
            Health::Fair
        );
        assert_eq!(
            health(None, None, None, None, Some(5.0), None),
            Health::Poor
        );
        assert_eq!(
            health(None, None, None, Some(40.0), None, None),
            Health::Fair
        );
        assert_eq!(
            health(None, None, None, Some(80.0), None, None),
            Health::Poor
        );
        assert_eq!(
            health(Some(53.0), Some(60.0), None, None, None, None),
            Health::Fair
        );
        assert_eq!(
            health(Some(44.0), Some(60.0), None, None, None, None),
            Health::Poor
        );
        assert_eq!(
            health(Some(55.0), Some(60.0), None, None, None, None),
            Health::Good
        );
        // Decoding slower than a received frame is Fair; without a received rate it is not judged.
        assert_eq!(
            health(Some(60.0), Some(60.0), None, None, None, Some(17.0)),
            Health::Fair
        );
        assert_eq!(
            health(Some(60.0), None, None, None, None, Some(17.0)),
            Health::Good
        );
        assert_eq!(
            health(Some(60.0), Some(0.0), None, None, None, Some(17.0)),
            Health::Good
        );
        assert_eq!(
            [Health::Unknown, Health::Good, Health::Fair, Health::Poor].map(Health::glyph),
            ["●", "●", "▲", "✕"]
        );
    }

    // Regression: a 60 Hz handheld streaming 120 fps showed an amber mark for a healthy stream.
    #[test]
    fn a_stream_faster_than_the_screen_is_judged_against_the_refresh_rate() {
        assert_eq!(
            health(
                Some(60.0),
                Some(120.0),
                Some(60.0),
                Some(8.0),
                Some(0.0),
                Some(4.0)
            ),
            Health::Good
        );
        assert_eq!(
            health(
                Some(101.5),
                Some(120.0),
                Some(60.0),
                Some(8.0),
                Some(0.0),
                Some(4.0)
            ),
            Health::Good
        );
        // A real fault still shows: 40 of 60 frames on a 60 Hz panel, and below a faster panel.
        assert_eq!(
            health(Some(40.0), Some(60.0), Some(60.0), None, None, None),
            Health::Poor
        );
        assert_eq!(
            health(Some(50.0), Some(60.0), Some(60.0), None, None, None),
            Health::Fair
        );
        assert_eq!(
            health(Some(40.0), Some(60.0), Some(120.0), None, None, None),
            Health::Poor
        );
        // An unknown or invalid refresh rate judges the received rate.
        for refresh in [None, Some(0.0), Some(f32::NAN)] {
            assert_eq!(
                health(Some(60.0), Some(120.0), refresh, None, None, None),
                Health::Poor
            );
        }
        assert!(faster_than_screen(Some(120.0), Some(60.0)));
        assert!(!faster_than_screen(Some(60.0), Some(59.94)));
        assert!(!faster_than_screen(Some(120.0), None));
        assert!(!faster_than_screen(None, Some(60.0)));
    }

    #[test]
    fn a_still_pictures_low_rate_is_not_marked() {
        let mark = |shown, received| {
            health(
                Some(shown),
                Some(received),
                Some(60.0),
                Some(8.0),
                Some(0.0),
                Some(4.0),
            )
        };
        // One of two frames is not on the screen yet, or neither is.
        for (shown, received) in [(2.0, 2.0), (1.0, 2.0), (0.0, 2.0), (0.0, 1.0), (2.0, 4.9)] {
            assert_eq!(mark(shown, received), Health::Good, "{shown} of {received}");
        }
        // As the picture stops, one frame of a few is still on its way.
        for received in 5..10 {
            let received = received as f32;
            assert_eq!(mark(received - 1.0, received), Health::Good, "{received}");
        }
        // Frames that never reach the screen are a fault again from 5 a second on.
        assert_eq!(mark(3.0, 5.0), Health::Poor);
        assert_eq!(mark(6.5, 8.0), Health::Fair);
        // Loss that may be judged and a slow round trip count at any rate.
        let still = |network, loss| health(Some(1.0), Some(2.0), None, network, loss, None);
        assert_eq!(still(Some(8.0), Some(1.0)), Health::Fair);
        assert_eq!(still(Some(8.0), Some(5.0)), Health::Poor);
        assert_eq!(still(Some(40.0), None), Health::Fair);
        assert_eq!(still(Some(80.0), None), Health::Poor);
    }

    #[test]
    fn frames_that_come_and_are_never_shown_are_marked_on_a_still_picture_too() {
        let mut unshown = 0;
        let mut tick = |shown, received| {
            unshown = unshown_ticks(unshown, shown, received);
            super::health(shown, received, None, Some(8.0), Some(0.0), None, unshown)
        };
        let (none, two) = (Some(0.0), Some(2.0));
        // The decoder is stuck. A second without a frame changes nothing.
        assert_eq!(tick(none, two), Health::Good);
        assert_eq!(tick(None, None), Health::Good);
        assert_eq!(tick(none, two), Health::Good);
        assert_eq!(tick(none, two), Health::Poor);
        assert_eq!(tick(None, None), Health::Poor);
        assert_eq!(tick(none, two), Health::Poor);
        // One frame on the screen ends it, and frames shown a tick late never add up to it.
        for _ in 0..5 {
            assert_eq!(tick(two, two), Health::Good);
            assert_eq!(tick(none, two), Health::Good);
            assert_eq!(tick(none, two), Health::Good);
        }
        // Without a reading of the shown frames nothing is known.
        assert_eq!(unshown_ticks(2, None, two), 2);
        assert_eq!(unshown_ticks(2, Some(-1.0), two), 2);
        assert_eq!(unshown_ticks(2, none, Some(-1.0)), 2);
    }

    #[test]
    fn from_ten_frames_a_second_on_the_rate_is_marked_as_before() {
        let quarters = |n: u32| n as f32 / 4.0;
        for received in (40..=960).map(quarters) {
            for shown in (0..=960).map(quarters).take_while(|s| *s <= received) {
                let before = if shown < received * 0.75 {
                    Health::Poor
                } else if shown < received * 0.9 {
                    Health::Fair
                } else {
                    Health::Good
                };
                assert_eq!(
                    health(Some(shown), Some(received), None, None, None, None),
                    before,
                    "{shown} of {received}"
                );
            }
        }
    }

    #[test]
    fn the_poll_runs_at_the_hosts_interval_while_wanted() {
        let mut poll = HardwarePoll::default();
        assert_eq!(poll.due(0, false), None);
        let first = poll
            .due(1_000, true)
            .expect("the first request goes at once");
        assert_eq!(poll.due(1_500, true), None, "one request at a time");
        let sample = |at| HardwareAnswer::Sample {
            sampled_at_unix_ms: at,
            interval_ms: 1_000,
        };
        assert!(poll.answered(first, 1_200, sample(100)));
        assert!(
            poll.fresh(6_100) && !poll.fresh(6_200),
            "fresh for 5 s, twice 1 s being less"
        );
        assert_eq!(poll.due(3_100, true), None, "at least 2 s apart");
        let second = poll.due(3_200, true).unwrap();
        // The same sample again does not extend it.
        assert!(!poll.answered(second, 6_300, sample(100)));
        assert!(!poll.fresh(6_300));
        let third = poll.due(8_300, true).unwrap();
        assert!(poll.answered(third, 8_300, sample(200)));
        // A failed request waits 10 s and drops nothing more than the sample's own freshness.
        let fourth = poll.due(10_300, true).unwrap();
        assert!(!poll.answered(fourth, 10_300, HardwareAnswer::Failed));
        assert!(poll.fresh(13_200));
        assert_eq!(poll.due(20_299, true), None);
        assert!(poll.due(20_300, true).is_some());
    }

    #[test]
    fn stopping_drops_the_reading_and_late_answers() {
        let mut poll = HardwarePoll::default();
        let sent = poll.due(0, true).unwrap();
        assert_eq!(poll.due(100, false), None);
        let long = HardwareAnswer::Sample {
            sampled_at_unix_ms: 1,
            interval_ms: 10_000,
        };
        assert!(
            !poll.answered(sent, 200, long),
            "an answer after the stop is ignored"
        );
        assert!(!poll.fresh(200));
        let again = poll.due(300, true).expect("wanted again: at once");
        assert_ne!(again, sent);
        assert!(poll.answered(again, 400, long));
        assert!(
            poll.fresh(20_399) && !poll.fresh(20_400),
            "twice a 10 s interval"
        );
        poll.stop();
        assert!(!poll.fresh(500));
        // Wanted again, the host's unchanged sample shows again.
        let after = poll.due(600, true).unwrap();
        assert!(poll.answered(after, 700, long));
    }

    #[test]
    fn a_host_without_readings_is_not_asked_again() {
        let mut poll = HardwarePoll::default();
        let sent = poll.due(0, true).unwrap();
        assert!(!poll.answered(sent, 100, HardwareAnswer::Unavailable));
        assert!(poll.unavailable());
        assert_eq!(poll.due(60_000, true), None);
        assert!(!poll.fresh(60_000));
    }
}
