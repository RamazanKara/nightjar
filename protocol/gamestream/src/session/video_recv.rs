//! Internal to the sibling Nightjar crates.
//! Moonlight video socket, pings, frame assembly and batch scheduling.
//!
//! Ported from moonlight-common-c's `VideoStream.c` and the queue handling of
//! `VideoDepacketizer.c` (GPL-3.0, Cameron Gutman and contributors).
//! Modified 2026-12-21 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to document the padded Wi-Fi return packet, and 2026-12-22 to repeat a lost recovery request
//! while only Wi-Fi keep-awake packets arrive. On 2026-12-24, publish packet-only changes
//! without taking the statistics lock. On 2026-12-29, report decoded key frames to cancel
//! pending retries on sessions that pace recovery requests. On 2026-12-30, report HEVC startup waits.
//! Modified 2027-01-01 by [Rubylight](https://github.com/RamazanKara/Rubylight) for prompt receiver shutdown.
//! On 2027-01-01, count opening video datagrams before decryption for support.

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::ping::{PingHandle, Pinger};
use super::source_recovery::{
    MAX_PROBE_REJECTS_PER_TURN, MediaSourceRecovery, SourceVerdict, admit_source,
};
use super::trace::{PacketTrace, Stream};
use crate::control::driver::ControlHandle;
use crate::session::net::{self, NextSocket, REBIND_WAIT};
use crate::session::shared::{
    JoinOutcome, TEARDOWN_JOIN_BUDGET, join_bounded, join_bounded_outcome,
};
use crate::session::{Shared, VideoDecoder, error, now_us};
use crate::video::{FrameType, ReceiveDatagram, VideoReceiver, VideoSignal, VideoStats};

use crate::session::video::{
    DecoderCleanupGuard, DecoderFeedback, Direct, KeyFrameRequests, Sink, StagedChunks,
    VideoPipeline, lock, sink, start_decoder,
};
use crate::video::{Frame, VideoSink};

/// No video packet, or no complete key frame after the first packet, for this long ends the
/// stream (`FIRST_FRAME_TIMEOUT_SEC`). [`crate::session::SessionConfig::first_video_wait`] may give the
/// first packet longer.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);

pub type VideoShared = VideoPipeline<VideoReceiver>;

impl DecoderFeedback for VideoReceiver {
    fn stats(&self) -> VideoStats {
        self.stats()
    }

    fn frame_decoded(&mut self, kind: FrameType) {
        self.frame_decoded(kind);
    }

    fn request_decoder_refresh(&mut self, sink: &mut impl VideoSink) {
        self.request_decoder_refresh(sink);
    }

    fn recover_with_idr_only(&mut self) {
        self.recover_with_idr_only();
    }

    fn recycle(&mut self, frame: Frame) {
        self.recycle(frame);
    }
}

/// Hands the receiver's signals to the control stream: key frame requests, invalidations
/// (RFI, or a key frame request without it), FEC reports (queued for Sunshine hosts only)
/// and the per-frame quality and LTR feedback. Enqueues onto a dedicated lightweight queue so
/// `VideoRecv` never contends on `ControlSession` during AES-GCM crypto; only signals that
/// send something wake the control thread.
pub fn route(control: &ControlHandle, signals: &mut Vec<VideoSignal>) {
    if signals.is_empty() {
        return;
    }
    let urgent = signals.iter().any(wakes_control);
    control.push_video_signals(Instant::now(), signals, urgent);
}

pub fn wakes_control(signal: &VideoSignal) -> bool {
    match signal {
        VideoSignal::RequestIdr
        | VideoSignal::RetryIdr
        | VideoSignal::InvalidateFrames { .. }
        | VideoSignal::FrameReceived { ltr: true, .. }
        | VideoSignal::TransportFeedback(_) => true,
        VideoSignal::FecStatus(status) => {
            status
                .received_data_packets
                .saturating_add(status.received_parity_packets)
                < status.total_data_packets
        }
        _ => false,
    }
}

/// What the video stream needs from the session to run.
pub struct VideoStart {
    pub socket: UdpSocket,
    pub target: std::net::SocketAddr,
    pub ping_payload: Option<[u8; 16]>,
    pub direct_submit: bool,
    /// The stack may coalesce received video datagrams ([`SessionConfig::receive_coalescing`]).
    ///
    /// [`SessionConfig::receive_coalescing`]: crate::session::SessionConfig::receive_coalescing
    pub receive_coalescing: bool,
    /// Where a roam's rebind leaves the receive thread's next socket.
    pub next_socket: Arc<NextSocket>,
    /// The stream's frame rate, which paces a failing decoder's key frame requests.
    pub fps: i32,
    /// Minimum interval between decoder-driven key frame requests ([`crate::session::SessionConfig::idr_request_interval`]).
    pub idr_request_interval: Duration,
    /// Optional interval for padded `RLKA` returns on the video UDP socket.
    pub uplink_keepawake: Option<Duration>,
    /// How long to wait for the first packet ([`crate::session::SessionConfig::first_video_wait`]).
    pub first_video_wait: Duration,
    /// Authenticated alternate-source recovery when no video arrives for 2 s while control lives.
    pub recovery: Option<MediaSourceRecovery>,
}

/// The running video stream.
pub struct VideoStream {
    shared: Arc<VideoShared>,
    session: Arc<Shared>,
    stop: Arc<AtomicBool>,
    pinger: Option<Pinger>,
    receive: Option<JoinHandle<Option<Box<dyn VideoDecoder>>>>,
    decode: Option<JoinHandle<Option<Box<dyn VideoDecoder>>>>,
}

/// The receiver is live before the decoder opens. Direct submission transfers the
/// running decoder to that thread; queued submission starts its usual consumer.
pub(super) struct PendingDecoder {
    direct: Option<std::sync::mpsc::Sender<DecoderCleanupGuard>>,
    refresh: KeyFrameRequests,
    control: ControlHandle,
}

impl VideoStream {
    pub(super) fn listen(
        start: VideoStart,
        shared: Arc<VideoShared>,
        session: Arc<Shared>,
        control: ControlHandle,
    ) -> std::io::Result<(Self, PendingDecoder)> {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = std::sync::mpsc::channel();
        shared.queue.opening();
        let mut stream = Self {
            shared: shared.clone(),
            session: session.clone(),
            stop: stop.clone(),
            pinger: None,
            receive: None,
            decode: None,
        };
        let socket = start.socket.try_clone()?;
        let next_socket = start.next_socket.clone();
        next_socket.prepare(&socket)?;
        let receive_control = control.clone();
        let receive_shared = shared.clone();
        let receive_stop = stop.clone();
        let receive_session = session.clone();
        let direct_submit = start.direct_submit;
        let coalescing = start.receive_coalescing;
        let fps = start.fps;
        let idr_request_interval = start.idr_request_interval;
        let first_video_wait = if start.first_video_wait.is_zero() {
            FIRST_FRAME_TIMEOUT
        } else {
            start.first_video_wait
        };
        if !session.decode_priority {
            session.log("Decode priority is off for this stream (setting or switch)");
        }
        let pinger = Pinger::start_with_keepawake(
            "VideoPing",
            &start.socket,
            start.target,
            start.ping_payload,
            start.uplink_keepawake,
        )?;
        let mut recovery = start.recovery;
        if let Some(rec) = recovery.as_mut()
            && rec.ping.is_none()
        {
            rec.ping = Some(pinger.handle());
        }
        stream.pinger = Some(pinger);
        stream.receive = Some(std::thread::Builder::new().name("VideoRecv".into()).spawn(
            move || {
                receive_session.prioritize_receive_thread(direct_submit);
                receive_thread(
                    socket,
                    next_socket,
                    receive_shared,
                    receive_session,
                    receive_control,
                    receive_stop,
                    direct_submit.then_some((
                        receiver,
                        KeyFrameRequests::with_min_window(fps, idr_request_interval),
                    )),
                    fps,
                    coalescing,
                    first_video_wait,
                    recovery,
                )
            },
        )?);
        let pending = PendingDecoder {
            direct: direct_submit.then_some(sender),
            refresh: KeyFrameRequests::with_min_window(fps, idr_request_interval),
            control,
        };
        Ok((stream, pending))
    }

    pub(super) fn attach(
        &mut self,
        pending: PendingDecoder,
        decoder: Box<dyn VideoDecoder>,
    ) -> std::io::Result<()> {
        let guard = DecoderCleanupGuard::new(decoder);
        if let Some(sender) = pending.direct {
            return sender.send(guard).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "video receiver stopped during decoder setup",
                )
            });
        }
        self.decode = Some(start_decoder(
            guard,
            self.shared.clone(),
            self.session.clone(),
            pending.refresh,
            move |signals| route(&pending.control, signals),
        )?);
        Ok(())
    }

    /// Moves the pings to another socket, for a roam.
    pub fn ping_handle(&self) -> Option<PingHandle> {
        self.pinger.as_ref().map(Pinger::handle)
    }

    /// Signal the receiver before joining either media stream.
    pub(super) fn stop_receiving(&self) {
        self.stop.store(true, Ordering::Release);
    }

    fn shutdown_inner(&mut self, deadline: Instant) -> VideoShutdown {
        self.stop_receiving();
        self.shared.queue.shutdown();
        let session = self.session.clone();
        let log = |line: &str| session.warn(line);
        if let Some(thread) = self.pinger.take().and_then(Pinger::signal_stop) {
            let _ = join_bounded(thread, "VideoPing", deadline, &log);
        }
        let mut decoder = None;
        let mut abandoned = false;
        if let Some(thread) = self.receive.take() {
            match join_bounded_outcome(thread, "VideoRecv", deadline, &log) {
                JoinOutcome::Finished(joined) => decoder = joined,
                JoinOutcome::Panicked => {}
                JoinOutcome::Abandoned => abandoned = true,
            }
        }
        if let Some(thread) = self.decode.take() {
            match join_bounded_outcome(thread, "VideoDec", deadline, &log) {
                JoinOutcome::Finished(Some(joined)) => decoder = Some(joined),
                JoinOutcome::Finished(None) | JoinOutcome::Panicked => {}
                JoinOutcome::Abandoned => abandoned = true,
            }
        }
        // A thread abandoned at the deadline hands back nothing here, so the decoder it
        // still holds is never stopped or cleaned up from this side. Publish abandonment onto
        // the shared session state immediately so even a partial-startup `Drop` (before
        // `parts.video` is assigned) propagates to `Parts::teardown` and `StartError`.
        if abandoned {
            self.session.video_abandoned.store(true, Ordering::Release);
        }
        VideoShutdown { decoder, abandoned }
    }

    /// Stops and joins the threads under the caller's teardown deadline, returning the
    /// decoder for `stop` and `cleanup` and whether any video thread had to be abandoned.
    pub fn stop_until(mut self, deadline: Instant) -> VideoShutdown {
        self.shutdown_inner(deadline)
    }
}

pub struct VideoShutdown {
    pub decoder: Option<Box<dyn VideoDecoder>>,
    pub abandoned: bool,
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        let shutdown = self.shutdown_inner(Instant::now() + TEARDOWN_JOIN_BUDGET);
        if let Some(mut decoder) = shutdown.decoder {
            decoder.stop();
            decoder.cleanup();
        }
    }
}

/// Times the work that no arriving video triggers: asking again for a lost repair, sending a
/// held key frame request and ending a stream that never showed a picture. It is due after each
/// [`net::UDP_RECV_POLL_TIMEOUT`] without video, whatever else arrived: the host's Wi-Fi
/// keep-awakes end every wait after about 2 ms.
#[derive(Default)]
pub struct IdleTimer {
    /// The first keep-awake since the last video, or when the work last ran between keep-awakes.
    since_us: Option<u64>,
}

impl IdleTimer {
    /// Video arrived. Every batch of it comes through here, so this reads no clock.
    pub fn video(&mut self) {
        self.since_us = None;
    }

    /// Whether the work is due after a receive that brought no video. A `silent` one has waited
    /// out the timeout by itself.
    pub fn due(&mut self, silent: bool, now_us: impl FnOnce() -> u64) -> bool {
        if silent {
            self.since_us = None;
            return true;
        }
        let now = now_us();
        let since = self.since_us.get_or_insert(now);
        let due = now.saturating_sub(*since) >= net::UDP_RECV_POLL_TIMEOUT.as_micros() as u64;
        if due {
            *since = now;
        }
        due
    }
}

/// The oldest video packet (or `count` if none), video bytes and video packets.
/// A fresh tail can share a read with several pictures waiting for the decoder.
pub fn video_datagrams(batch: &net::BatchReceiver, count: usize) -> (usize, usize, usize) {
    let mut first = count;
    let mut bytes = 0;
    let mut packets = 0;
    for i in 0..count {
        let datagram = batch.datagram(i);
        if !rubylight_protocol::wifi_keepawake::is_datagram(datagram) {
            first = first.min(i);
            bytes += datagram.len();
            packets += 1;
        }
    }
    (first, bytes, packets)
}

/// Count real video before decryption. A silent socket must report zero too.
fn video_start_report(
    total: &mut Option<usize>,
    elapsed: Duration,
    packets: usize,
    socket: &UdpSocket,
) -> Option<String> {
    if elapsed < Duration::from_secs(5) {
        *total.as_mut()? += packets;
        return None;
    }
    let received = total.take()?;
    let port = socket.local_addr().map_or(0, |addr| addr.port());
    Some(format!(
        "video datagrams in the first 5 s client_port={port} received={received}"
    ))
}

#[allow(clippy::too_many_arguments)]
fn receive_thread(
    mut socket: UdpSocket,
    next_socket: Arc<NextSocket>,
    shared: Arc<VideoShared>,
    session: Arc<Shared>,
    control: ControlHandle,
    stop: Arc<AtomicBool>,
    mut opening: Option<(
        std::sync::mpsc::Receiver<DecoderCleanupGuard>,
        KeyFrameRequests,
    )>,
    fps: i32,
    coalescing: bool,
    first_video_wait: Duration,
    recovery: Option<MediaSourceRecovery>,
) -> Option<Box<dyn VideoDecoder>> {
    let mut signals = Vec::new();
    let mut direct = None;
    let waiting_since = Instant::now();
    let mut startup_packets = Some(0);
    let mut first_data: Option<Instant> = None;
    let mut reported_wait = false;
    let mut recovery_attempted = false;
    let mut recovery_probing = false;
    let mut recovery_rejected: u64 = 0;
    let mut probe_buf = Vec::new();
    let (encrypted, max_datagram, hevc) = {
        let receiver = lock(&shared.receiver);
        let encrypted = receiver.config().encryption_key.is_some();
        (
            encrypted,
            receiver.max_datagram_size(),
            receiver.config().format & crate::video::VIDEO_FORMAT_MASK_H265 != 0,
        )
    };
    let mut batch = net::BatchReceiver::new(&socket, max_datagram, coalescing);
    if !coalescing {
        session.log("Video receive coalescing is off (setting)");
    }
    match batch.take_fallback() {
        Some(e) => session.log(&format!("Video receive takes one datagram per call: {e}")),
        None if batch.batched() && cfg!(windows) => session.log(&format!(
            "Video receive coalescing is on: up to {} datagrams per call",
            net::RECEIVE_BATCH
        )),
        None if batch.batched() => session.log(&format!(
            "Video receive takes up to {} queued datagrams per call",
            net::RECEIVE_BATCH
        )),
        None => {}
    }
    if let Some(e) = batch.take_gro_refusal() {
        session.log(&format!("Video receive UDP_GRO is off: {e}"));
    } else if batch.gro() {
        session.log("Video receive UDP_GRO is on: coalesced reads are split per datagram");
    }
    let mut staged = StagedChunks::default();
    let mut trace = PacketTrace::from_env(Stream::Video { encrypted });
    let mut reorder_deadline: Option<u64> = None;
    let mut idle = IdleTimer::default();
    let mut last_published_stats: Option<VideoStats> = None;
    while !stop.load(Ordering::Acquire) {
        if let Some((receiver, _)) = &opening {
            match receiver.try_recv() {
                Ok(mut guard) => {
                    let mut decoder = Direct::new(guard.take()?, opening.take()?.1);
                    decoder.submit_opening(&shared, &mut staged, &mut signals);
                    route(&control, &mut signals);
                    // The pictures from before waited for the decoder to open, not for this reader.
                    if control.with_session_quiet(|s| s.capabilities().progress_ping) {
                        decoder.progress = Some(sink::Progress::new(fps));
                    }
                    direct = Some(decoder);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(trace) = trace.as_mut() {
            trace.waiting();
        }
        let timeout = reorder_deadline.map_or(net::UDP_RECV_POLL_TIMEOUT, |due| {
            Duration::from_micros(due.saturating_sub(now_us())).min(net::UDP_RECV_POLL_TIMEOUT)
        });
        // An idle desktop may have sent just one picture. Don't leave
        // that picture waiting for another packet to take the decoder.
        let timeout = if opening.is_some() && !shared.queue.is_empty() {
            timeout.min(Duration::from_millis(1))
        } else {
            timeout
        };
        if recovery_probing && let Some(rec) = recovery.as_ref() {
            let mut rejected_this_turn = 0usize;
            let mut recovered: Option<(usize, std::net::SocketAddr, SourceVerdict)> = None;
            let mut fatal = false;
            loop {
                let wait = if rejected_this_turn == 0 {
                    timeout
                } else {
                    Duration::ZERO
                };
                match next_socket.receive_from(&socket, &mut probe_buf, wait) {
                    Ok(None) => break,
                    Ok(Some((len, from))) => {
                        let pkt = &probe_buf[..len];
                        if rubylight_protocol::wifi_keepawake::is_datagram(pkt) {
                            rejected_this_turn += 1;
                            if rejected_this_turn >= MAX_PROBE_REJECTS_PER_TURN {
                                break;
                            }
                            continue;
                        }
                        let authenticated = lock(&shared.receiver).authenticate_datagram(pkt);
                        match admit_source(rec.target, from, authenticated, &rec.control) {
                            SourceVerdict::Reject => {
                                recovery_rejected += 1;
                                rejected_this_turn += 1;
                                if rejected_this_turn >= MAX_PROBE_REJECTS_PER_TURN {
                                    break;
                                }
                            }
                            verdict => {
                                recovered = Some((len, from, verdict));
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        if let Some(next) = next_socket.wait(REBIND_WAIT, &stop) {
                            session.log(&format!(
                                "Video receive failed on the recovery socket, moved to the roam's new one: {e}"
                            ));
                            socket = next;
                            recovery_probing = false;
                            break;
                        }
                        if !stop.load(Ordering::Acquire) {
                            session.log(&format!("Video receive failed: {e}"));
                            session.terminate(crate::session::shared::lost_code(&e));
                        }
                        fatal = true;
                        break;
                    }
                }
            }
            if fatal || stop.load(Ordering::Acquire) {
                break;
            }
            if let Some((len, from, verdict)) = recovered {
                recovery_probing = false;
                if let Err(e) = rec.lock_peer(&socket, from) {
                    session.warn(&format!(
                        "Could not lock recovered video socket to {from}: {e}"
                    ));
                }
                match verdict {
                    SourceVerdict::AcceptAlternate => {
                        if recovery_rejected > 0 {
                            session.log(&format!(
                                "Video arrived from another address of this host ({from}, authenticated); locked video socket to it (rejected {recovery_rejected} unauthenticated datagrams)"
                            ));
                        } else {
                            session.log(&format!(
                                "Video arrived from another address of this host ({from}, authenticated); locked video socket to it"
                            ));
                        }
                    }
                    SourceVerdict::AcceptOriginal => {
                        session.log("Video arrived after re-pinging on a fresh socket");
                    }
                    SourceVerdict::Reject => unreachable!(),
                }
                if startup_packets.is_some()
                    && let Some(line) = video_start_report(
                        &mut startup_packets,
                        waiting_since.elapsed(),
                        1,
                        &socket,
                    )
                {
                    session.log(&line);
                }
                idle.video();
                session.received(len);
                first_data.get_or_insert_with(|| {
                    session.log(&format!(
                        "Received first video packet after {} ms",
                        waiting_since.elapsed().as_millis()
                    ));
                    if let Some((timeline, _)) = &shared.launch {
                        timeline.mark("first packet");
                    }
                    Instant::now()
                });
                reorder_deadline = receive_batch_stamped_inner(
                    ReceiveBatchCtx {
                        shared: &shared,
                        direct: direct.as_mut(),
                        signals: &mut signals,
                        trace: &mut trace,
                        staged: &mut staged,
                        last_published_stats: &mut last_published_stats,
                    },
                    1,
                    SinglePacket(&probe_buf[..len]),
                    |signals| route(&control, signals),
                );
                if let Some(direct) = direct.as_mut()
                    && direct.send_held(&shared, &mut signals)
                {
                    route(&control, &mut signals);
                }
                continue;
            }
            if let Some(next) = next_socket.take() {
                session.log("Video moved to the roam's new socket");
                socket = next;
                recovery_probing = false;
                continue;
            }
            if startup_packets.is_some()
                && let Some(line) =
                    video_start_report(&mut startup_packets, waiting_since.elapsed(), 0, &socket)
            {
                session.log(&line);
            }
            if first_data.is_none() && waiting_since.elapsed() >= first_video_wait {
                session.log(&format!(
                    "Terminating connection due to lack of video traffic (local={:?}, peer={:?})",
                    socket.local_addr().ok(),
                    socket.peer_addr().ok(),
                ));
                session.terminate(error::NO_VIDEO_TRAFFIC);
                break;
            }
            continue;
        }
        let received = next_socket.receive(&mut batch, &socket, timeout);
        // Whatever that receive returned: a refusal followed by a timeout or a failure.
        if let Some(e) = batch.take_fallback() {
            session.log(&format!(
                "Video receive takes one datagram per call from now on: {e}"
            ));
        }
        let count = match received {
            Ok(0) if stop.load(Ordering::Acquire) => break,
            Ok(count) => count,
            Err(e) => {
                // The old socket's address went away with the network, maybe ahead of the
                // rebind: wait a while for the roam's new socket, then fail.
                if let Some(next) = next_socket.wait(REBIND_WAIT, &stop) {
                    session.log(&format!(
                        "Video receive failed on the old socket, moved to the roam's new one: {e}"
                    ));
                    socket = next;
                    continue;
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                session.log(&format!("Video receive failed: {e}"));
                session.terminate(crate::session::shared::lost_code(&e));
                break;
            }
        };
        if count == 0
            && let Some(next) = next_socket.take()
        {
            session.log("Video moved to the roam's new socket");
            socket = next;
            continue;
        }
        let (first, real_bytes, packets) = video_datagrams(&batch, count);
        if startup_packets.is_some()
            && let Some(line) = video_start_report(
                &mut startup_packets,
                waiting_since.elapsed(),
                packets,
                &socket,
            )
        {
            session.log(&line);
        }
        let has_real = first < count;
        if !has_real {
            if reorder_deadline.is_some_and(|due| now_us() >= due) {
                reorder_deadline = receive_batch_stamped_inner(
                    ReceiveBatchCtx {
                        shared: &shared,
                        direct: direct.as_mut(),
                        signals: &mut signals,
                        trace: &mut trace,
                        staged: &mut staged,
                        last_published_stats: &mut last_published_stats,
                    },
                    0,
                    &mut batch,
                    |signals| route(&control, signals),
                );
                continue;
            }
            if !idle.due(count == 0, now_us) {
                continue;
            }
            // A lost recovery frame can be the last video a still desktop sends, so the
            // network backstop runs here as well as with each batch of video.
            let decoder_requested = direct
                .as_mut()
                .is_some_and(|d| d.send_held(&shared, &mut signals));
            if shared.reanchor_active.load(Ordering::Acquire) {
                let drops = shared.stats().frame_drops;
                if shared.reanchor_poll(drops, false, None, None) && !decoder_requested {
                    signals.push(VideoSignal::RetryIdr);
                }
            }
            if !signals.is_empty() {
                route(&control, &mut signals);
            }
            if first_data.is_none()
                && !recovery_attempted
                && let Some(rec) = recovery.as_ref()
                && waiting_since.elapsed() >= rec.after
                && rec.control.is_alive()
            {
                recovery_attempted = true;
                match rec.open_probe_socket(|m| session.warn(m)) {
                    Ok(probe_socket) => {
                        socket = probe_socket;
                        probe_buf.resize(max_datagram.max(64), 0);
                        recovery_probing = true;
                        session.log(
                            "No video datagrams after 2 s while control is alive; re-pinging and listening for authenticated video from another address of this host",
                        );
                        continue;
                    }
                    Err(e) => {
                        session.warn(&format!(
                            "Could not open recovery video socket after 2 s without video: {e}"
                        ));
                    }
                }
            }
            if first_data.is_none() && waiting_since.elapsed() >= first_video_wait {
                session.log(&format!(
                    "Terminating connection due to lack of video traffic (local={:?}, peer={:?})",
                    socket.local_addr().ok(),
                    socket.peer_addr().ok(),
                ));
                session.terminate(error::NO_VIDEO_TRAFFIC);
                break;
            }
        } else {
            idle.video();
            if let Some(progress) = direct.as_mut().and_then(|d| d.progress.as_mut())
                && let Some(behind) = progress.received(batch.queued_us(first))
            {
                control.with_session_quiet(|s| s.video_backlogged = behind);
            }
            session.received(real_bytes);
            first_data.get_or_insert_with(|| {
                session.log(&format!(
                    "Received first video packet after {} ms",
                    waiting_since.elapsed().as_millis()
                ));
                if let Some((timeline, _)) = &shared.launch {
                    timeline.mark("first packet");
                }
                Instant::now()
            });
        }
        // Use the very same pre-decode condition as NO_VIDEO_FRAME. A decoder
        // asking for a second IDR or withholding an LTR ack is not this failure.
        if let Some(first) = first_data {
            if !shared.key_frame.load(Ordering::Relaxed) {
                let elapsed = first.elapsed();
                if elapsed >= FIRST_FRAME_TIMEOUT {
                    session.log("Terminating connection due to lack of a successful video frame");
                    session.terminate(error::NO_VIDEO_FRAME);
                    break;
                }
                if hevc && !reported_wait && elapsed >= Duration::from_secs(2) {
                    let skipped = lock(&shared.receiver)
                        .first_skipped()
                        .and_then(|frame| u16::try_from(frame).ok())
                        .unwrap_or(0);
                    control.with_session_quiet(|s| s.hevc_wait(Some(skipped)));
                    reported_wait = true;
                }
            } else if reported_wait {
                control.with_session_quiet(|s| s.hevc_wait(None));
                reported_wait = false;
            }
        }
        if !has_real {
            continue;
        }
        reorder_deadline = receive_batch_stamped_inner(
            ReceiveBatchCtx {
                shared: &shared,
                direct: direct.as_mut(),
                signals: &mut signals,
                trace: &mut trace,
                staged: &mut staged,
                last_published_stats: &mut last_published_stats,
            },
            count,
            &mut batch,
            |signals| route(&control, signals),
        );
        // Datagrams that completed no frame (a held request needs a frame or this to go out).
        if let Some(direct) = direct.as_mut()
            && direct.send_held(&shared, &mut signals)
        {
            route(&control, &mut signals);
        }
    }
    if let Some(trace) = trace {
        let session = session.clone();
        trace.finish(move |line| session.log(line));
    }
    // Stop can wake the poll just after attach sent the decoder. Return it
    // even if we never submitted a picture, so its guard cannot run cleanup
    // here on VideoRecv while the caller is still closing the sound output.
    direct
        .map(|d| d.decoder)
        .or_else(|| opening.and_then(|(rx, _)| rx.try_recv().ok()?.take()))
}

/// The batch under one lock of the receiver, each datagram at once. Work a datagram raised
/// that must not run under the lock ends the lock section and runs right after it, ahead of
/// the rest of the batch: a direct decoder's submissions (they may wait for the decoder),
/// then the signals (the control thread takes the receiver's lock too). The submissions'
/// feedback reaches the receiver at the start of the next lock section, before the next
/// datagram, and its signals are routed with the datagram's.
///
/// The batch's early chunks wait in `staged`: each frame takes the ones before it into the
/// queue when it completes, and the rest go at the end of the batch, so the decoder thread
/// wakes once for a batch of chunks rather than for each, and never later than the end of the
/// batch. The datagrams of a lock section share one receive time, read at its first: all of
/// them were queued when the batch was received, and a completed frame (whose signal ends
/// the section) or a submission starts a new section with a new reading. A datagram the
/// receive stamped itself (`arrival_at`: the kernel's receive time) takes its own.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_batch<'b>(
    shared: &VideoShared,
    direct: Option<&mut Direct>,
    signals: &mut Vec<VideoSignal>,
    count: usize,
    datagram_at: impl Fn(usize) -> &'b [u8],
    trace: &mut Option<PacketTrace>,
    staged: &mut StagedChunks,
    route_signals: impl FnMut(&mut Vec<VideoSignal>),
) {
    receive_batch_stamped(
        shared,
        direct,
        signals,
        count,
        datagram_at,
        |_| None,
        trace,
        staged,
        route_signals,
    );
}

/// Whether `signal` ends the current receiver lock section so it routes ahead of later
/// datagrams. Routine per-block and start signals (`FrameSeen`, `FecBlock`, `FecStatus`) stay
/// batched until a frame completes, an urgent recovery signal fires, or the call ends.
fn ends_section(signal: &VideoSignal) -> bool {
    !matches!(
        signal,
        VideoSignal::FrameSeen { .. } | VideoSignal::FecBlock(_) | VideoSignal::FecStatus(_)
    )
}

struct ReceiveBatchCtx<'a> {
    shared: &'a VideoShared,
    direct: Option<&'a mut Direct>,
    signals: &'a mut Vec<VideoSignal>,
    trace: &'a mut Option<PacketTrace>,
    staged: &'a mut StagedChunks,
    last_published_stats: &'a mut Option<VideoStats>,
}

/// [`receive_batch`] with each datagram's own arrival where the receive has one.
/// A zero count services a reorder deadline through the same sink and decoder path.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_batch_stamped<'b>(
    shared: &VideoShared,
    direct: Option<&mut Direct>,
    signals: &mut Vec<VideoSignal>,
    count: usize,
    datagram_at: impl Fn(usize) -> &'b [u8],
    arrival_at: impl Fn(usize) -> Option<u64>,
    trace: &mut Option<PacketTrace>,
    staged: &mut StagedChunks,
    route_signals: impl FnMut(&mut Vec<VideoSignal>),
) -> Option<u64> {
    let mut last_published_stats = None;
    receive_batch_stamped_inner(
        ReceiveBatchCtx {
            shared,
            direct,
            signals,
            trace,
            staged,
            last_published_stats: &mut last_published_stats,
        },
        count,
        TestBatch(datagram_at, arrival_at, std::marker::PhantomData),
        route_signals,
    )
}

/// The socket lends one slot at a time. Tracing reads it before any in-place work.
trait BatchPackets {
    fn packet(&mut self, index: usize, writable: bool) -> (ReceiveDatagram<'_>, Option<u64>);
}

impl BatchPackets for &mut net::BatchReceiver {
    fn packet(&mut self, index: usize, writable: bool) -> (ReceiveDatagram<'_>, Option<u64>) {
        let arrival = self.arrival_us(index);
        let packet = if writable {
            ReceiveDatagram::Slot(self.datagram_mut(index))
        } else {
            ReceiveDatagram::Shared(self.datagram(index))
        };
        (packet, arrival)
    }
}

struct SinglePacket<'a>(&'a [u8]);

impl BatchPackets for SinglePacket<'_> {
    fn packet(&mut self, index: usize, _: bool) -> (ReceiveDatagram<'_>, Option<u64>) {
        debug_assert_eq!(index, 0);
        (ReceiveDatagram::Shared(self.0), None)
    }
}

#[cfg(test)]
struct TestBatch<'a, F, G>(F, G, std::marker::PhantomData<&'a [u8]>);

#[cfg(test)]
impl<'a, F: Fn(usize) -> &'a [u8], G: Fn(usize) -> Option<u64>> BatchPackets
    for TestBatch<'a, F, G>
{
    fn packet(&mut self, index: usize, _: bool) -> (ReceiveDatagram<'_>, Option<u64>) {
        (ReceiveDatagram::Shared(self.0(index)), self.1(index))
    }
}

fn receive_batch_stamped_inner(
    ctx: ReceiveBatchCtx<'_>,
    count: usize,
    mut packets: impl BatchPackets,
    mut route_signals: impl FnMut(&mut Vec<VideoSignal>),
) -> Option<u64> {
    let ReceiveBatchCtx {
        shared,
        mut direct,
        signals,
        trace,
        staged,
        last_published_stats,
    } = ctx;
    let mut next = 0;
    // An idle timeout and a resumed drain both process only buffered packets.
    // Keep their original clock even across a blocking direct submission.
    let mut resume_at = (count == 0).then(now_us);
    loop {
        let deadline;
        {
            let mut receiver = lock(&shared.receiver);
            if direct.is_none() {
                shared.returns.take_into(&mut *receiver);
            }
            if let Some(d) = direct.as_deref_mut() {
                d.settle(&mut *receiver, shared, signals);
            }
            let reanchor_disabled =
                receiver.config().format & crate::video::VIDEO_FORMAT_MASK_PYROWAVE != 0
                    || !receiver.config().sunshine();
            let mut section_us = None;
            let mut section_ended = signals.iter().any(ends_section);
            let mut recovery_anchor = None;
            while !section_ended && (next < count || resume_at.is_some()) {
                let before = signals.len();
                let drops_before = receiver.stats().frame_drops;
                let mut sink = Sink {
                    shared,
                    direct: direct.as_deref_mut(),
                    staged: Some(&mut *staged),
                    signals: &mut *signals,
                    recovery_anchor: None,
                    frame_completed: false,
                };
                let (packet, now) = if let Some(now) = resume_at.take() {
                    (None, now)
                } else {
                    let (datagram, arrival) = packets.packet(next, receiver.can_decrypt_in_slot());
                    next += 1;
                    let now = arrival.unwrap_or_else(|| *section_us.get_or_insert_with(now_us));
                    if let Some(trace) = trace.as_mut() {
                        trace.push(now, datagram.as_ref());
                    }
                    (Some(datagram), now)
                };
                if receiver.receive_step(packet, now, next == count, count == 0, &mut sink) {
                    resume_at = Some(now);
                }
                recovery_anchor = sink.recovery_anchor;
                let frame_completed = sink.frame_completed;
                let drops_after = receiver.stats().frame_drops;
                if drops_after != drops_before
                    && shared.reanchor_poll(
                        drops_after,
                        reanchor_disabled,
                        recovery_anchor,
                        receiver.last_drop_boundary(),
                    )
                {
                    signals.push(VideoSignal::RetryIdr);
                }
                section_ended = frame_completed || signals[before..].iter().any(ends_section);
                if let Some(d) = direct.as_deref_mut() {
                    if !d.rfi_cleared && !d.decoder.recovers_with_rfi() {
                        receiver.recover_with_idr_only();
                        d.rfi_cleared = true;
                    }
                    if !d.ready.is_empty() {
                        break;
                    }
                }
            }
            let stats = receiver.stats();
            deadline = receiver.reorder_deadline_us();
            // Advance an expired deadline, but don't ask for another IDR when this
            // section handed off a repair. Decoder admission still controls the lift.
            if shared.reanchor_active.load(Ordering::Acquire)
                && shared.reanchor_poll(stats.frame_drops, reanchor_disabled, None, None)
                && recovery_anchor.is_none()
            {
                signals.push(VideoSignal::RetryIdr);
            }
            shared.publish_stats(stats, last_published_stats);
        }
        // Outside the lock.
        let finished = next >= count && resume_at.is_none();
        if let Some(d) = direct.as_deref_mut().filter(|d| !d.ready.is_empty()) {
            // Flush urgent signals (TransportFeedback, RequestIdr, InvalidateFrames) before
            // decoder submission can block waiting for an input buffer, then flush any decoder-
            // confirmed LTR acks emitted by `d.submit`.
            if !signals.is_empty() {
                route_signals(signals);
            }
            d.submit(shared, signals);
            if !signals.is_empty() {
                route_signals(signals);
            }
            if finished && !d.needs_settle() {
                return deadline;
            }
            continue;
        }
        if finished {
            // The chunks behind the batch's last frame, ahead of the signals so the decoder
            // starts on them first.
            let dropped = shared.queue.offer_staged(staged);
            shared.counters.count_chunks_dropped(dropped);
        }
        route_signals(signals);
        if finished {
            return deadline;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::tests::early_chunks::records;
    use std::sync::mpsc;

    #[test]
    fn video_start_counts_only_the_first_five_seconds_even_on_a_silent_socket() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        for packets in [0, 7] {
            let mut total = Some(0);
            let mut report =
                |ms, n| video_start_report(&mut total, Duration::from_millis(ms), n, &socket);
            assert_eq!(report(0, packets), None);
            assert_eq!(report(4999, packets), None);
            assert_eq!(
                report(5000, 1),
                Some(format!(
                    "video datagrams in the first 5 s client_port={port} received={}",
                    packets * 2
                ))
            );
            assert_eq!(report(5001, 1), None);
        }
    }

    #[test]
    fn partial_video_stream_abandonment_latches_on_shared_for_parts_teardown() {
        struct NoopListener;
        impl crate::session::Listener for NoopListener {}

        let mut parts = super::super::parts::Parts::new(Arc::new(NoopListener), false, false);
        let (release, released) = mpsc::channel::<()>();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let mut partial = VideoStream {
            shared: Arc::new(VideoShared::new(records(false))),
            session: parts.shared.clone(),
            stop: Arc::new(AtomicBool::new(false)),
            pinger: None,
            receive: None,
            decode: Some(std::thread::spawn(move || {
                let _ = started_tx.send(());
                let _ = released.recv();
                None
            })),
        };
        started_rx
            .recv()
            .expect("wedged video decode thread started");

        // Simulate a partial-startup rollback hitting the deadline (same helper `Drop` calls).
        let shutdown = partial.shutdown_inner(Instant::now() + Duration::from_millis(20));
        assert!(shutdown.abandoned);
        assert!(
            parts.shared.video_abandoned.load(Ordering::Acquire),
            "VideoStream abandonment must publish onto Shared even before parts.video is assigned"
        );
        assert!(
            !parts.teardown(),
            "Parts::teardown must still report abandoned rollback when parts.video was never set"
        );
        let _ = release.send(());
    }
}
