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

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::audio::AudioReceiver;
use crate::control::driver::ControlHandle;
use crate::session::audio::{AudioPipeline, AudioShared, AudioStream};
use crate::session::net::{self, NextSocket};
use super::peer_settle::{SettleOutcome, settle_peer};
use super::ping::PingHandle;
use super::trace::{PacketTrace, Stream};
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
    start_with_peer(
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
pub fn start_with_peer(
    socket: &UdpSocket,
    next_socket: Arc<NextSocket>,
    receiver: AudioReceiver,
    renderer: Box<dyn AudioRenderer>,
    direct_submit: bool,
    shared: Arc<AudioShared>,
    session: Arc<Shared>,
    peer: Option<(SocketAddr, ControlHandle, Option<PingHandle>)>,
) -> std::io::Result<AudioStream> {
    AudioStream::start(
        || {
            let socket = socket.try_clone()?;
            next_socket.prepare(&socket)?;
            Ok(
                move |pipeline: &mut AudioPipeline, session: &Arc<Shared>, stop: &AtomicBool| {
                    receive_thread(socket, next_socket, receiver, pipeline, session, stop, peer)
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
    peer: Option<(SocketAddr, ControlHandle, Option<PingHandle>)>,
) {
    // MAX_PACKET_SIZE, or more while AC3 or E-AC3 frames come unchunked.
    let mut batch = net::BatchReceiver::new(&socket, receiver.max_packet_size(), false);
    let mut received = false;
    let mut trace = PacketTrace::from_env(Stream::Audio);
    let mut probing = false;
    let mut settled = socket.peer_addr().is_ok();
    let mut rejected_strangers = 0u64;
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
        let received_batch = if !settled
            && let Some((target, control, ping)) = peer.as_ref()
        {
            match settle_peer(
                "Audio",
                &socket,
                &next_socket,
                &mut batch,
                *target,
                control,
                ping.as_ref(),
                timeout,
                &mut rejected_strangers,
                |datagram| receiver.authenticate_datagram(datagram),
                |line| session.log(line),
            ) {
                Ok(SettleOutcome::Settled) => {
                    settled = true;
                    next_socket.receive(&mut batch, &socket, Duration::ZERO)
                }
                Ok(SettleOutcome::Wait) => Ok(0),
                Err(e) => Err(e),
            }
        } else {
            next_socket.receive(&mut batch, &socket, timeout)
        };
        let count = match received_batch {
            Ok(0) if stop.load(Ordering::Acquire) => break,
            Ok(0) => {
                probing = false;
                if let Some(next) = next_socket.take() {
                    session.log("Audio moved to the roam's new socket");
                    settled = next.peer_addr().is_ok();
                    socket = next;
                    continue;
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
                    settled = next.peer_addr().is_ok();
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
