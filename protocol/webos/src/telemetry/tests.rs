//! Visible-only collection, negotiated timing sources and statistics output.
use super::*;

#[test]
fn old_hosts_receive_no_requests_and_closing_unsubscribes() {
    use nightjar_core::control::ClientMessage;
    let collector = Collector::default();
    let mut display = None;
    for enabled in [true, false] {
        collector.sync(
            &mut display,
            enabled,
            |_| false,
            |_| panic!("unadvertised request"),
        );
        assert_eq!(collector.begin_probe(500_000), None);
    }
    let mut sent = Vec::new();
    for (visible, requests) in [
        (false, 0),
        (false, 0),
        (true, 2),
        (true, 2),
        (false, 4),
        (false, 4),
    ] {
        collector.sync(
            &mut display,
            visible,
            |_| true,
            |message| {
                sent.push(match message {
                    ClientMessage::HostTimingRequest(r) => r.enabled,
                    ClientMessage::PipelineRatesRequest(r) => r.enabled,
                    _ => panic!("unexpected message"),
                })
            },
        );
        assert_eq!(collector.enabled(), visible);
        assert_eq!(display.is_some(), visible);
        assert_eq!(collector.next_probe_in(500_000).is_some(), visible);
        assert_eq!(sent.len(), requests);
    }
    assert_eq!(sent, [true, true, false, false]);
}

#[test]
fn statistics_own_clock_probes_reports_and_frame_samples_only_while_visible() {
    use nightjar_core::video::Frame;
    let shared = Collector::default();
    shared.capture_timing(true);
    assert_eq!(shared.next_probe_in(1_000_000), None);
    assert_eq!(shared.begin_probe(1_000_000), None);
    shared.record_frame(&Frame::default(), 0, 0);
    assert!(shared.active.lock().unwrap().is_none());
    shared.set_enabled(true, true);
    assert_eq!(shared.begin_probe(1_000_000), Some(ClockProbe::ClockSync));
    shared.accept_clock_sync(
        &ClockSyncReply {
            sequence: 1,
            client_us: 1_000_000,
            host_receive_us: 200,
            host_send_us: 200,
        },
        1_000_400,
    );

    let frame = Frame {
        number: 1,
        rtp_timestamp: 9_000, // 100_000 us on host clock -> 1_100_000 us client clock
        capture_start_host_us: 60_100_000, // different epoch, ignored under ClockSync
        receive_time_us: 1_104_000,
        enqueue_time_us: 1_108_600,
        ..Frame::default()
    };
    shared.record_frame(&frame, 1_108_900, 1_109_000);

    {
        let active = shared.active.lock().unwrap();
        // Statistics refresh holds the lock. A busy collector drops just this sample.
        shared.record_frame(&frame, 1_108_900, 1_109_000);
        assert_eq!(active.as_ref().unwrap().timing.frames, 1);
    }
    let summary = shared
        .with_active(|a| a.timing.summary())
        .flatten()
        .unwrap();
    let c2s = summary
        .capture_to_submit
        .expect("clock-synced capture_to_submit");
    assert!((c2s.p50_ms - 9.0).abs() < 0.25, "c2s={}", c2s.p50_ms);
    assert!(
        shared
            .with_active(|a| a.clock.stats(1_109_000))
            .flatten()
            .is_some()
    );

    shared.record_host_timing(&[(
        HostTiming {
            frame: 1,
            host_us: 8_100,
            queue_us: 300,
            encode_us: 3_300,
            send_us: 4_500,
        },
        None,
    )]);
    let hs = shared.with_active(|a| a.host.summary()).flatten().unwrap();
    assert!((hs.encode.p50_ms - 3.3).abs() < 0.15);
    assert!((hs.send.p50_ms - 4.5).abs() < 0.15);

    let report = PipelineRatesReport {
        window_ms: 1000,
        short_window: false,
        source_mhz: 120_000,
        capture_mhz: 120_000,
        submit_mhz: 120_000,
        output_mhz: 120_000,
        repeat_mhz: 0,
        drawing_p50_us: 1_000,
        drawing_p95_us: 2_000,
    };
    shared.set_pipeline_rates(report);
    let mut display = Display::default();
    display.sample(&shared, false);
    assert_eq!(display.rates, Some(report));
    let mut lines = Vec::new();
    display.lines(&mut lines).unwrap();
    assert!(lines.iter().any(|(_, v)| v.contains("p50/p95/p99")));
    shared.set_enabled(false, true);
    shared.set_pipeline_rates(report);
    shared.record_frame(&frame, 1_108_900, 1_109_000);
    assert!(shared.active.lock().unwrap().is_none());
    assert_eq!(shared.next_probe_in(2_000_000), None);
    assert_eq!(shared.begin_probe(2_000_000), None);
    shared.set_enabled(true, false);
    assert_eq!(
        shared.begin_probe(3_000_000),
        Some(ClockProbe::CaptureClock)
    );
    assert_eq!(shared.with_active(|a| a.timing.frames), Some(0));
    assert_eq!(shared.with_active(|a| a.rates), Some(None));
}

#[test]
fn histogram_percentiles_and_merge_across_tiers() {
    let mut h = Histogram::default();
    let storage = h.storage_ptr();
    // 100 samples: 51 at 450 us (tier 0), 44 at 4_600 us (tier 1), 5 at 25_000 us (tier 2)
    // Nearest-rank indices over 0..=99: p50=50 -> 0.45 ms, p95=94 -> 4.6 ms, p99=98 -> 25 ms.
    for _ in 0..51 {
        h.record(450);
    }
    for _ in 0..44 {
        h.record(4_600);
    }
    for _ in 0..5 {
        h.record(25_000);
    }
    let s = h.stats().expect("stats");
    assert_eq!(storage, h.storage_ptr());
    assert_eq!(s.count, 100);
    assert!((s.p50_ms - 0.45).abs() < 0.02, "p50={}", s.p50_ms);
    assert!((s.p95_ms - 4.6).abs() < 0.11, "p95={}", s.p95_ms);
    assert!((s.p99_ms - 25.0).abs() < 1.1, "p99={}", s.p99_ms);
    assert!((s.max_ms - 25.0).abs() < 0.01);
    assert!(s.p50_ms <= s.p95_ms && s.p95_ms <= s.p99_ms && s.p99_ms <= s.max_ms);

    // Merging preserves counts and extremes.
    let mut merged = Histogram::default();
    merged.merge_from(&h);
    let mut tail = Histogram::default();
    tail.record(500_000); // clamped to top bucket, exact max preserved
    merged.merge_from(&tail);
    let ms = merged.stats().expect("merged stats");
    assert_eq!(ms.count, 101);
    assert!((ms.max_ms - 500.0).abs() < 0.01);
    assert!(ms.p99_ms <= ms.max_ms);
}

#[test]
fn clock_sync_uses_rtp_clock_and_ignores_capture_header_epoch_mismatch() {
    let mut state = ClockSyncState::default();
    state.configure(true, true);
    assert_eq!(state.mode(), ClockMode::ClockSync);
    assert_eq!(state.begin_probe(1_000_000), Some(ClockProbe::ClockSync));

    // Client clock is +1_000_000 us ahead of the host's 0x5537 RTP epoch; RTT is 400 us.
    let reply = ClockSyncReply {
        sequence: 1,
        client_us: 1_000_000,
        host_receive_us: 200,
        host_send_us: 200,
    };
    assert!(state.accept_clock_sync(&reply, 1_000_400));

    // Frame captured at host_rtp = 100_000 us (9_000 ticks at 90 kHz), submitted at
    // client_us = 1_109_500 us -> true capture_to_submit = 9_500 us.
    // Deliberately pass a mismatched capture_start_host_us (60 s ahead, like Moonshine's
    // separate capture_timing epoch) to verify ClockSync pairs strictly with RTP.
    let e2e = state
        .record_submit(1, 9_000, 60_100_000, 1_109_500)
        .expect("e2e latency");
    assert!(
        (9_200..=9_800).contains(&e2e),
        "expected ~9.5 ms e2e, got {e2e} us"
    );
    let stats = state.stats(1_109_500).expect("capture latency stats");
    assert!(!stats.display_confirmed);
    assert!((9_200..=9_800).contains(&stats.median_us));
    assert!(stats.uncertainty_us >= 200);
}

#[test]
fn capture_timing_fallback_uses_capture_header_timestamps() {
    let mut state = ClockSyncState::default();
    state.configure(false, true);
    assert_eq!(state.mode(), ClockMode::CaptureTiming);
    assert_eq!(state.begin_probe(2_000_000), Some(ClockProbe::CaptureClock));
    let reply = CaptureClockReply {
        client_us: 2_000_000,
        host_receive_us: 60_000_200,
        host_send_us: 60_000_200,
    };
    assert!(state.accept_capture_clock(&reply, 2_000_400));

    // Host capture was 60_050_000 us -> client 2_050_000 us; submit at 2_062_000 us -> 12 ms.
    let e2e = state
        .record_submit(1, 0, 60_050_000, 2_062_000)
        .expect("capture timing e2e");
    assert!((11_700..=12_300).contains(&e2e), "got {e2e} us");
}

#[test]
fn host_timing_and_log_accumulator_format_structured_summary() {
    let start = Instant::now();
    let mut acc = LogAccumulator::new(start);
    let mut timing = Timing::default();
    let mut host = HostTimingWindow::default();
    for i in 0..120 {
        timing.frames += 1;
        timing.arrive.record(4_600);
        timing.handoff.record(480);
        timing.submit.record(50);
        timing.capture_to_submit.record(9_200);
        host.record(
            &HostTiming {
                frame: i,
                host_us: 8_200,
                queue_us: 300,
                encode_us: 3_300,
                send_us: 4_600,
            },
            None,
        );
    }
    let c2s_stats = CaptureLatencyStats {
        display_confirmed: false,
        median_us: 9_200,
        p95_us: 9_500,
        uncertainty_us: 250,
        eligible: 120,
        displayed: 0,
    };
    let rates = PipelineRatesReport {
        window_ms: 1000,
        short_window: false,
        source_mhz: 120_000,
        capture_mhz: 120_000,
        submit_mhz: 120_000,
        output_mhz: 120_000,
        repeat_mhz: 0,
        drawing_p50_us: 1_200,
        drawing_p95_us: 2_500,
    };
    acc.add(&timing, &host, Some(c2s_stats), Some(rates));
    assert!(acc.take_if_due(start + Duration::from_secs(5)).is_none());
    let line = acc
        .take_if_due(start + Duration::from_secs(10))
        .expect("due summary");
    assert!(
        line.contains("video: timing (120 frames, ms p50/p95/p99):"),
        "{line}"
    );
    assert!(line.contains("transfer 4.60/4.60/4.60"), "{line}");
    assert!(line.contains("nightjar 0.48/0.48/0.48"), "{line}");
    assert!(line.contains("submit 0.05/0.05/0.05"), "{line}");
    assert!(
        line.contains("host 8.20/8.20/8.20 (encode 3.30/3.30/3.30, send 4.60/4.60/4.60)"),
        "{line}"
    );
    assert!(
        line.contains("capture_to_submit 9.20/9.20/9.20 (±0.3)"),
        "{line}"
    );
    assert!(
        line.contains("host_fps 120.0/120.0/120.0/120.0/0.0"),
        "{line}"
    );
    assert_eq!(
        format_pipeline_rates(&rates),
        "120.0 source, 120.0 captured, 120.0 encoded, 120.0 sent, 0.0 repeated fps"
    );
    assert_eq!(
        format_drawing_wait(&rates).as_deref(),
        Some("50% under 1.2 ms, 95% under 2.5 ms")
    );
}
