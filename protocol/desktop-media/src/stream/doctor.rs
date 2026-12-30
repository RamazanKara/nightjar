//! The stream doctor on the desktop: nightjar-policy's `StreamHealth` and `BitrateTrial`, the same
//! code Android's report runs (docs/stream-health.md). The stream feeds it one stats tick a
//! second with the host and display p95 times collected here; the stream menu shows its report
//! and offers the trial, and the launcher shows the report after a stream that had findings.

use nightjar_core::http::bitrate_trial::TrialError;
pub use nightjar_core::http::bitrate_trial::TrialOutcome;
use nightjar_core::session::ReceiveBuffer;
use nightjar_policy::doctor_v2::Platform;
#[cfg(test)]
use nightjar_policy::health::TrialOffer;
use nightjar_policy::health::{BitrateTrial, Finding, Report, StreamHealth, TrialRefused};
use nightjar_policy::stats::{LateFrames, RecentP95, Stats};

use crate::strings::{tr, trf};
use nightjar_desktop_config::failure_text;
pub use nightjar_desktop_config::failure_text::with_host_reason;

#[derive(Default)]
pub struct Doctor {
    health: StreamHealth,
    pub trial: BitrateTrial,
    /// Once per stream, including when a player has already undone a reduction.
    pub(super) tried: bool,
    /// The frame header's host processing time of the frames shown.
    header: RecentP95,
    /// The host timing reports' present to last packet sent.
    sent: RecentP95,
    /// Decoded to shown: the pacer's hold and the present.
    display: RecentP95,
    /// Frames that arrived late against the host's clock, this tick.
    late: LateFrames,
    /// The video socket's receive buffer, as asked and as the OS granted it.
    pub receive_buffer: Option<ReceiveBuffer>,
    /// Status of Windows Wi-Fi media streaming mode (`wlan_intf_opcode_media_streaming_mode`).
    pub wlan_status: super::wlan::Status,
    /// The first tick's time: ticks within [`WARMUP_MS`] of it are not evidence.
    first_ms: Option<u64>,
}

/// The stream's first seconds hold one-off spikes (the first key frame, a switch to HDR or
/// fullscreen) that are no bottleneck: their ticks are left out of the report.
const WARMUP_MS: u64 = 2_000;

impl Doctor {
    /// A decoded frame: the host's frame number, its RTP timestamp, the frame header's host
    /// processing time (0.1 ms, 0 unknown) and when its first packet arrived (session clock), at
    /// the stream's frame rate.
    pub fn arrived(&mut self, frame: u32, rtp: u32, host_latency: u16, receive_us: u64, fps: u32) {
        self.late
            .push(frame, rtp, u32::from(host_latency) * 100, receive_us, fps);
    }

    /// A picture was shown: its header's processing time (100 us units, 0 when the host sends
    /// none) and its display wait from `ready_us` to `presented_us` (session clock).
    pub fn shown(&mut self, host_latency: u16, ready_us: u64, presented_us: u64) {
        if host_latency != 0 {
            self.header.push(u64::from(host_latency) * 100);
        }
        if ready_us != 0 && presented_us >= ready_us {
            self.display.push(presented_us - ready_us);
        }
    }

    /// One of the host's timing reports for frame `frame`: present to last packet sent and its
    /// send stage, first to last packet, in microseconds. The late frames take off what the
    /// host's own time added to the frame.
    pub fn host_sent(&mut self, frame: u32, host_us: u32, send_us: u32) {
        self.sent.push(u64::from(host_us));
        self.late.report(frame, host_us, send_us);
    }

    /// Fills the tick's host and display p95 over the last two ticks and its late frames, then
    /// starts the next one. `now_us` is the session clock, the frames' arrival clock: frames that
    /// waited long enough for a timing report count without it.
    /// As on Android, the host is judged by its present to last packet sent while it reports
    /// that, otherwise by the header's processing time. A spike counts in its own tick only
    /// (`RecentP95::tick_once`): in both ticks of the window it gave two votes, a finding alone.
    pub fn timings(&mut self, tick: &mut Stats, now_us: u64) {
        tick.host_includes_send = self.sent.has_samples();
        let (sent, header) = (self.sent.tick_once(), self.header.tick_once());
        tick.host_p95_ms = if tick.host_includes_send {
            sent
        } else {
            header
        };
        tick.display_p95_ms = self.display.tick_once();
        tick.late_frames = Some(self.late.tick(Some(now_us)));
        tick.channel_scan = self.late.channel_scan();
    }

    /// One stats tick, from [`WARMUP_MS`] after the first on.
    pub fn add(&mut self, tick: &Stats) {
        let first = *self.first_ms.get_or_insert(tick.now_ms);
        if tick.now_ms.saturating_sub(first) >= WARMUP_MS {
            self.health.add(tick);
        }
    }

    pub fn report(&mut self, now_ms: u64) -> Report {
        self.health.report(now_ms)
    }

    pub(super) fn sustained_loss(&mut self, now_ms: u64) -> bool {
        !self.tried && self.health.sustained_loss(now_ms)
    }

    /// The note under the report when the OS granted the video socket a smaller receive buffer
    /// than asked: a burst beyond it is lost before it is read, and shows as frame loss. Linux
    /// caps it at `net.core.rmem_max` without an error; the note gives the command that raises it.
    pub fn receive_buffer_hint(&self) -> Option<String> {
        let buffer = self.receive_buffer.filter(ReceiveBuffer::short)?;
        let (granted, asked) = (buffer.granted.div_ceil(1024), buffer.asked.div_ceil(1024));
        Some(if cfg!(target_os = "linux") {
            trf("Receive buffer: the system granted {} KiB of the {} KiB asked for, so a burst of video can be lost before it is read. Raise the limit with:
sudo sysctl -w net.core.rmem_max={}", &[&granted, &asked, &buffer.asked])
        } else {
            trf(
                "Receive buffer: the system granted {} KiB of the {} KiB asked for, so a burst of video can be lost before it is read.",
                &[&granted, &asked],
            )
        })
    }

    /// The note under the report when the Windows Wi-Fi adapter refused media streaming mode.
    pub fn wlan_streaming_hint(&self) -> Option<String> {
        super::wlan::refused_hint(&self.wlan_status)
    }
}

/// What to change on this device when its stalls come on a beat and it is on Wi-Fi.
pub fn scan_hint(report: &Report, wireless: bool, platform: Platform) -> Option<String> {
    (wireless && report.stall_period_ms > 0).then(|| failure_text::stop_scans(platform).to_owned())
}

/// Why decoding falls behind on a packed full chroma stream whose pictures are copied through
/// memory (`pipeline::packed_from_memory`, their coded size): said only when the report found
/// the decoder slow on this device (#80: 3840x4320 at 100 fps, 200 to 400 ms behind).
pub fn packed_hint(report: &Report, from_memory: Option<(i32, i32)>) -> Option<String> {
    let (width, height) = from_memory.filter(|_| {
        report
            .findings
            .iter()
            .any(|finding| matches!(finding, Finding::Decoder))
    })?;
    Some(trf(
        "4:4:4 full color: this device copies each {} × {} frame through memory, which takes longer than one frame at this rate. Turn off 4:4:4 full color, or lower resolution or frame rate.",
        &[&width, &height],
    ))
}

/// A value of the evidence, or "no data yet".
fn measurement(value: f32) -> String {
    if value.is_finite() && value >= 0.0 {
        number(f64::from(value), 1)
    } else {
        tr("no data yet").to_owned()
    }
}

/// `value` with `decimals`, with a decimal comma where the language writes one.
pub(super) fn number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if crate::strings::current().decimal_comma() {
        text.replace('.', ",")
    } else {
        text
    }
}

/// A stall rhythm as Android words it: seconds below 90 s, else minutes to the half minute.
fn period(period_ms: u64) -> String {
    let seconds = (period_ms + 500) / 1000;
    if seconds < 90 {
        return trf("{} s", &[&seconds]);
    }
    let minutes = (seconds as f64 / 30.0).round() / 2.0;
    trf(
        "{} min",
        &[&if minutes.fract() == 0.0 {
            format!("{minutes:.0}")
        } else {
            number(minutes, 1)
        }],
    )
}

/// The report as the stream menu and the screen after the stream show it.
pub fn report_text(report: &Report) -> String {
    let mut text = trf(
        "Active samples: {}. Evidence covers the last 30 seconds. Several stages can be slow at once; these observations suggest causes, not a guaranteed diagnosis. No video or personal information is recorded.",
        &[&report.samples],
    );
    if !report.recent || report.samples < 3 {
        text.push_str("\n\n");
        text.push_str(tr("Not enough recent video to assess. Play for a few seconds with the menu closed, then return just after a stutter."));
    } else if report.findings.is_empty() {
        text.push_str("\n\n");
        text.push_str(tr("No repeated bottleneck was observed in the available measurements. Short spikes and unmeasured stages can still cause a stutter."));
    }
    for finding in &report.findings {
        text.push_str("\n\n");
        match finding {
            Finding::Network => text.push_str(tr("Network: repeated frame loss or round-trip variation. Try a lower bitrate, a wired PC or a less congested Wi-Fi connection.")),
            Finding::Decoder => text.push_str(tr("Decode: output repeatedly took at least one frame interval. Try a lower resolution or frame rate; lowering bitrate alone may not help.")),
            Finding::Host => text.push_str(tr("Host: the PC's slower frames took longer than the frame interval. When the PC sends timing reports, this time runs from the frame to its last packet sent, so it includes waiting and sending, not only encoding. Compare game/GPU load and a lower game frame limit.")),
            Finding::Presentation => text.push_str(tr("Presentation: frames were released faster than they were shown, with long display waits. Compare frame-pacing modes and the screen refresh rate.")),
            Finding::Heat => text.push_str(tr("Temperature: this device reported high thermal pressure. Lower frame rate/resolution or disable expensive client processing; allow the device to cool.")),
            Finding::Bursts => text.push_str(&trf("Bursts: in {} of the last {} seconds, frames arrived bunched together, several at once. When the PC sends timing reports, they show no delay on its side that explains this. A cable or a less busy 5 or 6 GHz Wi-Fi channel may help.", &[&report.late_samples, &report.samples])),
            Finding::Periodic => {
                let router = report
                    .channel_scan
                    .map(|beat| failure_text::router_scan(beat.returns_ms, beat.pause_ms));
                let stalls = (report.stall_period_ms > 0 || router.is_none()).then(|| trf("Repeating stalls: {} network stalls in the last 35 minutes started about every {}. A steady rhythm like this usually comes from background Wi-Fi scans on this device or on the PC. To reduce them:\n• Connect this device or the PC by cable.\n• Stop tools that scan for Wi-Fi networks or nearby devices while streaming.", &[&report.stalls, &period(report.stall_period_ms)]));
                let texts: Vec<String> = router.into_iter().chain(stalls).collect();
                text.push_str(&texts.join("\n\n"));
            }
        }
    }
    let evidence = [
        measurement(report.worst_loss_percent),
        measurement(report.worst_decode_ms),
        measurement(report.worst_host_p95_ms),
        measurement(report.worst_display_p95_ms),
    ];
    let args: Vec<&dyn std::fmt::Display> = evidence
        .iter()
        .map(|value| value as &dyn std::fmt::Display)
        .collect();
    text.push_str("\n\n");
    text.push_str(&if report.host_includes_send {
        trf("Largest observed values:\nFrame loss: {} %\nDecode: {} ms\nHost to network p95: {} ms\nDisplay wait p95: {} ms\nThese stages do not add up to input-to-screen latency.", &args)
    } else {
        trf("Largest observed values:\nFrame loss: {} %\nDecode: {} ms\nHost processing p95: {} ms\nDisplay wait p95: {} ms\nThese stages do not add up to input-to-screen latency.", &args)
    });
    text
}

/// The trial's help, under the report while a trial can be tried or undone.
pub fn trial_help() -> &'static str {
    tr(
        "A bitrate trial changes only this session. Compare another 30 seconds of similar gameplay, then return here to undo it. Manual or automatic bitrate changes replace the trial.",
    )
}

/// The report after a stream, when it found something worth a look. With "Hide connection
/// warnings" (`hide_warnings`, on by default) no automatic post-stream summary is shown;
/// the stream menu's Stream Doctor still shows every finding on demand.
pub fn summary(report: &Report, hide_warnings: bool) -> Option<String> {
    if hide_warnings {
        return None;
    }
    (report.samples >= 3 && !report.findings.is_empty()).then(|| report_text(report))
}

/// The launcher's message after a stream: why it ended (`ended`, translated here) and the
/// [`summary`], or whichever of them there is.
pub fn after_stream(
    ended: Option<String>,
    health: Option<String>,
) -> Option<(&'static str, String)> {
    match (ended, health) {
        (Some(ended), Some(health)) => Some((
            tr("The stream ended"),
            format!("{}\n\n{health}", tr(&ended)),
        )),
        (Some(ended), None) => Some((tr("The stream ended"), tr(&ended).to_owned())),
        (None, Some(health)) => Some((tr("Why did my stream stutter?"), health)),
        (None, None) => None,
    }
}

/// The report for the log: findings and evidence, without the advice.
pub fn log_line(report: &Report) -> String {
    let findings: Vec<&str> = report
        .findings
        .iter()
        .map(|finding| finding.name())
        .collect();
    format!(
        "{} over {} samples, worst loss {:.1} %, decode {:.1} ms, host p95 {:.1} ms{}, display p95 {:.1} ms, {} stalls{}, late frames in {} samples{}",
        if findings.is_empty() {
            "no findings".to_owned()
        } else {
            findings.join(",")
        },
        report.samples,
        report.worst_loss_percent,
        report.worst_decode_ms,
        report.worst_host_p95_ms,
        if report.host_includes_send {
            " (to network)"
        } else {
            ""
        },
        report.worst_display_p95_ms,
        report.stalls,
        if report.stall_period_ms > 0 {
            format!(" every {} ms", report.stall_period_ms)
        } else {
            String::new()
        },
        report.late_samples,
        report.channel_scan.map_or_else(String::new, |beat| format!(
            ", the Wi-Fi pauses for {} ms every {} ms, {} ms apart",
            beat.pause_ms, beat.returns_ms, beat.apart_ms
        )),
    )
}

/// Applies a trial step's outcome: the bitrate now in effect when it is known, and the toast.
pub fn finished(trial: &mut BitrateTrial, outcome: TrialOutcome) -> (Option<u32>, String) {
    match outcome.result {
        Ok(applied) => {
            trial.applied(outcome.undo, outcome.live_kbps, applied);
            (
                Some(applied),
                trf(
                    "PC applied {} Mbps",
                    &[&number(f64::from(applied) / 1000.0, 1)],
                ),
            )
        }
        // The trial is kept: nothing changed, and the host may report its bitrate next time.
        Err(TrialError::Refused(TrialRefused::Unavailable)) => (
            None,
            tr("The PC did not report its current encoder bitrate. The trial was not applied.")
                .to_owned(),
        ),
        Err(TrialError::Refused(refused)) => {
            trial.clear();
            let text = if refused == TrialRefused::Replaced {
                tr(
                    "The PC’s bitrate has changed since the trial. Undo was cancelled to preserve that change.",
                )
            } else {
                tr("The encoder is already at the minimum trial bitrate. No change was made.")
            };
            (Some(outcome.live_kbps), text.to_owned())
        }
        Err(TrialError::Failed(error)) => (None, error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::{Lang, set};
    use nightjar_core::http::bitrate_trial::run_trial;

    fn tick(now_ms: u64, loss: f32) -> Stats {
        Stats {
            now_ms,
            recent_video: true,
            fps: 60,
            loss_percent: Some(loss),
            jitter_ms: Some(1.0),
            decode_ms: Some(2.0),
            received_fps: Some(60.0),
            released_fps: Some(60.0),
            shown_fps: Some(60.0),
            ..Stats::default()
        }
    }

    #[test]
    fn the_host_is_judged_by_its_reports_while_it_sends_them() {
        let mut doctor = Doctor::default();
        for units in [20u16, 30, 40] {
            doctor.shown(units, 1_000, 6_000);
        }
        doctor.shown(0, 0, 9_000);
        let mut first = Stats::default();
        doctor.timings(&mut first, 0);
        assert_eq!(
            (first.host_p95_ms, first.host_includes_send),
            (Some(4.0), false),
            "the header's 4 ms, 100 us units"
        );
        assert_eq!(
            first.display_p95_ms,
            Some(5.0),
            "frames without a decode time are not counted"
        );
        doctor.host_sent(1, 12_000, 500);
        let mut second = Stats::default();
        doctor.timings(&mut second, 0);
        assert_eq!(
            (second.host_p95_ms, second.host_includes_send),
            (Some(12.0), true)
        );
        assert_eq!(
            second.display_p95_ms, None,
            "a spike counts in its own tick only"
        );
        let mut third = Stats::default();
        doctor.timings(&mut third, 0);
        assert_eq!(
            (third.host_p95_ms, third.host_includes_send),
            (None, true),
            "reports from the last two ticks, counted once"
        );
        let mut fourth = Stats::default();
        doctor.timings(&mut fourth, 0);
        assert_eq!(
            (
                fourth.host_p95_ms,
                fourth.host_includes_send,
                fourth.display_p95_ms
            ),
            (None, false, None)
        );
    }

    /// Each second the host sends one frame, the 31st, 15 ms later after its capture than the one
    /// before (a wait for its turn), so it arrives 15 ms late (12.5 ms at 60 fps counts). The
    /// host's report for that frame takes it off; without reports it still counts. A frame the
    /// network held back 40 ms in the same seconds counts either way: the slow host frame cancels
    /// no other frame's lateness.
    #[test]
    fn a_host_send_spike_each_second_is_no_burst() {
        let run = |reports: bool, network_hold: bool| {
            let mut doctor = Doctor::default();
            let mut frame = 0u32;
            for n in 1..=20u64 {
                for i in 0..60u32 {
                    let host_late_us = if i == 30 { 15_000 } else { 0 };
                    let network_us = if network_hold && i == 10 { 40_000 } else { 0 };
                    let receive_us =
                        u64::from(frame) * 16_667 + u64::from(host_late_us) + network_us;
                    doctor.arrived(frame, frame * 1500, 6, receive_us, 60);
                    if reports {
                        // Present to last packet sent, with a 0.5 ms send stage.
                        doctor.host_sent(frame, 3_500 + host_late_us, 500);
                    }
                    frame += 1;
                }
                let mut stats = tick(n * 1000, 0.0);
                doctor.timings(&mut stats, u64::from(frame) * 16_667);
                let expected = u32::from(!reports) + u32::from(network_hold);
                assert_eq!(
                    stats.late_frames,
                    Some(expected),
                    "second {n}, reports {reports}, hold {network_hold}"
                );
                doctor.add(&stats);
            }
            doctor.report(20_000)
        };
        let spiky_host = run(true, false);
        assert!(
            !spiky_host.findings.contains(&Finding::Bursts),
            "{spiky_host:?}"
        );
        assert_eq!(spiky_host.late_samples, 0);
        let unreported = run(false, false);
        assert!(
            unreported.findings.contains(&Finding::Bursts),
            "{unreported:?}"
        );
        assert_eq!(
            unreported.late_samples, 18,
            "every second after the warm-up"
        );
        let network = run(true, true);
        assert!(network.findings.contains(&Finding::Bursts), "{network:?}");
        assert_eq!(
            network.late_samples, 18,
            "the network's frame counts beside the host's spike"
        );
    }

    #[test]
    fn a_lossy_stream_reports_the_network_and_offers_the_trial() {
        set(Lang::En);
        let mut doctor = Doctor::default();
        // The first two seconds are warm-up.
        for n in 1..=7 {
            let mut stats = tick(n * 1000, 6.0);
            doctor.timings(&mut stats, 0);
            doctor.add(&stats);
        }
        let report = doctor.report(7000);
        assert_eq!(report.findings, [Finding::Network]);
        assert!(report.can_suggest_bitrate());
        assert_eq!(
            doctor.trial.offer(true, 20_000, true, false, false),
            TrialOffer::Try
        );
        let text = report_text(&report);
        assert!(text.starts_with("Active samples: 5."), "{text}");
        assert!(text.contains("Network: repeated frame loss"), "{text}");
        assert!(
            text.contains("Frame loss: 6.0 %\nDecode: 2.0 ms\nHost processing p95: no data yet ms"),
            "{text}"
        );
        assert_eq!(summary(&report, false).as_deref(), Some(text.as_str()));
        assert!(log_line(&report).starts_with("NETWORK over 5 samples, worst loss 6.0 %"));
    }

    // Regression (nightjar#80): one startup spike (first key frame, HDR switch) made a HOST
    // finding alone, from a warm-up tick and from the two-tick window counting it twice.
    #[test]
    fn one_startup_spike_is_no_host_finding() {
        let mut doctor = Doctor::default();
        let run = |doctor: &mut Doctor, spike_at: u64| {
            for n in 1..=8u64 {
                for _ in 0..60 {
                    doctor.shown(if n == spike_at { 700 } else { 30 }, 1_000, 3_000);
                }
                let mut stats = tick(n * 1000, 0.0);
                doctor.timings(&mut stats, 0);
                doctor.add(&stats);
            }
            doctor.report(8000)
        };
        let warm_up = run(&mut doctor, 1);
        assert!(warm_up.findings.is_empty(), "{warm_up:?}");
        assert!(
            warm_up.worst_host_p95_ms < 16.0,
            "the warm-up spike is no evidence: {warm_up:?}"
        );
        let later = run(&mut Doctor::default(), 4);
        assert!(
            !later.findings.contains(&Finding::Host),
            "one spike is one vote: {later:?}"
        );
        assert_eq!(later.worst_host_p95_ms, 70.0);
    }

    #[test]
    fn a_short_receive_buffer_gets_a_note_with_the_way_to_raise_it() {
        set(Lang::En);
        let mut doctor = Doctor::default();
        assert_eq!(doctor.receive_buffer_hint(), None, "nothing known");
        doctor.receive_buffer = Some(ReceiveBuffer {
            asked: 4 << 20,
            granted: 4 << 20,
        });
        assert_eq!(doctor.receive_buffer_hint(), None, "granted as asked");
        doctor.receive_buffer = Some(ReceiveBuffer {
            asked: 4 << 20,
            granted: 212_992,
        });
        let hint = doctor.receive_buffer_hint().expect("a capped buffer");
        assert!(
            hint.starts_with(
                "Receive buffer: the system granted 208 KiB of the 4096 KiB asked for"
            ),
            "{hint}"
        );
        assert_eq!(
            hint.contains("sudo sysctl -w net.core.rmem_max=4194304"),
            cfg!(target_os = "linux"),
            "{hint}"
        );
        set(Lang::De);
        assert_ne!(
            doctor.receive_buffer_hint().unwrap(),
            hint,
            "the note has a German text"
        );
    }

    #[test]
    fn refused_wlan_streaming_mode_gets_a_localized_note() {
        set(Lang::En);
        let mut doctor = Doctor::default();
        assert_eq!(doctor.wlan_streaming_hint(), None, "inactive by default");
        doctor.wlan_status = super::super::wlan::Status::Active;
        assert_eq!(
            doctor.wlan_streaming_hint(),
            None,
            "active streaming mode needs no hint"
        );
        doctor.wlan_status = super::super::wlan::Status::Refused {
            adapter: "MediaTek Wi-Fi 7 MT7925".into(),
            error: 50,
        };
        let hint = doctor.wlan_streaming_hint().expect("refused hint");
        assert!(
            hint.contains("MediaTek Wi-Fi 7 MT7925") && hint.contains("50"),
            "{hint}"
        );
        set(Lang::De);
        let de = doctor.wlan_streaming_hint().expect("German refused hint");
        assert_ne!(de, hint, "the note has a German text");
        assert!(
            de.contains("MediaTek Wi-Fi 7 MT7925") && de.contains("50"),
            "{de}"
        );
    }

    #[test]
    fn packed_full_chroma_copied_through_memory_is_named_when_decoding_falls_behind() {
        set(Lang::En);
        // #80: 3840x4320 packed pictures at 100 fps, 80.8 ms decode against a 10 ms frame.
        let mut slow = Doctor::default();
        let mut quick = Doctor::default();
        for n in 1..=7 {
            slow.add(&Stats {
                fps: 100,
                decode_ms: Some(80.8),
                ..tick(n * 1000, 0.0)
            });
            quick.add(&Stats {
                fps: 100,
                ..tick(n * 1000, 0.0)
            });
        }
        let (slow, quick) = (slow.report(7000), quick.report(7000));
        assert!(
            slow.findings.contains(&Finding::Decoder),
            "{:?}",
            slow.findings
        );
        let hint = packed_hint(&slow, Some((3840, 4320))).expect("named");
        assert!(
            hint.starts_with(
                "4:4:4 full color: this device copies each 3840 × 4320 frame through memory"
            ),
            "{hint}"
        );
        assert_eq!(
            packed_hint(&slow, None),
            None,
            "an unpacked stream has its own causes"
        );
        assert_eq!(
            packed_hint(&quick, Some((3840, 4320))),
            None,
            "a decoder that keeps up says nothing"
        );
        set(Lang::De);
        assert_ne!(
            packed_hint(&slow, Some((3840, 4320))).unwrap(),
            hint,
            "the hint has a German text"
        );
    }

    #[test]
    fn a_clean_stream_has_no_summary_after_it() {
        set(Lang::En);
        let mut doctor = Doctor::default();
        for n in 1..=7 {
            doctor.add(&tick(n * 1000, 0.0));
        }
        let report = doctor.report(7000);
        assert!(report.findings.is_empty());
        assert_eq!(summary(&report, false), None);
        assert!(report_text(&report).contains("No repeated bottleneck"));
        let short = Doctor::default().report(1000);
        assert!(report_text(&short).contains("Not enough recent video"));
        assert_eq!(summary(&short, false), None);
    }

    /// "Hide connection warnings" (default on): suppresses every automatic post-stream
    /// "Why did my stream stutter?" popup while keeping manual Stream Doctor (`report_text`),
    /// opt-in (`hide_warnings = false`), and fatal stream-ended errors (`after_stream`) intact.
    #[test]
    fn hidden_connection_warnings_suppress_all_automatic_post_stream_summaries() {
        set(Lang::En);
        let mut doctor = Doctor::default();
        for n in 1..=7 {
            let mut stats = tick(n * 1000, 6.0);
            doctor.timings(&mut stats, 0);
            doctor.add(&stats);
        }
        let lossy = doctor.report(7000);
        assert_eq!(lossy.findings, [Finding::Network]);
        assert!(
            summary(&lossy, false)
                .is_some_and(|text| text.contains("Network: repeated frame loss"))
        );
        assert_eq!(
            summary(&lossy, true),
            None,
            "default hide_connection_warnings suppresses automatic post-stream summary"
        );
        assert!(
            report_text(&lossy).contains("Network: repeated frame loss"),
            "manual Control Center Stream Doctor report keeps all findings"
        );
        for finding in [
            Finding::Network,
            Finding::Bursts,
            Finding::Periodic,
            Finding::Decoder,
            Finding::Host,
            Finding::Presentation,
            Finding::Heat,
        ] {
            let single = Report {
                findings: vec![finding],
                ..lossy.clone()
            };
            assert!(
                summary(&single, false).is_some(),
                "opt-in shows {finding:?}"
            );
            assert_eq!(
                summary(&single, true),
                None,
                "default-off suppresses automatic popup for {finding:?}"
            );
        }
        let both = Report {
            findings: vec![Finding::Network, Finding::Decoder],
            ..lossy.clone()
        };
        assert_eq!(summary(&both, true), None);
        assert_eq!(
            summary(&both, false).as_deref(),
            Some(report_text(&both).as_str())
        );
        // Fatal stream-ended errors still surface even when health summary is suppressed.
        assert_eq!(
            after_stream(Some("Connection lost.".into()), summary(&both, true)),
            Some(("The stream ended", "Connection lost.".into()))
        );
        assert_eq!(after_stream(None, summary(&both, true)), None);
    }

    #[test]
    fn a_router_that_leaves_its_channel_is_named_with_its_numbers() {
        let mut doctor = Doctor::default();
        let beat = nightjar_policy::channel_scan::Beat {
            apart_ms: 225,
            returns_ms: 5_013,
            pause_ms: 28,
        };
        for n in 0..8 {
            let channel_scan = Some(beat);
            doctor.add(&Stats {
                channel_scan,
                ..tick(n * 1000, 0.0)
            });
        }
        let mut report = doctor.report(7000);
        assert_eq!(report.findings, [Finding::Periodic]);
        let text = summary(&report, false).unwrap();
        assert!(
            text.contains(
                "About every 5 s the Wi-Fi pauses several times, for about 28 ms each time."
            ),
            "{text}"
        );
        assert!(!text.contains("Repeating stalls"), "{text}");
        assert!(log_line(&report).ends_with("28 ms every 5013 ms, 225 ms apart"));
        // The router's part is not this device's: only stalls of its own rhythm name a setting here.
        assert_eq!(scan_hint(&report, true, Platform::Windows), None);
        report.stall_period_ms = 120_000;
        let hint = scan_hint(&report, true, Platform::Windows).unwrap();
        assert!(hint.contains("Roaming Aggressiveness"), "{hint}");
        assert_eq!(scan_hint(&report, false, Platform::Windows), None);
        let both = report_text(&report);
        assert!(both.contains("About every 5 s") && both.contains("Repeating stalls"));
    }

    #[test]
    fn the_report_reads_in_german_with_decimal_commas() {
        set(Lang::De);
        let mut doctor = Doctor::default();
        for n in 1..=7 {
            doctor.add(&Stats {
                host_p95_ms: Some(30.0),
                received_fps: Some(45.0),
                host_includes_send: true,
                ..tick(n * 1000, 2.5)
            });
        }
        let text = report_text(&doctor.report(7000));
        assert!(text.contains("Bildverlust: 2,5 %"), "{text}");
        assert!(text.contains("Host bis Netzwerk p95: 30,0 ms"), "{text}");
        assert!(
            text.contains("PC: Die langsameren Bilder des PCs"),
            "{text}"
        );
        assert_eq!(period(150_000), "2,5 min");
        assert_eq!(period(120_400), "2 min");
        assert_eq!(period(45_000), "45 s");
    }

    #[test]
    fn a_trial_lowers_by_a_fifth_and_undoes_to_the_live_rate_it_left() {
        set(Lang::En);
        let mut trial = BitrateTrial::default();
        let asked = std::cell::Cell::new(0);
        let outcome = run_trial(
            trial,
            false,
            || Ok(20_000),
            |kbps| {
                asked.set(kbps);
                Ok(kbps)
            },
        );
        assert_eq!(asked.get(), 16_000);
        assert_eq!(
            finished(&mut trial, outcome),
            (Some(16_000), "PC applied 16.0 Mbps".to_owned())
        );
        assert_eq!(
            trial.offer(false, 16_000, true, false, false),
            TrialOffer::Undo
        );
        let outcome = run_trial(
            trial,
            true,
            || Ok(16_000),
            |kbps| {
                asked.set(kbps);
                Ok(kbps)
            },
        );
        assert_eq!(asked.get(), 20_000);
        assert_eq!(
            finished(&mut trial, outcome),
            (Some(20_000), "PC applied 20.0 Mbps".to_owned())
        );
        assert_eq!(trial, BitrateTrial::default());
    }

    #[test]
    fn a_refused_or_failed_trial_says_why_and_never_asks_the_host() {
        set(Lang::En);
        let never = |_: u32| -> Result<u32, String> { panic!("the host must not be asked") };
        let mut trial = BitrateTrial::default();
        let unavailable = run_trial(trial, false, || Ok(0), never);
        assert_eq!(
            unavailable.result,
            Err(TrialError::Refused(TrialRefused::Unavailable))
        );
        assert!(
            finished(&mut trial, unavailable)
                .1
                .contains("did not report its current encoder bitrate")
        );
        let minimum = run_trial(trial, false, || Ok(400), never);
        assert_eq!(
            finished(&mut trial, minimum),
            (
                Some(400),
                "The encoder is already at the minimum trial bitrate. No change was made."
                    .to_owned()
            )
        );
        let failed = run_trial(
            trial,
            false,
            || Err("The PC does not allow bitrate changes.".into()),
            never,
        );
        assert_eq!(
            finished(&mut trial, failed),
            (None, "The PC does not allow bitrate changes.".to_owned())
        );
        // Something else changed the bitrate after a trial: undo keeps that change.
        trial.applied(false, 20_000, 16_000);
        let replaced = run_trial(trial, true, || Ok(12_000), never);
        let (kbps, text) = finished(&mut trial, replaced);
        assert_eq!(kbps, Some(12_000));
        assert!(text.contains("Undo was cancelled"), "{text}");
        assert_eq!(trial, BitrateTrial::default());
        // A host that applies something else is the trial's bitrate from then on.
        let outcome = run_trial(trial, false, || Ok(10_000), |_| Ok(8_500));
        finished(&mut trial, outcome);
        assert_eq!((trial.original_kbps(), trial.trial_kbps()), (10_000, 8_500));
        let failed_set = run_trial(trial, true, || Ok(8_500), |_| Err("timed out".into()));
        assert_eq!(
            finished(&mut trial, failed_set),
            (None, "timed out".to_owned())
        );
        assert_eq!(
            trial.trial_kbps(),
            8_500,
            "a failed request keeps the trial to undo later"
        );
    }

    #[test]
    fn the_report_follows_why_the_stream_ended() {
        set(Lang::De);
        assert_eq!(after_stream(None, None), None);
        assert_eq!(
            after_stream(None, Some("Netzwerk".into())),
            Some(("Warum hat der Stream geruckelt?", "Netzwerk".to_owned()))
        );
        // The reason is translated before the report joins it; the dialog cannot translate both at once.
        let reason = "No complete picture arrived from the PC.";
        let (title, body) = after_stream(Some(reason.into()), Some("Netzwerk".into())).unwrap();
        assert_eq!(title, "Der Stream wurde beendet");
        assert_eq!(body, format!("{}\n\nNetzwerk", tr(reason)));
        assert_ne!(tr(reason), reason, "the reason has a German text");
        assert_eq!(
            after_stream(Some(reason.into()), None),
            Some(("Der Stream wurde beendet", tr(reason).to_owned()))
        );
    }
}
