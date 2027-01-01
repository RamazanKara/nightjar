//! Picture numbers that cannot belong to the stream, on each receive path: a number far ahead,
//! one near enough to be believed, real gaps, a count that starts over, and late packets.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Path {
    Gf8,
    Records,
    Gf16,
    Gf16Records,
}

const PATHS: [Path; 4] = [Path::Gf8, Path::Records, Path::Gf16, Path::Gf16Records];

/// A sender and the receiver, a picture every `interval_us`, that answers a key frame request
/// three pictures later.
struct Stream {
    path: Path,
    host: Host,
    seq: u16,
    rx: VideoReceiver,
    now_us: u64,
    interval_us: u64,
    key_in: Option<u32>,
    shown: Vec<u32>,
    key_requests: usize,
}

impl Stream {
    fn new(path: Path, fps: u64) -> Self {
        Self::with_rfi(path, fps, false)
    }

    fn with_rfi(path: Path, fps: u64, rfi: bool) -> Self {
        let mut cfg = config(match path {
            Path::Gf8 | Path::Gf16 => 0x1,
            _ => 0x01_0000,
        });
        cfg.rfi = rfi;
        cfg.pyrowave_records = matches!(path, Path::Records | Path::Gf16Records);
        let mut rx = VideoReceiver::new(cfg);
        if matches!(path, Path::Gf16 | Path::Gf16Records) {
            rx.enable_gf16();
        }
        Self {
            path,
            host: Host::new(),
            seq: 100,
            rx,
            now_us: 1_000_000,
            interval_us: 1_000_000 / fps,
            key_in: Some(0),
            shown: Vec::new(),
            key_requests: 0,
        }
    }

    fn packets(&mut self, key: bool) -> Vec<Vec<u8>> {
        let (payload, kind) = if key {
            (h264_idr(), 2)
        } else {
            (h264_p(2500), 1)
        };
        match self.path {
            Path::Gf8 | Path::Records => self.host.frame(&payload, kind),
            _ => {
                let number = self.host.frame;
                self.host.frame = number.wrapping_add(1);
                gf16_test_frame(&mut self.seq, number, &payload, kind, 1000, 100, 20)
            }
        }
    }

    fn receive(&mut self, packet: &[u8]) {
        let mut events = Vec::new();
        self.rx.receive(packet, self.now_us, &mut events);
        self.take(events);
    }

    fn take(&mut self, events: Vec<VideoEvent>) {
        for event in events {
            match event {
                VideoEvent::Frame(f) => {
                    self.shown.push(f.number);
                    self.rx.frame_decoded(f.frame_type);
                }
                VideoEvent::Signal(VideoSignal::RequestIdr) => {
                    self.key_requests += 1;
                    self.key_in.get_or_insert(3);
                }
                // A key frame repairs lost references as well.
                VideoEvent::Signal(VideoSignal::InvalidateFrames { .. }) => {
                    self.key_in.get_or_insert(3);
                }
                _ => {}
            }
        }
    }

    fn next_packets(&mut self) -> Vec<Vec<u8>> {
        let key = match &mut self.key_in {
            Some(0) => {
                self.key_in = None;
                true
            }
            Some(n) => {
                *n -= 1;
                false
            }
            None => false,
        };
        self.packets(key)
    }

    /// `count` pictures as a clean network brings them.
    fn play(&mut self, count: usize) {
        for _ in 0..count {
            for packet in self.next_packets() {
                self.receive(&packet);
            }
            // The socket's idle wait between two pictures.
            let mut events = Vec::new();
            self.rx.expire_reorder(self.now_us + 1_500, &mut events);
            self.take(events);
            self.now_us += self.interval_us;
        }
    }

    /// The first packet of a picture `ahead` numbers past the next one. The stream's own
    /// numbers go on as if it had never been.
    fn stray(&mut self, ahead: u32) -> Vec<u8> {
        let (frame, seq, spi) = (self.host.frame, self.host.seq, self.host.spi);
        let own = self.seq;
        self.host.frame = frame.wrapping_add(ahead);
        let packet = self.packets(false).swap_remove(0);
        (self.host.frame, self.host.seq, self.host.spi) = (frame, seq, spi);
        self.seq = own;
        packet
    }

    /// Pictures in the longest run of numbers that was not shown.
    fn longest_gap(&self) -> u32 {
        let steps = self.shown.windows(2);
        steps.map(|w| w[1].wrapping_sub(w[0])).max().unwrap() - 1
    }
}

fn a_number_far_ahead_costs_no_picture(path: Path) {
    for ahead in [5_000, 2_000_000, 0x7000_0000, 0x7FFF_FFFF, 0x8000_0000] {
        let mut s = Stream::new(path, 120);
        s.play(9);
        let stray = s.stray(ahead);
        s.receive(&stray);
        s.play(1_191);
        assert_eq!(s.shown.len(), 1_200, "{path:?} {ahead}");
        assert_eq!(s.key_requests, 0, "{path:?} {ahead}");
    }
}

#[test]
fn a_number_far_ahead_costs_no_picture_gf8() {
    a_number_far_ahead_costs_no_picture(Path::Gf8);
}

#[test]
fn a_number_far_ahead_costs_no_picture_records() {
    a_number_far_ahead_costs_no_picture(Path::Records);
}

#[test]
fn a_number_far_ahead_costs_no_picture_gf16() {
    a_number_far_ahead_costs_no_picture(Path::Gf16);
}

#[test]
fn a_number_far_ahead_costs_no_picture_gf16_records() {
    a_number_far_ahead_costs_no_picture(Path::Gf16Records);
}

#[test]
fn a_believed_number_ahead_is_left_again_within_a_quarter_of_a_second() {
    for path in PATHS {
        for ((fps, ahead), rfi) in [(60, 900), (120, 900), (120, 100), (120, 30), (500, 1_000)]
            .into_iter()
            .flat_map(|case| [(case, false), (case, true)])
        {
            let mut s = Stream::with_rfi(path, fps, rfi);
            s.play(60);
            let stray = s.stray(ahead);
            s.receive(&stray);
            s.play(1_140);
            assert_eq!(s.shown.last(), Some(&1_200), "{path:?} {fps} {ahead} {rfi}");
            // The way back, the key frame's three pictures and the one it is noticed at.
            let most = fps as u32 / 4 + 8 + 5;
            let gap = s.longest_gap();
            assert!(gap <= most, "{path:?} {fps} {ahead} {rfi}: {gap} pictures");
            let keys = usize::from(matches!(path, Path::Gf8 | Path::Gf16));
            // With invalidation the short way that ends by itself needs no key frame.
            let keys = if rfi && ahead == 30 { 0 } else { keys };
            assert_eq!(s.key_requests, keys, "{path:?} {fps} {ahead} {rfi}");
        }
    }
}

#[test]
fn a_whole_small_picture_from_ahead_is_left_again_too() {
    // Unlike a first packet alone, it completes and moves everything behind the queue as well.
    for path in PATHS {
        let mut s = Stream::new(path, 120);
        s.play(60);
        let (frame, seq, spi, own) = (s.host.frame, s.host.seq, s.host.spi, s.seq);
        s.host.frame += 700;
        s.host.spi += 90_000;
        let number = s.host.frame;
        let packets = match path {
            Path::Gf8 | Path::Records => s.host.frame(&h264_p(300), 1),
            _ => gf16_test_frame(&mut s.seq, number, &h264_p(300), 1, 1000, 100, 20),
        };
        (s.host.frame, s.host.seq, s.host.spi, s.seq) = (frame, seq, spi, own);
        for packet in packets {
            s.receive(&packet);
        }
        s.play(300);
        assert_eq!(s.shown.last(), Some(&360), "{path:?}");
        let real = s.shown.iter().filter(|&&n| n <= 360).count();
        assert!(real >= 360 - 40, "{path:?}: {real}");
    }
}

#[test]
fn a_stray_first_packet_does_not_choose_the_streams_numbers() {
    for path in PATHS {
        let mut s = Stream::new(path, 120);
        let stray = s.stray(3_000_000);
        s.receive(&stray);
        s.play(120);
        assert_eq!(s.shown.last(), Some(&120), "{path:?}");
        assert!(s.shown.len() >= 80, "{path:?}: {}", s.shown.len());
    }
}

#[test]
fn a_long_gap_goes_on_with_its_first_picture() {
    for path in PATHS {
        for (fps, seconds) in [(120, 30), (500, 30), (500, 3_600)] {
            let mut s = Stream::new(path, fps);
            s.play(60);
            let away = (fps * seconds) as u32;
            s.host.frame += away;
            s.now_us += seconds * 1_000_000;
            s.key_in = Some(0);
            s.play(60);
            assert_eq!(s.shown.len(), 120, "{path:?} {fps} {seconds}");
        }
    }
}

#[test]
fn a_long_gap_the_clock_did_not_see_costs_three_pictures() {
    // The clock stood still while the device slept, or the access point first hands over what
    // it had kept: a big step with no time passed.
    for path in PATHS {
        let mut s = Stream::new(path, 120);
        s.play(60);
        s.host.frame += 30 * 120;
        s.play(60);
        let first = s.shown.iter().find(|&&n| n > 3_600).copied();
        let keys = matches!(path, Path::Gf8 | Path::Gf16);
        let wait = if keys { 3 + 4 } else { 3 };
        assert!(
            first.is_some_and(|n| n <= 3_661 + wait),
            "{path:?}: {first:?}"
        );
        assert_eq!(s.shown.last(), Some(&3_720), "{path:?}");
    }
}

#[test]
fn the_numbers_wrap() {
    for path in PATHS {
        let mut s = Stream::new(path, 120);
        s.play(1);
        for number in [0x5000_0000, 0xA000_0000, u32::MAX - 99] {
            // At a rate the receiver believes, in weeks.
            s.now_us += 3_000_000_000_000;
            (s.host.frame, s.key_in) = (number, Some(0));
            s.play(60);
        }
        let stray = s.stray(2_000_000);
        s.receive(&stray);
        s.play(140);
        assert_eq!(s.shown.len(), 321, "{path:?}");
    }
}

#[test]
fn a_count_that_starts_over_is_followed() {
    for path in PATHS {
        let mut s = Stream::new(path, 120);
        s.host.frame = 50_000;
        s.play(60);
        (s.host.frame, s.host.spi) = (1, 0);
        s.key_in = Some(0);
        s.play(120);
        assert_eq!(s.shown.last(), Some(&120), "{path:?}");
        assert!(s.shown.len() >= 60 + 85, "{path:?}: {}", s.shown.len());
    }
}

#[test]
fn late_and_repeated_packets_do_not_take_the_stream_back() {
    for path in PATHS {
        let mut s = Stream::new(path, 120);
        let mut old = Vec::new();
        for _ in 0..240 {
            let packets = s.next_packets();
            for packet in &packets {
                s.receive(packet);
            }
            old.extend(packets);
            s.now_us += s.interval_us;
        }
        // A second of the stream again in one burst while the picture stands still.
        for packet in &old[..old.len() / 2] {
            s.now_us += 100;
            s.receive(packet);
        }
        // Then slowly, a picture's worth of old packets between each two new ones.
        for old in old.chunks(4).take(120) {
            s.play(1);
            for packet in old {
                s.receive(packet);
            }
        }
        // And one old packet again and again while nothing new comes.
        for _ in 0..200 {
            s.now_us += 5_000;
            s.receive(&old[0]);
        }
        s.play(10);
        assert_eq!(s.shown.len(), 370, "{path:?}");
        assert!(s.shown.is_sorted(), "{path:?}");
        assert_eq!(s.key_requests, 0, "{path:?}");
    }
}

#[test]
fn a_stray_stream_position_costs_one_picture() {
    // The number of a picture is right, but its count of packets since the start is far ahead.
    let mut s = Stream::new(Path::Gf8, 120);
    s.play(20);
    let spi = s.host.spi;
    s.host.spi = spi + 4_000_000;
    let packet = s.host.frame(&h264_p(300), 1).swap_remove(0);
    s.host.spi = spi;
    s.receive(&packet);
    s.play(60);
    assert_eq!(s.shown.last(), Some(&81));
    assert!(s.shown.len() >= 81 - 5, "{}", s.shown.len());
    assert_eq!(s.key_requests, 1);
}

#[test]
fn a_packet_in_the_other_framing_does_not_stop_a_gf16_stream() {
    for path in [Path::Gf16, Path::Gf16Records] {
        for ahead in [500, 2_000_000] {
            let mut s = Stream::new(path, 120);
            s.play(20);
            let mut other = Host::new();
            other.frame = s.host.frame + ahead;
            for packet in other.frame(&h264_p(300), 1) {
                s.receive(&packet);
            }
            s.play(100);
            assert_eq!(s.shown.len(), 120, "{path:?} {ahead}");
        }
    }
}

#[test]
fn a_placeholder_in_the_other_framing_is_shown_until_the_video_starts() {
    for path in [Path::Gf16, Path::Gf16Records] {
        for number in [1, 900, 3_000_000] {
            let mut s = Stream::new(path, 120);
            let mut other = Host::new();
            other.frame = number;
            if path == Path::Gf16 {
                for packet in other.frame(&h264_idr(), 2) {
                    s.receive(&packet);
                }
                assert_eq!(s.shown, [number]);
                s.shown.clear();
            } else {
                let stray = other.frame(&h264_p(3_000), 1).swap_remove(0);
                s.receive(&stray);
            }
            s.play(100);
            s.shown.retain(|&n| n <= 100);
            assert!(s.shown.len() >= 95, "{path:?} {number}: {}", s.shown.len());
            assert_eq!(s.shown.last(), Some(&100), "{path:?} {number}");
        }
    }
}

#[test]
fn the_clear_header_of_encrypted_video_moves_nothing() {
    let key = [7u8; 16];
    let cipher = ring::aead::LessSafeKey::new(
        ring::aead::UnboundKey::new(&ring::aead::AES_128_GCM, &key).unwrap(),
    );
    for feedback in [false, true] {
        for gf16 in [false, true] {
            let mut cfg = config(0x1);
            cfg.encryption_key = Some(key);
            let mut rx = VideoReceiver::new(cfg);
            if gf16 {
                rx.enable_gf16();
            }
            if feedback {
                rx.enable_transport_feedback();
            }
            let (mut host, mut seq, mut iv) = (Host::new(), 0, 0u64);
            let mut events = Vec::new();
            for number in 1..=100u32 {
                let (payload, kind) = if number == 1 {
                    (h264_idr(), 2)
                } else {
                    (h264_p(2500), 1)
                };
                let packets = if gf16 {
                    gf16_test_frame(&mut seq, number, &payload, kind, 1000, 100, 20)
                } else {
                    host.frame(&payload, kind)
                };
                for mut packet in packets {
                    let mut nonce = [0u8; 12];
                    nonce[..8].copy_from_slice(&iv.to_le_bytes());
                    iv += 1;
                    let tag = cipher
                        .seal_in_place_separate_tag(
                            ring::aead::Nonce::assume_unique_for_key(nonce),
                            ring::aead::Aad::empty(),
                            &mut packet,
                        )
                        .unwrap();
                    let mut datagram = nonce.to_vec();
                    datagram.extend_from_slice(&number.to_le_bytes());
                    datagram.extend_from_slice(tag.as_ref());
                    datagram.extend_from_slice(&packet);
                    // The same packet with another clear number, or other clear counters.
                    let mut stray = datagram.clone();
                    stray[..2].copy_from_slice(&(iv as u16 + 1_900).to_le_bytes());
                    for clear in [0, number + 900, number + 0x7000_0000, 1] {
                        stray[12..16].copy_from_slice(&clear.to_le_bytes());
                        rx.receive(&stray, u64::from(number) * 8_333, &mut events);
                    }
                    rx.receive(&datagram, u64::from(number) * 8_333, &mut events);
                }
            }
            assert_eq!(frames(&events).len(), 100, "{feedback} {gf16}");
            assert!(!events.iter().any(|e| matches!(
                e,
                VideoEvent::Signal(VideoSignal::TransportFeedback(r))
                    if r.flags != 0 || r.late != 0 || r.entries.contains(&0xFFFF)
            )));
        }
    }
}

/// `cargo test --release -p nightjar-gamestream --lib bench_receive_pictures -- --ignored --nocapture`
#[test]
#[ignore = "release microbenchmark"]
fn bench_receive_pictures() {
    use std::time::Instant;
    struct Discard(Vec<Frame>);
    impl VideoSink for Discard {
        fn frame(&mut self, frame: Frame) -> Result<(), Frame> {
            self.0.push(frame);
            Ok(())
        }
        fn signal(&mut self, _: VideoSignal) {}
    }
    const PICTURES: u32 = 20_000;
    for path in PATHS {
        let mut s = Stream::new(path, 120);
        // About 100 Mbps at 120 fps. Only the numbers change from picture to picture.
        let payload = h264_p(100_000);
        let mut packets = match path {
            Path::Gf8 | Path::Records => s.host.frame(&payload, 2),
            _ => gf16_test_frame(&mut s.seq, 1, &payload, 2, 1000, 200, 20),
        };
        let count = packets.len();
        let data = payload.len().div_ceil(1008) as u32;
        let mut best = f64::MAX;
        let (mut number, mut now) = (0u32, 0u64);
        for _ in 0..7 {
            let mut sink = Discard(Vec::new());
            let mut spent = std::time::Duration::ZERO;
            let mut completed = 0;
            for _ in 0..PICTURES / 7 {
                number += 1;
                now += 8_333;
                for (i, p) in packets.iter_mut().enumerate() {
                    let seq = (number * count as u32 + i as u32) as u16;
                    p[2..4].copy_from_slice(&seq.to_be_bytes());
                    p[20..24].copy_from_slice(&number.to_le_bytes());
                    if matches!(path, Path::Gf8 | Path::Records) && (i as u32) < data {
                        let index = (number * data + i as u32) << 8;
                        p[16..20].copy_from_slice(&index.to_le_bytes());
                    }
                }
                let start = Instant::now();
                for p in &packets {
                    s.rx.receive(p, now, &mut sink);
                }
                spent += start.elapsed();
                completed += sink.0.len();
                for frame in sink.0.drain(..) {
                    s.rx.recycle(frame);
                }
            }
            assert!(completed > 0 || path == Path::Gf8 || path == Path::Gf16);
            let ns = spent.as_nanos() as f64 / f64::from(PICTURES / 7) / count as f64;
            best = best.min(ns);
        }
        eprintln!("{path:?}: {best:.2} ns/packet, {count} packets a picture");
    }
}
