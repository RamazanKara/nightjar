//! Client-side direct-UDP input sender (`rubylight_protocol::direct_input`): seals continuous
//! input payloads with AES-128-GCM and transmits them directly over a cloned control UDP socket
//! from the caller's thread, bypassing `InputQueue` wakeups and ENet framing/ACKs.

use std::collections::VecDeque;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use aes_gcm::aead::generic_array::GenericArray;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::aes::cipher::BlockEncrypt;
use aes_gcm::aes::Aes128;
use aes_gcm::Aes128Gcm;
use rubylight_protocol::direct_input::{
    write_datagram, Header, GCM_TAG_BYTES, KEY_BLOCK, MAX_DATAGRAM_BYTES, MAX_PAYLOAD_BYTES,
    SESSION_TAG_BYTES, TAG_BLOCK,
};

use super::socket::datagram_lost;
use crate::crypto::Key;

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
    cipher: Aes128Gcm,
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
        let ecb = Aes128::new(GenericArray::from_slice(&rikey));
        let mut key_block = GenericArray::from(KEY_BLOCK);
        ecb.encrypt_block(&mut key_block);
        let mut tag_block = GenericArray::from(TAG_BLOCK);
        ecb.encrypt_block(&mut tag_block);
        let mut session_tag = [0u8; SESSION_TAG_BYTES];
        session_tag.copy_from_slice(&tag_block[..SESSION_TAG_BYTES]);
        let seq = launch_seq(session_tag);
        Self {
            cipher: Aes128Gcm::new(&key_block),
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
        if self.contact_lost.load(Ordering::Relaxed) {
            return false;
        }
        if payload.is_empty() || payload.len() > MAX_PAYLOAD_BYTES {
            return false;
        }
        let guard = self
            .target
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((socket, remote)) = guard.as_ref() else {
            return false;
        };
        // Never wrap seq back to 0 (nonce reuse): once exhausted, fall back to ENet.
        let seq = loop {
            let cur = self.seq.load(Ordering::Relaxed);
            if cur == 0 {
                return false;
            }
            let next = cur.checked_add(1).unwrap_or(0);
            if self
                .seq
                .compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                break cur;
            }
        };
        let header = Header {
            flags,
            session_tag: self.session_tag,
            seq,
        };
        let nonce = header.nonce();
        let aad = header.aad();
        let mut ciphertext = [0u8; MAX_PAYLOAD_BYTES];
        let len = payload.len();
        ciphertext[..len].copy_from_slice(payload);
        let Ok(tag) = self.cipher.encrypt_in_place_detached(
            GenericArray::from_slice(&nonce),
            &aad,
            &mut ciphertext[..len],
        ) else {
            return false;
        };
        let mut gcm_tag = [0u8; GCM_TAG_BYTES];
        gcm_tag.copy_from_slice(&tag);
        let mut wire = [0u8; MAX_DATAGRAM_BYTES];
        let Some(wire_len) = write_datagram(&header, &gcm_tag, &ciphertext[..len], &mut wire)
        else {
            return false;
        };
        match socket.send_to(&wire[..wire_len], *remote) {
            Ok(_) => true,
            Err(ref e) if datagram_lost(e) || e.kind() == io::ErrorKind::WouldBlock => true,
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::negotiation::{encryption, feature, HostCapabilities};
    use crate::input::packets::{motion_type, touch_event};
    use crate::input::InputQueue;
    use rubylight_protocol::direct_input::{is_direct_input, DatagramRef, FLAG_ADDITIVE};
    use std::time::Duration;

    fn open_wire(rikey: &Key, wire: &[u8]) -> (Header, Vec<u8>) {
        assert!(is_direct_input(wire));
        let parsed = DatagramRef::parse(wire).expect("valid header");
        let ecb = Aes128::new(GenericArray::from_slice(rikey));
        let mut key_block = GenericArray::from(KEY_BLOCK);
        ecb.encrypt_block(&mut key_block);
        let cipher = Aes128Gcm::new(&key_block);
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
}
