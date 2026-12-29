//! The checks, the reply packing and the buffer pool of isochronous USB/IP transfers.
//!
//! `libusb.rs` sends them on macOS, Linux (when `usbip-host` is unavailable) and Windows devices
//! already bound to `libusbK`. Windows devices on Microsoft's inbox `WinUSB` driver use
//! `nightjar-desktop-media`'s `usb::winusb` instead.

use std::ffi::c_int;

use nightjar_core::usb::{wire, Direction, IsoPacket, Reply, Transfer};
use rusb::constants::{
    LIBUSB_TRANSFER_CANCELLED, LIBUSB_TRANSFER_COMPLETED, LIBUSB_TRANSFER_NO_DEVICE,
    LIBUSB_TRANSFER_OVERFLOW, LIBUSB_TRANSFER_STALL, LIBUSB_TRANSFER_TIMED_OUT,
};

/// Upper bound on packets per isochronous URB (matches USB/IP and Linux usbfs caps).
pub const MAX_ISO_PACKETS: usize = 1024;

const MAX_POOLED_ISO_RAW: usize = 32;
const MAX_POOLED_ISO_BUFFERS: usize = 32;
const MAX_POOLED_ISO_COMPLETED: usize = 32;
const MAX_POOLED_BUF_BYTES: usize = 512 * 1024;

struct PooledRawTransfer {
    raw: *mut rusb::ffi::libusb_transfer,
    cap_packets: usize,
}

// SAFETY: `PooledRawTransfer` holds an idle, unsubmitted `libusb_transfer` exclusively owned by the
// pool; nothing aliases or accesses it concurrently while parked in `IsoTransferPool`.
unsafe impl Send for PooledRawTransfer {}

impl Drop for PooledRawTransfer {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: idle pooled transfer with no in-flight kernel/libusb reference.
            unsafe { rusb::ffi::libusb_free_transfer(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

/// Bounded per-device pool of reusable isochronous libusb transfers, payload buffers, and
/// per-packet completion scratch vectors.
#[derive(Default)]
pub(crate) struct IsoTransferPool {
    raw: Vec<PooledRawTransfer>,
    buffers: Vec<Vec<u8>>,
    completed: Vec<Vec<CompletedPacket>>,
}

impl IsoTransferPool {
    pub(crate) fn take_raw(
        &mut self,
        min_packets: usize,
    ) -> Option<(*mut rusb::ffi::libusb_transfer, usize)> {
        if let Some(idx) = self.raw.iter().rposition(|slot| slot.cap_packets >= min_packets) {
            let mut slot = self.raw.swap_remove(idx);
            let raw = slot.raw;
            let cap = slot.cap_packets;
            slot.raw = std::ptr::null_mut();
            return Some((raw, cap));
        }
        // SAFETY: caller guarantees `1..=MAX_ISO_PACKETS` fits `c_int`.
        let raw = unsafe { rusb::ffi::libusb_alloc_transfer(min_packets as c_int) };
        if raw.is_null() {
            None
        } else {
            Some((raw, min_packets))
        }
    }

    pub(crate) fn put_raw(&mut self, raw: *mut rusb::ffi::libusb_transfer, cap_packets: usize) {
        if raw.is_null() {
            return;
        }
        if cap_packets > 0 && self.raw.len() < MAX_POOLED_ISO_RAW {
            self.raw.push(PooledRawTransfer { raw, cap_packets });
        } else {
            // SAFETY: unpooled surplus or non-iso transfer is freed immediately.
            unsafe { rusb::ffi::libusb_free_transfer(raw) };
        }
    }

    pub(crate) fn take_buffer(
        &mut self,
        direction: Direction,
        total: usize,
        out_data: &[u8],
        packets: &[IsoPacket],
    ) -> Vec<u8> {
        let mut buf = self
            .buffers
            .iter()
            .rposition(|b| b.capacity() >= total)
            .map(|idx| self.buffers.swap_remove(idx))
            .or_else(|| self.buffers.pop())
            .unwrap_or_default();
        buf.clear();
        match direction {
            Direction::In => buf.resize(total, 0),
            Direction::Out => {
                // USB/IP may leave padding between packets. libusb reads them back to back.
                buf.reserve(total);
                for packet in packets {
                    let start = packet.offset as usize;
                    buf.extend_from_slice(&out_data[start..start + packet.length as usize]);
                }
            }
        }
        buf
    }

    pub(crate) fn put_buffer(&mut self, mut buf: Vec<u8>) {
        if self.buffers.len() < MAX_POOLED_ISO_BUFFERS && buf.capacity() <= MAX_POOLED_BUF_BYTES {
            buf.clear();
            self.buffers.push(buf);
        }
    }

    pub(crate) fn take_completed(&mut self, min_packets: usize) -> Vec<CompletedPacket> {
        let mut completed = self
            .completed
            .iter()
            .rposition(|c| c.capacity() >= min_packets)
            .map(|idx| self.completed.swap_remove(idx))
            .unwrap_or_else(|| Vec::with_capacity(min_packets));
        completed.clear();
        completed
    }

    pub(crate) fn put_completed(&mut self, mut completed: Vec<CompletedPacket>) {
        if self.completed.len() < MAX_POOLED_ISO_COMPLETED
            && completed.capacity() <= MAX_ISO_PACKETS
        {
            completed.clear();
            self.completed.push(completed);
        }
    }
}

/// Outcome of one completed isochronous packet inside a contiguous transfer buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletedPacket {
    /// Byte offset of this packet's payload inside the completed transfer buffer.
    pub offset: usize,
    /// Bytes transferred for this packet before clamping.
    pub actual_length: u32,
    /// USB/IP negated errno (`0` on success).
    pub status: i32,
}

/// Validates an isochronous [`Transfer`]'s packet table and returns its total buffer byte length.
pub fn iso_plan(transfer: &Transfer) -> Result<usize, i32> {
    if transfer.iso.is_empty() || transfer.iso.len() > MAX_ISO_PACKETS {
        return Err(wire::EINVAL);
    }
    let mut total = 0usize;
    for packet in &transfer.iso {
        if transfer.direction == Direction::Out {
            let end = packet.offset.checked_add(packet.length).ok_or(wire::EINVAL)?;
            if end > transfer.length || end as usize > transfer.data.len() {
                return Err(wire::EINVAL);
            }
        }
        total = total.checked_add(packet.length as usize).ok_or(wire::EINVAL)?;
    }
    if total == 0 || total > transfer.length as usize || c_int::try_from(total).is_err() {
        return Err(wire::EINVAL);
    }
    if transfer.direction == Direction::Out && transfer.data.len() < total {
        return Err(wire::EINVAL);
    }
    Ok(total)
}

/// Maps a `libusb_transfer_status` code to USB/IP's negated errno.
pub fn libusb_transfer_status(status: c_int) -> i32 {
    match status {
        LIBUSB_TRANSFER_COMPLETED => 0,
        LIBUSB_TRANSFER_STALL => wire::EPIPE,
        LIBUSB_TRANSFER_NO_DEVICE => wire::ENODEV,
        LIBUSB_TRANSFER_OVERFLOW => wire::EOVERFLOW,
        LIBUSB_TRANSFER_TIMED_OUT => wire::ETIMEDOUT,
        LIBUSB_TRANSFER_CANCELLED => wire::ECONNRESET,
        _ => wire::EPROTO,
    }
}

/// Packs per-packet isochronous outcomes into a USB/IP [`Reply`] that satisfies
/// [`wire::iso_reply_fits`].
pub fn pack_iso_reply(
    direction: Direction,
    max_total: u32,
    asked: &[IsoPacket],
    completed: &[CompletedPacket],
    buffer: &[u8],
) -> Reply {
    let mut reply = Reply {
        iso: Vec::with_capacity(asked.len()),
        ..Reply::default()
    };
    let mut remaining = max_total;
    let mut total_actual = 0u32;
    let mut errors = 0u32;

    for (idx, packet) in asked.iter().enumerate() {
        let done = completed.get(idx).copied().unwrap_or(CompletedPacket {
            offset: 0,
            actual_length: 0,
            status: wire::EPROTO,
        });
        let mut actual = done.actual_length.min(packet.length).min(remaining);
        if direction == Direction::In {
            let start = done.offset.min(buffer.len());
            let avail = buffer.len() - start;
            actual = actual.min(u32::try_from(avail).unwrap_or(u32::MAX));
            if actual > 0 {
                reply.data.extend_from_slice(&buffer[start..start + actual as usize]);
            }
        }
        remaining -= actual;
        total_actual += actual;
        if done.status != 0 {
            errors += 1;
        }
        reply.iso.push(IsoPacket {
            actual_length: actual,
            status: done.status,
            ..*packet
        });
    }

    if direction == Direction::Out {
        reply.sent = total_actual;
    }
    reply.error_count = errors;
    reply
}

#[cfg(test)]
mod pool_tests {
    use nightjar_core::usb::Direction;

    use super::{CompletedPacket, IsoPacket, IsoTransferPool, Transfer, iso_plan, wire};

    #[test]
    fn iso_out_skips_padding_and_rejects_packets_outside_the_payload() {
        let packet = |offset| IsoPacket { offset, length: 2, ..IsoPacket::default() };
        let mut transfer = Transfer {
            seqnum: 1,
            endpoint: 1,
            direction: Direction::Out,
            flags: 0,
            length: 6,
            setup: [0; 8],
            data: vec![1, 2, 0, 0, 3, 4],
            start_frame: 0,
            interval: 1,
            iso: vec![packet(0), packet(4)],
        };
        let total = iso_plan(&transfer).unwrap();
        let mut pool = IsoTransferPool::default();
        let buf = pool.take_buffer(transfer.direction, total, &transfer.data, &transfer.iso);
        assert_eq!(buf, [1, 2, 3, 4]);
        for offset in [5, u32::MAX] {
            transfer.iso[1].offset = offset;
            assert_eq!(iso_plan(&transfer), Err(wire::EINVAL));
        }
    }

    #[test]
    fn iso_transfer_pool_reuses_raw_buffers_and_completed_scratch() {
        let mut pool = IsoTransferPool::default();

        let (raw1, cap1) = pool.take_raw(8).expect("allocates 8 iso descriptors");
        assert!(!raw1.is_null());
        assert_eq!(cap1, 8);
        pool.put_raw(raw1, cap1);

        let (raw2, cap2) = pool.take_raw(4).expect("reuses >=4 packet slot");
        assert_eq!(raw2, raw1);
        assert_eq!(cap2, 8);

        let (raw3, cap3) = pool.take_raw(16).expect("allocates larger 16 packet slot when empty");
        assert_eq!(cap3, 16);
        pool.put_raw(raw2, cap2);
        pool.put_raw(raw3, cap3);

        let (raw4, cap4) = pool.take_raw(12).expect("selects slot with >=12 capacity");
        assert_eq!(raw4, raw3);
        assert_eq!(cap4, 16);
        pool.put_raw(raw4, cap4);

        let buf1 = pool.take_buffer(Direction::In, 4096, &[], &[]);
        assert_eq!(buf1.len(), 4096);
        let ptr1 = buf1.as_ptr();
        let cap_b1 = buf1.capacity();
        pool.put_buffer(buf1);

        let out_payload = vec![0xA5u8; 2048];
        let packet = IsoPacket { length: 2048, ..IsoPacket::default() };
        let buf2 = pool.take_buffer(Direction::Out, 2048, &out_payload, &[packet]);
        assert_eq!(buf2.len(), 2048);
        assert_eq!(buf2.as_ptr(), ptr1);
        assert_eq!(buf2.capacity(), cap_b1);
        assert_eq!(&buf2[..], &out_payload[..]);
        pool.put_buffer(buf2);

        let mut comp1 = pool.take_completed(8);
        let comp_ptr1 = comp1.as_ptr();
        let comp_cap1 = comp1.capacity();
        comp1.push(CompletedPacket {
            offset: 0,
            actual_length: 64,
            status: 0,
        });
        pool.put_completed(comp1);

        let comp2 = pool.take_completed(4);
        assert!(comp2.is_empty());
        assert_eq!(comp2.as_ptr(), comp_ptr1);
        assert_eq!(comp2.capacity(), comp_cap1);
        pool.put_completed(comp2);
    }
}
