//! Internal to the sibling Nightjar crates.
//! Batched and coalesced UDP receive (`BatchReceiver`), segment splitting and control-message
//! parsing across Linux/Android (`recvmmsg` + `UDP_GRO`) and Windows (`WSARecvMsg` coalescing).

use std::io;
use std::net::{SocketAddr, UdpSocket};

#[cfg(any(target_os = "linux", target_os = "android"))]
use super::mmsg::{self, gro};
#[cfg(windows)]
use super::uro;
use super::{Failure, failure};

/// Datagrams one [`BatchReceiver::receive`] takes at most.
/// Sized to 64 so a full 64 KiB Windows URO / Linux GRO coalesced read (~46 × 1392 B datagrams)
/// drains in one lock section instead of splitting across two batches.
pub const RECEIVE_BATCH: usize = 64;
/// Large enough that no datagram is truncated: Windows fails a truncating receive. It holds a
/// coalesced read too, which is at most `uro::MAX_COALESCED` bytes.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
const WHOLE_DATAGRAM: usize = 65536;

/// Takes bursts of queued media datagrams in one system call. Linux and Android use
/// `recvmmsg` with `MSG_WAITFORONE`, which waits for the first datagram only. On Linux,
/// consecutive isolated datagrams use `recvmsg` to avoid probing an empty queue.
/// On Windows, UDP receive coalescing (`UDP_RECV_MAX_COALESCED_SIZE`) hands over consecutive
/// datagrams of one sender in one buffer. `WSARecvMsg` reads their size (`UDP_COALESCED_INFO`)
/// and the receiver splits them. Where the kernel refuses `recvmmsg` or the system refuses
/// coalescing (older Windows versions), one datagram per receive as `receive`; where the
/// adapter does not coalesce, each read is one datagram all the same. (Windows' Registered I/O takes batches too, but its sockets
/// refuse the plain sends and the clone the video socket needs.)
pub struct BatchReceiver {
    /// Bytes per datagram slot of `buffer`.
    slot: usize,
    buffer: Vec<u8>,
    /// The length of each datagram of the last receive on the wire, which may exceed `slot`.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    lengths: [usize; RECEIVE_BATCH],
    /// Where the last receive's first datagram starts in `buffer`, and the distance from each
    /// datagram to the next: the slot, or a coalesced read's datagram size.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    base: usize,
    /// Physical slot spacing for Linux/Android, or the current segment size elsewhere.
    stride: usize,
    /// Linux and Android: the datagrams of the last receive, each a span of `buffer` (see
    /// [`push_segments`]). A message of UDP_GRO segments is several of them.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    spans: Vec<Span>,
    /// Linux and Android: the most bytes kept of each datagram, the reader's maximum with
    /// UDP_GRO and the slot otherwise.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    cut: usize,
    /// Linux and Android: the arrival of each datagram of the last receive on the clock of
    /// [`now_us`](super::super::now_us), as the kernel stamped it; None without a stamp.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    arrivals: Vec<Option<u64>>,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    read_us: u64,
    /// Linux and Android: whether UDP_GRO is on for the socket.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    gro: bool,
    /// Linux and Android: the socket descriptor UDP_GRO was set on.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    gro_fd: Option<std::os::fd::RawFd>,
    /// Linux and Android: why UDP_GRO was refused, until the caller takes it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    gro_refused: Option<io::Error>,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    batch: Option<mmsg::Batch>,
    /// A writable slot borrow requires fresh kernel pointers before the next read.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    rebind_slots: bool,
    /// The last nonblocking read had to wait for media. Already-queued lone
    /// packets, like bursts, should keep taking the direct receive path.
    #[cfg(target_os = "linux")]
    pub(super) polled: bool,
    #[cfg(windows)]
    pub(super) coalesce: Option<uro::Coalesce>,
    /// The datagrams of the last coalesced read that the receives so far have not taken.
    #[cfg(windows)]
    pending: Segments,
    /// Windows: the reader's own maximum. A coalesced read that its size leaves with a
    /// datagram longer than this came from an adapter that lost the size (see
    /// [`BatchReceiver::receive_coalesced`]).
    #[cfg(windows)]
    max_datagram: usize,
    /// Why batching stopped, until the caller takes it.
    fallback: Option<io::Error>,
}

impl BatchReceiver {
    /// A receiver for `socket` and the sockets that replace it. With `recvmmsg` batches, a
    /// datagram longer than `max_datagram` (the reader's own maximum) is cut to it; its length
    /// still counts in full. Otherwise, coalesced or not, datagrams are read whole.
    /// `coalescing` is the setting for the stack's coalescing (UDP_GRO on Linux and Android,
    /// receive coalescing on Windows); off, Linux and Android still take `recvmmsg` batches.
    pub fn new(socket: &UdpSocket, max_datagram: usize, coalescing: bool) -> Self {
        Self::with_batches(socket, max_datagram, true, coalescing)
    }

    /// One datagram per receive, as where the kernel refuses batches.
    #[cfg(test)]
    pub fn unbatched(socket: &UdpSocket, max_datagram: usize) -> Self {
        Self::with_batches(socket, max_datagram, false, false)
    }

    fn with_batches(
        socket: &UdpSocket,
        max_datagram: usize,
        batches: bool,
        coalescing: bool,
    ) -> Self {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let (probed, fallback) = match mmsg::probe(socket) {
                Ok(()) => (true, None),
                Err(e) => (false, Some(e)),
            };
            // A coalesced message is split only by batches, so UDP_GRO is asked for with them.
            let (coalescing, gro_fd, refused) = if probed && batches && coalescing {
                match gro::set(socket, true) {
                    Ok(()) => (true, Some(std::os::fd::AsRawFd::as_raw_fd(socket)), None),
                    Err(e) => (false, None, Some(e)),
                }
            } else {
                (false, None, None)
            };
            let slot = if coalescing {
                gro::SLOT
            } else {
                max_datagram.max(1).next_multiple_of(64)
            };
            // Avoid mapping all 64 coalesced slot headers to the same cache set.
            // Keep the padding outside the kernel iovec and the reported datagram.
            let stride = slot + if coalescing { 128 } else { 0 };
            let mut buffer = vec![0u8; stride * RECEIVE_BATCH];
            // Points into `buffer`'s allocation, which is never resized and outlives it here.
            let batch = mmsg::Batch::new(&mut buffer, slot, stride);
            Self {
                slot,
                stride,
                buffer,
                spans: Vec::with_capacity(RECEIVE_BATCH),
                arrivals: Vec::with_capacity(RECEIVE_BATCH),
                read_us: 0,
                cut: if coalescing {
                    max_datagram.max(1)
                } else {
                    slot
                },
                gro: coalescing,
                gro_fd,
                gro_refused: refused,
                batch: (probed && batches).then_some(batch),
                rebind_slots: false,
                #[cfg(target_os = "linux")]
                polled: false,
                fallback,
            }
        }
        #[cfg(windows)]
        {
            // Batches on Windows are coalesced reads, so they come only with the setting.
            let (coalesce, fallback) = if batches && coalescing {
                match uro::Coalesce::new(socket, max_datagram) {
                    Ok(coalesce) => (Some(coalesce), None),
                    Err(e) => (None, Some(e)),
                }
            } else {
                (None, None)
            };
            Self {
                slot: WHOLE_DATAGRAM,
                buffer: vec![0u8; WHOLE_DATAGRAM],
                lengths: [0; RECEIVE_BATCH],
                base: 0,
                stride: WHOLE_DATAGRAM,
                coalesce,
                pending: Segments::default(),
                max_datagram: max_datagram.max(1),
                fallback,
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
        {
            let _ = (socket, max_datagram, batches, coalescing);
            Self {
                slot: WHOLE_DATAGRAM,
                buffer: vec![0u8; WHOLE_DATAGRAM],
                lengths: [0; RECEIVE_BATCH],
                base: 0,
                stride: WHOLE_DATAGRAM,
                fallback: None,
            }
        }
    }

    /// Whether receives take batches: `recvmmsg`, or coalesced reads on Windows.
    #[inline]
    pub fn batched(&self) -> bool {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return self.batch.is_some();
        #[cfg(windows)]
        return self.coalesce.as_ref().is_some_and(uro::Coalesce::on);
        #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
        false
    }

    #[cfg(target_os = "linux")]
    pub(super) fn isolated(&self, socket: &UdpSocket) -> bool {
        self.batch
            .as_ref()
            .is_some_and(|batch| batch.isolated(socket))
    }

    /// Why receives stopped taking batches, once: the kernel refused `recvmmsg`, or the system
    /// refused coalescing on the socket or the roam's new one.
    pub fn take_fallback(&mut self) -> Option<io::Error> {
        self.fallback.take()
    }

    /// Waits up to the socket's poll timeout for a datagram. Takes up to [`RECEIVE_BATCH`]
    /// queued messages and returns the datagram count, 0 on the timeout. ICMP
    /// port-unreachable reports are skipped as in `receive`.
    pub fn receive(&mut self, socket: &UdpSocket) -> io::Result<usize> {
        #[cfg(windows)]
        if (self.coalesce.is_some() || self.pending.left() > 0)
            && let Some(count) = self.receive_coalesced(socket)?
        {
            return Ok(count);
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            self.base = 0;
            self.stride = self.slot;
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        while let Some(batch) = self.batch.as_mut() {
            if self.gro {
                let fd = std::os::fd::AsRawFd::as_raw_fd(socket);
                if self.gro_fd != Some(fd) {
                    match gro::set(socket, true) {
                        Ok(()) => self.gro_fd = Some(fd),
                        Err(e) => {
                            self.gro = false;
                            self.gro_fd = None;
                            self.gro_refused = Some(e);
                        }
                    }
                }
            }
            if std::mem::take(&mut self.rebind_slots) {
                batch.rebind(&mut self.buffer, self.stride);
            }
            // SAFETY: this receiver owns the fixed allocation for the life
            // of the batch. datagram_mut forces the rebind above and the
            // exclusive receiver borrow excludes outstanding datagrams.
            match unsafe { batch.receive(socket) } {
                Ok(count) => {
                    self.spans.clear();
                    self.arrivals.clear();
                    // One reading of both clocks for the batch: each datagram's stamp is
                    // taken back from it by its age on the kernel's clock.
                    let clocks =
                        mmsg::Batch::realtime_now_ns().map(|real| (real, super::super::now_us()));
                    self.read_us = clocks.map_or(0, |(_, local)| local);
                    let mut stamped = 0;
                    for i in 0..count {
                        let (segment, stamp) = batch.gro_and_stamp(i);
                        #[cfg(target_os = "linux")]
                        if i == 0 {
                            let lone = count == 1 && segment.is_none();
                            batch.observe(lone, stamp, clocks.map(|(real, _)| real));
                        }
                        let total = batch.length(i);
                        let arrival = clocks
                            .zip(stamp)
                            .map(|((real, local), ns)| arrival_us(ns, real, local));
                        stamped += usize::from(arrival.is_some());
                        let before = self.spans.len();
                        push_segments(
                            &mut self.spans,
                            i * self.stride,
                            self.slot,
                            self.cut,
                            total,
                            segment,
                        );
                        self.arrivals
                            .resize(self.arrivals.len() + self.spans.len() - before, arrival);
                    }
                    if stamped == 0 && count > 0 {
                        batch.forget_stamps();
                    }
                    return Ok(self.spans.len());
                }
                Err(e) if mmsg::unsupported(&e) => {
                    self.batch = None;
                    self.fallback = Some(e);
                    if self.gro {
                        // One-datagram reads cannot split a coalesced read, so UDP_GRO goes off.
                        let _ = gro::set(socket, false);
                        self.gro = false;
                        self.gro_fd = None;
                        self.cut = self.slot;
                    }
                }
                Err(e) => match failure(e) {
                    Failure::Timeout => return Ok(0),
                    Failure::Retry => {}
                    Failure::Fatal(e) => return Err(e),
                },
            }
        }
        loop {
            match self.receive_one(socket).map_err(failure) {
                Ok(length) => {
                    #[cfg(any(target_os = "linux", target_os = "android"))]
                    {
                        self.spans.clear();
                        push_segments(&mut self.spans, 0, self.slot, self.cut, length, None);
                        self.arrivals.clear();
                        self.arrivals.resize(self.spans.len(), None);
                        return Ok(self.spans.len());
                    }
                    #[cfg(not(any(target_os = "linux", target_os = "android")))]
                    {
                        self.lengths[0] = length;
                        return Ok(1);
                    }
                }
                Err(Failure::Timeout) => return Ok(0),
                Err(Failure::Retry) => {}
                Err(Failure::Fatal(e)) => return Err(e),
            }
        }
    }

    /// One datagram into the first slot: its length on the wire.
    fn receive_one(&mut self, socket: &UdpSocket) -> io::Result<usize> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return mmsg::receive_one(socket, &mut self.buffer[..self.slot]);
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        socket.recv(&mut self.buffer[..self.slot])
    }

    /// Peeks the first datagram of the next queued read without consuming it, returning its
    /// bytes and sender address (`Ok(None)` when the socket has nothing queued). Uses the
    /// receiver's full-sized buffer (up to 64 KiB) so coalesced URO/GRO reads do not fail with
    /// `WSAEMSGSIZE` and splits out the first datagram when coalesced.
    pub fn peek_from(&mut self, socket: &UdpSocket) -> io::Result<Option<(&[u8], SocketAddr)>> {
        let cap = self.buffer.len().min(65536);
        loop {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let result = mmsg::peek_from(socket, &mut self.buffer[..cap]);
            #[cfg(windows)]
            let result = if let Some(coalesce) = self.coalesce.as_mut() {
                match coalesce.peek_from(socket, &mut self.buffer[..cap]) {
                    Err(e)
                        if matches!(
                            e.raw_os_error(),
                            Some(10022 | 10045)
                        ) =>
                    {
                        socket.peek_from(&mut self.buffer[..cap])
                    }
                    other => other,
                }
            } else {
                socket.peek_from(&mut self.buffer[..cap])
            };
            #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
            let result = socket.peek_from(&mut self.buffer[..cap]);
            match result.map_err(failure) {
                Ok((len, from)) => return Ok(Some((&self.buffer[..len.min(cap)], from))),
                Err(Failure::Timeout) => return Ok(None),
                Err(Failure::Retry) => {}
                Err(Failure::Fatal(e)) => return Err(e),
            }
        }
    }

    /// Consumes and drops one queued datagram (using a full-sized buffer so Windows never fails
    /// with `WSAEMSGSIZE` on coalesced reads).
    pub fn discard_one(&mut self, socket: &UdpSocket) {
        let cap = self.buffer.len().min(65536);
        let _ = socket.recv_from(&mut self.buffer[..cap]);
    }

    #[cfg(all(windows, test))]
    pub(super) fn set_pending(&mut self, pending: Segments) {
        self.pending = pending;
    }

    /// The next datagrams of a coalesced read: those the last receive left, or a new read's.
    /// None when the roam's new socket refused coalescing, which leaves the receive to the
    /// one-datagram path from now on.
    ///
    /// A read that its size (`UDP_COALESCED_INFO`) leaves with a datagram longer than the
    /// reader's maximum held several datagrams whose size the stack did not report: some
    /// network adapters' receive segment coalescing (RSC) loses it (quinn-rs/quinn#2041).
    /// Split by guesswork, a read could come apart wrongly, so it is passed on as before (the
    /// video receiver keeps its first datagram's worth), and coalescing goes off on the socket
    /// for the rest of the stream; the reads already queued are still read with their size.
    #[cfg(windows)]
    fn receive_coalesced(&mut self, socket: &UdpSocket) -> io::Result<Option<usize>> {
        let Some(coalesce) = self.coalesce.as_mut() else {
            return Ok(None);
        };
        match coalesce.follow(socket) {
            Ok(true) => self.pending = Segments::default(),
            Ok(false) => {}
            Err(e) => {
                self.pending = Segments::default();
                self.coalesce = None;
                self.fallback = Some(e);
                return Ok(None);
            }
        }
        if self.pending.left() == 0 {
            loop {
                match coalesce.receive(socket, &mut self.buffer).map_err(failure) {
                    Ok((total, segment)) => {
                        self.pending = Segments::new(total, segment);
                        if coalesce.on() && self.pending.segment() > self.max_datagram {
                            self.fallback = Some(unsized_read(
                                coalesce.turn_off(),
                                total,
                                segment,
                                self.max_datagram,
                            ));
                        }
                        break;
                    }
                    Err(Failure::Timeout) => return Ok(Some(0)),
                    Err(Failure::Retry) => {}
                    Err(Failure::Fatal(e)) => return Err(e),
                }
            }
        }
        let (base, count) = self.pending.take(&mut self.lengths);
        self.base = base;
        self.stride = self.pending.segment();
        Ok(Some(count))
    }

    fn range(&self, index: usize) -> std::ops::Range<usize> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return {
            let span = self.spans[index];
            span.start..span.start + span.kept
        };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let start = self.base + index * self.stride;
            start..start + self.lengths[index].min(self.stride)
        }
    }

    /// Datagram `index` of the last receive, cut to the slot.
    #[inline]
    pub fn datagram(&self, index: usize) -> &[u8] {
        &self.buffer[self.range(index)]
    }

    /// Exclusive access to exactly one kept datagram, never adjacent GRO/URO segments.
    #[inline]
    pub fn datagram_mut(&mut self, index: usize) -> &mut [u8] {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            self.rebind_slots = true;
        }
        let range = self.range(index);
        &mut self.buffer[range]
    }

    /// When datagram `index` of the last receive arrived, in microseconds on the clock of
    /// [`now_us`](super::super::now_us), as the kernel stamped it: Linux and Android with batches.
    /// None where the receive has no stamp (Windows, a kernel without it, one-datagram
    /// reads); the caller then stamps the batch.
    #[inline]
    pub fn arrival_us(&self, index: usize) -> Option<u64> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return self.arrivals.get(index).copied().flatten();
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = index;
            None
        }
    }

    /// Time spent waiting for the reader, using the same clock sample as the batch.
    #[inline]
    pub fn queued_us(&self, index: usize) -> Option<u64> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return self
            .arrival_us(index)
            .map(|at| self.read_us.saturating_sub(at));
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = index;
            None
        }
    }

    /// The length on the wire of datagram `index` of the last receive.
    #[inline]
    pub fn length(&self, index: usize) -> usize {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return self.spans[index].wire;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        self.lengths[index]
    }

    /// Whether receives take UDP_GRO coalesced reads: Linux and Android, with batches.
    #[inline]
    pub fn gro(&self) -> bool {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return self.gro;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        false
    }

    /// Why UDP_GRO was refused for the socket, once: receives then take one datagram per read
    /// as before.
    pub fn take_gro_refusal(&mut self) -> Option<io::Error> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return self.gro_refused.take();
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        None
    }
}

/// The datagrams of one coalesced read still to take: `left` datagrams of `segment` bytes back
/// to back from `next`, the last one of what remains up to `end` when the read did not divide
/// evenly.
#[cfg(any(windows, target_os = "linux", target_os = "android", test))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Segments {
    next: usize,
    end: usize,
    segment: usize,
    left: usize,
}

#[cfg(any(windows, target_os = "linux", target_os = "android", test))]
impl Segments {
    /// A read of `total` bytes from the start of the buffer, with the datagram size its
    /// `UDP_COALESCED_INFO` gave (None without one). Without one, or with a size that does not
    /// split the read (0, or the whole read or more), the read is one datagram: what Windows
    /// hands over when it did not coalesce.
    pub(super) fn new(total: usize, segment: Option<usize>) -> Self {
        let (segment, left) = match segment {
            Some(segment) if segment > 0 && segment < total => (segment, total.div_ceil(segment)),
            _ => (total, 1),
        };
        Self {
            next: 0,
            end: total,
            segment,
            left,
        }
    }

    pub(super) fn left(&self) -> usize {
        self.left
    }

    // Windows' coalesced reads and the tests use it; Linux reads the GRO size per datagram.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn segment(&self) -> usize {
        self.segment
    }

    /// Takes up to `lengths.len()` datagrams, writing their lengths: where the first starts,
    /// and how many.
    pub(super) fn take(&mut self, lengths: &mut [usize]) -> (usize, usize) {
        let base = self.next;
        let count = self.left.min(lengths.len());
        for length in &mut lengths[..count] {
            *length = self.segment.min(self.end - self.next);
            self.next += *length;
        }
        self.left -= count;
        (base, count)
    }
}

/// Walk native `cmsghdr` or `WSACMSGHDR` records in order, stopping at a malformed
/// length. As before, only records with at least one full integer carry useful data.
#[cfg(any(windows, target_os = "linux", target_os = "android", test))]
fn control_messages(control: &[u8]) -> impl Iterator<Item = (i32, i32, &[u8])> {
    const WORD: usize = std::mem::size_of::<usize>();
    const HEADER: usize = WORD + 8;
    const DATA: usize = HEADER.next_multiple_of(WORD);
    let mut at = 0;
    std::iter::from_fn(move || {
        while at + HEADER <= control.len() {
            let start = at;
            let length = usize::from_ne_bytes(control[start..start + WORD].try_into().unwrap());
            if length < HEADER || length > control.len() - start {
                return None;
            }
            at += length.next_multiple_of(WORD);
            if length >= DATA + 4 {
                let int = |i| i32::from_ne_bytes(control[i..i + 4].try_into().unwrap());
                return Some((
                    int(start + WORD),
                    int(start + WORD + 4),
                    &control[start + DATA..start + length],
                ));
            }
        }
        None
    })
}

#[cfg(any(windows, target_os = "linux", target_os = "android", test))]
fn segment_size(data: &[u8]) -> usize {
    u32::from_ne_bytes(data[..4].try_into().unwrap()) as usize
}

/// The first integer of the requested control message.
#[cfg(any(windows, test))]
pub(super) fn cmsg_int(control: &[u8], level: i32, kind: i32) -> Option<usize> {
    control_messages(control)
        .find(|&(l, k, _)| (l, k) == (level, kind))
        .map(|(_, _, data)| segment_size(data))
}

/// `SOL_SOCKET` and `SO_TIMESTAMPNS` (which also names its control message, `SCM_TIMESTAMPNS`),
/// as Linux and Android define them on every architecture Nightjar builds for.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) const SOL_SOCKET: i32 = 1;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) const SO_TIMESTAMPNS: i32 = 35;

/// Read each type's first record in one pass, independent of ancillary order.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn gro_and_stamp(control: &[u8]) -> (Option<usize>, Option<u64>) {
    let (mut segment, mut stamp) = (None, None);
    for (level, kind, data) in control_messages(control) {
        match (level, kind) {
            (gro::SOL_UDP, gro::UDP_GRO) if segment.is_none() => segment = Some(segment_size(data)),
            (SOL_SOCKET, SO_TIMESTAMPNS) if stamp.is_none() => stamp = Some(data),
            _ => {}
        }
        if segment.is_some() && stamp.is_some() {
            break;
        }
    }
    (segment, stamp.and_then(timestamp_ns))
}

/// The kernel's receive time of a datagram, in nanoseconds on `CLOCK_REALTIME`, from its
/// `SCM_TIMESTAMPNS` control message (a `timespec`). None without one, or before the epoch.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn timestamp_ns(data: &[u8]) -> Option<u64> {
    const SEC: usize = std::mem::size_of::<std::os::raw::c_long>();
    // `timespec`: seconds, then nanoseconds, each the architecture's own word.
    let word = |at: usize| -> Option<i64> {
        let bytes = data.get(at..at + SEC)?;
        Some(if SEC == 8 {
            i64::from_ne_bytes(bytes.try_into().unwrap())
        } else {
            i64::from(i32::from_ne_bytes(bytes.try_into().unwrap()))
        })
    };
    let (sec, nsec) = (word(0)?, word(SEC)?);
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        return None;
    }
    (sec as u64)
        .checked_mul(1_000_000_000)?
        .checked_add(nsec as u64)
}

/// The arrival of a datagram on the clock of [`super::super::now_us`]: its kernel stamp
/// (`stamp_ns`, `CLOCK_REALTIME`) taken back from `local_now_us` by how long ago it was
/// against `realtime_now_ns`, both read together once for the batch. A stamp that reads later
/// than that moment (the wall clock stepped back) counts as now; one before the clock's origin
/// as 0.
#[cfg(any(target_os = "linux", target_os = "android", test))]
pub(super) fn arrival_us(stamp_ns: u64, realtime_now_ns: u64, local_now_us: u64) -> u64 {
    let age_us = realtime_now_ns.saturating_sub(stamp_ns) / 1000;
    local_now_us.saturating_sub(age_us)
}

/// The datagram size of a coalesced read: the `UDP_COALESCED_INFO` message among the `WSARecvMsg`
/// control messages in `control` (see [`cmsg_int`]).
#[cfg(any(windows, test))]
pub(super) fn coalesced_segment(control: &[u8]) -> Option<usize> {
    const IPPROTO_UDP: i32 = 17;
    const UDP_COALESCED_INFO: i32 = 3;
    cmsg_int(control, IPPROTO_UDP, UDP_COALESCED_INFO)
}

/// One datagram of a Linux or Android receive: where it starts in the buffer, its length on the
/// wire, and the bytes of it kept there.
#[cfg(any(target_os = "linux", target_os = "android", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) start: usize,
    pub(super) wire: usize,
    pub(super) kept: usize,
}

/// Appends the datagrams of one received message to `spans`. The message starts at `slot_start`
/// in a slot of `slot` bytes, is `total` bytes on the wire, and UDP_GRO coalesced it into
/// `segment`-byte datagrams (the last may be shorter) when that is Some; otherwise it is one
/// datagram. Each keeps up to `cut` bytes, and no bytes past the slot.
#[cfg(any(target_os = "linux", target_os = "android", test))]
pub(super) fn push_segments(
    spans: &mut Vec<Span>,
    slot_start: usize,
    slot: usize,
    cut: usize,
    total: usize,
    segment: Option<usize>,
) {
    let mut segments = Segments::new(total, segment);
    // Ordinary reads need no scratch lengths or segment walk, even when truncated.
    if segments.left() == 1 {
        spans.push(Span {
            start: slot_start,
            wire: total,
            kept: total.min(cut).min(slot),
        });
        return;
    }
    let slot_end = slot_start + slot;
    let mut lengths = [0; 64];
    while segments.left() > 0 {
        let (base, count) = segments.take(&mut lengths);
        let mut start = slot_start + base;
        for &wire in &lengths[..count] {
            let clamped = start.min(slot_end);
            let kept = wire.min(cut).min(slot_end.saturating_sub(clamped));
            spans.push(Span {
                start: clamped,
                wire,
                kept,
            });
            start = start.saturating_add(wire);
        }
    }
}

/// Why receive coalescing went off for the stream: a read of `total` bytes whose size
/// (`segment`, from `UDP_COALESCED_INFO`) left a datagram longer than `max_datagram`, and
/// whether turning it off worked (`turned_off`).
#[cfg(any(windows, test))]
pub(super) fn unsized_read(
    turned_off: io::Result<()>,
    total: usize,
    segment: Option<usize>,
    max_datagram: usize,
) -> io::Error {
    let size = match segment {
        Some(segment) => format!("a datagram size of {segment}"),
        None => "no datagram size".to_owned(),
    };
    let read = format!(
        "a {total}-byte read of datagrams of at most {max_datagram} bytes came with {size}: \
         this network adapter loses the size of coalesced reads"
    );
    match turned_off {
        Ok(()) => io::Error::other(format!("receive coalescing is off for this stream, {read}")),
        Err(e) => io::Error::new(
            e.kind(),
            format!("turning receive coalescing off failed ({e}), {read}"),
        ),
    }
}
