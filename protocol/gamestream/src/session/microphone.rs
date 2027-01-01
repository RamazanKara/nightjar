//! Internal to the sibling Nightjar crates.
//! Moonlight microphone packet framing and transmission.
//!
//! Ported from Nightjar's `android_connection.c` patch to moonlight-common-c (GPL-3.0, Cameron
//! Gutman and contributors).

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::Instant;

use crate::input::microphone;

pub struct Microphone {
    pub(super) socket: UdpSocket,
    pub(super) target: SocketAddr,
    pub(super) cipher: aes::Aes128,
    pub(super) key_id: u32,
    pub(super) sequence: u16,
    pub(super) single_pkcs7: bool,
    pub(super) aead: Option<Box<rubylight_wire::aead_media::MicAeadSealer>>,
    pub(super) aead_buf: Vec<u8>,
    pub(super) started: Instant,
    pub(super) packet: [u8; microphone::MAX_PACKET_BYTES],
}

impl Microphone {
    pub fn send(&mut self, opus: &[u8]) -> io::Result<()> {
        let timestamp = self.started.elapsed().as_millis() as u32;
        if let Some(sealer) = self.aead.as_deref_mut() {
            if opus.is_empty() || opus.len() > 1360 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "bad Opus packet size",
                ));
            }
            sealer
                .seal_opus(timestamp, opus, &mut self.aead_buf)
                .map_err(|e| io::Error::other(e.to_string()))?;
            self.sequence = self.sequence.wrapping_add(1);
            return self.socket.send_to(&self.aead_buf, self.target).map(|_| ());
        }
        let len = microphone::build_packet_framed_into(
            &self.cipher,
            self.key_id,
            self.sequence,
            timestamp,
            opus,
            self.single_pkcs7,
            &mut self.packet,
        )
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad Opus packet size"))?;
        self.sequence = self.sequence.wrapping_add(1);
        self.socket
            .send_to(&self.packet[..len], self.target)
            .map(|_| ())
    }
}
