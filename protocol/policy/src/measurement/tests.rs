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
    let mut hits = [0; 3];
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
        println!(
            "{} {auto:?} -> {picked:?}, fastest {:?}",
            entry["name"], best.1
        );
    }
    assert_eq!(hits, [5, 5, 6]);
}
