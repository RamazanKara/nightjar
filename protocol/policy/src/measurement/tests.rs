//! Launch and replay contracts.
use super::*;

fn request() -> Request {
    let key = Key {
        device: "d".into(),
        screen: "s".into(),
        system: "os".into(),
        app: "v".into(),
        pc: "p".into(),
        network: "n".into(),
    };
    let path = Path {
        mode: Mode {
            width: 1920,
            height: 1080,
            fps: 60,
            codec: Codec::Hevc,
        },
        output: Output::Direct,
        pacing: Pacing::Balanced,
    };
    let baseline = Stream {
        path,
        kbps: 20000,
        packet_bytes: 1200,
        fec_percent: 20,
    };
    let alternative = Stream {
        path: Path {
            output: Output::Vulkan,
            ..path
        },
        ..baseline
    };
    let sample = Sample {
        path,
        frames: 90,
        decode_us: 3000,
        spread_us: 1000,
        output_p95_us: 1000,
        missed_per_mille: 0,
    };
    let record = Record {
        version: VERSION,
        key: key.clone(),
        device_at: 99999,
        pc_at: 99999,
        link_at: 99999,
        device: Device {
            refresh_millihz: 59940,
            hot: false,
            low_battery: false,
            sound_path: None,
            sound_delay_us: None,
            samples: vec![
                Sample {
                    missed_per_mille: 45,
                    ..sample
                },
                Sample {
                    path: alternative.path,
                    ..sample
                },
            ],
        },
        link: Some(Link {
            usable_kbps: 100000,
            burst_bytes: 100000,
            jitter_p95_us: 1000,
            loss_per_mille: 0,
            packet_bytes: 1200,
            metered: false,
        }),
        pc: Some(vec![Encoder {
            mode: path.mode,
            encode_p95_us: 2000,
            max_kbps: 50000,
        }]),
    };
    Request {
        now: 100000,
        key,
        record,
        baseline,
        fixed: vec![],
        candidates: vec![alternative],
        enabled: true,
        blocked_until: 0,
    }
}

#[test]
fn json_changes_only_the_measured_path_and_respects_pins() {
    let mut q = request();
    let d: Decision = serde_json::from_str(&call(&serde_json::to_string(&q).unwrap())).unwrap();
    assert_eq!(d.rows, [Row::Output]);
    assert_eq!(d.reason, Some(Reason::FewerMisses));
    assert_eq!(d.stream, Some(q.candidates[0]));
    q.fixed.push(Row::Output);
    assert_eq!(decide(&q).confidence, Confidence::Unknown);
    assert_eq!(call("{}"), "null");
}

#[test]
fn incomplete_stale_or_unsafe_keeps_today() {
    let mutations: &[fn(&mut Request)] = &[
        |q| q.enabled = false,
        |q| q.blocked_until = q.now + 1,
        |q| q.key.screen.clear(),
        |q| q.key.network.push('2'),
        |q| q.record.version += 1,
        |q| q.record.device_at = q.now + 1,
        |q| q.record.link_at -= 600,
        |q| q.record.pc_at = 1,
        |q| q.record.pc = None,
        |q| q.record.link = None,
        |q| q.record.device.hot = true,
        |q| q.record.device.low_battery = true,
        |q| q.record.link.as_mut().unwrap().metered = true,
        |q| q.record.device.samples[0].missed_per_mille = 0,
        |q| q.record.device.samples[1].frames = 12,
        |q| q.record.device.samples[1].spread_us = u32::MAX,
        |q| q.record.link.as_mut().unwrap().burst_bytes = 1000,
    ];
    for (i, mutate) in mutations.iter().enumerate() {
        let mut q = request();
        mutate(&mut q);
        assert!(decide(&q).stream.is_none(), "{i}");
    }
}

#[test]
fn link_counts_repair_bytes_and_never_rewrites_a_fixed_bitrate() {
    let mut q = request();
    q.record.device.samples[0].missed_per_mille = 0;
    q.record.link.as_mut().unwrap().usable_kbps = 25000;
    q.candidates[0] = Stream {
        kbps: 16000,
        ..q.baseline
    };
    let d = decide(&q);
    assert_eq!(d.rows, [Row::Kbps]);
    assert_eq!((d.before, d.after, d.limit), (24000, 19200, 20000));
    q.fixed.push(Row::Kbps);
    assert!(decide(&q).stream.is_none());
}

#[test]
fn paired_evidence_and_immediate_rollback() {
    let mut t = Trial::default();
    for o in [
        Outcome::Win,
        Outcome::Tie,
        Outcome::Loss,
        Outcome::Win,
        Outcome::Win,
    ] {
        assert_eq!(t.observe(1, o), Action::Observe);
    }
    assert_eq!(t.observe(2, Outcome::Win), Action::Keep);
    assert_eq!(t.observe(3, Outcome::Regression), Action::Undo);
    assert_eq!(t.observe(4, Outcome::Win), Action::Blocked);
    for _ in 0..2 {
        assert_eq!(t.observe(700000, Outcome::Loss), Action::Observe);
    }
    assert_eq!(t.observe(700000, Outcome::Loss), Action::Undo);
}

#[test]
fn october_codec_replay() {
    let table: serde_json::Value =
        serde_json::from_str(include_str!("../../../../site/data/device-results.json")).unwrap();
    let mut hits = [0; 4];
    for entry in table["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["added"].as_str().unwrap() <= "2026-10-27")
    {
        let bench = &entry["results"]["decoderBenchmark"];
        assert_eq!(bench["clip"], "1920x1080@60");
        let mut q = request();
        let sample = q.record.device.samples[1].clone();
        let encoder = q.record.pc.take().unwrap()[0].clone();
        q.record.device.samples.clear();
        q.candidates.clear();
        let mut pc = vec![];
        let mut best = (u32::MAX, Codec::Auto);
        // All listed decoders and host codecs eligible. RTSP prefers AV1 then HEVC.
        for codec in bench["results"].as_array().unwrap() {
            let id = match codec["codec"].as_str().unwrap() {
                "H.264" => Codec::H264,
                "HEVC" => Codec::Hevc,
                "AV1" => Codec::Av1,
                _ => unreachable!(),
            };
            let us = (codec["medianDecodeMs"].as_f64().unwrap() * 1000.).round() as u32;
            if us < best.0 {
                best = (us, id);
            }
            let mut s = q.baseline;
            s.path.mode.codec = id;
            q.candidates.push(s);
            if id == Codec::Av1 || (id == Codec::Hevc && q.baseline.path.mode.codec != Codec::Av1) {
                q.baseline = s;
            }
            q.record.device.samples.push(Sample {
                path: s.path,
                decode_us: us,
                spread_us: us * 6 / 10,
                ..sample
            });
            pc.push(Encoder {
                mode: s.path.mode,
                ..encoder
            });
        }
        let auto = q.baseline.path.mode.codec;
        hits[0] += i32::from(auto == best.1);
        assert!(decide(&q).stream.is_none());
        hits[1] += i32::from(auto == best.1);
        // Sensitivity case only. The table contains neither host times nor tails.
        q.record.pc = Some(pc);
        let picked = decide(&q).stream.unwrap_or(q.baseline).path.mode.codec;
        hits[2] += i32::from(picked == best.1);
        // Remove the link to isolate Faster from the frame-budget rescue.
        q.record.link = None;
        let local = decide(&q).stream.unwrap_or(q.baseline).path.mode.codec;
        hits[3] += i32::from(local == best.1);
        let median = |id| {
            q.record
                .device
                .samples
                .iter()
                .find(|s| s.path.mode.codec == id)
                .unwrap()
                .decode_us
        };
        assert!(median(picked) <= median(auto) && median(local) <= median(auto));
        println!(
            "{} {auto:?} -> {picked:?}, fastest {:?}",
            entry["name"], best.1
        );
    }
    assert_eq!(hits, [5, 5, 6, 6]);
}

fn caps() -> Caps {
    Caps {
        codecs: vec![CodecCap {
            codec: Codec::Hevc,
            max_width: 1920,
            max_height: 1080,
            max_fps: 60,
        }],
        outputs: vec![Output::Direct, Output::Vulkan],
        pacings: vec![Pacing::Balanced],
        refresh_millihz: 60000,
    }
}

fn local() -> (Request, Store) {
    let mut q = request();
    q.record.pc = None;
    q.record.link = None;
    q.record.device.samples[0].missed_per_mille = 0;
    q.record.device.samples[0].decode_us = 5000;
    let mut s = Store::default();
    for x in &q.record.device.samples {
        s.add_stream(q.now, &q.key, x.clone(), 120);
    }
    (q, s)
}

#[test]
fn faster_needs_both_margins_and_no_loss_of_evenness() {
    let (mut q, _) = local();
    assert_eq!(decide(&q).reason, Some(Reason::Faster));
    q.record.device.samples[0].decode_us -= 1;
    assert!(decide(&q).stream.is_none());
    q.record.device.samples[0].decode_us = 10000;
    q.record.device.samples[1].decode_us = 8000;
    assert!(decide(&q).stream.is_none());
    q.record.device.samples[1].decode_us = 3000;
    q.record.device.samples[1].spread_us += 1;
    assert!(decide(&q).stream.is_none());
    q.record.device.samples[1].spread_us -= 1;
    q.record.device.samples[1].missed_per_mille = 1;
    assert!(decide(&q).stream.is_none());
}

#[test]
fn codec_needs_both_encoder_times_and_cannot_drop_to_avc() {
    let (mut q, _) = local();
    let mut path = q.baseline.path;
    path.mode.codec = Codec::Av1;
    q.record.device.samples[1].path = path;
    q.candidates[0].path = path;
    assert!(decide(&q).stream.is_none());
    let enc = Encoder {
        mode: path.mode,
        max_kbps: 30000,
        encode_p95_us: 2000,
    };
    q.record.pc = Some(vec![enc.clone()]);
    assert!(decide(&q).stream.is_none());
    q.record.pc.as_mut().unwrap().push(Encoder {
        mode: q.baseline.path.mode,
        ..enc
    });
    assert_eq!(decide(&q).rows, [Row::Codec]);
    q.record.pc.as_mut().unwrap()[0].mode.codec = Codec::H264;
    q.record.device.samples[1].path.mode.codec = Codec::H264;
    q.candidates[0].path.mode.codec = Codec::H264;
    assert!(decide(&q).stream.is_none());
}

#[test]
fn probe_priority_quarantine_and_expiry() {
    let q = request();
    let mut s = Store::default();
    let k = &q.key;
    let probe =
        |s: &Store, key: &Key, spent| s.next_probe(q.now, key, q.baseline, &[], &caps(), spent);
    assert_eq!(probe(&s, k, 0).unwrap().path, q.baseline.path);
    assert!(probe(&s, k, 3001).is_none());
    s.add_sample(q.now, k, q.record.device.samples[0].clone(), Source::Probe);
    let p = probe(&s, k, 1000).unwrap();
    assert_eq!(p.path.output, Output::Vulkan);
    s.add_failure(q.now, k, p.path);
    s.measure_again(k);
    let mut other = k.clone();
    other.network.push('2');
    s.add_sample(q.now, k, q.record.device.samples[0].clone(), Source::Probe);
    assert_ne!(probe(&s, &other, 0).unwrap().path, p.path);
    other.system.push('2');
    assert_eq!(probe(&s, &other, 0).unwrap().path, q.baseline.path);
    assert_eq!(
        s.next_probe(q.now + 31 * 86400, k, q.baseline, &[], &caps(), 0)
            .unwrap()
            .path,
        q.baseline.path
    );
}

#[test]
fn stream_wins_over_probe_undo_and_rollback_survive_reload() {
    let (q, mut s) = local();
    let k = &q.key;
    let start = |s: &mut Store, now| s.start(now, k, q.baseline, &[], &caps());
    s.add_sample(
        q.now,
        k,
        Sample {
            decode_us: 1000,
            ..q.record.device.samples[0].clone()
        },
        Source::Probe,
    );
    assert!(start(&mut s, q.now).is_some());
    s.ended(q.now, k, Outcome::Regression);
    assert!(start(&mut s, q.now + 1).is_none());
    assert!(start(&mut s, q.now + 7 * 86400).is_some());
    s.undo(q.now, k);
    let mut reloaded = Store::from_blob(&s.blob());
    assert!(start(&mut reloaded, q.now + 8 * 86400).is_none());
    assert!(reloaded.line(q.now, k).is_none());
    assert!(Store::from_blob("bad").blob() == Store::default().blob());
    assert_eq!(
        Store::from_blob(&s.blob().replace("\"version\":1", "\"version\":9")).blob(),
        Store::default().blob()
    );
}

#[test]
fn launch_rechecks_caps_pins_clock_switch_and_line_lifetime() {
    let (q, mut s) = local();
    let k = &q.key;
    let mut c = caps();
    c.outputs.pop();
    assert!(s.start(q.now, k, q.baseline, &[], &c).is_none());
    assert!(
        s.start(q.now, k, q.baseline, &[Row::Output], &caps())
            .is_none()
    );
    assert!(s.start(q.now - 1, k, q.baseline, &[], &caps()).is_none());
    for _ in 0..3 {
        assert!(s.start(q.now, k, q.baseline, &[], &caps()).is_some());
        assert!(s.line(q.now, k).is_some());
        s.ended(q.now, k, Outcome::Tie);
    }
    assert!(s.line(q.now, k).is_none());
    s.set_enabled(false);
    assert!(s.start(q.now, k, q.baseline, &[], &caps()).is_none());
}

#[test]
fn operations_round_trip_the_opaque_blob() {
    let (q, s) = local();
    let ask = |v: serde_json::Value| {
        serde_json::from_str::<serde_json::Value>(&call(&v.to_string())).unwrap()
    };
    let a = ask(
        serde_json::json!({"op":"start","now":q.now,"key":q.key,"baseline":q.baseline,"caps":caps(),"fixed":[],"blob":s.blob()}),
    );
    assert_eq!(a["result"]["reason"], "faster");
    let l = ask(serde_json::json!({"op":"line","now":q.now,"key":q.key,"blob":a["blob"]}));
    assert_eq!(l["result"]["can_undo"], true);
    assert_eq!(l["result"]["rows"][0], "output");
}

#[test]
fn existing_book_judges_only_matching_streams() {
    use rubylight_native_api::advice as tips;
    let q = request();
    let mut book = tips::Book::default();
    let a = Applied {
        baseline: q.baseline,
        stream: Stream {
            kbps: 16000,
            ..q.baseline
        },
        rows: vec![Row::Kbps],
        reason: Reason::LinkBudget,
        before: 24000,
        after: 19200,
        limit: 20000,
    };
    let mut r = tips::Record {
        seconds: 600,
        ended: q.now - 1000,
        setup: tips::Setup {
            width: 1920,
            height: 1080,
            fps: 60,
            codec: tips::Codec::Hevc,
            bitrate_kbps: 20000,
            ..Default::default()
        },
        place: tips::Place {
            peer: "p".into(),
            network: "n".into(),
            ..Default::default()
        },
        uneven: Some(10),
        lossy: Some(0),
        shown_ms: Some(10.),
        ..Default::default()
    };
    book.add(r.clone(), q.now);
    r.ended = q.now;
    r.setup.bitrate_kbps = 16000;
    r.shown_ms = Some(17.);
    r.place.network = "other".into();
    book.add(r.clone(), q.now);
    assert_eq!(a.from_history(&book, q.now), Outcome::Tie);
    r.place.network = "n".into();
    book.add(r.clone(), q.now);
    assert_eq!(a.from_history(&book, q.now), Outcome::Regression);
    r.own_settings = true;
    book.add(r, q.now);
    assert_eq!(a.from_history(&book, q.now), Outcome::Tie);
}

#[test]
fn stale_or_mismatched_device_cannot_apply_a_probe() {
    let (q, s) = local();
    for field in 0..4 {
        let mut k = q.key.clone();
        match field {
            0 => k.app.clear(),
            1 => k.system.push('2'),
            2 => k.screen.push('2'),
            _ => k.device.push('2'),
        }
        assert!(
            s.clone()
                .start(q.now, &k, q.baseline, &[], &caps())
                .is_none()
        );
    }
    assert!(
        s.clone()
            .start(q.now + 31 * 86400, &q.key, q.baseline, &[], &caps())
            .is_none()
    );
}

#[test]
fn faster_requires_matched_sources_and_real_pair_supersedes_probes() {
    let (q, _) = local();
    let mut store = Store::default();
    let k = &q.key;
    let base = q.record.device.samples[0].clone();
    let alt = q.record.device.samples[1].clone();
    let launch = |s: &mut Store| s.start(q.now, k, q.baseline, &[], &caps());
    store.add_stream(q.now, k, base.clone(), 120);
    store.add_sample(q.now, k, alt.clone(), Source::Probe);
    assert!(launch(&mut store).is_none());
    assert_eq!(
        store
            .next_probe(q.now, k, q.baseline, &[], &caps(), 0)
            .unwrap()
            .path,
        base.path
    );
    store.add_sample(
        q.now,
        k,
        Sample {
            decode_us: 6000,
            ..base.clone()
        },
        Source::Probe,
    );
    let mut store = Store::from_blob(&store.blob());
    let a = launch(&mut store).unwrap();
    assert_eq!((a.reason, a.before, a.after), (Reason::Faster, 8000, 5000));
    store.add_stream(
        q.now,
        k,
        Sample {
            decode_us: 5000,
            ..alt.clone()
        },
        120,
    );
    assert!(launch(&mut store).is_none());
    store.add_sample(q.now + 1, k, alt.clone(), Source::Probe);
    assert!(
        store
            .start(q.now + 1, k, q.baseline, &[], &caps())
            .is_none()
    );
    let mut reverse = Store::default();
    reverse.add_sample(q.now, k, base, Source::Probe);
    reverse.add_stream(q.now, k, alt, 120);
    assert!(launch(&mut reverse).is_none());
}

#[test]
fn only_rescue_can_change_pacing() {
    let (mut q, _) = local();
    let mut p = q.baseline.path;
    p.pacing = Pacing::Latency;
    q.candidates[0].path = p;
    q.record.device.samples[1].path = p;
    assert!(decide(&q).stream.is_none());
    let full = request();
    q.record.link = full.record.link;
    q.record.pc = full.record.pc;
    q.record.device.samples[0].missed_per_mille = 45;
    assert_eq!(decide(&q).rows, [Row::Pacing]);
}

#[test]
fn failed_real_rescue_blocks_other_bad_paths_even_after_reload() {
    let q = request();
    let k = &q.key;
    let mut store = Store::default();
    let mut c = caps();
    c.outputs.push(Output::OpenGl);
    let base = q.record.device.samples[0].clone();
    let alt = q.record.device.samples[1].clone();
    let launch = |s: &mut Store, at| s.start(at, k, q.baseline, &[], &c);
    store.add_pc(q.now, k, q.record.pc.clone().unwrap());
    store.add_link(q.now, k, q.record.link.clone().unwrap());
    store.add_sample(q.now, k, base.clone(), Source::Probe);
    store.add_sample(q.now, k, alt.clone(), Source::Probe);
    store.add_sample(
        q.now,
        k,
        Sample {
            path: Path {
                output: Output::OpenGl,
                ..alt.path
            },
            decode_us: 4000,
            ..alt.clone()
        },
        Source::Probe,
    );
    store.add_stream(
        q.now,
        k,
        Sample {
            missed_per_mille: 0,
            ..base.clone()
        },
        120,
    );
    assert!(
        launch(&mut store, q.now).is_none(),
        "bad baseline probe lost to healthy stream"
    );
    store.add_stream(q.now, k, base.clone(), 120);
    let a = launch(&mut store, q.now).unwrap();
    assert_eq!((a.reason, a.stream.path), (Reason::FewerMisses, alt.path));
    store.ended(q.now + 120, k, Outcome::Tie);
    store.add_stream(
        q.now + 120,
        k,
        Sample {
            missed_per_mille: base.missed_per_mille,
            ..alt
        },
        120,
    );
    let mut store = Store::from_blob(&store.blob());
    assert!(store.line(q.now + 120, k).is_none());
    assert!(
        launch(&mut store, q.now + 121).is_none(),
        "must not switch to third path"
    );
    let later = q.now + 120 + 7 * 86400;
    store.add_pc(later, k, q.record.pc.unwrap());
    store.add_link(later, k, q.record.link.unwrap());
    assert_eq!(
        launch(&mut store, later).unwrap().stream.path.output,
        Output::OpenGl
    );
}

#[test]
fn short_streams_do_not_enter_the_store_even_with_many_frames() {
    let (q, _) = local();
    let sample = Sample {
        frames: 8000,
        ..q.record.device.samples[0].clone()
    };
    let ask = |seconds| {
        let v = serde_json::json!({"op":"add_sample","now":q.now,"key":q.key,"sample":sample,"source":"stream","seconds":seconds});
        let answer: serde_json::Value = serde_json::from_str(&call(&v.to_string())).unwrap();
        Store::from_blob(answer["blob"].as_str().unwrap()).blob()
    };
    assert_eq!(ask(119), Store::default().blob());
    assert_ne!(ask(120), Store::default().blob());
}

#[test]
fn no_gain_in_real_frame_time_cancels_the_rescue_before_ended() {
    let q = request();
    let mut store = Store::default();
    let k = &q.key;
    store.add_pc(q.now, k, q.record.pc.unwrap());
    store.add_link(q.now, k, q.record.link.unwrap());
    let base = Sample {
        missed_per_mille: 0,
        decode_us: 13000,
        ..q.record.device.samples[0].clone()
    };
    let alt = q.record.device.samples[1].clone();
    store.add_stream(q.now, k, base.clone(), 120);
    store.add_sample(q.now, k, alt.clone(), Source::Probe);
    let start = |s: &mut Store, at| s.start(at, k, q.baseline, &[], &caps());
    assert_eq!(
        start(&mut store, q.now).unwrap().reason,
        Reason::FrameBudget
    );
    store.add_stream(
        q.now + 120,
        k,
        Sample {
            path: alt.path,
            ..base
        },
        120,
    );
    store.ended(q.now + 120, k, Outcome::Win);
    store.add_stream(q.now + 240, k, alt, 120);
    assert!(start(&mut store, q.now + 241).is_none());
}
