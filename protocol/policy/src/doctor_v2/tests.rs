//! The doctor's verdicts on synthetic reports and host snapshots, and its upscaler rules.
use super::*;
use rubylight_native_api::doctor::{ActiveTrial, EligibleRemedy, HostStages, StageTimes};

fn report(findings: &[Finding]) -> Report {
    Report {
        findings: findings.to_vec(),
        samples: 20,
        recent: true,
        worst_loss_percent: 0.0,
        worst_decode_ms: 3.0,
        worst_host_p95_ms: 6.0,
        worst_display_p95_ms: 4.0,
        stalls: 0,
        stall_period_ms: 0,
        host_includes_send: true,
        late_samples: 0,
        channel_scan: None,
    }
}

fn stream() -> StreamFacts {
    StreamFacts {
        width: 2560,
        height: 1440,
        fps: 120,
        hdr: false,
        ten_bit: false,
        pyrowave: false,
        packed_from_memory: false,
        screen_width: 2560,
        screen_height: 1440,
    }
}

fn device(platform: Platform) -> DeviceFacts {
    DeviceFacts {
        platform,
        constrained: false,
        metalfx: false,
        upscaler: ActiveUpscaler::Off,
        receive_buffer: None,
        wireless: false,
        wifi_keepawake_active: false,
    }
}

const CAN: Abilities = Abilities {
    bitrate: true,
    live_kbps: 45_000,
    resize: true,
    wifi_keepawake: false,
};

/// The host's snapshot with `late` of 1800 pictures late, most time lost in `stage`.
fn host(stage: HostStage, late: u64, step_down: bool) -> DoctorSnapshot {
    let mut lost = StageTimes::default();
    match stage {
        HostStage::Encode => lost.encode = 640_000,
        HostStage::Send => lost.send = 300_000,
        _ => lost.capture = 100_000,
    }
    DoctorSnapshot {
        schema_version: 1,
        session_active: true,
        caller_is_owner: true,
        window_seconds: 30,
        encoder: None,
        host_stages: Some(HostStages {
            pictures: 1800,
            late_pictures: late,
            dominant_stage: Some(stage),
            lost_us: lost,
            pipeline_rates: None,
        }),
        active_trials: Vec::new(),
        eligible_remedies: vec![EligibleRemedy {
            id: RemedyId::BitrateStepdown,
            configurable: step_down,
            target_kbps: step_down.then_some(36_000),
            display: None,
            reason: None,
            message: None,
        }],
        problems: Vec::new(),
    }
}

#[test]
fn a_picture_that_stands_still_is_named_instead_of_asking_to_play_on() {
    assert_eq!(frozen(None), None, "before the first picture");
    assert_eq!(frozen(Some(FROZEN_MS - 1)), None);
    let d = frozen(Some(12_400)).expect("frozen");
    assert_eq!(
        (d.cause, d.key),
        (RootCause::Frozen, KeyNumber::NoPicture { seconds: 12 })
    );
    assert!(d.remedies.is_empty() && d.advice.is_empty());
}

#[test]
fn the_first_seconds_and_a_clean_stream_offer_nothing() {
    let gathering = Report {
        samples: 2,
        ..report(&[Finding::Host])
    };
    let d = diagnose(
        &gathering,
        None,
        &stream(),
        &device(Platform::Windows),
        &CAN,
    );
    assert_eq!((d.cause, d.remedies.len()), (RootCause::Gathering, 0));
    let stale = Report {
        recent: false,
        ..report(&[Finding::Network])
    };
    assert_eq!(
        diagnose(&stale, None, &stream(), &device(Platform::Windows), &CAN).cause,
        RootCause::Gathering
    );
    let clean = diagnose(
        &report(&[]),
        Some(&host(HostStage::Encode, 2, true)),
        &stream(),
        &device(Platform::Windows),
        &CAN,
    );
    assert_eq!(
        (clean.cause, clean.stage),
        (RootCause::Healthy, Stage::None)
    );
    assert!(clean.remedies.is_empty() && clean.advice.is_empty());
    assert!(clean.host_measured);
}

#[test]
fn ios_prefers_metalfx_when_available_and_falls_back_to_sgsr1() {
    let small = StreamFacts {
        width: 1920,
        height: 1080,
        screen_width: 2732,
        screen_height: 2048,
        ..stream()
    };
    let ios_fx = DeviceFacts {
        metalfx: true,
        ..device(Platform::Ios)
    };
    assert_eq!(
        recommend_upscaler(&small, &ios_fx, small.width, small.height),
        Ok(RecommendedUpscaler::MetalFx)
    );
    let ios_no_fx = DeviceFacts {
        metalfx: false,
        ..device(Platform::Ios)
    };
    assert_eq!(
        recommend_upscaler(&small, &ios_no_fx, small.width, small.height),
        Ok(RecommendedUpscaler::Sgsr1)
    );
}

#[test]
fn an_encoder_that_falls_behind_is_the_host_not_the_network() {
    // Frames also arrived bunched: the host's own report names its encoder.
    let r = Report {
        late_samples: 12,
        ..report(&[Finding::Bursts, Finding::Host])
    };
    let d = diagnose(
        &r,
        Some(&host(HostStage::Encode, 94, true)),
        &stream(),
        &device(Platform::Windows),
        &CAN,
    );
    assert_eq!(
        (d.cause, d.stage),
        (RootCause::HostOverload, Stage::HostEncode)
    );
    assert_eq!(
        d.key,
        KeyNumber::HostLost {
            stage: HostStageName::Encode,
            lost_ms: 640.0,
            late: 94,
            pictures: 1800
        }
    );
    // 1440p on a 1440p screen steps to 85 %, and FSR 1 keeps it sharp on a desktop GPU.
    assert_eq!(
        d.remedies,
        [Remedy::ResolutionStepdown {
            width: 2176,
            height: 1224,
            upscaler: RecommendedUpscaler::Fsr1
        }]
    );
    assert!(d.advice.contains(&Advice::UseUpscaler {
        upscaler: RecommendedUpscaler::Fsr1
    }));
    assert!(d.advice.contains(&Advice::EaseThePc));
    // Without the host's report, its long present-to-sent time still names the PC.
    let alone = diagnose(
        &report(&[Finding::Host]),
        None,
        &stream(),
        &device(Platform::Windows),
        &CAN,
    );
    assert_eq!(alone.cause, RootCause::HostOverload);
    assert!(matches!(alone.key, KeyNumber::HostP95 { .. }));
}

#[test]
fn a_host_that_measured_itself_has_the_last_word_on_its_speed() {
    let judge = |host: Option<DoctorSnapshot>| {
        diagnose(
            &report(&[Finding::Host]),
            host.as_ref(),
            &stream(),
            &device(Platform::Android),
            &CAN,
        )
    };
    let fine = judge(Some(host(HostStage::Encode, 2, true)));
    assert_eq!(fine.cause, RootCause::Healthy);
    assert!(fine.host_measured && fine.remedies.is_empty());
    let slow = judge(Some(host(HostStage::Encode, 94, true)));
    assert_eq!(slow.cause, RootCause::HostOverload);
    assert!(matches!(slow.key, KeyNumber::HostLost { late: 94, .. }));
    // Late pictures without a stage to name, no pictures measured, no report: the long time counts.
    let unnamed = host(HostStage::Unknown, 94, true);
    let mut nothing = host(HostStage::Encode, 0, true);
    nothing.host_stages.as_mut().unwrap().pictures = 0;
    for other in [Some(unnamed), Some(nothing), None] {
        let d = judge(other);
        assert_eq!(d.cause, RootCause::HostOverload);
        assert!(matches!(d.key, KeyNumber::HostP95 { .. }));
    }
}

#[test]
fn a_few_late_host_pictures_are_no_host_finding() {
    let r = Report {
        worst_loss_percent: 6.0,
        ..report(&[Finding::Network])
    };
    let d = diagnose(
        &r,
        Some(&host(HostStage::Encode, 10, true)),
        &stream(),
        &device(Platform::Android),
        &CAN,
    );
    assert_eq!(
        (d.cause, d.stage),
        (RootCause::NetworkJitter, Stage::Network)
    );
    assert_eq!(d.key, KeyNumber::LossPercent { percent: 6.0 });
    assert_eq!(
        d.remedies,
        [Remedy::BitrateStepdown {
            target_kbps: 36_000,
            on_host: true
        }]
    );
    assert_eq!(d.advice, [Advice::WiredOrQuieterWifi]);
}

#[test]
fn wifi_bursts_and_scans_name_the_network_with_their_numbers() {
    let r = Report {
        late_samples: 9,
        stalls: 6,
        stall_period_ms: 120_000,
        ..report(&[Finding::Bursts, Finding::Periodic])
    };
    // A host without the doctor: the classic trial.
    let d = diagnose(&r, None, &stream(), &device(Platform::Linux), &CAN);
    assert_eq!(d.cause, RootCause::NetworkJitter);
    assert_eq!(d.key, KeyNumber::LateSeconds { late: 9, of: 20 });
    assert_eq!(
        d.remedies,
        [Remedy::BitrateStepdown {
            target_kbps: 36_000,
            on_host: false
        }]
    );
    assert_eq!(
        d.advice,
        [
            Advice::PeriodicScans {
                period_ms: 120_000,
                stalls: 6
            },
            Advice::WiredOrQuieterWifi
        ]
    );
    assert!(!d.host_measured);
    // The PC's own send stage: the PC's network adapter, not the Wi-Fi.
    let sending = diagnose(
        &report(&[]),
        Some(&host(HostStage::Send, 90, true)),
        &stream(),
        &device(Platform::Linux),
        &CAN,
    );
    assert_eq!(
        (sending.cause, sending.stage),
        (RootCause::NetworkJitter, Stage::HostSend)
    );
    assert_eq!(sending.advice, [Advice::EaseThePc]);
}

#[test]
fn a_router_that_leaves_its_channel_gets_its_own_advice() {
    let router = Report {
        late_samples: 9,
        channel_scan: Some(crate::channel_scan::Beat {
            apart_ms: 225,
            returns_ms: 5_000,
            pause_ms: 28,
        }),
        ..report(&[Finding::Bursts, Finding::Periodic])
    };
    let wifi = DeviceFacts {
        wireless: true,
        ..device(Platform::Linux)
    };
    let can = Abilities {
        wifi_keepawake: true,
        ..CAN
    };
    let named = Advice::RouterScan {
        returns_ms: 5_000,
        pause_ms: 28,
    };
    let d = diagnose(&router, None, &stream(), &wifi, &can);
    assert_eq!(d.cause, RootCause::NetworkJitter);
    // This device's Wi-Fi is not what sleeps, and no setting of it helps.
    assert!(!d.remedies.contains(&Remedy::WifiKeepAwake));
    assert_eq!(d.advice, [named, Advice::WiredOrQuieterWifi]);
    // This device's own rhythm, beside the router's: its settings, only on Wi-Fi.
    let both = Report {
        stalls: 6,
        stall_period_ms: 120_000,
        ..router
    };
    let scans = Advice::PeriodicScans {
        period_ms: 120_000,
        stalls: 6,
    };
    let stop = Advice::StopScans {
        platform: Platform::Linux,
    };
    let d = diagnose(&both, None, &stream(), &wifi, &can);
    assert_eq!(d.advice, [named, scans, stop, Advice::WiredOrQuieterWifi]);
    let d = diagnose(&both, None, &stream(), &device(Platform::Linux), &can);
    assert_eq!(d.advice, [named, scans, Advice::WiredOrQuieterWifi]);
}

#[test]
fn a_short_receive_buffer_names_its_numbers_and_the_linux_command() {
    let r = Report {
        worst_loss_percent: 1.2,
        ..report(&[])
    };
    let mut linux = device(Platform::Linux);
    linux.receive_buffer = Some((212_992, 4 << 20));
    let d = diagnose(&r, None, &stream(), &linux, &CAN);
    assert_eq!(
        (d.cause, d.stage),
        (RootCause::ReceiveBufferShort, Stage::Network)
    );
    assert_eq!(
        d.key,
        KeyNumber::ReceiveBuffer {
            granted_kib: 208,
            asked_kib: 4096
        }
    );
    assert_eq!(
        d.advice,
        [Advice::RaiseReceiveBuffer {
            asked_bytes: 4 << 20,
            linux_command: true
        }]
    );
    let mut windows = linux;
    windows.platform = Platform::Windows;
    let d = diagnose(&r, None, &stream(), &windows, &CAN);
    assert_eq!(
        d.advice,
        [Advice::RaiseReceiveBuffer {
            asked_bytes: 4 << 20,
            linux_command: false
        }]
    );
    // No loss: the short buffer is not what the player sees.
    assert_eq!(
        diagnose(&report(&[]), None, &stream(), &linux, &CAN).cause,
        RootCause::Healthy
    );
}

#[test]
fn a_slow_decoder_names_full_chroma_and_steps_down() {
    // #80: packed 4:4:4 copied through memory at 100 fps.
    let r = Report {
        worst_decode_ms: 80.8,
        ..report(&[Finding::Decoder])
    };
    let s = StreamFacts {
        fps: 100,
        packed_from_memory: true,
        ..stream()
    };
    let d = diagnose(
        &r,
        Some(&host(HostStage::Encode, 0, true)),
        &s,
        &device(Platform::Android),
        &CAN,
    );
    assert_eq!(
        (d.cause, d.stage),
        (RootCause::DecodePressure, Stage::Decode)
    );
    assert_eq!(
        d.key,
        KeyNumber::DecodeMs {
            ms: 80.8,
            budget_ms: 10.0
        }
    );
    assert_eq!(d.advice, [Advice::FullChromaOff, Advice::LowerFrameRate]);
    assert_eq!(
        d.remedies,
        [Remedy::ResolutionStepdown {
            width: 2176,
            height: 1224,
            upscaler: RecommendedUpscaler::Sgsr1
        }]
    );
    let hot = diagnose(
        &report(&[Finding::Heat]),
        None,
        &stream(),
        &device(Platform::Android),
        &CAN,
    );
    assert!(hot.advice.contains(&Advice::CoolDown));
    // Thermal pressure without decode samples (`worst_decode_ms < 0.0`) emits KeyNumber::None.
    let hot_no_decode = diagnose(
        &Report {
            worst_decode_ms: -1.0,
            ..report(&[Finding::Heat])
        },
        None,
        &stream(),
        &device(Platform::Android),
        &CAN,
    );
    assert_eq!(hot_no_decode.cause, RootCause::DecodePressure);
    assert_eq!(hot_no_decode.key, KeyNumber::None);
    // Bitrate stepdown is omitted once live_kbps is already at or below TRIAL_FLOOR_KBPS.
    let at_floor = Abilities {
        live_kbps: rubylight_native_api::doctor::TRIAL_FLOOR_KBPS,
        ..CAN
    };
    let net_at_floor = diagnose(
        &Report {
            worst_loss_percent: 4.0,
            ..report(&[Finding::Network])
        },
        None,
        &stream(),
        &device(Platform::Android),
        &at_floor,
    );
    assert!(net_at_floor.remedies.is_empty());
    // A host that cannot change the stream's mode gets the advice alone.
    let fixed = Abilities {
        resize: false,
        ..CAN
    };
    assert!(
        diagnose(&r, None, &s, &device(Platform::Android), &fixed)
            .remedies
            .is_empty()
    );
}

#[test]
fn late_presentation_judges_the_upscaler() {
    let r = report(&[Finding::Presentation]);
    let small = StreamFacts {
        width: 1920,
        height: 1080,
        ..stream()
    };
    let mut d = device(Platform::Windows);
    d.upscaler = ActiveUpscaler::Fsr1;
    let fsr = diagnose(&r, None, &small, &d, &CAN);
    assert_eq!(
        (fsr.cause, fsr.stage),
        (RootCause::DisplayPacing, Stage::Present)
    );
    assert_eq!(fsr.advice, [Advice::FramePacing]);
    assert_eq!(
        fsr.upscaler,
        UpscalerVerdict::TooCostly {
            lighter: RecommendedUpscaler::Sgsr1
        }
    );
    d.upscaler = ActiveUpscaler::Sgsr1;
    assert_eq!(
        diagnose(&r, None, &small, &d, &CAN).upscaler,
        UpscalerVerdict::TooCostly {
            lighter: RecommendedUpscaler::None
        }
    );
    // A stream as large as the screen: the upscaler only costs.
    assert_eq!(
        judge_upscaler(&stream(), &d, RootCause::Healthy),
        UpscalerVerdict::NotNeeded
    );
    assert_eq!(
        judge_upscaler(&small, &d, RootCause::Healthy),
        UpscalerVerdict::Fine
    );
    let hdr = StreamFacts { hdr: true, ..small };
    // Desktop shader upscalers (FSR 1 / SGSR 1) support HDR; Android GLES and macOS MetalFX do not.
    assert_eq!(
        judge_upscaler(&hdr, &d, RootCause::Healthy),
        UpscalerVerdict::Fine
    );
    let mut android = device(Platform::Android);
    android.upscaler = ActiveUpscaler::Sgsr1;
    assert_eq!(
        judge_upscaler(&hdr, &android, RootCause::Healthy),
        UpscalerVerdict::Blocked {
            blocker: UpscaleBlocker::Hdr
        }
    );
    let mut mac_mfx = device(Platform::MacOs);
    mac_mfx.metalfx = true;
    mac_mfx.upscaler = ActiveUpscaler::MetalFx;
    assert_eq!(
        judge_upscaler(&hdr, &mac_mfx, RootCause::Healthy),
        UpscalerVerdict::Blocked {
            blocker: UpscaleBlocker::Hdr
        }
    );
}

#[test]
fn upscaler_choices_are_spatial_and_metalfx_only_on_macos() {
    let small = StreamFacts {
        width: 1920,
        height: 1080,
        ..stream()
    };
    let mut every = Vec::new();
    for platform in [
        Platform::Android,
        Platform::Windows,
        Platform::Linux,
        Platform::MacOs,
    ] {
        for (constrained, metalfx) in [(false, false), (false, true), (true, false), (true, true)] {
            for (hdr, ten_bit, pyrowave) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                let s = StreamFacts {
                    hdr,
                    ten_bit,
                    pyrowave,
                    ..small
                };
                let d = DeviceFacts {
                    constrained,
                    metalfx,
                    ..device(platform)
                };
                let pick = recommend_upscaler(&s, &d, s.width, s.height);
                if let Ok(RecommendedUpscaler::MetalFx) = pick {
                    assert!(platform == Platform::MacOs && metalfx && !hdr && !pyrowave);
                }
                if platform == Platform::Android && (hdr || ten_bit || pyrowave) {
                    assert!(pick.is_err());
                } else {
                    assert!(
                        pick.is_ok(),
                        "{platform:?} {hdr} {ten_bit} {pyrowave}: {pick:?}"
                    );
                }
                every.push(format!("{pick:?}"));
            }
        }
    }
    assert_eq!(
        recommend_upscaler(
            &small,
            &DeviceFacts {
                metalfx: true,
                ..device(Platform::MacOs)
            },
            1920,
            1080
        ),
        Ok(RecommendedUpscaler::MetalFx)
    );
    assert_eq!(
        recommend_upscaler(&small, &device(Platform::Android), 1920, 1080),
        Ok(RecommendedUpscaler::Sgsr1)
    );
    assert_eq!(
        recommend_upscaler(
            &small,
            &DeviceFacts {
                constrained: true,
                ..device(Platform::Windows)
            },
            1920,
            1080
        ),
        Ok(RecommendedUpscaler::Sgsr1)
    );
    assert_eq!(
        recommend_upscaler(&stream(), &device(Platform::Windows), 2560, 1440),
        Err(UpscaleBlocker::NoUpscale)
    );
    // No verdict, remedy or advice ever names a retired or experimental upscaler.
    let r = report(&[Finding::Presentation, Finding::Decoder]);
    for platform in [
        Platform::Android,
        Platform::Windows,
        Platform::Linux,
        Platform::MacOs,
    ] {
        let json =
            serde_json::to_string(&diagnose(&r, None, &small, &device(platform), &CAN)).unwrap();
        every.push(json);
    }
    let all = every.join(" ").to_lowercase();
    for word in ["sgsr2", "sgsr 2", "temporal", "experimental"] {
        assert!(!all.contains(word), "{word}");
    }
}

#[test]
fn wifi_bursts_prioritize_keepawake_remedy_on_wireless_and_stay_quiet_on_wired() {
    let bursts = Report {
        late_samples: 12,
        ..report(&[Finding::Bursts])
    };
    let can_ka = Abilities {
        wifi_keepawake: true,
        ..CAN
    };
    // Wired device never gets Keep Wi-Fi awake remedy or advice.
    let wired = diagnose(
        &bursts,
        None,
        &stream(),
        &device(Platform::Windows),
        &can_ka,
    );
    assert_eq!(wired.cause, RootCause::NetworkJitter);
    assert!(!wired.remedies.contains(&Remedy::WifiKeepAwake));
    assert!(!wired.advice.contains(&Advice::WifiKeepAwake));

    // Wireless device with bunched frames puts Keep Wi-Fi awake BEFORE bitrate step-down.
    let wireless = DeviceFacts {
        wireless: true,
        ..device(Platform::Android)
    };
    let offered = diagnose(&bursts, None, &stream(), &wireless, &can_ka);
    assert_eq!(offered.remedies.first(), Some(&Remedy::WifiKeepAwake));
    assert!(offered.remedies.len() == 2);
    // The press is for this stream: the advice beside it says where the setting is.
    assert!(offered.advice.contains(&Advice::WifiKeepAwake));

    // Without live remedy eligibility (e.g. older host or guest), advise the setting when not active.
    let advised = diagnose(&bursts, None, &stream(), &wireless, &CAN);
    assert!(!advised.remedies.contains(&Remedy::WifiKeepAwake));
    assert!(advised.advice.contains(&Advice::WifiKeepAwake));

    // Once keep-awake is already active, neither redundant remedy nor redundant advice appears.
    let active = DeviceFacts {
        wifi_keepawake_active: true,
        ..wireless
    };
    let quiet = diagnose(&bursts, None, &stream(), &active, &CAN);
    assert!(!quiet.remedies.contains(&Remedy::WifiKeepAwake));
    assert!(!quiet.advice.contains(&Advice::WifiKeepAwake));

    // A trial that helped: nothing is wrong any more, and the card still says how to keep it.
    let mut pc = host(HostStage::Send, 0, true);
    pc.active_trials = vec![ActiveTrial {
        trial_id: "t-ka-1".into(),
        remedy: RemedyId::WifiKeepAwake,
        previous_value: 0,
        applied_value: 2,
        can_undo: true,
    }];
    let kept = diagnose(&report(&[]), Some(&pc), &stream(), &active, &CAN);
    assert_eq!(kept.cause, RootCause::Healthy);
    assert_eq!(kept.advice, [Advice::WifiKeepAwake]);

    // Plain network loss without bursts still offers bitrate first, then Keep Wi-Fi awake.
    let loss = Report {
        worst_loss_percent: 4.0,
        ..report(&[Finding::Network])
    };
    let ordered = diagnose(&loss, None, &stream(), &wireless, &can_ka);
    assert!(matches!(
        ordered.remedies.as_slice(),
        [Remedy::BitrateStepdown { .. }, Remedy::WifiKeepAwake]
    ));
}

/// From the arrivals to the offer, with the numbers a Galaxy Fold 7 logged for Samsung's Scheduled PM
/// (8192/40960 us): the radio is awake for the first 8.2 of every 41 ms, and what comes later waits
/// for the next cycle. A 30 fps game is not found: each picture is then only 7.6 ms later than the
/// one before, until one is early.
#[test]
fn a_radio_that_sleeps_through_most_of_every_41_ms_gets_the_offer() {
    const CYCLE_US: u64 = 40_960;
    const AWAKE_US: u64 = 8_192;
    let wireless = DeviceFacts {
        wireless: true,
        ..device(Platform::Android)
    };
    let can = Abilities {
        wifi_keepawake: true,
        ..CAN
    };
    for (game, fps) in [(40, 60), (60, 60), (60, 120), (120, 120)] {
        for sleeps in [true, false] {
            let mut late = crate::stats::LateFrames::default();
            let mut health = crate::health::StreamHealth::default();
            for frame in 0..game * 30u32 {
                let sent_us = u64::from(frame) * 1_000_000 / u64::from(game);
                let into_us = sent_us % CYCLE_US;
                let held_us = if sleeps && into_us >= AWAKE_US {
                    CYCLE_US - into_us
                } else {
                    0
                };
                let rtp = (sent_us * 90 / 1000) as u32;
                late.push(frame, rtp, 0, sent_us + held_us, fps);
                if (frame + 1) % game == 0 {
                    health.add(&crate::stats::Stats {
                        now_ms: u64::from(frame / game + 1) * 1000,
                        recent_video: true,
                        fps,
                        late_frames: Some(late.tick(None)),
                        channel_scan: late.channel_scan(),
                        ..Default::default()
                    });
                }
            }
            let report = health.report(30_000);
            let d = diagnose(&report, None, &stream(), &wireless, &can);
            let first = d.remedies.first();
            let what = format!("{game} fps in a {fps} fps stream: {report:?}");
            if sleeps {
                assert_eq!(first, Some(&Remedy::WifiKeepAwake), "{what}");
            } else {
                assert_eq!((d.cause, first), (RootCause::Healthy, None), "{what}");
            }
        }
    }
}

#[test]
fn a_step_down_follows_the_screens_steps() {
    assert_eq!(step_down(&stream()), Some((2176, 1224)));
    let at_75 = StreamFacts {
        width: 1920,
        height: 1080,
        ..stream()
    };
    assert_eq!(step_down(&at_75), Some((1708, 960)), "the 67 % step");
    // A stream larger than the screen steps to the screen's own size.
    let supersampled = StreamFacts {
        width: 3840,
        height: 2160,
        ..stream()
    };
    assert_eq!(step_down(&supersampled), Some((2560, 1440)));
    let smallest = StreamFacts {
        width: 1280,
        height: 720,
        ..stream()
    };
    assert_eq!(step_down(&smallest), None);
}

#[test]
fn the_verdict_serializes_with_stable_names() {
    let r = Report {
        worst_loss_percent: 6.0,
        ..report(&[Finding::Network])
    };
    let d = diagnose(&r, None, &stream(), &device(Platform::Android), &CAN);
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(json["cause"], "network_jitter");
    assert_eq!(json["stage"], "network");
    assert_eq!(json["key"]["kind"], "loss_percent");
    assert_eq!(json["remedies"][0]["remedy"], "bitrate_stepdown");
    assert_eq!(json["advice"][0]["advice"], "wired_or_quieter_wifi");
    assert_eq!(json["upscaler"]["verdict"], "fine");
}

#[test]
fn packet_offer_yields_to_host_decoder_buffer_and_wifi_evidence() {
    let mut device = device(Platform::Linux);
    let loss = report(&[Finding::Network]);
    for finding in [
        Finding::Decoder,
        Finding::Host,
        Finding::Periodic,
        Finding::Heat,
        Finding::Bursts,
    ] {
        let r = report(&[Finding::Network, finding]);
        let d = diagnose(&r, None, &stream(), &device, &CAN);
        assert!(!packets::eligible(&d, &r, true));
    }
    let d = diagnose(&loss, None, &stream(), &device, &CAN);
    assert!(packets::eligible(&d, &loss, false));
    let d = diagnose(
        &loss,
        Some(&host(HostStage::Send, 200, false)),
        &stream(),
        &device,
        &CAN,
    );
    assert!(!packets::eligible(&d, &loss, false));
    device.receive_buffer = Some((1024, 4096));
    let d = diagnose(&loss, None, &stream(), &device, &CAN);
    assert!(!packets::eligible(&d, &loss, false));
}
