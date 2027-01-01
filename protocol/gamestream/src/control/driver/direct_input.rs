//! Client-side direct-UDP input sender (`rubylight_protocol::direct_input`): seals continuous
//! input payloads with AES-128-GCM and transmits them directly over a cloned control UDP socket
//! from the caller's thread, bypassing `InputQueue` wakeups and ENet framing/ACKs.

use std::collections::VecDeque;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes128;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
use rubylight_protocol::direct_input::{
    Header, AAD_BYTES, HEADER_BYTES, KEY_BLOCK, MAX_DATAGRAM_BYTES, MAX_PAYLOAD_BYTES,
    SESSION_TAG_BYTES, TAG_BLOCK,
};

use super::socket::datagram_lost;
use crate::crypto::Key;

/// Fast-path stack buffer size covering all common continuous input payloads (relative/absolute
/// mouse, multi-controller, gyro/accel, touchpad moves: 12-34 B plaintext + 36 B framing).
const FAST_WIRE_BYTES: usize = 128;

/// Recent launch keys whose direct-input sequence counters are kept so reconnects under the
/// same `rikey` never reuse an AES-128-GCM nonce.
const LAUNCH_SEQS: usize = 8;

fn launch_seq(session_tag: [u8; SESSION_TAG_BYTES]) -> Arc<AtomicU32> {
    static SEQS: Mutex<VecDeque<([u8; SESSION_TAG_BYTES], Arc<AtomicU32>)>> =
        Mutex::new(VecDeque::new());
    let mut seqs = SEQS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let seq = match seqs.iter().position(|(known, _)| *known == session_tag) {
        Some(index) => seqs.remove(index).expect("found").1,
        None => Arc::new(AtomicU32::new(1)),
    };
    seqs.truncate(LAUNCH_SEQS - 1);
    seqs.push_front((session_tag, seq.clone()));
    seq
}

/// Thread-safe direct-UDP input sender shared between `InputQueue` and `ControlClient`.
pub(crate) struct DirectInputSender {
    cipher: LessSafeKey,
    session_tag: [u8; SESSION_TAG_BYTES],
    seq: Arc<AtomicU32>,
    target: RwLock<Option<(UdpSocket, SocketAddr)>>,
    contact_lost: Arc<AtomicBool>,
}

impl DirectInputSender {
    /// Derives the direct-input AES-128-GCM key and session tag from the launch `rikey`
    /// and binds to a clone of the connected control UDP socket.
    pub(crate) fn new(
        rikey: Key,
        socket: UdpSocket,
        remote: SocketAddr,
        contact_lost: Arc<AtomicBool>,
    ) -> Self {
        let ecb = Aes128::new((&rikey).into());
        let mut key_block = KEY_BLOCK;
        ecb.encrypt_block((&mut key_block).into());
        let mut tag_block = TAG_BLOCK;
        ecb.encrypt_block((&mut tag_block).into());
        let mut session_tag = [0u8; SESSION_TAG_BYTES];
        session_tag.copy_from_slice(&tag_block[..SESSION_TAG_BYTES]);
        let seq = launch_seq(session_tag);
        let cipher = LessSafeKey::new(
            UnboundKey::new(&AES_128_GCM, &key_block).expect("16-byte AES-128 key"),
        );
        Self {
            cipher,
            session_tag,
            seq,
            target: RwLock::new(Some((socket, remote))),
            contact_lost,
        }
    }

    /// Updates the cloned control socket and remote address after a roam socket swap.
    pub(crate) fn update_socket(&self, socket: UdpSocket, remote: SocketAddr) {
        let mut guard = self
            .target
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some((socket, remote));
    }

    /// Disables further direct-UDP sends on disconnect or teardown.
    pub(crate) fn clear(&self) {
        let mut guard = self
            .target
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = None;
    }

    /// Seals `payload` with AES-128-GCM on the stack and sends it directly over the control UDP
    /// socket. Returns `true` if handled (sent or best-effort UDP dropped), or `false` if the
    /// caller should fall back to `InputQueue` / ENet (contact lost, disconnected, or seq exhausted).
    pub(crate) fn try_send(&self, payload: &[u8], flags: u8) -> bool {
        if payload.is_empty() || payload.len() > MAX_PAYLOAD_BYTES {
            return false;
        }
        self.next_seq()
            .is_some_and(|seq| self.send(seq, payload, flags))
    }

    fn connected(&self) -> bool {
        !self.contact_lost.load(Ordering::Relaxed) && self.target().is_some()
    }

    /// Checks the direct path without consuming a datagram number.
    pub(crate) fn ready(&self) -> bool {
        self.connected() && self.seq.load(Ordering::Relaxed) != 0
    }

    /// Takes the number of the next datagram, for a payload that depends on it. None when no
    /// datagram can go out: contact lost, disconnected, or the numbers used up.
    pub(crate) fn next_seq(&self) -> Option<u32> {
        if !self.connected() {
            return None;
        }
        // Never wrap seq back to 0 (nonce reuse): once exhausted, fall back to ENet.
        loop {
            let cur = self.seq.load(Ordering::Relaxed);
            if cur == 0 {
                return None;
            }
            let next = cur.checked_add(1).unwrap_or(0);
            if self
                .seq
                .compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                return Some(cur);
            }
        }
    }

    fn target(&self) -> std::sync::RwLockReadGuard<'_, Option<(UdpSocket, SocketAddr)>> {
        self.target
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn seal_datagram(
        &self,
        seq: u32,
        payload: &[u8],
        flags: u8,
        out: &mut [u8],
    ) -> Option<usize> {
        let len = payload.len();
        if len == 0 || len > MAX_PAYLOAD_BYTES {
            return None;
        }
        let total = HEADER_BYTES + len;
        if out.len() < total {
            return None;
        }
        let header = Header {
            flags,
            session_tag: self.session_tag,
            seq,
        };
        let aad = header.aad();
        let nonce = Nonce::assume_unique_for_key(header.nonce());
        out[..AAD_BYTES].copy_from_slice(&aad);
        out[HEADER_BYTES..total].copy_from_slice(payload);
        let tag = self
            .cipher
            .seal_in_place_separate_tag(nonce, Aad::from(&aad), &mut out[HEADER_BYTES..total])
            .ok()?;
        out[AAD_BYTES..HEADER_BYTES].copy_from_slice(tag.as_ref());
        Some(total)
    }

    fn send_wire(socket: &UdpSocket, remote: SocketAddr, wire: &[u8]) -> bool {
        match socket.send_to(wire, remote) {
            Ok(_) => true,
            Err(ref e) if datagram_lost(e) || e.kind() == io::ErrorKind::WouldBlock => true,
            Err(_) => false,
        }
    }

    /// Seals `payload` as the datagram `seq` from [`Self::next_seq`], which is used only once,
    /// and sends it. As [`Self::try_send`], true also for a datagram the network lost.
    pub(crate) fn send(&self, seq: u32, payload: &[u8], flags: u8) -> bool {
        if payload.is_empty() || payload.len() > MAX_PAYLOAD_BYTES {
            return false;
        }
        let guard = self.target();
        let Some((socket, remote)) = guard.as_ref() else {
            return false;
        };
        if HEADER_BYTES + payload.len() <= FAST_WIRE_BYTES {
            let mut wire = [0u8; FAST_WIRE_BYTES];
            let Some(wire_len) = self.seal_datagram(seq, payload, flags, &mut wire) else {
                return false;
            };
            Self::send_wire(socket, *remote, &wire[..wire_len])
        } else {
            let mut wire = [0u8; MAX_DATAGRAM_BYTES];
            let Some(wire_len) = self.seal_datagram(seq, payload, flags, &mut wire) else {
                return false;
            };
            Self::send_wire(socket, *remote, &wire[..wire_len])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::negotiation::{encryption, feature, HostCapabilities};
    use crate::input::packets::{motion_type, touch_event};
    use crate::input::InputQueue;
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::AeadInPlace;
    use aes_gcm::Aes128Gcm;
    use rubylight_protocol::direct_input::{is_direct_input, DatagramRef, FLAG_ADDITIVE};
    use std::time::{Duration, Instant};

    fn open_wire(rikey: &Key, wire: &[u8]) -> (Header, Vec<u8>) {
        assert!(is_direct_input(wire));
        let parsed = DatagramRef::parse(wire).expect("valid header");
        let ecb = Aes128::new(rikey.into());
        let mut key_block = KEY_BLOCK;
        ecb.encrypt_block((&mut key_block).into());
        let cipher = Aes128Gcm::new(GenericArray::from_slice(&key_block));
        let mut plain = parsed.ciphertext.to_vec();
        cipher
            .decrypt_in_place_detached(
                GenericArray::from_slice(&parsed.header.nonce()),
                &parsed.header.aad(),
                &mut plain,
                GenericArray::from_slice(&parsed.gcm_tag),
            )
            .expect("valid GCM tag");
        (parsed.header, plain)
    }

    #[test]
    fn reconnect_under_one_launch_key_continues_the_direct_input_sequence() {
        let key = [0xD6; 16];
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let connect = || {
            DirectInputSender::new(
                key,
                UdpSocket::bind("127.0.0.1:0").unwrap(),
                peer.local_addr().unwrap(),
                Arc::new(AtomicBool::new(false)),
            )
        };
        let send = |sender: &DirectInputSender| {
            assert!(sender.try_send(&[1, 2], 0));
            let mut buf = [0; MAX_DATAGRAM_BYTES];
            let (n, _) = peer.recv_from(&mut buf).unwrap();
            open_wire(&key, &buf[..n]).0.seq
        };
        let first = connect();
        let last = send(&first);
        first.clear();
        drop(first);
        let resumed = connect();
        assert_eq!(send(&resumed), last + 1);
        // Exhaustion survives a reconnect too. The caller must take the queued path.
        resumed.seq.store(u32::MAX, Ordering::Relaxed);
        assert_eq!(send(&resumed), u32::MAX);
        drop(resumed);
        assert!(!connect().try_send(&[1, 2], 0));
    }

    #[test]
    fn fast_and_large_payloads_seal_compatibly_with_aes_gcm() {
        let key: Key = [0x7B; 16];
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let remote = receiver.local_addr().unwrap();
        let sender_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sender = DirectInputSender::new(
            key,
            sender_sock,
            remote,
            Arc::new(AtomicBool::new(false)),
        );
        let mut buf = [0u8; MAX_DATAGRAM_BYTES];
        for len in [
            1usize,
            12,
            34,
            FAST_WIRE_BYTES - HEADER_BYTES,
            FAST_WIRE_BYTES - HEADER_BYTES + 1,
            MAX_PAYLOAD_BYTES,
        ] {
            let payload: Vec<u8> = (0..len).map(|i| (i.wrapping_mul(31) ^ 0xA5) as u8).collect();
            assert!(sender.try_send(&payload, FLAG_ADDITIVE));
            let (n, _) = receiver.recv_from(&mut buf).unwrap();
            assert_eq!(n, HEADER_BYTES + len);
            let (hdr, plain) = open_wire(&key, &buf[..n]);
            assert_eq!(hdr.flags, FLAG_ADDITIVE);
            assert_eq!(plain, payload);
        }
    }

    #[test]
    #[ignore]
    fn bench_direct_input_seal_ring_vs_aes_gcm() {
        use std::hint::black_box;
        let key: Key = [0x5A; 16];
        let ecb = Aes128::new((&key).into());
        let mut key_block = KEY_BLOCK;
        ecb.encrypt_block((&mut key_block).into());
        let legacy = Aes128Gcm::new(GenericArray::from_slice(&key_block));
        let ring_key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key_block).unwrap());
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let remote = sock.local_addr().unwrap();
        let sender = DirectInputSender::new(key, sock, remote, Arc::new(AtomicBool::new(false)));
        let payload = [0x42u8; 34]; // typical multi-controller report
        let iters = 200_000u32;

        // Legacy aes_gcm + two 1 KiB buffers
        let t0 = Instant::now();
        let mut acc_old = 0usize;
        for seq in 1..=iters {
            let header = Header {
                flags: 0,
                session_tag: sender.session_tag,
                seq,
            };
            let nonce = header.nonce();
            let aad = header.aad();
            let mut ct = [0u8; MAX_PAYLOAD_BYTES];
            ct[..payload.len()].copy_from_slice(black_box(&payload));
            let tag = legacy
                .encrypt_in_place_detached(
                    GenericArray::from_slice(&nonce),
                    &aad,
                    &mut ct[..payload.len()],
                )
                .unwrap();
            let mut gcm_tag = [0u8; rubylight_protocol::direct_input::GCM_TAG_BYTES];
            gcm_tag.copy_from_slice(&tag);
            let mut wire = [0u8; MAX_DATAGRAM_BYTES];
            let n = rubylight_protocol::direct_input::write_datagram(
                &header,
                &gcm_tag,
                &ct[..payload.len()],
                &mut wire,
            )
            .unwrap();
            acc_old = acc_old.wrapping_add(black_box(wire[n - 1]) as usize);
        }
        let old_ns = t0.elapsed().as_nanos() as f64 / f64::from(iters);

        // New ring single-copy + 128 B fast stack buffer
        let t1 = Instant::now();
        let mut acc_new = 0usize;
        for seq in 1..=iters {
            let mut wire = [0u8; FAST_WIRE_BYTES];
            let n = sender
                .seal_datagram(seq, black_box(&payload), 0, &mut wire)
                .unwrap();
            acc_new = acc_new.wrapping_add(black_box(wire[n - 1]) as usize);
        }
        let new_ns = t1.elapsed().as_nanos() as f64 / f64::from(iters);
        assert_eq!(acc_old, acc_new);
        let _ = ring_key;
        eprintln!(
            "direct_input 34B seal: aes_gcm+2x1KB={old_ns:.1} ns/pkt, ring+128B={new_ns:.1} ns/pkt ({:.2}x)",
            old_ns / new_ns
        );
    }

    #[test]
    fn continuous_inputs_bypass_enet_while_discrete_transitions_stay_queued() {
        let key: Key = [0x42; 16];
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let remote = receiver.local_addr().unwrap();
        let sender_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let contact_lost = Arc::new(AtomicBool::new(false));
        let sender = Arc::new(DirectInputSender::new(
            key,
            sender_sock,
            remote,
            contact_lost.clone(),
        ));

        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: feature::CONTROLLER_TOUCH_EVENTS,
            encryption_enabled: encryption::CONTROL_V2,
            control_messages: Vec::new(),
            client_roaming: false,
            direct_input: true,
            progress_ping: false,
            cursor_shape_large: false,
            cursor_state: false,
        };
        let mut q = InputQueue::new(&caps);
        q.set_unbatched(true);
        // Drain initial EnableHaptics so queue starts empty.
        let mut init = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut init);
        q.set_direct_input(Some(sender));

        // 1. Relative mouse -> direct UDP with FLAG_ADDITIVE, queue stays empty.
        q.send_mouse_move(12, -8).unwrap();
        assert!(q.is_empty());
        let mut buf = [0u8; MAX_DATAGRAM_BYTES];
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, _plain) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, FLAG_ADDITIVE);
        assert_eq!(hdr.seq, 1);

        // 2. First controller report (button/mask establish) -> reliable ENet queue.
        q.send_controller(0, 1, 0, 0, 0, (0, 0), (0, 0)).unwrap();
        assert!(!q.is_empty());
        let mut enet = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut enet);
        assert_eq!(enet.len(), 1);

        // 3. Pure analog stick update -> direct UDP (superseding, flags=0), queue stays empty.
        q.send_controller(0, 1, 0, 128, 0, (12000, -4000), (0, 0))
            .unwrap();
        assert!(q.is_empty());
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, _) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, 0);
        assert_eq!(hdr.seq, 2);

        // 4a. Releasing ONE axis (left_stick -> (0,0)) while still holding left_trigger
        //     must stay on reliable ENet so that axis never sticks on packet loss.
        q.send_controller(0, 1, 0, 128, 0, (0, 0), (0, 0)).unwrap();
        assert!(!q.is_empty());
        enet.clear();
        q.drain(std::time::Instant::now(), false, &mut enet);
        assert_eq!(enet.len(), 1);

        // 4b. Releasing remaining left_trigger -> reliable ENet too.
        q.send_controller(0, 1, 0, 0, 0, (0, 0), (0, 0)).unwrap();
        assert!(!q.is_empty());
        enet.clear();
        q.drain(std::time::Instant::now(), false, &mut enet);
        assert_eq!(enet.len(), 1);

        // 5. Button press -> reliable ENet.
        q.send_controller(0, 1, 0x1000, 0, 0, (0, 0), (0, 0))
            .unwrap();
        assert!(!q.is_empty());
        enet.clear();
        q.drain(std::time::Instant::now(), false, &mut enet);
        assert_eq!(enet.len(), 1);

        // 6. Active gyro -> direct UDP; zero-gyro park -> reliable ENet.
        q.send_controller_motion(0, motion_type::GYRO, 1.5, -0.5, 0.25)
            .unwrap();
        assert!(q.is_empty());
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, _) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.seq, 3);

        q.send_controller_motion(0, motion_type::GYRO, 0.0, 0.0, 0.0)
            .unwrap();
        assert!(!q.is_empty());
        enet.clear();
        q.drain(std::time::Instant::now(), false, &mut enet);
        assert_eq!(enet.len(), 1);

        // 7. Touchpad MOVE -> direct UDP; Touchpad DOWN -> reliable ENet.
        q.send_controller_touch(0, touch_event::MOVE, 0, 1, 0.5, 0.5, 1.0)
            .unwrap();
        assert!(q.is_empty());
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, _) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.seq, 4);

        q.send_controller_touch(0, touch_event::DOWN, 0, 1, 0.5, 0.5, 1.0)
            .unwrap();
        assert!(!q.is_empty());

        // 8. When contact_lost is true, direct UDP falls back to ENet queue (network grace).
        contact_lost.store(true, Ordering::Relaxed);
        enet.clear();
        q.drain(std::time::Instant::now(), false, &mut enet);
        q.send_mouse_move(5, 5).unwrap();
        assert!(!q.is_empty());

        // 9. Reconnecting under the same rikey continues seq strictly above previous sends.
        let sender_sock2 = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sender2 = DirectInputSender::new(
            key,
            sender_sock2,
            remote,
            Arc::new(AtomicBool::new(false)),
        );
        assert!(sender2.try_send(b"reconnect", FLAG_ADDITIVE));
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, plain) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.seq, 5);
        assert_eq!(plain, b"reconnect");
    }

    #[test]
    fn coalesced_mouse_stays_on_direct_udp_without_spurious_wakes_and_motion_respects_barrier() {
        let key: Key = [0x24; 16];
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let remote = receiver.local_addr().unwrap();
        let sender_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sender = Arc::new(DirectInputSender::new(
            key,
            sender_sock,
            remote,
            Arc::new(AtomicBool::new(false)),
        ));
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: feature::CONTROLLER_TOUCH_EVENTS,
            encryption_enabled: encryption::CONTROL_V2,
            control_messages: Vec::new(),
            client_roaming: false,
            direct_input: true,
            progress_ping: false,
            cursor_shape_large: false,
            cursor_state: false,
        };
        let mut q = InputQueue::new(&caps);
        q.set_unbatched(true);
        q.set_relative_motion_floor(Duration::from_millis(50));
        let mut enet = Vec::new();
        q.drain(std::time::Instant::now(), false, &mut enet);
        enet.clear();
        q.set_direct_input(Some(sender));

        // 1. First relative move sends immediately over Direct UDP; no control wake needed.
        q.send_mouse_move(10, -5).unwrap();
        assert!(!q.needs_wake());
        let mut buf = [0u8; MAX_DATAGRAM_BYTES];
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, _) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, FLAG_ADDITIVE);

        // 2. Subsequent high-rate report within floor coalesces and needs ONE wake so the control
        //    thread arms its sub-ms timer.
        q.send_mouse_move(3, 4).unwrap();
        assert!(q.needs_wake());
        let wake_at = q
            .poll(std::time::Instant::now(), false, &mut enet)
            .expect("mouse flush timer armed");
        assert!(enet.is_empty());
        assert!(!q.needs_wake(), "timer already armed");

        // 3. Another report within the same window merges without asking for a redundant wake.
        q.send_mouse_move(7, -1).unwrap();
        assert!(
            !q.needs_wake(),
            "coalesced mouse report must not wake control thread spuriously"
        );

        // 4. When the timer fires, the combined delta (10, 3) flushes over Direct UDP, NOT ENet!
        assert!(q.poll(wake_at, false, &mut enet).is_none());
        assert!(enet.is_empty(), "coalesced relative mouse must not trap on ENet");
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, plain) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, FLAG_ADDITIVE);
        assert_eq!(i16::from_be_bytes([plain[8], plain[9]]), 10);
        assert_eq!(i16::from_be_bytes([plain[10], plain[11]]), 3);

        // 5. Absolute mouse coalescing stays on Direct UDP when continuous.
        q.set_unbatched(false);
        q.set_motion_batching_interval(Duration::from_millis(50));
        q.send_mouse_position(100, 200, 1920, 1080).unwrap();
        // Within interval of the previous mouse flush -> coalesced, then flushed via Direct UDP.
        let wake_at = q
            .poll(std::time::Instant::now(), false, &mut enet)
            .expect("abs mouse timer armed");
        assert!(enet.is_empty());
        q.send_mouse_position(150, 250, 1920, 1080).unwrap();
        assert!(!q.needs_wake());
        assert!(q.poll(wake_at, false, &mut enet).is_none());
        assert!(enet.is_empty(), "coalesced absolute mouse must stay on Direct UDP");
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, plain) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, 0);
        assert_eq!(i16::from_be_bytes([plain[8], plain[9]]), 150);
        assert_eq!(i16::from_be_bytes([plain[10], plain[11]]), 250);

        // 6. Controller motion must not bypass a queued ControllerArrival barrier in `entries`.
        q.send_controller_arrival(0, 1, 1, 0, 0).unwrap();
        assert!(!q.is_empty());
        q.send_controller_motion(0, motion_type::GYRO, 2.0, 1.0, 0.5)
            .unwrap();
        // Must have been queued behind arrival on ENet rather than sent directly over UDP.
        q.drain(std::time::Instant::now(), false, &mut enet);
        assert_eq!(enet.len(), 3, "arrival + neutral controller + motion all ordered in ENet");
    }

    #[test]
    fn direct_udp_and_unreliable_entries_do_not_stall_behind_unrelated_reliable_or_full_window() {
        let key: Key = [0x33; 16];
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let remote = receiver.local_addr().unwrap();
        let sender_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sender = Arc::new(DirectInputSender::new(
            key,
            sender_sock,
            remote,
            Arc::new(AtomicBool::new(false)),
        ));
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: feature::CONTROLLER_TOUCH_EVENTS | feature::PEN_TOUCH_EVENTS,
            encryption_enabled: encryption::CONTROL_V2,
            control_messages: Vec::new(),
            client_roaming: false,
            direct_input: true,
            progress_ping: false,
            cursor_shape_large: false,
            cursor_state: false,
        };
        let mut q = InputQueue::new(&caps);
        q.set_unbatched(true);
        let mut init = Vec::new();
        let now = std::time::Instant::now();
        q.drain(now, false, &mut init);
        q.set_direct_input(Some(sender));

        // Put a reliable keyboard press and reliable controller button press in `entries`
        // (simulating reliable entries held in queue while ENet window is full).
        q.send_keyboard(0x41, true, 0, 0).unwrap();
        q.send_controller(0, 1, 0x1000, 0, 0, (0, 0), (0, 0))
            .unwrap();
        assert_eq!(q.len(), 2);

        // 1. Direct-UDP mouse move, absolute mouse, gyro, and controller touchpad MOVE must
        //    NOT be blocked by unrelated Keyboard/Controller entries in `self.entries`.
        q.send_mouse_move(11, -4).unwrap();
        let mut buf = [0u8; MAX_DATAGRAM_BYTES];
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, _) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, FLAG_ADDITIVE);

        q.send_mouse_position(400, 300, 1920, 1080).unwrap();
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, _) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, 0);

        q.send_controller_motion(0, motion_type::GYRO, 0.5, 1.0, -0.5)
            .unwrap();
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let _ = open_wire(&key, &buf[..n]);

        q.send_controller_touch(0, touch_event::MOVE, 0, 1, 0.25, 0.75, 1.0)
            .unwrap();
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let _ = open_wire(&key, &buf[..n]);
        assert_eq!(q.len(), 2, "only the 2 held reliable entries remain queued");

        // 2. When ENet's reliable window is full (`hold_reliable = true`), `poll_batch_with_window`
        //    holds reliable entries (Keyboard, Controller, MouseButton, Touch::DOWN, gyro park)
        //    while still draining unreliable entries (Touch::MOVE on non-conflicting channel) and
        //    coalesced Direct-UDP RelativeMouse!
        q.send_touch(touch_event::MOVE, 1, 0.5, 0.5, 1.0, 0.0, 0.0, 0)
            .unwrap();
        q.set_unbatched(false);
        q.set_motion_batching_interval(Duration::from_millis(20));
        // Coalesce a relative move behind the held reliable entries.
        q.send_mouse_move(3, 5).unwrap();
        // Force it into `entries` (since `due` is false right after the previous mouse move).
        assert_eq!(q.len(), 4);

        let mut batch = crate::input::queue::InputBatch::default();
        let (wake, waited) = q.poll_batch_with_window(now, false, true, &mut batch);
        assert!(waited, "Keyboard + Controller remain held for ENet window");
        assert!(wake.is_some(), "mouse batching timer armed while window is full");
        // Touch::MOVE (unreliable) drained even while reliable entries waited!
        let mut drained_magics = Vec::new();
        batch.for_each(|_, data, _ch, del| {
            drained_magics.push((u32::from_le_bytes(data[4..8].try_into().unwrap()), del));
        });
        assert_eq!(
            drained_magics,
            [(crate::input::packets::magic::TOUCH, crate::control::wire::Delivery::Unreliable)]
        );
        // Once the mouse batching timer fires, RelativeMouse drains over Direct UDP while
        // Keyboard + Controller stay queued waiting for the ENet reliable window!
        batch.clear();
        let (wake2, waited2) =
            q.poll_batch_with_window(wake.unwrap(), false, true, &mut batch);
        assert!(waited2);
        assert!(wake2.is_none());
        let mut second_magics = Vec::new();
        batch.for_each(|_, data, _, _| second_magics.push(data.len()));
        assert!(second_magics.is_empty(), "mouse flushed over Direct UDP, not ENet");
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let (hdr, plain) = open_wire(&key, &buf[..n]);
        assert_eq!(hdr.flags, FLAG_ADDITIVE);
        assert_eq!(i16::from_be_bytes([plain[8], plain[9]]), 3);
        assert_eq!(i16::from_be_bytes([plain[10], plain[11]]), 5);
        assert_eq!(q.len(), 2, "Keyboard and Controller still held cleanly");

        // 3. A conflicting ordered mouse button in `entries` DOES still fence Direct-UDP mouse.
        q.send_mouse_button(1, true).unwrap();
        q.set_unbatched(true);
        q.send_mouse_move(9, 9).unwrap();
        assert!(
            receiver.recv_from(&mut buf).is_err(),
            "MouseButton in entries must block Direct-UDP mouse bypass"
        );
        // With `hold_reliable = true`, MouseMove also stays behind the held MouseButton. On a busy
        // PC the test itself takes longer than the mouse's batching, so its time starts here.
        batch.clear();
        let later = Instant::now() + Duration::from_millis(50);
        let (_, waited3) = q.poll_batch_with_window(
            later,
            false,
            true,
            &mut batch,
        );
        assert!(waited3);
        let mut count = 0;
        batch.for_each(|_, _, _, _| count += 1);
        assert_eq!(count, 0, "MouseMove must stay behind held MouseButton");

        // Once the reliable window opens (`hold_reliable = false`), everything drains in order.
        batch.clear();
        let (_, waited4) = q.poll_batch_with_window(
            later,
            false,
            false,
            &mut batch,
        );
        assert!(!waited4);
        assert!(q.is_empty());
    }
}
