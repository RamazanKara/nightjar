//! The meter over made-up ticks, and the app's calls from a stream to its tip.
use super::*;
use rubylight_native_api::advice::{Codec, Link, Pacing, Place};
use serde_json::{Value, json};

fn setup(kbps: u32) -> Setup {
    Setup {
        codec: Codec::Av1,
        width: 2560,
        height: 1440,
        fps: 60,
        hdr: false,
        bitrate_kbps: kbps,
        pacing: Pacing::Latency,
    }
}

fn tick(second: u64) -> Stats {
    Stats {
        now_ms: 5_000 + second * 1_000,
        recent_video: true,
        fps: 60,
        loss_percent: Some(0.0),
        decode_ms: Some(5.0),
        received_fps: Some(60.0),
        released_fps: Some(60.0),
        shown_fps: Some(60.0),
        ..Stats::default()
    }
}

fn extra(shown_ms: f32) -> Extra {
    Extra {
        shown_ms: Some(shown_ms),
        shown_at: ShownAt::Screen,
        large_kbps: Some(90_000),
        thermal: true,
        router_scan_ms: None,
    }
}

fn play(
    meter: &mut Meter,
    seconds: std::ops::Range<u64>,
    setup: Setup,
    change: impl Fn(u64, &mut Stats, &mut Extra),
) {
    for second in seconds {
        let (mut stats, mut extra) = (tick(second), extra(12.0));
        change(second, &mut stats, &mut extra);
        meter.tick(&stats, &extra, setup);
    }
}

#[test]
fn a_stream_becomes_its_usual_numbers() {
    let mut meter = Meter::default();
    play(
        &mut meter,
        0..1_010,
        setup(20_000),
        |second, stats, extra| {
            // The start is slow, later one second in ten is, one in twenty misses pictures.
            if second < 9 || second % 10 == 0 {
                extra.shown_ms = Some(60.0);
            }
            if second % 20 == 0 {
                stats.shown_fps = Some(50.0);
            }
            if second % 50 == 0 {
                stats.loss_percent = Some(1.0);
                extra.large_kbps = Some(5_000);
            }
            if second % 4 == 1 {
                extra.large_kbps = Some(60_000);
            }
        },
    );
    let record = meter.finish().unwrap();
    assert_eq!(record.setup, setup(20_000));
    assert_eq!(record.seconds, 1_000);
    assert!(!record.own_settings);
    assert_eq!(
        (record.shown_ms, record.shown_at),
        (Some(12.0), ShownAt::Screen)
    );
    assert_eq!(record.decode_ms, Some(5.0));
    assert_eq!(record.uneven, Some(50));
    assert_eq!(record.lossy, Some(20));
    assert_eq!(
        record.room_kbps,
        Some(60_000),
        "seconds with loss do not count"
    );
    assert_eq!(record.heat, Some(Heat { hot_after: None }));
}

#[test]
fn what_was_not_measured_stays_unknown() {
    let mut meter = Meter::default();
    play(&mut meter, 0..400, setup(20_000), |_, stats, extra| {
        *stats = Stats {
            now_ms: stats.now_ms,
            recent_video: true,
            fps: 60,
            received_fps: stats.received_fps,
            decode_ms: Some(f32::NAN),
            ..Stats::default()
        };
        *extra = Extra::default();
    });
    let record = meter.finish().unwrap();
    assert_eq!(record.shown_ms, None);
    assert_eq!(record.decode_ms, None);
    assert_eq!((record.uneven, record.lossy), (None, None));
    assert_eq!((record.room_kbps, record.heat), (None, None));
}

#[test]
fn a_short_stream_a_still_picture_and_a_pause_do_not_count() {
    let mut meter = Meter::default();
    play(&mut meter, 0..305, setup(20_000), |_, _, _| {});
    assert_eq!(meter.finish(), None, "warm-up does not count");

    let mut meter = Meter::default();
    play(&mut meter, 0..400, setup(20_000), |_, stats, _| {
        stats.received_fps = Some(2.0);
        stats.shown_fps = Some(1.0);
    });
    let record = meter.finish().unwrap();
    assert_eq!((record.uneven, record.shown_ms), (None, None));

    let mut meter = Meter::default();
    play(&mut meter, 0..200, setup(20_000), |_, _, _| {});
    play(&mut meter, 5_000..5_050, setup(20_000), |_, _, _| {});
    assert_eq!(
        meter.finish(),
        None,
        "an hour in the background is no hour played"
    );
}

#[test]
fn the_longest_part_with_one_setup_is_the_streams() {
    let mut meter = Meter::default();
    play(&mut meter, 0..200, setup(20_000), |_, _, _| {});
    play(&mut meter, 200..800, setup(40_000), |_, _, extra| {
        extra.shown_ms = Some(15.0)
    });
    play(&mut meter, 800..1_000, setup(20_000), |_, _, _| {});
    let record = meter.finish().unwrap();
    assert_eq!(record.setup.bitrate_kbps, 40_000);
    assert_eq!((record.seconds, record.shown_ms), (600, Some(15.0)));
    assert!(record.own_settings, "set for this evening only");
}

#[test]
fn heat_counts_from_the_start_and_only_when_it_lasts() {
    let mut meter = Meter::default();
    play(&mut meter, 0..2_000, setup(20_000), |second, stats, _| {
        let moment = (600..620).contains(&second);
        stats.thermal_level = if moment || second >= 1_200 { 2 } else { 1 };
    });
    let hot_after = meter.finish().unwrap().heat.unwrap().hot_after.unwrap();
    assert!((1_195..=1_205).contains(&hot_after), "{hot_after}");
}

#[test]
fn a_router_that_leaves_its_channel_is_kept_for_the_whole_stream() {
    let mut meter = Meter::default();
    play(&mut meter, 0..400, setup(20_000), |second, _, extra| {
        extra.router_scan_ms = (second == 200).then_some(5_000);
    });
    assert_eq!(meter.finish().unwrap().router_scan_ms, Some(5_000));
}

#[test]
fn large_pictures_give_the_speed_since_the_last_second() {
    let mut large = LargePictures::default();
    assert_eq!(large.tick(0, 0), None);
    assert_eq!(large.tick(100_000, 10_000), Some(80_000));
    assert_eq!(large.tick(100_000, 10_000), None, "none came");
    assert_eq!(large.tick(300_000, 20_000), Some(160_000));
    assert_eq!(large.tick(0, 0), None, "a new stream");
}

const DAY: u64 = 24 * 60 * 60;

fn ask(request: Value) -> Value {
    let answer: Value = serde_json::from_str(&call(&request.to_string())).unwrap();
    assert!(answer["book"].is_string(), "{answer}");
    answer
}

#[test]
fn measured_start_uses_the_most_recent_matching_measurement_and_never_raises_a_cap() {
    let now = DAY * 10;
    let mut stream = Record {
        ended: now - 20,
        seconds: MIN_SECONDS,
        place: Place {
            peer: "pc".into(),
            network: "net".into(),
            link: Link::Wifi,
            ..Place::default()
        },
        setup: setup(22_000),
        room_kbps: Some(24_000),
        lossy: Some(20),
        ..Record::default()
    };
    let test = TestSpeed {
        peer: "pc".into(),
        network: "net".into(),
        kbps: 15_000,
        at: now - 5,
    };
    let start = |usual, record: &Record, test| {
        measured_start(usual, "pc", "net", now, test, std::slice::from_ref(record))
    };
    assert_eq!(start(50_000, &stream, Some(&test)), 10_000);
    assert_eq!(start(5_000, &stream, Some(&test)), 5_000);
    assert_eq!(start(50_000, &stream, None), 16_000);
    stream.lossy = Some(0);
    stream.ended = now;
    assert_eq!(
        start(50_000, &stream, Some(&test)),
        22_000,
        "a clean stream does not ratchet down"
    );
    stream.ended = now - DAY - 1;
    assert_eq!(start(50_000, &stream, None), 50_000);
    stream.ended = now + 1;
    assert_eq!(start(50_000, &stream, None), 50_000);
    stream.ended = now;
    stream.place.network = "other".into();
    assert_eq!(start(50_000, &stream, None), 50_000);
}

#[test]
fn android_can_start_from_just_a_test_on_this_network() {
    let test = json!({"peer": "pc", "network": "net", "kbps": 15_000, "at": DAY});
    let rate = |peer: &str, net: &str, now: u64| {
        ask(json!({"do":"start", "usual":50_000, "peer":peer, "network":net, "now":now, "test":test}))["kbps"].as_u64()
    };
    assert_eq!(rate("pc", "net", DAY + 10), Some(10_000));
    assert_eq!(rate("pc", "net", DAY - 1), Some(50_000));
    assert_eq!(rate("pc", "net", DAY + 3_601), Some(50_000));
    assert_eq!(rate("other", "net", DAY), Some(50_000));
    assert_eq!(rate("pc", "other", DAY), Some(50_000));
}

#[test]
fn the_app_gets_from_a_stream_to_a_tip_and_back() {
    let start = 1_796_083_200u64;
    let record = |day: u64| {
        json!(Record {
            ended: start + day * DAY,
            seconds: 1_800,
            place: Place {
                peer: "pc".into(),
                link: Link::Wifi,
                ..Place::default()
            },
            setup: setup(20_000),
            settings: "s".into(),
            decode_ms: Some(5.0),
            lossy: Some(0),
            room_kbps: Some(60_000),
            ..Record::default()
        })
    };
    let mut book = Value::Null;
    for day in 0..4 {
        let now = start + day * DAY;
        book = ask(json!({"do": "add", "book": book, "now": now, "record": record(day)}))["book"]
            .take();
    }
    let now = start + 3 * DAY;
    let here = json!({"settings": "s", "codecs": ["hevc", "av1"], "frame_rates": [60], "usual_kbps": 36_000});
    let auto =
        ask(json!({"do":"show", "book":book, "now":now, "here":here, "auto":{"bitrate":true}}));
    assert_eq!(auto["tip"]["automatic"], true);
    let owned = ask(
        json!({"do":"show","book":book,"now":now,"here":here,"auto":{"bitrate":true},"measured":["kbps"]}),
    );
    assert!(owned["tip"]["automatic"].is_null());
    let taken =
        ask(json!({"do":"automatic", "book":auto["book"], "now":now, "id":auto["tip"]["id"]}));
    assert_eq!(taken["done"], true);
    let trial = serde_json::from_str(taken["book"].as_str().unwrap()).unwrap();
    assert_eq!(
        super::trial_row(&trial),
        Some(crate::measurement::Row::Kbps)
    );
    let undone = ask(json!({"do":"undo", "book":taken["book"], "now":now}));
    assert_eq!(undone["change"]["to"], 20_000);
    let codec =
        ask(json!({"do":"show", "book":book, "now":now, "here":here, "auto":{"codec":true}}));
    assert!(codec["tip"]["automatic"].is_null());
    let mut shown = ask(json!({"do": "show", "book": book, "now": now, "here": here}));
    let tip = &shown["tip"];
    assert_eq!(tip["template"], "room_wifi");
    assert_eq!(
        tip["args"],
        json!([{"is": "kbps", "value": 60_000}, {"is": "kbps", "value": 20_000}])
    );
    assert_eq!(
        tip["change"],
        json!({"setting": "bitrate", "from": 20_000, "to": 40_000})
    );
    assert_eq!(tip["to"], json!({"is": "kbps", "value": 40_000}));
    assert_eq!(
        (&tip["peer"], &tip["missed"]),
        (&json!("pc"), &json!(false))
    );
    assert_eq!(tip["sides"][0]["streams"], 4);
    let id = tip["id"].clone();
    let book = shown["book"].take();

    let wrong =
        ask(json!({"do": "answer", "book": book, "now": now, "id": "other", "answer": "accept"}));
    assert_eq!(wrong["done"], false);
    let mut taken =
        ask(json!({"do": "answer", "book": book, "now": now, "id": id, "answer": "accept"}));
    assert_eq!(taken["done"], true);
    let trial = serde_json::from_str(taken["book"].as_str().unwrap()).unwrap();
    assert_eq!(
        super::trial_row(&trial),
        Some(crate::measurement::Row::Kbps)
    );
    let mut undone = ask(json!({"do": "undo", "book": taken["book"].take(), "now": now}));
    assert_eq!(
        undone["change"],
        json!({"setting": "bitrate", "from": 40_000, "to": 20_000})
    );
    let again = ask(json!({"do": "undo", "book": undone["book"].take(), "now": now}));
    assert_eq!(again["change"], Value::Null);
}

#[test]
fn a_damaged_book_is_empty_and_a_damaged_call_is_an_error() {
    let answer = ask(json!({"do": "show", "book": "{nonsense", "now": 1, "here": {}}));
    assert_eq!(answer["tip"], Value::Null);
    let answer: Value = serde_json::from_str(&call("{")).unwrap();
    assert_eq!(answer["error"], "invalid");
    assert!(answer.get("book").is_none(), "nothing to save");
}
