//! Internal to the sibling Nightjar crates.
//! Bounded decode-unit queue, early-chunk staging in contiguous batches, backlog skipping rule
//! and lock-free frame return queue for the video pipeline.
//!
//! Ported from moonlight-common-c's `VideoDepacketizer.c` queue handling (GPL-3.0, Cameron
//! Gutman and contributors).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

use super::lock;
use crate::video::Frame;

/// `decodeUnitQueue`'s bound, the most frames [`FrameQueue`] holds and its default.
pub const DECODE_UNIT_QUEUE_BOUND: usize = 15;

/// Extra time allowed for an overfull initial reference chain.
pub const OPENING_CATCH_UP: std::time::Duration = std::time::Duration::from_millis(450);

/// The decode-unit queue's bound for [`SessionConfig::decode_queue_bound`]: 0 (unset) and
/// anything above [`DECODE_UNIT_QUEUE_BOUND`] keep that bound, which the frame pool is sized for.
///
/// [`SessionConfig::decode_queue_bound`]: super::super::SessionConfig::decode_queue_bound
pub fn decode_queue_bound(setting: usize) -> usize {
    if setting == 0 {
        DECODE_UNIT_QUEUE_BOUND
    } else {
        setting.min(DECODE_UNIT_QUEUE_BOUND)
    }
}

/// Early chunks queued at most: a frame is at most 4092 packets, so this holds a few frames
/// when the decoder falls behind. A chunk over the bound is dropped, which the decoder finds
/// from the frame (see [`super::super::VideoDecoder::chunk`]).
pub const CHUNK_QUEUE_BOUND: usize = 16384;

/// Chunk batches the decoder thread collects before it hands them back to the queue.
pub const RETURN_BATCH: usize = 32;

/// Early-chunk batches one [`FrameQueue::wait_batch`] takes under one lock. Every batch is one
/// receive call's chunks (a frame's completing datagram ends it), so this is many datagrams'
/// worth of chunks handed to the decoder per lock section.
pub const POP_BATCH: usize = RETURN_BATCH;

/// Chunk batches the decoder thread's returned list holds at once: a wait can leave it one shy
/// of [`RETURN_BATCH`], and the next wait adds a full [`POP_BATCH`] run before the queue gets
/// them back, so reserving this high-water mark keeps returning them from reallocating.
pub const RETURNED_CAPACITY: usize = RETURN_BATCH + POP_BATCH - 1;

/// Spare (empty) chunk batches a [`StagedChunks`] keeps from the queue's for the next receive
/// call: the frames a full decode queue can hold, plus the one being filled, so a call never
/// waits on the queue for a buffer.
const STAGED_SPARES: usize = DECODE_UNIT_QUEUE_BOUND + 2;

/// Upper bound on empty chunk batches retained in [`QueueState::spare`] for reuse.
pub const MAX_SPARE_BATCHES: usize = STAGED_SPARES * 2;

/// One early chunk in a [`ChunkBatch`]: where its payload sits in the batch's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChunkEntry {
    /// The first packet of a records frame.
    first: bool,
    flags: u32,
    /// Where the chunk's `[len_le][flags_le][payload]` framing starts in the batch.
    offset: usize,
    /// Payload length.
    len: usize,
}

/// One early chunk of a records frame, as [`super::super::VideoDecoder::chunks`] hands it over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoChunk<'a> {
    /// The first packet of a records frame.
    pub first: bool,
    pub flags: u32,
    /// The packet's payload.
    pub data: &'a [u8],
    /// The same packet in the records envelope's own layout: its payload length and its flags in
    /// little endian ahead of the payload (`[len_le: u32][flags_le: u32][payload]`), which the
    /// Android bridge hands to native code as it stands.
    pub framed: &'a [u8],
}

/// A run of early chunks in one reusable buffer: per chunk its payload length and flags in
/// little endian ahead of the payload, so [`Self::framed_bytes`] is exactly the layout
/// `nativeSubmitChunksRaw` reads, and the entries say which chunk is a frame's first and where
/// each chunk starts. A batch never spans a complete frame: the receiver hands a frame's chunks
/// over when it completes, before the frame itself is queued, so only the first chunk of a batch
/// can start a frame (and none does when a receive call begins mid-frame).
#[derive(Default)]
pub struct ChunkBatch {
    bytes: Vec<u8>,
    entries: Vec<ChunkEntry>,
}

impl ChunkBatch {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The batch's bytes as the records envelope lays a run of records out, with no header and
    /// no gap between chunks. A run that starts a frame (its first chunk's [`VideoChunk::first`])
    /// in the records envelope's own layout is exactly what Android's `nativeSubmitChunksRaw`
    /// reads.
    pub fn framed_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The records-envelope bytes of the chunks `range` (start inclusive, end exclusive) as one
    /// checked slice of the batch's single backing buffer. Returns `None` when `range` is not a
    /// valid chunk range of this batch; an empty range yields an empty slice.
    pub fn framed_range(&self, range: std::ops::Range<usize>) -> Option<&[u8]> {
        if range.start > range.end || range.end > self.entries.len() {
            return None;
        }
        if range.start == range.end {
            return Some(&[]);
        }
        let first = self.entries[range.start];
        let last = self.entries[range.end - 1];
        let start = first.offset;
        let end = last.offset.checked_add(8)?.checked_add(last.len)?;
        self.bytes.get(start..end)
    }

    /// The `index`-th chunk.
    pub fn get(&self, index: usize) -> Option<VideoChunk<'_>> {
        self.entries.get(index).map(|entry| self.chunk_at(entry))
    }

    /// The batch's chunks in arrival order.
    pub fn chunks(&self) -> impl Iterator<Item = VideoChunk<'_>> {
        self.entries.iter().map(|entry| self.chunk_at(entry))
    }

    fn chunk_at(&self, entry: &ChunkEntry) -> VideoChunk<'_> {
        let framed = &self.bytes[entry.offset..entry.offset + 8 + entry.len];
        VideoChunk {
            first: entry.first,
            flags: entry.flags,
            data: &framed[8..],
            framed,
        }
    }

    /// Appends a chunk; the chunks already in the batch keep their place.
    pub fn push(&mut self, first: bool, flags: u32, payload: &[u8]) {
        let offset = self.bytes.len();
        self.bytes
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.bytes.extend_from_slice(&flags.to_le_bytes());
        self.bytes.extend_from_slice(payload);
        self.entries.push(ChunkEntry {
            first,
            flags,
            offset,
            len: payload.len(),
        });
    }

    /// Empties the batch, keeping its buffers.
    fn reset(&mut self) {
        self.bytes.clear();
        self.entries.clear();
    }

    /// Keeps the first `keep` chunks, dropping the rest with their bytes.
    fn truncate(&mut self, keep: usize) {
        if keep >= self.entries.len() {
            return;
        }
        self.entries.truncate(keep);
        match self.entries.last() {
            Some(last) => self.bytes.truncate(last.offset + 8 + last.len),
            None => self.bytes.clear(),
        }
    }

    /// Fills `out` with the descriptors starting at `start`, returning how many it wrote.
    pub fn fill_slices<'a>(&'a self, start: usize, out: &mut [VideoChunk<'a>]) -> usize {
        let mut count = 0;
        for (slot, chunk) in out.iter_mut().zip(self.chunks().skip(start)) {
            *slot = chunk;
            count += 1;
        }
        count
    }

    /// Whether the batch still carries a buffer: a batch handed to the queue leaves an empty one
    /// behind for the next chunks.
    fn holds_buffer(&self) -> bool {
        self.bytes.capacity() > 0
    }

    /// The batch's buffer capacity, for the buffer-reuse tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn buffer_capacity(&self) -> usize {
        self.bytes.capacity()
    }

    /// A batch whose buffer is already `capacity` bytes, for the buffer-reuse tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_buffer(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
            entries: Vec::new(),
        }
    }
}

/// What the decoder thread takes from the queue, in the order the receiver produced it.
pub enum Item {
    Frame(Frame),
    /// Consecutive early chunks of one receive call, in arrival order.
    Chunks(ChunkBatch),
}

/// What [`FrameQueue::wait_batch`] came back with.
pub enum Waited {
    /// The next complete frame and the number of frames still queued behind it.
    Frame(Frame, usize),
    /// Consecutive early-chunk batches, in arrival order, appended to the caller's list, the
    /// number of frames still queued behind them, and the cancellation generation when they
    /// were drained: a later flush or shutdown invalidates the rest of the run.
    Chunks {
        behind: usize,
        cancel_generation: u64,
    },
    /// Nothing came by the deadline.
    TimedOut,
    Shutdown,
}

#[derive(Default)]
pub struct QueueState {
    pub items: VecDeque<Item>,
    /// Frames among `items`, which the bound counts.
    pub frames: usize,
    pub chunks: usize,
    /// Empty chunk batches handed back by the decoder thread.
    pub spare: Vec<ChunkBatch>,
    shutdown: bool,
    /// Until the decoder starts draining: hold whole compressed pictures, not
    /// individual datagrams. Never reserve this memory on a clean start.
    opening: Option<usize>,
    /// Once the decoder is live, an opening backlog gets only a short
    /// catch-up period. A decoder just below real time must not retain it.
    drain_by: Option<Instant>,
}

impl QueueState {
    /// Keeps the batches the decoder is done with for the next chunks, up to [`MAX_SPARE_BATCHES`].
    fn take_spares(&mut self, returned: &mut Vec<ChunkBatch>) {
        let room = MAX_SPARE_BATCHES.saturating_sub(self.spare.len());
        returned.truncate(room);
        for mut batch in returned.drain(..) {
            batch.reset();
            self.spare.push(batch);
        }
    }

    /// The last queued chunk, for the tests that check the bound and the order.
    #[cfg(any(test, feature = "test-support"))]
    pub fn last_chunk(&self) -> Option<VideoChunk<'_>> {
        match self.items.back() {
            Some(Item::Chunks(batch)) => batch.get(batch.len().saturating_sub(1)),
            _ => None,
        }
    }
}

/// The early chunks of one receive call on their way to the [`FrameQueue`]. They reach it
/// together, under one lock and with at most one wakeup of the decoder thread: with the frame
/// they end ([`FrameQueue::offer_behind`]), or at the end of the call
/// ([`FrameQueue::offer_staged`]). Queued one at a time, nearly every chunk of a decoder that
/// keeps up found it asleep on an empty queue and woke it, about 125,000 times a second at 4K
/// PyroWave. Only the receive thread stages chunks; the queue applies each chunk's bound when
/// the chunks arrive there, in their order, as [`FrameQueue::offer_chunk`] does.
///
/// The staged chunks share one buffer in the records envelope's own layout, so handing them on
/// copies nothing and a decoder that takes them in batches reads the bytes where they were
/// staged.
#[derive(Default)]
pub struct StagedChunks {
    /// The batch being filled by this receive call.
    pub batch: ChunkBatch,
    /// Empty batches taken from the queue's spares for the next chunks.
    pub spare: Vec<ChunkBatch>,
    /// The queue's flush count when the chunks were last checked against it: a flush drops the
    /// chunks staged before it, as it drops the queued ones.
    flushes: u64,
}

impl StagedChunks {
    /// Stages a chunk behind the ones staged so far, after dropping those a flush has dropped
    /// since. The flush count is read without the queue's lock: the receive thread stages under
    /// the receiver's lock, which every flush also runs under, so it has seen every flush before
    /// this one.
    #[inline]
    pub fn stage(&mut self, queue: &FrameQueue, first: bool, flags: u32, payload: &[u8]) {
        let flushes = queue.flushes.load(Ordering::Relaxed);
        if flushes != self.flushes {
            self.discard();
            self.flushes = flushes;
        }
        self.batch.push(first, flags, payload);
    }

    /// Drops the staged chunks, keeping their buffer for the next ones.
    fn discard(&mut self) {
        self.batch.reset();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn is_empty(&self) -> bool {
        self.batch.is_empty()
    }
}

/// The bounded decode-unit queue between the receive and decoder threads.
pub struct FrameQueue {
    pub state: Mutex<QueueState>,
    ready: Condvar,
    /// Mirror of `state.frames`, updated under `state` so [`Self::len`] is lock-free.
    len: AtomicUsize,
    /// Flushes so far, which [`StagedChunks`] reads without the lock. Changed under the lock.
    flushes: AtomicU64,
    /// Incremented under the lock on every flush and shutdown so the decoder thread can stop
    /// dispatching a drained chunk run that a flush or shutdown has overtaken.
    cancel_generation: AtomicU64,
    /// Frames queued at most: a frame over it is refused, and the receiver flushes the queue
    /// and asks for a key frame.
    bound: usize,
    /// Wakeups of the decoder thread.
    #[cfg(any(test, feature = "test-support"))]
    pub wakes: AtomicU64,
}

impl Default for FrameQueue {
    fn default() -> Self {
        Self::with_bound(DECODE_UNIT_QUEUE_BOUND)
    }
}

/// Leave room for the largest legal IDR (4092 x 8192, or PyroWave's
/// 32 MiB), even with a one-frame playback queue. Bound small frames too.
pub fn opening_size(frames: usize, bytes: usize, next: usize) -> Option<usize> {
    bytes
        .checked_add(next)
        .filter(|total| frames < 256 && *total <= 64 * 1024 * 1024)
}

impl FrameQueue {
    /// A queue of at most [`decode_queue_bound`]`(bound)` frames.
    pub fn with_bound(bound: usize) -> Self {
        Self {
            state: Mutex::default(),
            ready: Condvar::new(),
            len: AtomicUsize::new(0),
            flushes: AtomicU64::new(0),
            cancel_generation: AtomicU64::new(0),
            bound: decode_queue_bound(bound),
            #[cfg(any(test, feature = "test-support"))]
            wakes: AtomicU64::new(0),
        }
    }

    pub fn opening(&self) {
        lock(&self.state).opening = Some(0);
    }

    pub fn started(&self) {
        self.started_at(Instant::now());
    }

    pub fn started_at(&self, now: Instant) {
        let mut state = lock(&self.state);
        if state.frames < self.bound {
            state.opening = None;
        } else {
            state.drain_by = Some(now + OPENING_CATCH_UP);
        }
    }

    /// The next complete key frame can replace the queued reference chain
    /// without losing the first picture or asking the host for another IDR.
    pub fn catching_up(&self) -> bool {
        let state = lock(&self.state);
        state.opening.is_some() && state.drain_by.is_some() && state.frames >= self.bound
    }

    fn accepts(&self, state: &mut QueueState, frame: &Frame) -> bool {
        if state.shutdown {
            return false;
        }
        let Some(bytes) = &mut state.opening else {
            return state.frames < self.bound;
        };
        if state
            .drain_by
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            // Resume the normal overflow and recovery policy on this packet.
            state.opening = None;
            return state.frames < self.bound;
        }
        let Some(total) = opening_size(state.frames, *bytes, frame.data().len()) else {
            return false;
        };
        *bytes = total;
        true
    }

    /// The most frames the queue holds during playback.
    pub fn bound(&self) -> usize {
        self.bound
    }

    fn wake(&self) {
        #[cfg(any(test, feature = "test-support"))]
        self.wakes.fetch_add(1, Ordering::Relaxed);
        self.ready.notify_one();
    }

    /// Queues a frame, or hands it back when the queue holds its [`bound`](Self::bound).
    pub fn offer(&self, frame: Frame) -> Result<(), Frame> {
        let mut state = lock(&self.state);
        if !self.accepts(&mut state, &frame) {
            return Err(frame);
        }
        // The decoder thread only sleeps on an empty queue.
        let empty = state.items.is_empty();
        state.items.push_back(Item::Frame(frame));
        state.frames += 1;
        self.len.store(state.frames, Ordering::Relaxed);
        let wake = empty && !state.items.is_empty();
        drop(state);
        if wake {
            self.wake();
        }
        Ok(())
    }

    /// [`offer`](Self::offer) behind the staged chunks, which are queued first as
    /// [`offer_staged`](Self::offer_staged) queues them, under the same lock and with one
    /// wakeup: the chunks dropped over [`CHUNK_QUEUE_BOUND`], and the frame's outcome.
    pub fn offer_behind(
        &self,
        staged: &mut StagedChunks,
        frame: Frame,
    ) -> (usize, Result<(), Frame>) {
        let mut state = lock(&self.state);
        let empty = state.items.is_empty();
        let dropped = self.take_staged(&mut state, staged);
        let result = if !self.accepts(&mut state, &frame) {
            Err(frame)
        } else {
            state.items.push_back(Item::Frame(frame));
            state.frames += 1;
            self.len.store(state.frames, Ordering::Relaxed);
            Ok(())
        };
        // The decoder thread only sleeps on an empty queue.
        let wake = empty && !state.items.is_empty();
        drop(state);
        if wake {
            self.wake();
        }
        (dropped, result)
    }

    /// Queues the staged chunks behind everything queued so far, in their order, under one
    /// lock, waking the decoder thread at most once. Each is queued or dropped as
    /// [`offer_chunk`](Self::offer_chunk) would have: returns how many went over
    /// [`CHUNK_QUEUE_BOUND`], which the caller counts.
    pub fn offer_staged(&self, staged: &mut StagedChunks) -> usize {
        if staged.batch.is_empty() {
            return 0;
        }
        let mut state = lock(&self.state);
        // The decoder thread only sleeps on an empty queue.
        let empty = state.items.is_empty();
        let dropped = self.take_staged(&mut state, staged);
        let wake = empty && !state.items.is_empty();
        drop(state);
        if wake {
            self.wake();
        }
        dropped
    }

    /// Moves the staged batch into the queue under its lock (see
    /// [`offer_staged`](Self::offer_staged)), and refills the stage's spare batches from the
    /// queue's. The chunks staged before a flush that has run since are dropped with it,
    /// uncounted as a flush's are.
    fn take_staged(&self, state: &mut QueueState, staged: &mut StagedChunks) -> usize {
        let flushes = self.flushes.load(Ordering::Relaxed);
        if flushes != staged.flushes {
            staged.discard();
            staged.flushes = flushes;
        }
        let mut dropped = 0;
        let StagedChunks { batch, spare, .. } = staged;
        if !batch.is_empty() {
            let room = CHUNK_QUEUE_BOUND.saturating_sub(state.chunks);
            let keep = if state.shutdown {
                0
            } else {
                batch.len().min(room)
            };
            if keep == 0 {
                if !state.shutdown {
                    dropped += batch.len();
                }
                batch.reset();
            } else {
                dropped += batch.len() - keep;
                batch.truncate(keep);
                state.chunks += keep;
                state.items.push_back(Item::Chunks(std::mem::take(batch)));
            }
        }
        // An empty batch for the next chunks, and the spares the queue can give.
        let refill = STAGED_SPARES
            .saturating_sub(spare.len())
            .min(state.spare.len());
        let from = state.spare.len() - refill;
        spare.extend(state.spare.drain(from..));
        if !batch.holds_buffer()
            && let Some(mut fresh) = spare.pop()
        {
            fresh.reset();
            *batch = fresh;
        }
        dropped
    }

    /// Queues an early chunk behind everything queued so far. Returns false when it was
    /// dropped over [`CHUNK_QUEUE_BOUND`], which the caller counts.
    pub fn offer_chunk(&self, first: bool, flags: u32, payload: &[u8]) -> bool {
        let mut state = lock(&self.state);
        if state.shutdown {
            return true;
        }
        if state.chunks >= CHUNK_QUEUE_BOUND {
            return false;
        }
        let mut batch = match state.spare.pop() {
            Some(mut batch) => {
                batch.reset();
                batch
            }
            None => ChunkBatch::default(),
        };
        batch.push(first, flags, payload);
        // The decoder thread only sleeps on an empty queue.
        let wake = state.items.is_empty();
        state.items.push_back(Item::Chunks(batch));
        state.chunks += 1;
        drop(state);
        if wake {
            self.wake();
        }
        true
    }

    /// Drops every queued frame and chunk, returning the frames. The queue keeps its
    /// capacity, and the chunk buffers go back to the spares.
    #[cfg(any(test, feature = "test-support"))]
    pub fn flush(&self) -> Vec<Frame> {
        self.flush_staged(None)
    }

    /// [`flush`](Self::flush) that drops the chunks `staged` holds too: the flush comes after
    /// them in the receiver's order.
    #[cfg(any(test, feature = "test-support"))]
    pub fn flush_staged(&self, staged: Option<&mut StagedChunks>) -> Vec<Frame> {
        let mut frames = Vec::new();
        self.flush_staged_into(staged, |frame| frames.push(frame));
        frames
    }

    /// Drops every queued frame and chunk (plus any chunks `staged` holds), handing each flushed
    /// frame to `on_frame` and returning how many frames were flushed, without allocating a `Vec`.
    pub fn flush_staged_into(
        &self,
        staged: Option<&mut StagedChunks>,
        mut on_frame: impl FnMut(Frame),
    ) -> usize {
        let mut state = lock(&self.state);
        let flushes = self.flushes.fetch_add(1, Ordering::Relaxed) + 1;
        self.cancel_generation.fetch_add(1, Ordering::Release);
        if let Some(staged) = staged {
            staged.discard();
            staged.flushes = flushes;
        }
        state.frames = 0;
        if state.drain_by.is_some() {
            state.opening = None;
        } else if let Some(bytes) = &mut state.opening {
            *bytes = 0;
        }
        self.len.store(0, Ordering::Relaxed);
        state.chunks = 0;
        let QueueState { items, spare, .. } = &mut *state;
        let mut count = 0;
        for item in items.drain(..) {
            match item {
                Item::Frame(frame) => {
                    count += 1;
                    on_frame(frame);
                }
                Item::Chunks(mut batch) => {
                    if spare.len() < MAX_SPARE_BATCHES {
                        batch.reset();
                        spare.push(batch);
                    }
                }
            }
        }
        count
    }

    /// [`wait_batch`](Self::wait_batch) with a run of one chunk batch: one item at a time, for
    /// the tests that compare single pops with a batched drain.
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_one(
        &self,
        returned: &mut Vec<ChunkBatch>,
        drained: &mut Vec<ChunkBatch>,
    ) -> Waited {
        self.wait_batch(returned, drained, 1, None)
    }

    /// The next item, waiting for it until `deadline`: one frame, or the consecutive runs of
    /// early chunks behind each other, at most `max` batches in all, moved into `drained` under
    /// this one lock. A frame ends a run, so its `behind` count and its release timing stay
    /// exact, and the queue is never waited on to fill a run.
    ///
    /// The chunk buffers in `returned` go back to the spares under the lock this takes anyway:
    /// once [`RETURN_BATCH`] have gathered, before sleeping on an empty queue, and with every
    /// frame, which the decoder may take a while over while the receiver needs buffers for the
    /// next frame's chunks.
    pub fn wait_batch(
        &self,
        returned: &mut Vec<ChunkBatch>,
        drained: &mut Vec<ChunkBatch>,
        max: usize,
        deadline: Option<Instant>,
    ) -> Waited {
        debug_assert!(max > 0);
        let mut state = lock(&self.state);
        loop {
            if state.shutdown {
                state.take_spares(returned);
                return Waited::Shutdown;
            }
            if returned.len() >= RETURN_BATCH {
                state.take_spares(returned);
            }
            if let Some(item) = state.items.pop_front() {
                match item {
                    Item::Frame(frame) => {
                        state.frames -= 1;
                        if state.frames < self.bound {
                            state.opening = None;
                        } else if let Some(bytes) = &mut state.opening {
                            *bytes = bytes.saturating_sub(frame.data().len());
                        }
                        self.len.store(state.frames, Ordering::Relaxed);
                        state.take_spares(returned);
                        return Waited::Frame(frame, state.frames);
                    }
                    Item::Chunks(batch) => {
                        state.chunks -= batch.len();
                        drained.clear();
                        drained.push(batch);
                        let behind = self.take_chunks(&mut state, drained, max);
                        let cancel_generation = self.cancel_generation.load(Ordering::Acquire);
                        return Waited::Chunks {
                            behind,
                            cancel_generation,
                        };
                    }
                }
            }
            state.take_spares(returned);
            state = match deadline {
                None => self.ready.wait(state).unwrap_or_else(|p| p.into_inner()),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Waited::TimedOut;
                    }
                    self.ready
                        .wait_timeout(state, left)
                        .unwrap_or_else(|p| p.into_inner())
                        .0
                }
            };
        }
    }

    /// Moves the consecutive early-chunk batches at the front of `state` into `out`, up to `max`
    /// in all, and returns the number of frames queued behind them. A frame at the front stays
    /// queued.
    fn take_chunks(&self, state: &mut QueueState, out: &mut Vec<ChunkBatch>, max: usize) -> usize {
        while out.len() < max {
            if !matches!(state.items.front(), Some(Item::Chunks(_))) {
                break;
            }
            let Some(Item::Chunks(batch)) = state.items.pop_front() else {
                break;
            };
            state.chunks -= batch.len();
            out.push(batch);
        }
        state.frames
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.len.load(Ordering::Relaxed)
    }

    /// Cancellation generation, incremented on every flush and shutdown. The decoder thread
    /// compares it against the one [`wait_batch`](Self::wait_batch) returned before each batch
    /// callback so a flush or shutdown stops a drained run instead of finishing it.
    pub fn cancel_generation(&self) -> u64 {
        self.cancel_generation.load(Ordering::Acquire)
    }

    pub fn shutdown(&self) {
        let mut state = lock(&self.state);
        state.shutdown = true;
        self.cancel_generation.fetch_add(1, Ordering::Release);
        drop(state);
        self.ready.notify_all();
    }
}

/// Newer frames queued behind the one the decoder thread just took at which an intra-only
/// decoder is behind for certain. One newer frame can be a pair the network delivered together,
/// which a decoder that keeps up works off within a frame; two mean every frame after it would
/// be shown at least two frame intervals late, and with a decoder slower than the stream the
/// queue would only grow until it overflows.
pub const SKIP_BACKLOG: usize = 2;
/// For this long after a skip a single newer frame is enough for the next one. A decoder a
/// little slower than the stream then drops one frame at a time as each falls due, instead of
/// two in a row each time the backlog reaches [`SKIP_BACKLOG`] again.
pub const SKIP_HOLD_US: u64 = 1_000_000;

/// Which frames of a decoder whose frames decode on their own ([`super::super::VideoDecoder::intra_only`])
/// give way to a newer one already queued, so that the decoder falling behind costs frames and
/// not latency. Without it every frame waits behind the ones before it, up to
/// [`DECODE_UNIT_QUEUE_BOUND`] decodes, until the queue overflows and is flushed. A decoder that
/// keeps up never has two newer frames queued, and nothing changes for it.
#[derive(Default)]
pub struct Backlog {
    /// When the last frame was skipped (session clock, us).
    skipped_us: Option<u64>,
}

impl Backlog {
    fn held(&self, now_us: u64) -> bool {
        self.skipped_us
            .is_some_and(|at| now_us.saturating_sub(at) < SKIP_HOLD_US)
    }

    /// Whether the frame just taken, with `behind` newer frames queued, is skipped.
    pub fn skips(&mut self, behind: usize, now_us: u64) -> bool {
        let skip = behind >= SKIP_BACKLOG || (behind >= 1 && self.held(now_us));
        if skip {
            self.skipped_us = Some(now_us);
        }
        skip
    }

    /// Whether a chunk taken with `behind` frames queued after it is of no use: the first of
    /// those frames is its own (or a later one, when its own was lost), and that one will be
    /// skipped when it is taken with the rest still behind it.
    pub fn skips_chunk(&self, behind: usize, now_us: u64) -> bool {
        behind > SKIP_BACKLOG || (behind >= 2 && self.held(now_us))
    }
}

/// Frames the decoder thread returns at most before the receive thread takes them back: every
/// frame the decode queue holds and the one being decoded, as the receiver's frame pool keeps.
const RETURNED_FRAMES: usize = DECODE_UNIT_QUEUE_BOUND + 1;

/// The frames the decoder thread is done with, on their way back to the receiver's pool. The
/// decoder hands each over under this list's own lock, so it never waits for the receiver's
/// lock (FEC recovery, frame assembly); the receive thread recycles them at the start of its
/// next lock section, before any frame of that section needs storage.
pub struct FrameReturns {
    /// Allocated once, at [`RETURNED_FRAMES`]; a frame past it is freed instead.
    pub frames: Mutex<Vec<Frame>>,
    /// Set after a frame is handed over, so a lock section with nothing to take skips the lock.
    pub pending: AtomicBool,
}

impl Default for FrameReturns {
    fn default() -> Self {
        Self {
            frames: Mutex::new(Vec::with_capacity(RETURNED_FRAMES)),
            pending: AtomicBool::new(false),
        }
    }

}

impl FrameReturns {
    /// Hands a frame back from the decoder thread.
    pub fn give(&self, frame: Frame) {
        let mut frames = lock(&self.frames);
        // Only frames in flight come back, so the list never reaches its bound in practice; a
        // frame past it would be freed by the full pool too.
        let spare = if frames.len() < RETURNED_FRAMES {
            frames.push(frame);
            None
        } else {
            Some(frame)
        };
        drop(frames);
        self.pending.store(true, Ordering::Release);
        drop(spare);
    }

    /// Recycles the returned frames into the receiver, under its lock.
    #[inline]
    pub fn take_into(&self, receiver: &mut impl super::DecoderFeedback) {
        if !self.pending.load(Ordering::Acquire) || !self.pending.swap(false, Ordering::Acquire) {
            return;
        }
        for frame in lock(&self.frames).drain(..) {
            receiver.recycle(frame);
        }
    }
}
