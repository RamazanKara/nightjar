use super::*;

/// The header the Android app writes, read from its source so the two cannot drift apart.
fn android_header() -> Option<String> {
    let source = include_str!("../../../../app/src/main/java/com/limelight/binding/video/FrameLatencyStats.java");
    let start = source.find("CSV_HEADER =")?;
    let end = start + source[start..].find(';')?;
    let mut header = String::new();
    for line in source[start..end].lines() {
        let line = line.trim();
        if line.starts_with("//") {
            continue;
        }
        let mut quoted = line.split('"');
        quoted.next();
        while let Some(text) = quoted.next() {
            header.push_str(text);
            quoted.next();
        }
    }
    // The source spells the line end as a backslash and an n.
    Some(header.trim_end_matches("\\n").to_owned())
}

fn row() -> Row {
    Row {
        number: 7,
        rtp: 90_000,
        receive_us: 1_000_000,
        enqueue_us: 1_001_000,
        input_us: 1_001_500,
        output_us: 1_004_500,
        render_us: 1_010_000,
        host_latency: 25,
        drops: 3,
        clock: Some((-5_000, 800)),
        early: 1,
        first_block_us: 1_000_900,
        due_us: 0,
        begin_us: 0,
        scan: ScanReport::default(),
        flip: Flip::default(),
    }
}

#[test]
fn the_header_is_the_androids_byte_for_byte() {
    let android = android_header().expect("Android's CSV_HEADER");
    let ours = header();
    let ours = ours.trim_end();
    assert!(ours.starts_with(android.trim_end()), "Android's columns come first, unchanged");
    assert_eq!(&ours[android.trim_end().len()..], format!(",{}", EXTRA_COLUMNS.join(",")));
    assert_eq!(OWN_COLUMNS.len() + 9 + SCHEDULER_COLUMNS.len(), android.split(',').count());
    assert_eq!(ours.split(',').count(), android.split(',').count() + EXTRA_COLUMNS.len());
}

#[test]
fn shown_fps_counts_the_presents_of_the_last_second() {
    let mut shown = ShownFps::default();
    assert_eq!(shown.push(5_000_000), None, "one present has no rate");
    let mut last = None;
    for i in 1..=120u64 {
        last = shown.push(5_000_000 + i * 16_667);
    }
    assert!((last.unwrap() - 60.0).abs() < 0.1, "{last:?}");
    // A stall: the next present, 2 s later, has only itself in the window.
    assert_eq!(shown.push(5_000_000 + 120 * 16_667 + 2_000_000), None);
}

#[test]
fn a_row_fills_the_columns_the_report_reads() {
    let fields = own_fields(&row(), 2, 1_000_000 + 1_000, Some(59.94));
    let fields: Vec<&str> = fields.split(',').collect();
    assert_eq!(fields.len(), OWN_COLUMNS.len());
    let at = |name: &str| fields[OWN_COLUMNS.iter().position(|c| *c == name).unwrap()];
    assert_eq!(at("frame_number"), "7");
    assert_eq!(at("pts_us"), "1000000", "90000 ticks of 90 kHz is one second");
    assert_eq!(at("receive_ns"), "1000000000");
    assert_eq!(at("decoder_input_ns"), "1001500000");
    assert_eq!(at("decoder_output_ns"), "1004500000");
    assert_eq!(at("render_ns"), "1010000000");
    assert_eq!(at("status"), "rendered");
    assert_eq!(at("input_to_output_ms"), "3.000000");
    assert_eq!(at("receive_to_present_ms"), "10.000000");
    assert_eq!(at("host_processing_ms"), "2.500000");
    assert_eq!(at("decode_interval_ms"), "3.500000");
    assert_eq!(at("csv_rows_lost"), "2");
    assert_eq!(at("present_drops"), "3");
    assert_eq!(at("shown_fps"), "59.94");
    assert_eq!(at("release_ns"), "", "MediaCodec's release time has no counterpart");
}

#[test]
fn a_reused_line_has_no_stale_fields_and_consumes_each_report_once() {
    let mut record = Record::default();
    let mut line = String::with_capacity(640);
    let initial = line.as_ptr();
    let timing = HostTiming {
        frame: 7,
        host_us: 900,
        queue_us: 300,
        encode_us: 200,
        send_us: 100,
    };
    let extra = HostTimingExtra {
        presented_at_us: 2_000_000,
        capture_us: 100,
        convert_us: 150,
    };
    record.add_reports(vec![(timing, Some(extra))]);
    for (row, report) in [
        (row(), Some((timing, Some(extra)))),
        (
            Row {
                number: 7,
                ..Row::default()
            },
            None,
        ),
    ] {
        let queued = QueuedRow {
            row,
            glass: Glass::default(),
            lost: 3,
            previous_output: 999_100,
            fps: Some(60.0),
            due_us: 0,
        };
        queued.write_line(&mut line, &mut record);
        assert_eq!(line.as_ptr(), initial);
        assert_eq!(
            line,
            format!(
                "{},{},{},{}",
                own_fields(&row, 3, 999_100, Some(60.0)),
                record::columns(row.rtp, report.as_ref(), row.clock),
                scheduler_fields(&row),
                extra_fields(&row)
            )
        );
        assert_eq!(
            line.split(',').count(),
            header().trim_end().split(',').count()
        );
    }
}

#[test]
fn the_file_has_the_host_columns_from_the_report_and_the_offset() {
    let dir = std::env::temp_dir().join(format!("nightjar-timing-{}", std::process::id()));
    let path = resolve(&dir);
    assert_eq!(path, dir, "a path that is not a folder yet is the file itself");
    let csv = TimingCsv::create(&path).unwrap();
    let timing = HostTiming { frame: 7, host_us: 900, queue_us: 300, encode_us: 200, send_us: 100 };
    let extra = HostTimingExtra { presented_at_us: 2_000_000, capture_us: 100, convert_us: 150 };
    csv.reports(&[(timing, Some(extra))]);
    csv.row(row());
    // A frame without a report is still written, with empty host stamps.
    csv.row(Row { number: 8, ..row() });
    drop(csv);
    let text = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert_eq!(format!("{}\n", lines[0]), header());
    let tail = |line: &str| line.split(',').skip(OWN_COLUMNS.len()).collect::<Vec<_>>().join(",");
    assert_eq!(tail(lines[1]), "1000000,2000000,2000100,2000300,2000500,2000800,2000900,-5000,800,,,,,,,,,,6.000000,1,1000900000,,,,,,,,,,,,,,,");
    assert_eq!(tail(lines[2]), "1000000,,,,,,,-5000,800,,,,,,,,,,6.000000,1,1000900000,,,,,,,,,,,,,,,");
    for line in &lines {
        assert_eq!(line.split(',').count(), header().trim_end().split(',').count());
    }
}

#[test]
fn the_early_columns_say_how_the_frame_was_decoded() {
    assert_eq!(
        extra_fields(&Row {
            early: 0,
            first_block_us: 0,
            ..row()
        }),
        "0,,,,,,,,,,,,,,,,"
    );
    assert_eq!(
        extra_fields(&Row {
            early: 2,
            first_block_us: 0,
            ..row()
        }),
        "2,,,,,,,,,,,,,,,,"
    );
    assert_eq!(extra_fields(&row()), "1,1000900000,,,,,,,,,,,,,,,");
    let timed = Row {
        due_us: 1_008_000,
        begin_us: 1_008_100,
        flip: Flip { present_count: 7, stat_present_count: 6, stat_present_refresh: 100, stat_sync_refresh: 101, stat_sync_us: 1_009_500, ..Flip::default() },
        ..row()
    };
    assert_eq!(
        extra_fields(&timed),
        "1,1000900000,1008000000,1008100000,7,6,100,101,1009500000,,,,,,,,"
    );
    // Rows come back in the order they went in, each with its own columns.
    let path = std::env::temp_dir().join(format!("nightjar-timing-early-{}", std::process::id()));
    let csv = TimingCsv::create(&path).unwrap();
    for (number, early) in [(1, 0u8), (2, 1), (3, 2)] {
        csv.row(Row { number, early, first_block_us: if early == 1 { 1_000_900 } else { 0 }, ..row() });
    }
    drop(csv);
    let text = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let ends: Vec<String> = text.lines().skip(1).map(|l| { let f: Vec<&str> = l.split(',').skip(l.split(',').count() - EXTRA_COLUMNS.len()).collect(); format!("{}|{}", f[1], f[0]) }).collect();
    assert_eq!(ends, ["|0", "1000900000|1", "|2"]);
}

#[test]
fn the_scan_columns_say_where_the_beam_was_and_the_display_check_verdict() {
    let tail = |row: &Row| extra_fields(row).split(',').skip(EXTRA_COLUMNS.len() - GLASS - 4).take(4).collect::<Vec<_>>().join(",");
    let scan = |line, vblank, reason, issued_us| Row {
        scan: ScanReport { line, vblank, reason },
        flip: Flip { issued_us, ..Flip::default() },
        ..row()
    };
    assert_eq!(tail(&scan(Some(412), Some(false), "on", 2_000_000)), "412,0,on,2000000000");
    assert_eq!(tail(&scan(Some(7), Some(true), "no VRR scan restart", 0)), "7,1,no VRR scan restart,");
    assert_eq!(tail(&scan(None, None, "no scanline", 0)), ",,no scanline,", "no reading, but the reason stays");
    let vrr = scan(None, None, "no scanline, VRR on", 42);
    let glass = Glass {
        frame: Some(37),
        to_glass_us: Some(3135),
        flags: Some(crate::stream::wl_presentation::VSYNC | crate::stream::wl_presentation::HW_CLOCK),
        at_us: Some(1601174),
    };
    let mut fields = String::new();
    write_extra_fields(&mut fields, &vrr, &glass);
    assert_eq!(fields.split(',').count(), EXTRA_COLUMNS.len());
    assert!(fields.ends_with(",no scanline VRR on,42000,37,3.135000,vsync|hw_clock,1601174000"));
    assert_eq!(tail(&scan(Some(90), Some(true), "", 0)), "90,1,,", "no verdict yet");
    assert_eq!(tail(&row()), ",,,", "no probe leaves the columns empty");
    let names = &EXTRA_COLUMNS[EXTRA_COLUMNS.len() - GLASS - 4..EXTRA_COLUMNS.len() - GLASS];
    assert_eq!(names, ["scan_line_at_present", "in_vblank_at_present", "race_reason", "present_ns"]);
}

/// The glass columns at the end.
const GLASS: usize = 4;

#[test]
fn the_glass_columns_carry_a_presentation_answer() {
    use crate::stream::wl_presentation::{Outcome, Shown, VSYNC, ZERO_COPY};

    let tail = |glass: Glass| {
        let mut fields = String::new();
        write_extra_fields(&mut fields, &row(), &glass);
        fields.split(',').skip(EXTRA_COLUMNS.len() - GLASS).collect::<Vec<_>>().join(",")
    };
    // The request precedes the fractional V-Sync wait, so its timestamp differs from the issue time.
    let answer = |to_glass_ns| Shown {
        frame: 5,
        rtp: 0,
        ready_us: 950_000,
        requested_us: 960_000,
        refresh_ns: 8_333_333,
        outcome: Outcome::Presented {
            to_glass_ns,
            flags: VSYNC | ZERO_COPY,
        },
    };
    let glass = Glass::presented(&answer(Some(6_250_000))).unwrap();
    assert_eq!(
        tail(glass),
        "5,6.250000,vsync|zero_copy,966250000"
    );
    let untimed = Glass::presented(&answer(None)).unwrap();
    assert_eq!(
        tail(untimed),
        "5,,vsync|zero_copy,",
        "an untimed answer keeps its flags"
    );
    assert_eq!(
        Glass::presented(&Shown {
            outcome: Outcome::Discarded,
            ..answer(None)
        }),
        None
    );
    assert_eq!(tail(Glass::default()), ",,,", "no answer leaves the columns empty");
    assert_eq!(
        &EXTRA_COLUMNS[EXTRA_COLUMNS.len() - GLASS..],
        [
            "glass_frame",
            "present_to_glass_ms",
            "presentation_flags",
            "glass_ns"
        ]
    );
}

#[test]
fn a_stalled_writer_never_blocks_the_caller() {
    let dir = std::env::temp_dir().join(format!("nightjar-timing-stall-{}", std::process::id()));
    let csv = TimingCsv::create(&dir).unwrap();
    // The channel holds 4096; the writer drains it, but nothing may ever wait on it.
    let started = std::time::Instant::now();
    for number in 0..20_000 {
        csv.row(Row { number, ..row() });
    }
    assert!(started.elapsed() < Duration::from_secs(5), "queuing 20000 rows took {:?}", started.elapsed());
    let lost = csv.lost();
    drop(csv);
    let rows = std::fs::read_to_string(&dir).unwrap().lines().count() - 1;
    let _ = std::fs::remove_file(&dir);
    assert_eq!(rows as u64 + lost, 20_000, "every row is written or counted as lost");
}

/// Manual: `RUBYLIGHT_TIMING_REPORT=<path to rust/release/timing_report.py> cargo test -p
/// nightjar-desktop timing_report -- --ignored`: Rubylight's report reads what is written.
#[test]
#[ignore = "needs Rubylight's timing_report.py; see the doc comment"]
fn timing_report_accepts_a_file_the_desktop_wrote() {
    let Some(script) = crate::sdl::test_input("RUBYLIGHT_TIMING_REPORT", "Rubylight's timing_report.py") else { return };
    let script = script.to_string_lossy().into_owned();
    let path = std::env::temp_dir().join(format!("nightjar-timing-report-{}.csv", std::process::id()));
    let csv = TimingCsv::create(&path).unwrap();
    for number in 0..40u32 {
        let base = 5_000_000 + u64::from(number) * 16_667;
        let present = 100_000 + u64::from(number) * 16_667;
        let timing = HostTiming { frame: number, host_us: 3_000, queue_us: 1_000, encode_us: 1_500, send_us: 200 };
        let extra = HostTimingExtra { presented_at_us: present, capture_us: 200, convert_us: 300 };
        csv.reports(&[(timing, Some(extra))]);
        csv.row(Row {
            number,
            rtp: (u64::from(number) * 1_500) as u32,
            receive_us: base,
            enqueue_us: base + 300,
            input_us: base + 400,
            output_us: base + 2_400,
            render_us: base + 5_000,
            host_latency: 0,
            drops: 0,
            // client = host + 4.9 s
            clock: Some((4_900_000, 600)),
            early: 1,
            first_block_us: base + 1_000,
            due_us: 0,
            begin_us: 0,
            scan: ScanReport::default(),
            flip: Flip::default(),
        });
    }
    drop(csv);
    let output = std::process::Command::new("python").args([&script]).arg(&path).output().expect("python");
    let _ = std::fs::remove_file(&path);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "timing_report.py failed: {}{}", text, String::from_utf8_lossy(&output.stderr));
    println!("{text}");
    assert!(text.contains("clock_sync"), "joined with the clock offset: {text}");
    assert!(text.contains("end_to_end") && text.contains("decode"), "{text}");
}

#[test]
fn batched_out_of_order_answers_stay_with_their_frames_without_another_present() {
    let path = std::env::temp_dir().join(format!("nightjar-glass-{}", std::process::id()));
    let csv = TimingCsv::create(&path).unwrap();
    for number in 7..=10 {
        csv.row(Row { number, ..row() });
    }
    for frame in [10, 6, 7, 9] {
        csv.glass(Glass {
            frame: Some(frame),
            at_us: Some(1000 + u64::from(frame)),
            ..Glass::default()
        });
    }
    drop(csv);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let tails: Vec<_> = text.lines().skip(1).map(|line| {
        let fields: Vec<_> = line.split(',').collect();
        (fields[0], fields[fields.len() - GLASS], fields[fields.len() - 1])
    }).collect();
    assert_eq!(tails, [("7", "7", "1007000"), ("8", "", ""), ("9", "9", "1009000"), ("10", "10", "1010000")]);
}

#[test]
fn the_picture_channel_does_not_carry_space_for_an_empty_wayland_reply() {
    // At 4096 slots another 48 bytes per message costs 192 KiB, even on Windows.
    let message = Message::Row(row());
    let bytes = std::mem::size_of_val(&message);
    assert!(bytes <= 200, "{bytes} bytes per slot");
    let Message::Row(picture) = message else { unreachable!() };
    assert_eq!(picture, row(), "the picture stays inline");
}
