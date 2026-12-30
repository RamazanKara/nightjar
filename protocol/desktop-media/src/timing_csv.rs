//! The client timing CSV (3.0 A8, measure only): one row per picture shown, in the format of
//! Nightjar Android's `nightjar-latency.csv` (`FrameLatencyStats.CSV_HEADER`), so Rubylight's
//! `rust/release/timing_report.py` joins it with the host record through the 0x5537 clock
//! offset (docs/timing-record.md, section 2).
//!
//! Off unless `NIGHTJAR_TIMING_CSV` names a file, or a folder that gets `nightjar-latency.csv`.
//! The UI thread hands each row to a bounded channel with `try_send` and never waits: a writer
//! thread formats and writes, holding every row for a short while so the host's report for the
//! frame (it follows the frame's last packet) can be joined. A full channel drops the row and
//! counts it in `csv_rows_lost`.
//!
//! Times are nanoseconds on the session clock (`session::now_us`, the clock 0x5537 offsets are
//! measured against, `client = host + offset`). Columns that exist only for MediaCodec (release,
//! callback, frame rates, the host stage milliseconds) are empty; the nine host columns come
//! from the extended 0x5536 report. Two desktop columns follow the host columns (a reader
//! that goes by name ignores them): `early` (0 decoded whole, 1 early decode, 2 early decode
//! fell back to the whole frame) and `first_block_ns` (when the first block of an early frame
//! was decoded; empty otherwise), for the early-decode comparison in docs/early-decode.md.
//!
//! Four columns follow for the beam race (docs/beam-racing.md): `slices_decoded` (slice decodes
//! done for the frame, the final decode included), `first_slice_ready_ns` and
//! `last_slice_ready_ns` (when the first slice's decode and the last one finished) and
//! `row_ordered` (1 when the frame's records arrived in the host's row order, 0 when not); all
//! empty when the beam race is off.
//! Three more tell where the display's beam was when the present was issued (the same
//! doc, "Scan line and capability"): `scan_line_at_present` and `in_vblank_at_present`
//! (`D3DKMTGetScanLine`, 1 or 0) and `race_reason` (`on`, or what rules racing out: `no tearing`,
//! `no scanline`, `no scan seen`, `scan rows differ from the display's`, `not fullscreen`,
//! `no VRR`, `no idle at this frame rate`, `no VRR scan restart`, `no scanline VRR on`, the words of
//! `stream::scanline::Reason`; empty while it is being checked); all empty when the beam race is
//! off.
//! Four more describe how the frame was put on the screen (docs/beam-racing.md, "Raced
//! presenter"), all empty when the beam race is off or the display's scan is not known:
//! `scan_start_ns` (when the first picture row was expected on the screen: the first present's
//! issue time plus the measured start delay), `present_ns` (the issue time of each present of the
//! frame, `|` separated, a raced frame has several), `mid_row_age_ns` (when the beam reaches the
//! middle row minus when the slice that holds it was ready, for raced frames and for frames shown
//! whole alike) and `late_slices` (slices the beam had already passed when they were ready).
//! The present-scheduler columns Android appends to the host's (`sched_vsync_ns` to
//! `our_stack_ms`) are empty here, so a reader that goes by name sees the same header, but for
//! `sched_hold_ms` (how long fractional V-Sync held the picture for its turn) and `our_stack_ms`
//! (enqueue-to-input plus output-to-render). A frame the beam race
//! did not present has its one present's issue time in `present_ns`.
//!
//! Seven more desktop columns break the wait between decoding and showing a picture down
//! (docs/pyrowave-decode.md, "Where the time between decoded and shown goes"): `due_ns` (when the
//! pacer meant to present it), `present_begin_ns` (the presenter began drawing it), and, on
//! Windows, the swap chain's frame statistics read right after the present call:
//! `present_count` (the chain's count for this present), `stat_present_count`,
//! `stat_present_refresh` and `stat_sync_refresh` (DXGI_FRAME_STATISTICS' PresentCount,
//! PresentRefreshCount and SyncRefreshCount) and `stat_sync_ns` (SyncQPCTime on the session clock).
//!
//! On Wayland, `glass_ns` dates `glass_frame` on the session clock. The compositor answers
//! asynchronously. Its `present_to_glass_ms` starts at the feedback request, before the
//! fractional V-Sync wait, so adding this duration to `present_ns` would count the wait twice.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use nightjar_core::session;
use nightjar_core::timing_record::{self as record, Record};
use rubylight_protocol::control::{HostTiming, HostTimingExtra};

use crate::stream::race_probe::ScanReport;

/// The receiver's own columns, in `FrameLatencyStats.CSV_HEADER` order; the nine host columns
/// (`record::HEADER`) follow.
pub const OWN_COLUMNS: [&str; 32] = [
    "frame_number", "pts_us", "receive_ns", "decoder_input_ns", "decoder_output_ns",
    "render_ns", "release_ns", "status", "receive_to_input_ms", "input_to_output_ms", "output_to_render_ms",
    "receive_to_render_ms", "csv_rows_lost", "host_processing_ms",
    "decode_to_present_ms", "receive_to_present_ms",
    "decode_to_release_ms", "decode_interval_ms", "release_interval_ms",
    "fps_sample_ns", "received_fps", "released_fps", "shown_fps", "present_drops", "enqueue_ns", "queue_wait_ms",
    "host_present_to_sent_ms", "host_queue_ms", "host_encode_ms", "host_send_ms",
    "callback_received_ns", "callback_delay_ms",
];

/// The Android present scheduler's columns after the host's, in `FrameLatencyStats.CSV_HEADER`
/// order: the desktop has no such scheduler, so they are always empty.
pub const SCHEDULER_COLUMNS: [&str; 10] = [
    "sched_vsync_ns", "sched_hold_ms", "sched_late", "queue_depth", "residency_excess_ms", "in_flight", "drop_reason",
    "release_timestamp_ns", "handoff_ns", "our_stack_ms",
];

/// The desktop's own columns after those.
pub const EXTRA_COLUMNS: [&str; 17] = [
    "early", "first_block_ns", "due_ns", "present_begin_ns", "present_count", "stat_present_count", "stat_present_refresh",
    "stat_sync_refresh", "stat_sync_ns",
    "scan_line_at_present", "in_vblank_at_present", "race_reason", "present_ns",
    "glass_frame", "present_to_glass_ms", "presentation_flags", "glass_ns",
];

pub fn header() -> String {
    format!("{},{},{},{}\n", OWN_COLUMNS.join(","), record::HEADER, SCHEDULER_COLUMNS.join(","), EXTRA_COLUMNS.join(","))
}

/// Rows waiting for the writer.
const QUEUE: usize = 4096;

/// What the UI thread knows when a picture has been presented. Times are µs on the session
/// clock, 0 when unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub number: u32,
    pub rtp: u32,
    /// The frame's first packet arrived.
    pub receive_us: u64,
    /// The frame was complete and queued for decoding.
    pub enqueue_us: u64,
    pub input_us: u64,
    /// Decoding finished.
    pub output_us: u64,
    /// The picture was handed to the display.
    pub render_us: u64,
    /// The host's processing latency in 1/10 ms (0 when not reported).
    pub host_latency: u16,
    /// Pictures replaced before they were shown, since the stream began.
    pub drops: u64,
    /// The clock offset (`client = host + offset`) and round trip, µs, when known.
    pub clock: Option<(i64, i64)>,
    /// 0 decoded whole, 1 early decode, 2 early decode fell back (see `Decoded::early`).
    pub early: u8,
    /// The first block of an early frame was decoded (µs), 0 when not.
    pub first_block_us: u64,
    /// When the pacer meant to present the picture, and when the presenter began on it (µs).
    pub due_us: u64,
    pub begin_us: u64,
    /// The display's beam at the present and the VRR display check verdict.
    pub scan: ScanReport,
    /// The swap chain's counters and vblank time just after the present call (0 when unknown).
    pub flip: Flip,
}

/// A delayed `wp_presentation` answer, matched by frame number in the host report window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Glass {
    pub frame: Option<u32>,
    /// From the feedback request to the glass (µs), None for an untimed answer.
    pub to_glass_us: Option<u64>,
    /// `wp_presentation_feedback.kind` bits.
    pub flags: Option<u32>,
    /// Presentation timestamp of `frame` on the session clock.
    pub at_us: Option<u64>,
}

impl Glass {
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn presented(shown: &crate::stream::wl_presentation::Shown) -> Option<Self> {
        use crate::stream::wl_presentation::Outcome;

        let Outcome::Presented { to_glass_ns, flags } = shown.outcome else {
            return None;
        };
        Some(Self {
            frame: Some(shown.frame),
            to_glass_us: to_glass_ns.map(|ns| ns / 1000),
            flags: Some(flags),
            at_us: shown.glass_us(),
        })
    }
}

/// `IDXGISwapChain::GetFrameStatistics` and the chain's present count, read after a present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flip {
    pub present_count: u32,
    pub stat_present_count: u32,
    pub stat_present_refresh: u32,
    pub stat_sync_refresh: u32,
    /// SyncQPCTime on the session clock, µs.
    pub stat_sync_us: u64,
    /// How long fractional V-Sync held the picture before its present (`sched_hold_ms`).
    pub held_wait_us: Option<u64>,
    /// When the present call was issued (`present_ns`).
    pub issued_us: u64,
}

// The bounded channel reserves slots once. Keep rows inline to avoid allocating per picture.
enum Message {
    Row(Row),
    #[cfg(any(target_os = "linux", test))]
    Glass(Glass),
    Reports(Vec<(HostTiming, Option<HostTimingExtra>)>),
}

/// The open file. Dropping it writes what is waiting and closes the file.
pub struct TimingCsv {
    sender: Option<SyncSender<Message>>,
    lost: Arc<AtomicU64>,
    writer: Option<JoinHandle<()>>,
}

/// The file named by `NIGHTJAR_TIMING_CSV`, if it is set.
pub fn path_from_env() -> Option<PathBuf> {
    let value = std::env::var_os("NIGHTJAR_TIMING_CSV").filter(|v| !v.is_empty())?;
    // An iPhone's app folder has a new name with each install: a plain file name goes to the
    // folder the Files app shows (Library/Caches on an Apple TV).
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    let value = nightjar_desktop_config::downloads_dir()?.join(value);
    Some(resolve(Path::new(&value)))
}

/// A folder gets `nightjar-latency.csv` (Android's file name); anything else is the file.
pub fn resolve(path: &Path) -> PathBuf {
    if path.is_dir() { path.join("nightjar-latency.csv") } else { path.to_owned() }
}

impl TimingCsv {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        Self::open(path, false)
    }

    pub fn append(path: &Path) -> std::io::Result<Self> {
        Self::open(path, true)
    }

    fn open(path: &Path, append: bool) -> std::io::Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let raw = if append {
            OpenOptions::new().create(true).append(true).open(path)?
        } else {
            File::create(path)?
        };
        let needs_header = !append || raw.metadata()?.len() == 0;
        let mut file = BufWriter::new(raw);
        if needs_header {
            file.write_all(header().as_bytes())?;
            file.flush()?;
        }
        let (sender, inbox) = sync_channel(QUEUE);
        let lost = Arc::new(AtomicU64::new(0));
        let counter = lost.clone();
        let writer = std::thread::Builder::new()
            .name("timing-csv".into())
            .spawn(move || run(file, inbox, &counter))?;
        Ok(Self { sender: Some(sender), lost, writer: Some(writer) })
    }

    /// Queues one row. Never blocks; a full queue counts the row as lost.
    pub fn row(&self, row: Row) {
        self.send(Message::Row(row));
    }

    /// The row is queued before the next compositor poll. Send every reply, even between pictures.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn glass(&self, answer: Glass) {
        self.send(Message::Glass(answer));
    }

    /// Hands over the records of a 0x5536 report.
    pub fn reports(&self, records: &[(HostTiming, Option<HostTimingExtra>)]) {
        self.send(Message::Reports(records.to_vec()));
    }

    fn send(&self, message: Message) {
        let Some(sender) = &self.sender else { return };
        match sender.try_send(message) {
            Ok(()) => {}
            Err(TrySendError::Full(Message::Row(_))) => {
                self.lost.fetch_add(1, Ordering::Relaxed);
            }
            // A lost report leaves empty host columns; the row is still written.
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Rows lost because the writer fell behind.
    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }
}

impl Drop for TimingCsv {
    fn drop(&mut self) {
        self.sender = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if self.lost() > 0 {
            eprintln!("nightjar: the timing CSV lost {} rows (the writer fell behind)", self.lost());
        }
    }
}

// Keep the values sampled on arrival, including the loss count and FPS.
// Format once the report is due, directly into the writer's reusable line.
struct QueuedRow {
    row: Row,
    // Only the writer knows the answer. Don't send an empty copy with every picture.
    glass: Glass,
    lost: u64,
    previous_output: u64,
    fps: Option<f64>,
    due_us: u64,
}

impl QueuedRow {
    fn write_line(&self, out: &mut String, record: &mut Record) {
        let row = &self.row;
        out.clear();
        write_own_fields(out, row, self.lost, self.previous_output, self.fps);
        out.push(',');
        record.write_host_columns(out, row.number, row.rtp, row.clock);
        out.push(',');
        write_scheduler_fields(out, row);
        out.push(',');
        write_extra_fields(out, row, &self.glass);
    }
}

fn run(mut file: BufWriter<File>, inbox: std::sync::mpsc::Receiver<Message>, lost: &AtomicU64) {
    let mut record = Record::default();
    let mut previous_output = 0u64;
    let mut shown = ShownFps::default();
    let mut pending = VecDeque::new();
    let mut line = String::with_capacity(640);
    loop {
        let done = match inbox.recv_timeout(Duration::from_millis(100)) {
            Ok(Message::Row(row)) => {
                pending.push_back(QueuedRow {
                    row,
                    glass: Glass::default(),
                    lost: lost.load(Ordering::Relaxed),
                    previous_output,
                    fps: shown.push(row.render_us),
                    due_us: session::now_us() + record::ROW_DELAY_US,
                });
                previous_output = row.output_us;
                false
            }
            #[cfg(any(target_os = "linux", test))]
            Ok(Message::Glass(answer)) => {
                // A missing or expired row must never donate its timestamp to the next picture.
                if let Some(row) = pending.iter_mut().rev().find(|r| Some(r.row.number) == answer.frame) {
                    row.glass = answer;
                }
                false
            }
            Ok(Message::Reports(reports)) => {
                record.add_reports(reports);
                false
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => true,
        };
        let now = if done { u64::MAX } else { session::now_us() };
        let mut wrote = false;
        while pending.front().is_some_and(|row| row.due_us <= now || pending.len() >= QUEUE) {
            let row = pending.pop_front().expect("front row");
            row.write_line(&mut line, &mut record);
            let _ = writeln!(file, "{line}");
            wrote = true;
        }
        if wrote || done {
            let _ = file.flush();
        }
        if done {
            return;
        }
    }
}

fn timestamp(us: u64) -> Option<u64> {
    (us != 0).then(|| us * 1000)
}

fn duration(start_us: u64, end_us: u64) -> Option<u64> {
    (start_us != 0 && end_us >= start_us).then(|| (end_us - start_us) * 1000)
}

fn field(out: &mut String, value: Option<impl std::fmt::Display>) {
    out.push(',');
    if let Some(value) = value {
        write!(out, "{value}").unwrap();
    }
}

fn milliseconds(out: &mut String, ns: Option<u64>) {
    out.push(',');
    if let Some(ns) = ns {
        write!(out, "{}.{:06}", ns / 1_000_000, ns % 1_000_000).unwrap();
    }
}

/// Shown pictures per second over the last second of presents.
#[derive(Default)]
struct ShownFps {
    renders: VecDeque<u64>,
}

impl ShownFps {
    /// Adds a present and gives the rate when the window spans two or more.
    fn push(&mut self, render_us: u64) -> Option<f64> {
        self.renders.push_back(render_us);
        while self
            .renders
            .front()
            .is_some_and(|first| render_us.saturating_sub(*first) > 1_000_000)
        {
            self.renders.pop_front();
        }
        let span = render_us.saturating_sub(*self.renders.front()?);
        (self.renders.len() >= 2 && span > 0)
            .then(|| (self.renders.len() - 1) as f64 * 1e6 / span as f64)
    }
}

/// The receiver's own 32 columns of one row, comma separated.
pub fn own_fields(row: &Row, lost: u64, previous_output_us: u64, shown_fps: Option<f64>) -> String {
    let mut out = String::with_capacity(256);
    write_own_fields(&mut out, row, lost, previous_output_us, shown_fps);
    out
}

fn write_own_fields(
    out: &mut String,
    row: &Row,
    lost: u64,
    previous_output_us: u64,
    shown_fps: Option<f64>,
) {
    let output_to_render = duration(row.output_us, row.render_us);
    let receive_to_render = duration(row.receive_us, row.render_us);
    write!(out, "{},{}", row.number, record::rtp_host_us(row.rtp)).unwrap();
    field(out, timestamp(row.receive_us));
    field(out, timestamp(row.input_us));
    field(out, timestamp(row.output_us));
    field(out, timestamp(row.render_us));
    out.push_str(",,rendered"); // no release_ns
    milliseconds(out, duration(row.receive_us, row.input_us));
    milliseconds(out, duration(row.input_us, row.output_us));
    milliseconds(out, output_to_render);
    milliseconds(out, receive_to_render);
    field(out, Some(lost));
    milliseconds(
        out,
        (row.host_latency != 0).then_some(u64::from(row.host_latency) * 100_000),
    );
    milliseconds(out, output_to_render);
    milliseconds(out, receive_to_render);
    out.push(','); // decode_to_release_ms
    milliseconds(out, duration(previous_output_us, row.output_us));
    out.push(','); // release_interval_ms
    field(out, timestamp(row.render_us));
    out.push_str(",,,"); // received_fps, released_fps, then shown_fps
    if let Some(fps) = shown_fps {
        write!(out, "{fps:.2}").unwrap();
    }
    field(out, Some(row.drops));
    field(out, timestamp(row.enqueue_us));
    milliseconds(out, duration(row.enqueue_us, row.input_us));
    out.push_str(",,,,,,"); // four host stages, callback_received_ns and callback_delay_ms
}

/// The scheduler columns of one row. Only the fractional V-Sync hold and our
/// stack (enqueue-to-input plus output-to-render) are measured on desktop.
pub fn scheduler_fields(row: &Row) -> String {
    let mut out = String::with_capacity(48);
    write_scheduler_fields(&mut out, row);
    out
}

fn write_scheduler_fields(out: &mut String, row: &Row) {
    milliseconds(out, row.flip.held_wait_us.map(|us| us * 1000));
    out.push_str(",,,,,,,"); // sched_late through handoff_ns
    let stack = duration(row.enqueue_us, row.input_us)
        .zip(duration(row.output_us, row.render_us))
        .map(|(before, after)| before + after);
    milliseconds(out, stack);
}

/// The desktop columns of one row, comma separated.
pub fn extra_fields(row: &Row) -> String {
    let mut out = String::with_capacity(128);
    write_extra_fields(&mut out, row, &Glass::default());
    out
}

fn write_extra_fields(out: &mut String, row: &Row, glass: &Glass) {
    let count = |n: u32| (n != 0).then_some(n);
    let flip = &row.flip;
    write!(out, "{}", row.early).unwrap();
    field(out, timestamp(row.first_block_us));
    field(out, timestamp(row.due_us));
    field(out, timestamp(row.begin_us));
    field(out, count(flip.present_count));
    field(out, count(flip.stat_present_count));
    field(out, count(flip.stat_present_refresh));
    field(out, count(flip.stat_sync_refresh));
    field(out, timestamp(flip.stat_sync_us));
    field(out, row.scan.line);
    field(out, row.scan.vblank.map(u8::from));
    // Readers split on commas even inside quotes. The verdict is the only free text:
    // status is always "rendered" and presentation flags are fixed names joined by '|'.
    out.push(',');
    out.extend(
        row.scan
            .reason
            .chars()
            .filter(|&c| !matches!(c, ',' | '"' | '\r' | '\n')),
    );
    field(out, timestamp(flip.issued_us));
    field(out, glass.frame);
    milliseconds(out, glass.to_glass_us.map(|us| us * 1000));
    out.push(',');
    if let Some(flags) = glass.flags {
        crate::stream::wl_presentation::write_flag_names(out, flags);
    }
    field(out, glass.at_us.and_then(timestamp));
}

#[cfg(test)]
mod tests;
