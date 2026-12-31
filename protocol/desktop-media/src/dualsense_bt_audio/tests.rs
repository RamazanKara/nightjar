//! Report 0x36 against vectors from an independent CRC-32 (Python's zlib), the resampling and
//! decimation, the Opus packet size, the haptics that go two blocks at a time, and the worker on
//! a recording HID device.

use super::*;
use std::sync::mpsc::{Receiver, Sender, channel};

#[test]
fn the_checksum_is_crc32_over_the_0xa2_seed() {
    assert_eq!(
        crc32(0, b"123456789"),
        0xCBF4_3926,
        "the standard check value"
    );
    // The register after the seed byte, as moonlight-qt starts from it.
    assert_eq!(crc32(0, &[0xA2]), 0xEADA_2D49);
}

fn golden(haptics: Option<&[u8; 64]>) -> [u8; REPORT_BYTES] {
    report(0x13, 7, &[0x11; OPUS_BYTES], haptics)
}

#[test]
fn a_report_with_haptics_matches_the_golden_vector() {
    let out = golden(Some(&[0x22; 64]));
    assert_eq!(
        out[..15],
        [
            0x36, 0x30, 0x91, 7, 0xFE, 0x30, 0x30, 0x30, 0x30, 0x30, 7, 0x90, 63, 0xA0, 0x80
        ]
    );
    assert_eq!((out[18], out[20], out[50]), (0x64, 0x30, 0x02));
    assert_eq!(out[76..78], [0x92, 64]);
    assert!(out[78..142].iter().all(|b| *b == 0x22));
    assert_eq!(out[142..144], [0x93, 200]);
    assert!(out[144..344].iter().all(|b| *b == 0x11));
    assert!(out[344..394].iter().all(|b| *b == 0));
    assert_eq!(
        u32::from_le_bytes(out[394..].try_into().unwrap()),
        0x8720_8C8D
    );
}

#[test]
fn a_speaker_only_report_moves_the_opus_packet_up() {
    let out = golden(None);
    assert_eq!(out[76..78], [0x93, 200]);
    assert!(out[78..278].iter().all(|b| *b == 0x11));
    assert!(out[278..394].iter().all(|b| *b == 0));
    assert_eq!(
        u32::from_le_bytes(out[394..].try_into().unwrap()),
        0x77E4_4BFD
    );
}

#[test]
fn resampling_uses_exact_16_15_phase_and_stays_continuous_across_blocks() {
    let mut frames = [[0i16; 2]; REPORT_FRAMES];
    for (i, frame) in frames.iter_mut().enumerate() {
        *frame = [i as i16 * 8, -(i as i16) * 8];
    }
    let out = resample(&frames);
    assert_eq!(out[..2], [0, 0]);
    // Output frame 240 sits at exact input 240 * 16 / 15 = 256.
    assert_eq!(out[480], 2048);
    // Output frame 479 sits at input 479 * 16 / 15 = 510 + 14/15 -> round(4087.47) = 4087.
    assert_eq!(out[958..], [4087, -4087]);
    assert!(
        out.as_chunks::<2>()
            .0
            .iter()
            .all(|frame| frame[0] == -frame[1])
    );

    // Continuous 4 kHz sine wave spanning two 512-frame blocks must advance by exact 16/15
    // input frames across the block boundary with no endpoint-pinned phase reset.
    let sample_at = |t: f64| -> i16 {
        ((2.0 * std::f64::consts::PI * 4000.0 * t / 48_000.0).sin() * 20_000.0).round() as i16
    };
    let mut block0 = [[0i16; 2]; REPORT_FRAMES];
    let mut block1 = [[0i16; 2]; REPORT_FRAMES];
    for i in 0..REPORT_FRAMES {
        let s0 = sample_at(i as f64);
        let s1 = sample_at((i + REPORT_FRAMES) as f64);
        block0[i] = [s0, -s0];
        block1[i] = [s1, -s1];
    }
    let out0 = resample(&block0);
    let out1 = resample(&block1);
    let combined: Vec<i16> = out0
        .as_chunks::<2>()
        .0
        .iter()
        .chain(out1.as_chunks::<2>().0.iter())
        .map(|f| f[0])
        .collect();
    // Check across the boundary (indices 475..485) against the analytical 16/15-stepped sine.
    // Linear interpolation of a 4 kHz sine at 48 kHz has max chord error < 1000 LSB; a phase
    // reset jumps by thousands of LSB across 479 -> 480.
    for (idx, &actual) in combined.iter().enumerate().take(486).skip(474) {
        let t = idx as f64 * (16.0 / 15.0);
        let lo = t.floor() as usize;
        let frac = t - lo as f64;
        let expected = ((1.0 - frac) * f64::from(sample_at(lo as f64))
            + frac * f64::from(sample_at((lo + 1) as f64)))
        .round() as i16;
        assert!(
            (i32::from(actual) - i32::from(expected)).abs() <= 1,
            "phase discontinuity at output frame {idx}: actual={actual} expected={expected}"
        );
    }
}

#[test]
fn haptics_go_as_32_signed_bytes_per_channel_at_3_khz() {
    let mut frames = [[0i16; 2]; REPORT_FRAMES];
    for (i, frame) in frames.iter_mut().enumerate() {
        *frame = if i < 16 {
            [0x4000, -0x4000]
        } else if i >= 496 {
            [i16::MAX, i16::MIN]
        } else {
            [0, 0]
        };
    }
    let out = decimate(&frames);
    assert_eq!(out[..2], [0x40, 0xC0]);
    assert_eq!(out[2..62], [0; 60]);
    assert_eq!(out[62..], [0x7F, 0x80]);
}

#[test]
fn every_packet_is_exactly_200_bytes() {
    let mut player = Player::new(Arc::default()).unwrap();
    assert!(player.silence().is_some());
    let mut loud = [[0i16; 2]; REPORT_FRAMES];
    for (i, frame) in loud.iter_mut().enumerate() {
        let v = ((i as f32 * 0.07).sin() * 20_000.0) as i16;
        *frame = [v, v / 2];
    }
    for _ in 0..4 {
        let out = player.make(&loud, None).unwrap();
        assert_eq!(out[76..78], [0x93, 200]);
    }
}

fn pcm(sequence: u32, value: i16) -> Pcm {
    Pcm {
        controller: 0,
        sequence,
        samples: [value, value]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .cycle()
            .take(960)
            .collect(),
    }
}

#[test]
fn reports_go_only_while_there_is_sound_and_haptics_only_while_they_play() {
    let mix = Arc::new(Mutex::new(Mix::default()));
    let mut player = Player::new(mix.clone()).unwrap();
    let now = Instant::now();
    assert!(player.tick(now).is_none(), "silence sends nothing");
    for sequence in 0..4 {
        lock(&mix).speaker.offer(&pcm(sequence, 1000), now);
    }
    let first = player.tick(now).unwrap();
    assert_eq!(
        (first[1], first[10], first[76]),
        (0, 0, 0x93),
        "speaker alone"
    );
    lock(&mix).haptics.offer(&pcm(9, 300), now);
    let second = player.tick(now).unwrap();
    assert_eq!(
        (second[1], second[10], second[76]),
        (0x10, 1, 0x92),
        "with haptics"
    );
    assert!(player.tick(now + IDLE).is_none(), "quiet again");
}

#[test]
fn a_stream_starts_once_it_holds_enough_and_a_gap_starts_it_over() {
    let mut fifo = Fifo::default();
    let now = Instant::now();
    fifo.offer(&pcm(0, 5), now);
    fifo.offer(&pcm(1, 5), now);
    assert_eq!(fifo.take(now)[0], [0, 0], "480 frames: still filling");
    fifo.offer(&pcm(2, 5), now);
    fifo.offer(&pcm(2, 7), now);
    assert_eq!(fifo.frames.len(), 720, "a duplicate is dropped");
    fifo.offer(&pcm(3, 5), now);
    assert_eq!(fifo.take(now)[511], [5, 5]);
    fifo.offer(&pcm(9, 6), now);
    assert_eq!(fifo.frames.len(), 240, "a gap drops what was held");
    assert_eq!(fifo.take(now)[0], [0, 0]);
    for sequence in 10..20 {
        fifo.offer(&pcm(sequence, 6), now);
    }
    assert!(fifo.frames.len() <= MAX_FRAMES);
}

#[test]
fn silent_packets_while_inactive_are_not_queued_and_short_tails_flush_with_fade() {
    let mut fifo = Fifo::default();
    let t0 = Instant::now();
    // Silent packets while inactive must never fill the FIFO.
    for seq in 0..4 {
        fifo.offer(&pcm(seq, 0), t0);
    }
    assert!(fifo.frames.is_empty());
    assert!(!fifo.active(t0));

    // A short 240-frame (< 512 and < 768) sound waits briefly, then flushes with a smooth fade-out.
    fifo.offer(&pcm(4, 16_000), t0);
    assert_eq!(fifo.frames.len(), 240);
    assert_eq!(
        fifo.take(t0)[0],
        [0, 0],
        "not yet idle long enough to flush"
    );
    let flushed = fifo.take(t0 + TAIL_FLUSH);
    assert_eq!(flushed[0], [16_000, 16_000]);
    assert_eq!(flushed[239], [16_000, 16_000]);
    let max_step = 16_000 / TAIL_FADE_FRAMES as i32 + 2;
    for i in 240..(240 + TAIL_FADE_FRAMES) {
        let prev = i32::from(flushed[i - 1][0]);
        let cur = i32::from(flushed[i][0]);
        assert!(
            (prev - cur).abs() <= max_step,
            "tail click at {i}: {prev} -> {cur}"
        );
        assert!(cur <= prev);
    }
    assert_eq!(flushed[240 + TAIL_FADE_FRAMES - 1], [0, 0]);
    assert!(
        flushed[240 + TAIL_FADE_FRAMES..]
            .iter()
            .all(|&f| f == [0, 0])
    );
    assert!(fifo.frames.is_empty());
}

/// A HID device that records the reports it takes: `refuse(n)` says whether its `n`th write
/// (0 being the probe) fails.
struct Recorder {
    sent: Sender<Vec<u8>>,
    refuse: fn(usize) -> bool,
    writes: usize,
    held: Option<Held>,
}

/// Writes from the `from`th on say they started, then wait until the test lets them go.
struct Held {
    from: usize,
    entered: Sender<()>,
    release: Receiver<()>,
}

/// Ends a held call that nothing released, so a caller that waited for it fails its test.
const HANG: Duration = Duration::from_secs(30);

impl Recorder {
    fn new(sent: Sender<Vec<u8>>, refuse: fn(usize) -> bool) -> Self {
        Self {
            sent,
            refuse,
            writes: 0,
            held: None,
        }
    }

    /// A recorder whose writes are held from the `from`th on, with the word that one started
    /// and the sender that lets them go when dropped.
    fn held(
        sent: Sender<Vec<u8>>,
        refuse: fn(usize) -> bool,
        from: usize,
    ) -> (Self, Receiver<()>, Sender<()>) {
        let (entered, started) = channel();
        let (release, released) = channel();
        let mut recorder = Self::new(sent, refuse);
        recorder.held = Some(Held {
            from,
            entered,
            release: released,
        });
        (recorder, started, release)
    }
}

impl Output for Recorder {
    fn write(&mut self, report: &[u8]) -> bool {
        let n = self.writes;
        self.writes += 1;
        if let Some(held) = self.held.as_ref().filter(|held| n >= held.from) {
            let _ = held.entered.send(());
            let _ = held.release.recv_timeout(HANG);
        }
        if (self.refuse)(n) {
            return false;
        }
        let _ = self.sent.send(report.to_vec());
        true
    }
}

/// Feeds `audio` a speaker block per 5 ms, as a host does however late the worker runs, until
/// it stops, `until` passes or `want` reports arrived: the reports it took meanwhile.
fn play(
    audio: &BtAudio,
    reports: &Receiver<Vec<u8>>,
    until: Duration,
    want: usize,
) -> Vec<Vec<u8>> {
    let (mut sequence, mut played) = (0, Vec::new());
    let deadline = Instant::now() + until;
    while audio.alive() && played.len() < want && Instant::now() < deadline {
        audio.offer(&pcm(sequence, 2000), true);
        sequence += 1;
        if let Ok(out) = reports.recv_timeout(Duration::from_millis(5)) {
            played.push(out);
        }
    }
    played.extend(reports.try_iter());
    played
}

#[test]
fn the_worker_probes_plays_and_stops_after_a_second_of_refused_writes() {
    let (sent, reports) = channel();
    let refused = BtAudio::start(Recorder::new(sent.clone(), |_| true)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while refused.alive() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!refused.alive(), "refused probe stops the worker");
    let audio = BtAudio::start(Recorder::new(sent, |n| n >= 3)).unwrap();
    let probe = reports.recv().unwrap();
    assert_eq!(
        (probe.len(), probe[0], probe[76]),
        (REPORT_BYTES, 0x36, 0x93)
    );
    let started = Instant::now();
    let played = play(&audio, &reports, Duration::from_secs(10), usize::MAX);
    assert_eq!(played.len(), 2, "two accepted reports");
    for out in played {
        let mut check = out.clone();
        seal(&mut check);
        assert_eq!(check, out, "a valid checksum");
    }
    assert!(!audio.alive(), "refused writes stop the worker");
    assert!(started.elapsed() >= GIVE_UP, "only after a second of them");
}

#[test]
fn start_runs_probe_on_worker_thread_without_blocking_caller() {
    let (sent, reports) = channel();
    let (slow, _started, release) = Recorder::held(sent, |_| false, 0);
    let audio = BtAudio::start(slow).unwrap();
    assert!(reports.try_recv().is_err(), "start waited for the probe");
    drop(release);
    let probe = reports
        .recv_timeout(Duration::from_secs(2))
        .expect("worker sent probe");
    assert_eq!(
        (probe.len(), probe[0], probe[76]),
        (REPORT_BYTES, 0x36, 0x93)
    );
    drop(audio);
    settle(Duration::from_secs(2));
}

#[test]
fn a_moment_of_refused_writes_leaves_it_playing() {
    let (sent, reports) = channel();
    let audio = BtAudio::start(Recorder::new(sent, |n| (2..=6).contains(&n))).unwrap();
    reports.recv().unwrap();
    // Eight writes take under 100 ms: two seconds allow for a busy machine, not for a worker
    // that pauses after a refusal.
    let played = play(&audio, &reports, Duration::from_secs(2), 3);
    assert!(
        audio.alive(),
        "five refused writes in a row are a busy link"
    );
    assert!(
        played.len() >= 3,
        "it plays on soon after them: {} reports",
        played.len()
    );
}

#[test]
fn dropping_it_never_waits_for_a_write_in_progress() {
    let (sent, reports) = channel();
    let (slow, started, release) = Recorder::held(sent, |_| false, 1);
    let audio = BtAudio::start(slow).unwrap();
    reports.recv().unwrap();
    audio.offer(&pcm(0, 2000), true);
    // The worker's next tick starts a write that stays in progress.
    started.recv_timeout(HANG).expect("a write in progress");
    drop(audio);
    assert!(reports.try_recv().is_err(), "drop waited for the write");
    drop(release);
    settle(Duration::from_secs(2));
}

#[test]
fn desktop_platforms_including_macos_enable_bluetooth_dualsense_audio() {
    assert!(supports_bt_audio_os("windows"));
    assert!(supports_bt_audio_os("linux"));
    assert!(supports_bt_audio_os("macos"));
    assert!(!supports_bt_audio_os("android"));
    assert!(!supports_bt_audio_os("ios"));

    // Windows and Linux require WIRELESS regardless of HID path.
    for os in ["windows", "linux"] {
        assert!(supports_bt_audio_connection(
            os,
            SDL_JOYSTICK_CONNECTION_WIRELESS,
            true
        ));
        assert!(supports_bt_audio_connection(
            os,
            SDL_JOYSTICK_CONNECTION_WIRELESS,
            false
        ));
        assert!(!supports_bt_audio_connection(
            os,
            SDL_JOYSTICK_CONNECTION_WIRED,
            true
        ));
        assert!(!supports_bt_audio_connection(
            os,
            SDL_JOYSTICK_CONNECTION_UNKNOWN,
            false
        ));
        assert!(!supports_bt_audio_connection(
            os,
            SDL_JOYSTICK_CONNECTION_UNKNOWN,
            true
        ));
    }

    // macOS also admits UNKNOWN when SDL exposes no HID path (MFI/GameController or IOKit);
    // wired HIDAPI pads (WIRED) and unknown HIDAPI pads (has_hid_path=true) stay excluded.
    assert!(supports_bt_audio_connection(
        "macos",
        SDL_JOYSTICK_CONNECTION_WIRELESS,
        true
    ));
    assert!(supports_bt_audio_connection(
        "macos",
        SDL_JOYSTICK_CONNECTION_UNKNOWN,
        false
    ));
    assert!(!supports_bt_audio_connection(
        "macos",
        SDL_JOYSTICK_CONNECTION_UNKNOWN,
        true
    ));
    assert!(!supports_bt_audio_connection(
        "macos",
        SDL_JOYSTICK_CONNECTION_WIRED,
        true
    ));
    assert!(!supports_bt_audio_connection(
        "macos",
        SDL_JOYSTICK_CONNECTION_WIRED,
        false
    ));
    assert!(!supports_bt_audio_connection(
        "android",
        SDL_JOYSTICK_CONNECTION_WIRELESS,
        false
    ));
}

#[test]
fn report_and_audio_sequence_counters_wrap_cleanly() {
    let r0 = report(0x0F, 0xFF, &[0x55; OPUS_BYTES], None);
    assert_eq!((r0[0], r0[1], r0[10]), (0x36, 0xF0, 0xFF));
    let mut check = r0;
    seal(&mut check);
    assert_eq!(check, r0);

    let r1 = report(0x10, 0x00, &[0x55; OPUS_BYTES], None);
    assert_eq!((r1[0], r1[1], r1[10]), (0x36, 0x00, 0x00));
    let mut check1 = r1;
    seal(&mut check1);
    assert_eq!(check1, r1);
}

#[test]
fn macos_bt_hid_selection_filters_bus_serial_pid_and_collection() {
    let usb_ds = HidCandidate {
        path: "IOService:/usb/dualsense".into(),
        vendor_id: SONY_VENDOR_ID,
        product_id: DUALSENSE_PRODUCT_ID,
        serial: Some("AA:BB:CC:DD:EE:FF".into()),
        usage_page: HID_USAGE_PAGE_GENERIC_DESKTOP,
        usage: HID_USAGE_GAMEPAD,
        is_bluetooth: false,
    };
    let bt_ds_vendor = HidCandidate {
        path: "IOService:/bt/dualsense-aux".into(),
        vendor_id: SONY_VENDOR_ID,
        product_id: DUALSENSE_PRODUCT_ID,
        serial: Some("aa-bb-cc-dd-ee-ff".into()),
        usage_page: 0xFF00,
        usage: 0x01,
        is_bluetooth: true,
    };
    let bt_ds_pad = HidCandidate {
        path: "IOService:/bt/dualsense-pad".into(),
        vendor_id: SONY_VENDOR_ID,
        product_id: DUALSENSE_PRODUCT_ID,
        serial: Some("aa-bb-cc-dd-ee-ff".into()),
        usage_page: HID_USAGE_PAGE_GENERIC_DESKTOP,
        usage: HID_USAGE_GAMEPAD,
        is_bluetooth: true,
    };
    let bt_edge = HidCandidate {
        path: "IOService:/bt/edge-pad".into(),
        vendor_id: SONY_VENDOR_ID,
        product_id: DUALSENSE_EDGE_PRODUCT_ID,
        serial: Some("112233445566".into()),
        usage_page: HID_USAGE_PAGE_GENERIC_DESKTOP,
        usage: HID_USAGE_GAMEPAD,
        is_bluetooth: true,
    };

    // Never selects USB endpoints.
    assert_eq!(
        select_bt_hid_path(
            std::slice::from_ref(&usb_ds),
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            Some("AA:BB:CC:DD:EE:FF"),
        ),
        None
    );

    // Prefers Generic Desktop Gamepad collection and matches normalized serial across punctuation/case.
    assert_eq!(
        select_bt_hid_path(
            &[
                usb_ds.clone(),
                bt_ds_vendor.clone(),
                bt_ds_pad.clone(),
                bt_edge.clone(),
            ],
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            Some("AA:BB:CC:DD:EE:FF"),
        ),
        Some("IOService:/bt/dualsense-pad".into())
    );

    // Matches DualSense Edge by PID and normalized serial.
    assert_eq!(
        select_bt_hid_path(
            &[bt_ds_pad.clone(), bt_edge.clone()],
            SONY_VENDOR_ID,
            DUALSENSE_EDGE_PRODUCT_ID,
            Some("11-22-33-44-55-66"),
        ),
        Some("IOService:/bt/edge-pad".into())
    );

    // macOS MFI/GameController synthesizes DualSense PID (0x0CE6) even for a DualSense Edge (0x0DF2):
    // a sole Bluetooth DualSense Edge still matches cleanly, and serial matching works across both pads.
    assert_eq!(
        select_bt_hid_path(
            std::slice::from_ref(&bt_edge),
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            None,
        ),
        Some("IOService:/bt/edge-pad".into())
    );
    assert_eq!(
        select_bt_hid_path(
            &[bt_ds_pad.clone(), bt_edge.clone()],
            SONY_VENDOR_ID,
            DUALSENSE_PRODUCT_ID,
            Some("11:22:33:44:55:66"),
        ),
        Some("IOService:/bt/edge-pad".into())
    );

    // Refuses to guess when two Bluetooth DualSense controllers are connected without a serial.
    assert_eq!(
        select_bt_hid_path(&[bt_ds_pad.clone(), bt_edge.clone()], 0, 0, None),
        None
    );

    // Picks the sole Bluetooth DualSense unambiguously when serial is unavailable.
    assert_eq!(
        select_bt_hid_path(&[usb_ds, bt_ds_pad], 0, 0, None),
        Some("IOService:/bt/dualsense-pad".into())
    );
}

struct LifecycleOutput {
    prepare_ok: bool,
    /// What `prepare` waits for before it answers.
    prepare_gate: Option<Receiver<()>>,
    events: Sender<&'static str>,
    drains: Arc<AtomicUsize>,
}

impl Output for LifecycleOutput {
    fn prepare(&mut self) -> bool {
        if let Some(gate) = &self.prepare_gate {
            let _ = gate.recv_timeout(HANG);
        }
        let _ = self.events.send("prepare");
        self.prepare_ok
    }

    fn write(&mut self, _: &[u8]) -> bool {
        let _ = self.events.send("write");
        true
    }

    fn drain(&mut self) {
        self.drains.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn prepare_runs_before_probe_on_worker_and_failure_aborts_without_probing() {
    let (tx, rx) = channel();
    let drains = Arc::new(AtomicUsize::new(0));
    let (release, gate) = channel();
    let failed = BtAudio::start(LifecycleOutput {
        prepare_ok: false,
        prepare_gate: Some(gate),
        events: tx.clone(),
        drains: drains.clone(),
    })
    .unwrap();
    assert!(
        rx.try_recv().is_err(),
        "prepare must run on worker thread, not block start()"
    );
    drop(release);
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "prepare");
    let deadline = Instant::now() + Duration::from_secs(2);
    while failed.alive() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!failed.alive(), "failed prepare stops the worker cleanly");
    assert!(
        rx.try_recv().is_err(),
        "failed prepare must not send probe write"
    );
    assert_eq!(drains.load(Ordering::Relaxed), 0);

    // Successful prepare runs before probe and drains even while idle.
    let ok = BtAudio::start(LifecycleOutput {
        prepare_ok: true,
        prepare_gate: None,
        events: tx,
        drains: drains.clone(),
    })
    .unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "prepare");
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "write");
    // The worker drains after the probe and once per PERIOD while idle; wait on
    // its own counter with a deadline instead of a fixed sleep, which a loaded
    // machine can starve past (the same polling the `alive()` waits above use).
    let deadline = Instant::now() + Duration::from_secs(2);
    while drains.load(Ordering::Relaxed) < 3 && ok.alive() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        drains.load(Ordering::Relaxed) >= 3,
        "worker drains input queue while idle too: {} drains",
        drains.load(Ordering::Relaxed)
    );
    drop(ok);
    settle(Duration::from_secs(2));
}

#[test]
fn a_paired_report_matches_the_golden_vector() {
    let out = pair_report(0x13, 7, [&[0x22; 64], &[0x33; 64]]);
    assert_eq!(out.len(), 142);
    assert_eq!(
        out[..10],
        [0x32, 0x30, 0x91, 4, 0x66, 0x30, 0x30, 7, 0xD2, 64]
    );
    assert!(out[10..74].iter().all(|b| *b == 0x22), "first block first");
    assert!(out[74..138].iter().all(|b| *b == 0x33));
    assert_eq!(
        u32::from_le_bytes(out[138..].try_into().unwrap()),
        0x4293_2073
    );
}

/// A player of haptics alone on a link that takes one report per `write`, on a clock of its own,
/// for four seconds: the longest its queue was, and the share of the blocks offered that went out.
fn on_a_slow_link(write: Duration, pairs: bool) -> (usize, f64) {
    let mix = Arc::new(Mutex::new(Mix::default()));
    let mut player = Player::new(mix.clone()).unwrap();
    let start = Instant::now();
    let (mut at, mut offered, mut blocks, mut longest) = (Duration::ZERO, 0u32, 0u32, 0);
    while at < Duration::from_secs(4) {
        while Duration::from_millis(5) * offered <= at {
            let now = start + Duration::from_millis(5) * offered;
            lock(&mix).haptics.offer(&pcm(offered, 3000), now);
            longest = longest.max(lock(&mix).haptics.frames.len());
            offered += 1;
        }
        let now = start + at;
        let sent = match if pairs { player.pair(now) } else { Pair::No } {
            Pair::Due(_) => 2,
            Pair::Filling => {
                at += PAIR_POLL;
                continue;
            }
            Pair::No => u32::from(player.tick(now).is_some()),
        };
        blocks += sent;
        at += write.max(PERIOD * sent);
    }
    let due = f64::from(offered) * 240.0 / REPORT_FRAMES as f64;
    (longest, f64::from(blocks) / due)
}

#[test]
fn a_link_with_45_reports_a_second_plays_haptics_through_in_pairs() {
    // What a Mac's link was measured to take: a report per 22 ms or so.
    let slow = Duration::from_micros(22_200);
    let (longest, share) = on_a_slow_link(slow, true);
    assert!(share > 0.93, "only {share:.2} of the haptics went out");
    assert!(longest <= MAX_PAIR_FRAMES, "{longest} frames held");
    let (_, single) = on_a_slow_link(slow, false);
    assert!(single < 0.5, "single blocks cannot: {single:.2}");
    // A link much slower still drops old frames instead of falling ever further behind.
    let (longest, _) = on_a_slow_link(Duration::from_millis(60), true);
    assert!(longest <= MAX_PAIR_FRAMES, "{longest} frames held");
    // One that keeps up loses nothing.
    let (_, share) = on_a_slow_link(Duration::from_millis(15), true);
    assert!(share > 0.98, "{share:.2}");
}

#[test]
fn pairs_hold_consecutive_frames_and_leave_the_speaker_and_short_tails_to_single_blocks() {
    let mix = Arc::new(Mutex::new(Mix::default()));
    let mut player = Player::new(mix.clone()).unwrap();
    let now = Instant::now();
    assert!(matches!(player.pair(now), Pair::No), "silence");
    for sequence in 0..4 {
        lock(&mix)
            .haptics
            .offer(&pcm(sequence, 0x100 * (sequence as i16 + 1)), now);
    }
    assert!(
        matches!(player.pair(now), Pair::Filling),
        "960 of 1024 frames"
    );
    lock(&mix).haptics.offer(&pcm(4, 0x500), now);
    let Pair::Due(first) = player.pair(now) else {
        panic!("1200 frames are a pair")
    };
    assert_eq!((first[1], first[7]), (0, 0));
    // 240 host frames are 15 of the controller's: four packets and the start of the fifth.
    for (i, frame) in first[10..138].as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(*frame, [(i / 15 + 1) as u8; 2], "frame {i}");
    }

    // 176 frames are left and nothing follows: they go as a single block.
    let later = now + TAIL_FLUSH;
    assert!(matches!(player.pair(later), Pair::No));
    let tail = player.tick(later).unwrap();
    assert_eq!((tail[0], tail[1], tail[10], tail[78]), (0x36, 0x10, 2, 5));

    // Speaker sound: both go in report 0x36, though a pair's frames are held.
    for sequence in 5..10 {
        lock(&mix).haptics.offer(&pcm(sequence, 0x600), later);
        lock(&mix).speaker.offer(&pcm(sequence, 1000), later);
    }
    assert!(matches!(player.pair(later), Pair::No));
    let both = player.tick(later).unwrap();
    assert_eq!((both[0], both[1], both[10]), (0x36, 0x20, 3));
    assert_eq!((both[76], both[78], both[142]), (0x92, 6, 0x93));
}

/// A controller on a Mac that takes paired blocks or refuses each of them.
struct Mac {
    sent: Sender<Vec<u8>>,
    takes_pairs: bool,
}

impl Output for Mac {
    fn pairs(&self) -> bool {
        true
    }

    fn write(&mut self, report: &[u8]) -> bool {
        let _ = self.sent.send(report.to_vec());
        self.takes_pairs || report[0] != 0x32
    }
}

/// The reports `output` was given while haptics alone played, until they are `enough`.
fn haptics_on(
    output: Mac,
    reports: &Receiver<Vec<u8>>,
    enough: impl Fn(&[Vec<u8>]) -> bool,
) -> Vec<Vec<u8>> {
    const BLOCK: Duration = Duration::from_millis(5);
    let audio = BtAudio::start(output).unwrap();
    assert_eq!(reports.recv_timeout(HANG).unwrap()[0], 0x36, "the probe");
    let (mut sequence, mut played) = (0, Vec::new());
    let begun = Instant::now();
    while !enough(&played) && begun.elapsed() < HANG {
        // By the clock and a pair ahead of it: a busy Mac wakes this thread late.
        while BLOCK * sequence < begun.elapsed() + 5 * BLOCK {
            audio.offer(&pcm(sequence, 2000), false);
            sequence += 1;
        }
        if let Ok(out) = reports.recv_timeout(BLOCK) {
            played.push(out);
        }
    }
    assert!(audio.alive());
    played
}

/// How many of `played` are paired blocks.
fn pairs_in(played: &[Vec<u8>]) -> usize {
    played.iter().filter(|out| out[0] == 0x32).count()
}

#[test]
fn a_mac_gets_pairs_and_single_blocks_once_the_controller_refuses_them() {
    let (sent, reports) = channel();
    let taken = haptics_on(
        Mac {
            sent,
            takes_pairs: true,
        },
        &reports,
        |played| pairs_in(played) == 4,
    );
    assert_eq!(pairs_in(&taken), 4, "of {}", taken.len());
    for out in taken.iter().filter(|out| out[0] == 0x32) {
        assert_eq!(out.len(), PAIR_BYTES);
        let mut check = out.clone();
        seal(&mut check);
        assert_eq!(&check, out, "a valid checksum");
    }

    let (sent, reports) = channel();
    let refused = haptics_on(
        Mac {
            sent,
            takes_pairs: false,
        },
        &reports,
        |played| {
            let single = played.iter().rev().take_while(|out| out[0] == 0x36);
            pairs_in(played) >= PAIR_TRIES as usize && single.count() >= 9
        },
    );
    assert_eq!(
        pairs_in(&refused),
        PAIR_TRIES as usize,
        "no more tries than that"
    );
    let last = refused.last().unwrap();
    assert_eq!((last[0], last[76]), (0x36, 0x92), "single blocks play on");
    settle(Duration::from_secs(2));
}

#[test]
fn a_link_that_keeps_up_gets_no_pairs() {
    let (sent, reports) = channel();
    let audio = BtAudio::start(Recorder::new(sent, |_| false)).unwrap();
    for sequence in 0..12 {
        audio.offer(&pcm(sequence, 2000), false);
    }
    for _ in 0..3 {
        assert_eq!(reports.recv_timeout(HANG).unwrap()[0], 0x36);
    }
}
