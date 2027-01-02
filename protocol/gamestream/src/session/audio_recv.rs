//! Internal to the sibling Nightjar crates.
//! The audio stream's threads: UDP receive with bounded poll timeouts and the 30-packet
//! queue to the renderer's thread (or direct submission on the receive thread). The socket
//! and its pings start during the RTSP handshake, as GFE 3.22 answers PLAY only after an
//! audio ping.
//!
//! Ported from moonlight-common-c's `AudioStream.c` (GPL-3.0, Cameron Gutman and
//! contributors).
//! Modified 2026-12-27 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to check for a drained socket after a block of live audio.
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) for timed audio recovery.
//! Modified 2027-01-01 by [Rubylight](https://github.com/RamazanKara/Rubylight) for prompt receiver shutdown.

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::source_recovery::{
    MAX_PROBE_REJECTS_PER_TURN, MediaSourceRecovery, SourceVerdict, admit_source,
};
use super::trace::{PacketTrace, Stream};
use crate::audio::AudioReceiver;
use crate::session::audio::{AudioPipeline, AudioShared, AudioStream};
use crate::session::net::{self, NextSocket};
use crate::session::{AudioRenderer, Shared, now_us};

pub fn start(
    socket: &UdpSocket,
    next_socket: Arc<NextSocket>,
    receiver: AudioReceiver,
    renderer: Box<dyn AudioRenderer>,
    direct_submit: bool,
    shared: Arc<AudioShared>,
    session: Arc<Shared>,
) -> std::io::Result<AudioStream> {
    start_with_recovery(
        socket,
        next_socket,
        receiver,
        renderer,
        direct_submit,
        shared,
        session,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn start_with_recovery(
    socket: &UdpSocket,
    next_socket: Arc<NextSocket>,
    receiver: AudioReceiver,
    renderer: Box<dyn AudioRenderer>,
    direct_submit: bool,
    shared: Arc<AudioShared>,
    session: Arc<Shared>,
    recovery: Option<MediaSourceRecovery>,
) -> std::io::Result<AudioStream> {
    AudioStream::start(
        || {
            let socket = socket.try_clone()?;
            next_socket.prepare(&socket)?;
            Ok(
                move |pipeline: &mut AudioPipeline, session: &Arc<Shared>, stop: &AtomicBool| {
                    receive_thread(
                        socket,
                        next_socket,
                        receiver,
                        pipeline,
                        session,
                        stop,
                        recovery,
                    )
                },
            )
        },
        renderer,
        direct_submit,
        shared,
        session,
    )
}

fn receive_thread(
    mut socket: UdpSocket,
    next_socket: Arc<NextSocket>,
    mut receiver: AudioReceiver,
    pipeline: &mut AudioPipeline,
    session: &Arc<Shared>,
    stop: &AtomicBool,
    recovery: Option<MediaSourceRecovery>,
) {
    // MAX_PACKET_SIZE, or more while AC3 or E-AC3 frames come unchunked.
    let mut batch = net::BatchReceiver::new(&socket, receiver.max_packet_size(), false);
    let mut received = false;
    let waiting_since = Instant::now();
    let mut recovery_attempted = false;
    let mut recovery_probing = false;
    let mut recovery_rejected: u64 = 0;
    let mut probe_buf = Vec::new();
    let mut trace = PacketTrace::from_env(Stream::Audio);
    let mut probing = false;
    while !stop.load(Ordering::Acquire) {
        if let Some(trace) = trace.as_mut() {
            trace.waiting();
        }
        let timeout = if probing {
            Duration::ZERO
        } else if let Some(due) = receiver.deadline_us() {
            Duration::from_micros(due.saturating_sub(now_us())).min(net::UDP_RECV_POLL_TIMEOUT)
        } else {
            net::UDP_RECV_POLL_TIMEOUT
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
                        let authenticated = receiver.authenticate_datagram(pkt);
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
                        if let Some(next) = next_socket.wait(net::REBIND_WAIT, stop) {
                            session.log(&format!(
                                "Audio receive failed on the recovery socket, moved to the roam's new one: {e}"
                            ));
                            socket = next;
                            recovery_probing = false;
                            break;
                        }
                        if !stop.load(Ordering::Acquire) {
                            session.log(&format!("Audio receive failed: {e}"));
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
                        "Could not lock recovered audio socket to {from}: {e}"
                    ));
                }
                match verdict {
                    SourceVerdict::AcceptAlternate => {
                        if recovery_rejected > 0 {
                            session.log(&format!(
                                "Audio arrived from another address of this host ({from}, authenticated); locked audio socket to it (rejected {recovery_rejected} unauthenticated datagrams)"
                            ));
                        } else {
                            session.log(&format!(
                                "Audio arrived from another address of this host ({from}, authenticated); locked audio socket to it"
                            ));
                        }
                    }
                    SourceVerdict::AcceptOriginal => {
                        session.log("Audio arrived after re-pinging on a fresh socket");
                    }
                    SourceVerdict::Reject => unreachable!(),
                }
                let datagram = &probe_buf[..len];
                session.received(len);
                let arrival = now_us();
                if !received && datagram.len() >= 12 {
                    received = true;
                    session.log("Received first audio packet");
                }
                if let Some(trace) = trace.as_mut() {
                    trace.push(arrival, datagram);
                }
                receiver.receive(datagram, arrival, &mut |output| {
                    pipeline.play(session, arrival, output)
                });
                pipeline.publish_stats(receiver.stats());
                continue;
            }
            if let Some(next) = next_socket.take() {
                session.log("Audio moved to the roam's new socket");
                socket = next;
                recovery_probing = false;
                continue;
            }
            receiver.receive_timeout();
            continue;
        }
        let count = match next_socket.receive(&mut batch, &socket, timeout) {
            Ok(0) if stop.load(Ordering::Acquire) => break,
            Ok(0) => {
                probing = false;
                if let Some(next) = next_socket.take() {
                    session.log("Audio moved to the roam's new socket");
                    socket = next;
                    continue;
                }
                if !received
                    && !recovery_attempted
                    && let Some(rec) = recovery.as_ref()
                    && waiting_since.elapsed() >= rec.after
                    && rec.control.is_alive()
                {
                    recovery_attempted = true;
                    match rec.open_probe_socket(|m| session.warn(m)) {
                        Ok(probe_socket) => {
                            socket = probe_socket;
                            probe_buf.resize(receiver.max_packet_size().max(64), 0);
                            recovery_probing = true;
                            session.log(
                                "No audio datagrams after 2 s while control is alive; re-pinging and listening for authenticated audio from another address of this host",
                            );
                            continue;
                        }
                        Err(e) => {
                            session.warn(&format!(
                                "Could not open recovery audio socket after 2 s without audio: {e}"
                            ));
                        }
                    }
                }
                receiver.receive_timeout();
                if receiver.deadline_us().is_some() {
                    let now = now_us();
                    receiver.expire(now, &mut |output| pipeline.play(session, now, output));
                    pipeline.publish_stats(receiver.stats());
                }
                continue;
            }
            Ok(count) => count,
            Err(e) => {
                // The old socket's address went away with the network, maybe ahead of the
                // rebind: wait a while for the roam's new socket, then fail.
                if let Some(next) = next_socket.wait(net::REBIND_WAIT, stop) {
                    session.log(&format!(
                        "Audio receive failed on the old socket, moved to the roam's new one: {e}"
                    ));
                    socket = next;
                    continue;
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                session.log(&format!("Audio receive failed: {e}"));
                session.terminate(crate::session::shared::lost_code(&e));
                break;
            }
        };
        let pending = receiver.startup_packets();
        let read_us = (pending != 0).then(now_us);
        session.received((0..count).map(|i| batch.length(i)).sum());
        let mut fallback_now = read_us;
        for i in 0..count {
            let datagram = batch.datagram(i);
            let arrival = batch
                .arrival_us(i)
                .unwrap_or_else(|| *fallback_now.get_or_insert_with(now_us));
            if !received && datagram.len() >= 12 {
                received = true;
                session.log("Received first audio packet");
            }
            if let Some(trace) = trace.as_mut() {
                trace.push(arrival, datagram);
            }
            receiver.receive(datagram, arrival, &mut |output| {
                pipeline.play(session, arrival, output)
            });
        }
        // The socket may stay readable with duplicates. Once the wait is
        // over, give queued packets one read before releasing the gap.
        if !probing && timeout.is_zero() {
            let now = now_us();
            receiver.expire(now, &mut |output| pipeline.play(session, now, output));
        }
        if let Some(read_us) = read_us {
            probing = receiver.finish_startup_read(pending, read_us, probing);
        }
        pipeline.publish_stats(receiver.stats());
    }
    if let Some(trace) = trace {
        let session = session.clone();
        trace.finish(move |line| session.log(line));
    }
}
