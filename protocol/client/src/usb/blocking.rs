//! Runs a device whose USB stack only has blocking calls (Android's `UsbDeviceConnection`,
//! libusb's synchronous API): one thread per endpoint, transfers in the order the driver
//! submitted them, as the endpoint itself takes them. A driver may send SET_INTERFACE and the
//! first isochronous transfers of the new setting without waiting for the answer in between, so
//! those transfers wait for it here ([`Lanes::waits`]).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rubylight_protocol::usbip as wire;

use super::server::{Completion, Direction, Reply, Transfer, UsbDevice};

/// Maximum concurrent in-flight isochronous transfers per endpoint lane.
const MAX_ISO_IN_FLIGHT: usize = 8;
/// Maximum shared worker threads servicing concurrent isochronous transfers.
const MAX_ISO_WORKERS: usize = 16;
/// How long `unlink` and `close` wait for a cancelled transfer's lane to let go
/// before abandoning it: slices are a second or less by contract, so this is
/// several slices of grace, not a freeze of the serve loop. Abandoning never
/// touches the lane's state or the device: the lane stays busy until its thread
/// actually exits, and `close` defers the device's own close until then.
#[cfg(not(test))]
const ABANDON_AFTER: Duration = Duration::from_secs(5);
#[cfg(test)]
const ABANDON_AFTER: Duration = Duration::from_millis(400);

/// A device that runs one transfer at a time per endpoint, blocking until it ends.
pub trait BlockingDevice: Send + Sync + 'static {
    /// See [`UsbDevice::describe`].
    fn describe(&self) -> wire::Device;
    /// See [`UsbDevice::class`].
    fn class(&self) -> u8 {
        self.describe().class
    }
    /// Runs `transfer` to its end. A transfer that waits for the device (an interrupt IN with
    /// nothing to report) waits in short slices, a second or less, and gives up with
    /// [`wire::ECONNRESET`] once `cancelled` is set. An implementation that ignores
    /// `cancelled` past its slices is not waited on forever: `unlink` and `close` give
    /// it a bounded grace, then abandon the lane thread (named in the log) and go on.
    /// An abandoned lane takes no new transfer until that thread actually exits, and
    /// `close` then defers this device's own [`close`](BlockingDevice::close) until the
    /// abandoned threads have ended, so the device is never closed under a transfer
    /// still inside it.
    fn transfer(&self, transfer: &Transfer, cancelled: &AtomicBool) -> Reply;
    /// The attachment ended; no transfer runs any more.
    fn close(&self) {}
}

struct Job {
    transfer: Transfer,
    done: Completion,
    cancelled: Arc<AtomicBool>,
    /// The SET_INTERFACE requests submitted before it, by [`Lanes::settings`]' count.
    after: u64,
}

#[derive(Default)]
struct IsoLane {
    next_ticket: u64,
    next_complete: u64,
    in_flight: usize,
    ready: HashMap<u64, (Completion, Reply)>,
    completing: bool,
}

/// A transfer a lane has started and not yet finished: its cancel flag, the lane it
/// runs on, and whether an unlink already gave up waiting for it. An abandoned
/// transfer's lane stays busy until the transfer's thread actually exits.
struct Running {
    cancelled: Arc<AtomicBool>,
    lane: (u8, Direction),
    abandoned: bool,
}

#[derive(Default)]
struct LaneQueue {
    jobs: VecDeque<Job>,
    /// Only this endpoint's dispatcher waits here. The ISO pool has its
    /// own wakeup because workers in that pool can run any endpoint.
    wake: Arc<Condvar>,
}

#[derive(Default)]
struct Lanes {
    queues: HashMap<(u8, Direction), LaneQueue>,
    #[cfg(test)]
    on_iso_drain: Option<std::sync::mpsc::Sender<()>>,
    iso: HashMap<(u8, Direction), IsoLane>,
    iso_queue: VecDeque<((u8, Direction), u64, Job)>,
    iso_idle: usize,
    iso_threads: Vec<std::thread::JoinHandle<()>>,
    /// Each transfer a lane runs now, by seqnum.
    running: HashMap<u32, Running>,
    /// Lanes with an abandoned transfer still inside the device, by count: a lane
    /// dispatcher takes no new transfer for such a lane until the count reaches zero.
    abandoned: HashMap<(u8, Direction), usize>,
    /// SET_INTERFACE requests submitted so far, and those not finished: number and seqnum.
    settings: u64,
    setting: VecDeque<(u64, u32)>,
    threads: Vec<std::thread::JoinHandle<()>>,
    closed: bool,
}

impl Lanes {
    /// Whether `job` has to wait for a SET_INTERFACE submitted before it: its endpoint may only
    /// exist, or have its bandwidth, in the new setting. Isochronous transfers alone, whose
    /// endpoints are what alternate settings are for: a report of a wheel or a controller that
    /// also has sound never waits for the sound to start.
    fn waits(&self, job: &Job) -> bool {
        job.transfer.is_isochronous()
            && self
                .setting
                .front()
                .is_some_and(|&(number, _)| number <= job.after)
    }

    /// The SET_INTERFACE `seqnum`, if it is one, finished or never runs: what waited goes on.
    fn set(&mut self, seqnum: u32) {
        let before = self.setting.len();
        self.setting.retain(|&(_, setting)| setting != seqnum);
        if self.setting.len() != before {
            for queue in self.queues.values().filter(|queue| !queue.jobs.is_empty()) {
                queue.wake.notify_one();
            }
        }
    }
}

fn is_set_interface(transfer: &Transfer) -> bool {
    transfer.is_control() && transfer.setup[..2] == [0x01, 0x0b]
}

struct Inner<D> {
    device: D,
    lanes: Mutex<Lanes>,
    iso_wake: Condvar,
    /// A lane finished a transfer; an unlink waits on it.
    stopped: Condvar,
}

impl<D> Inner<D> {
    fn lanes(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A [`UsbDevice`] made of a [`BlockingDevice`].
pub struct Blocking<D: BlockingDevice> {
    inner: Arc<Inner<D>>,
}

impl<D: BlockingDevice> Blocking<D> {
    pub fn new(device: D) -> Self {
        Self {
            inner: Arc::new(Inner {
                device,
                lanes: Mutex::new(Lanes::default()),
                iso_wake: Condvar::new(),
                stopped: Condvar::new(),
            }),
        }
    }

    pub fn device(&self) -> &D {
        &self.inner.device
    }

    /// Synchronize a test with the dispatcher parking behind an ISO transfer.
    #[cfg(test)]
    pub(super) fn on_iso_drain(&self) -> std::sync::mpsc::Receiver<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.inner.lanes().on_iso_drain = Some(tx);
        rx
    }
}

/// The control endpoint is one lane both ways; every other endpoint is one per direction.
fn lane_of(transfer: &Transfer) -> (u8, Direction) {
    if transfer.is_control() {
        (0, Direction::Out)
    } else {
        (transfer.endpoint, transfer.direction)
    }
}

/// Drops `seqnum` from `running`, letting its lane go if an unlink had abandoned it.
fn remove_running(lanes: &mut Lanes, seqnum: u32) -> bool {
    let Some(running) = lanes.running.remove(&seqnum) else {
        return false;
    };
    if running.abandoned {
        let emptied = match lanes.abandoned.get_mut(&running.lane) {
            Some(count) => {
                *count = count.saturating_sub(1);
                *count == 0
            }
            None => false,
        };
        if emptied {
            lanes.abandoned.remove(&running.lane);
        }
    }
    // Only an unlink can wait on stopped, and it sets cancelled under
    // this same mutex before waiting. Close also wakes all waiters.
    running.cancelled.load(Ordering::SeqCst)
}

/// Cleans up `running` if `device.transfer` unwinds so later `unlink` calls cannot hang.
struct SerialGuard<'a, D: BlockingDevice> {
    inner: &'a Inner<D>,
    seqnum: u32,
    armed: bool,
}

impl<D: BlockingDevice> SerialGuard<'_, D> {
    fn finish(&mut self) {
        self.armed = false;
        // This thread is itself the serial dispatcher and will check
        // its queue again before sleeping.
        let mut lanes = self.inner.lanes();
        if remove_running(&mut lanes, self.seqnum) {
            self.inner.stopped.notify_all();
        }
        lanes.set(self.seqnum);
    }
}

impl<D: BlockingDevice> Drop for SerialGuard<'_, D> {
    fn drop(&mut self) {
        if self.armed {
            self.finish();
        }
    }
}

struct IsoGuard<'a, D: BlockingDevice> {
    inner: &'a Inner<D>,
    lane: (u8, Direction),
    ticket: u64,
    seqnum: u32,
    done: Option<Completion>,
}

impl<D: BlockingDevice> IsoGuard<'_, D> {
    fn finish(mut self, reply: Reply) {
        let done = self.done.take().expect("iso guard finished once");
        complete_iso(self.inner, self.lane, self.ticket, self.seqnum, done, reply);
    }
}

impl<D: BlockingDevice> Drop for IsoGuard<'_, D> {
    fn drop(&mut self) {
        if let Some(done) = self.done.take() {
            complete_iso(
                self.inner,
                self.lane,
                self.ticket,
                self.seqnum,
                done,
                Reply::failed(wire::EPROTO),
            );
        }
    }
}

fn complete_iso<D: BlockingDevice>(
    inner: &Inner<D>,
    lane: (u8, Direction),
    ticket: u64,
    seqnum: u32,
    done: Completion,
    reply: Reply,
) {
    let mut lanes = inner.lanes();
    if remove_running(&mut lanes, seqnum) {
        inner.stopped.notify_all();
    }
    if let Some(iso) = lanes.iso.get_mut(&lane) {
        iso.in_flight = iso.in_flight.saturating_sub(1);
        iso.ready.insert(ticket, (done, reply));
    } else {
        drop(lanes);
        done.complete(reply);
        return;
    }
    if let Some(queue) = lanes.queues.get(&lane)
        && !queue.jobs.is_empty()
    {
        queue.wake.notify_one();
    }

    let can_drain = lanes
        .iso
        .get_mut(&lane)
        .filter(|iso| !iso.completing && iso.ready.contains_key(&iso.next_complete))
        .map(|iso| iso.completing = true)
        .is_some();
    if !can_drain {
        return;
    }

    loop {
        let next = lanes.iso.get_mut(&lane).and_then(|iso| {
            let entry = iso.ready.remove(&iso.next_complete)?;
            iso.next_complete += 1;
            Some(entry)
        });
        let Some((done, reply)) = next else {
            if let Some(iso) = lanes.iso.get_mut(&lane) {
                iso.completing = false;
            }
            if let Some(queue) = lanes.queues.get(&lane)
                && !queue.jobs.is_empty()
            {
                queue.wake.notify_one();
            }
            break;
        };
        drop(lanes);
        done.complete(reply);
        lanes = inner.lanes();
    }
}

fn run_iso_worker<D: BlockingDevice>(inner: Arc<Inner<D>>) {
    loop {
        let work = {
            let mut lanes = inner.lanes();
            loop {
                if lanes.closed {
                    return;
                }
                if let Some(work) = lanes.iso_queue.pop_front() {
                    break work;
                }
                lanes.iso_idle += 1;
                lanes = inner
                    .iso_wake
                    .wait(lanes)
                    .unwrap_or_else(PoisonError::into_inner);
                lanes.iso_idle -= 1;
            }
        };
        let (lane, ticket, job) = work;
        let guard = IsoGuard {
            inner: &inner,
            lane,
            ticket,
            seqnum: job.transfer.seqnum,
            done: Some(job.done),
        };
        let reply = inner.device.transfer(&job.transfer, &job.cancelled);
        guard.finish(reply);
    }
}

fn run_lane<D: BlockingDevice>(inner: Arc<Inner<D>>, lane: (u8, Direction), wake: Arc<Condvar>) {
    loop {
        enum Next {
            Serial(Job),
            IsoDispatched,
        }
        let next = {
            let mut lanes = inner.lanes();
            loop {
                if lanes.closed {
                    return;
                }
                if lanes.abandoned.contains_key(&lane) {
                    // An unlink abandoned a transfer still inside the device on this lane:
                    // take no new transfer on the endpoint until that thread actually exits
                    // (its guard clears the count and wakes us).
                    lanes = wake.wait(lanes).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                let is_iso = match lanes.queues.get(&lane).and_then(|queue| queue.jobs.front()) {
                    Some(job) if lanes.waits(job) => {
                        lanes = wake.wait(lanes).unwrap_or_else(PoisonError::into_inner);
                        continue;
                    }
                    Some(job) => job.transfer.is_isochronous(),
                    None => {
                        lanes = wake.wait(lanes).unwrap_or_else(PoisonError::into_inner);
                        continue;
                    }
                };
                if is_iso {
                    let busy = lanes
                        .iso
                        .get(&lane)
                        .is_some_and(|iso| iso.in_flight >= MAX_ISO_IN_FLIGHT);
                    if busy {
                        lanes = wake.wait(lanes).unwrap_or_else(PoisonError::into_inner);
                        continue;
                    }
                    let job = lanes
                        .queues
                        .get_mut(&lane)
                        .and_then(|queue| queue.jobs.pop_front())
                        .expect("front existed");
                    lanes.running.insert(
                        job.transfer.seqnum,
                        Running {
                            cancelled: job.cancelled.clone(),
                            lane,
                            abandoned: false,
                        },
                    );
                    let iso = lanes.iso.entry(lane).or_default();
                    let ticket = iso.next_ticket;
                    iso.next_ticket += 1;
                    iso.in_flight += 1;
                    lanes.iso_queue.push_back((lane, ticket, job));
                    let need_worker =
                        lanes.iso_idle == 0 && lanes.iso_threads.len() < MAX_ISO_WORKERS;
                    if need_worker {
                        let worker_inner = inner.clone();
                        match std::thread::Builder::new()
                            .name(format!("usb-iso-{}", lanes.iso_threads.len()))
                            .spawn(move || run_iso_worker(worker_inner))
                        {
                            Ok(thread) => lanes.iso_threads.push(thread),
                            Err(_) if lanes.iso_threads.is_empty() => {
                                let (lane, ticket, job) =
                                    lanes.iso_queue.pop_back().expect("just pushed");
                                let seqnum = job.transfer.seqnum;
                                drop(lanes);
                                complete_iso(
                                    &inner,
                                    lane,
                                    ticket,
                                    seqnum,
                                    job.done,
                                    Reply::failed(wire::EPROTO),
                                );
                                break Next::IsoDispatched;
                            }
                            Err(_) => {}
                        }
                    }
                    break Next::IsoDispatched;
                }
                let iso_draining = lanes.iso.get(&lane).is_some_and(|iso| {
                    iso.in_flight > 0 || iso.completing || !iso.ready.is_empty()
                });
                if iso_draining {
                    #[cfg(test)]
                    if let Some(tx) = lanes.on_iso_drain.take() {
                        let _ = tx.send(());
                    }
                    lanes = wake.wait(lanes).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                let job = lanes
                    .queues
                    .get_mut(&lane)
                    .and_then(|queue| queue.jobs.pop_front())
                    .expect("front existed");
                lanes.running.insert(
                    job.transfer.seqnum,
                    Running {
                        cancelled: job.cancelled.clone(),
                        lane,
                        abandoned: false,
                    },
                );
                break Next::Serial(job);
            }
        };
        match next {
            Next::IsoDispatched => inner.iso_wake.notify_one(),
            Next::Serial(job) => {
                let mut guard = SerialGuard {
                    inner: &inner,
                    seqnum: job.transfer.seqnum,
                    armed: true,
                };
                let reply = inner.device.transfer(&job.transfer, &job.cancelled);
                guard.finish();
                job.done.complete(reply);
            }
        }
    }
}

impl<D: BlockingDevice> UsbDevice for Blocking<D> {
    fn describe(&self) -> wire::Device {
        self.inner.device.describe()
    }

    fn class(&self) -> u8 {
        self.inner.device.class()
    }

    fn submit(&self, transfer: Transfer, done: Completion) {
        let lane = lane_of(&transfer);
        let mut lanes = self.inner.lanes();
        if lanes.closed {
            drop(lanes);
            return done.complete(Reply::failed(wire::ESHUTDOWN));
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = lanes.queues.entry(lane) {
            let inner = self.inner.clone();
            let queue = LaneQueue::default();
            let wake = queue.wake.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("usb-ep{}-{:?}", lane.0, lane.1))
                .spawn(move || run_lane(inner, lane, wake));
            match spawned {
                Ok(thread) => {
                    slot.insert(queue);
                    lanes.threads.push(thread);
                }
                Err(_) => {
                    drop(lanes);
                    return done.complete(Reply::failed(wire::EPROTO));
                }
            }
        }
        if is_set_interface(&transfer) {
            lanes.settings += 1;
            let number = lanes.settings;
            lanes.setting.push_back((number, transfer.seqnum));
        }
        let after = lanes.settings;
        let queue = lanes.queues.get_mut(&lane).expect("dispatcher started");
        queue.jobs.push_back(Job {
            transfer,
            done,
            cancelled: Arc::new(AtomicBool::new(false)),
            after,
        });
        if queue.jobs.len() == 1 {
            queue.wake.notify_one();
        }
    }

    fn unlink(&self, seqnum: u32) {
        let mut lanes = self.inner.lanes();
        if let Some(cancelled) = lanes
            .running
            .get(&seqnum)
            .map(|running| running.cancelled.clone())
        {
            cancelled.store(true, Ordering::SeqCst);
            // The device sees the flag only between its slices, and the slice that runs may
            // still take data (a key-up) the driver now expects the next transfer to get. The
            // server answers the unlink once this returns, so wait for the lane to let go —
            // bounded: a device that never checks the flag must not wedge the serve loop.
            let deadline = Instant::now() + ABANDON_AFTER;
            while lanes.running.contains_key(&seqnum) {
                let now = Instant::now();
                if now >= deadline {
                    // Abandon, but keep the lane marked busy: its thread is still inside the
                    // device, so the dispatcher takes no new transfer on this endpoint until
                    // that thread actually exits and its guard clears the mark.
                    let mut newly_abandoned = None;
                    if let Some(running) = lanes.running.get_mut(&seqnum)
                        && !running.abandoned
                    {
                        running.abandoned = true;
                        newly_abandoned = Some(running.lane);
                    }
                    if let Some(lane) = newly_abandoned {
                        *lanes.abandoned.entry(lane).or_insert(0) += 1;
                    }
                    eprintln!(
                        "nightjar: usb unlink of seqnum {seqnum} gave up after {} s: the lane thread is left to finish (or not) on its own and the lane stays busy until it exits",
                        ABANDON_AFTER.as_secs()
                    );
                    return;
                }
                lanes = match self.inner.stopped.wait_timeout(lanes, deadline - now) {
                    Ok((guard, _)) => guard,
                    Err(poison) => poison.into_inner().0,
                };
            }
            return;
        }
        // Not started: it never runs. The server already dropped it, so its completion
        // writes nothing.
        for queue in lanes.queues.values_mut() {
            let removed_front = queue
                .jobs
                .front()
                .is_some_and(|job| job.transfer.seqnum == seqnum);
            queue.jobs.retain(|job| job.transfer.seqnum != seqnum);
            // Removing a serial transfer waiting for ISO to drain can expose
            // another ISO transfer that is runnable immediately.
            if removed_front && !queue.jobs.is_empty() {
                queue.wake.notify_one();
            }
        }
        lanes.set(seqnum);
    }

    fn close(&self) {
        let (was_closed, threads, iso_threads, queued) = {
            let mut lanes = self.inner.lanes();
            let was_closed = std::mem::replace(&mut lanes.closed, true);
            for running in lanes.running.values() {
                running.cancelled.store(true, Ordering::SeqCst);
            }
            let mut queued: Vec<Job> = lanes
                .queues
                .values_mut()
                .flat_map(|q| {
                    q.wake.notify_one();
                    q.jobs.drain(..)
                })
                .collect();
            let iso_queue = std::mem::take(&mut lanes.iso_queue);
            for (lane, _ticket, job) in iso_queue {
                remove_running(&mut lanes, job.transfer.seqnum);
                if let Some(iso) = lanes.iso.get_mut(&lane) {
                    iso.in_flight = iso.in_flight.saturating_sub(1);
                }
                queued.push(job);
            }
            (
                was_closed,
                std::mem::take(&mut lanes.threads),
                std::mem::take(&mut lanes.iso_threads),
                queued,
            )
        };
        self.inner.iso_wake.notify_all();
        self.inner.stopped.notify_all();
        drop(queued);
        let current = std::thread::current().id();
        let threads: Vec<_> = threads
            .into_iter()
            .chain(iso_threads)
            .filter(|thread| thread.thread().id() != current)
            .collect();
        let mut waiter_owns_close = false;
        if !threads.is_empty() {
            // Joined on a detached waiter thread so this wait is bounded: a lane
            // wedged in a device call that ignores its slices is abandoned (named
            // in the log) instead of freezing whoever closes the device. The device
            // itself is closed by that waiter once every lane thread has truly
            // ended: closing it here after the bounded wait would release the
            // device's interfaces/handles under a transfer still inside it. The
            // waiter holds an `Inner`, so the device outlives this `close` until then.
            let done = Arc::new((Mutex::new(false), Condvar::new()));
            let waiter_done = done.clone();
            let waiter_inner = self.inner.clone();
            let close_device = !was_closed;
            let spawned = std::thread::Builder::new()
                .name("usb close waiter".into())
                .spawn(move || {
                    for thread in threads {
                        let _ = thread.join();
                    }
                    if close_device {
                        waiter_inner.device.close();
                    }
                    let (lock, cvar) = &*waiter_done;
                    *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
                    cvar.notify_all();
                });
            match spawned {
                Ok(_) => {
                    waiter_owns_close = true;
                    let (lock, cvar) = &*done;
                    let mut finished = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let deadline = Instant::now() + ABANDON_AFTER;
                    while !*finished {
                        let now = Instant::now();
                        if now >= deadline {
                            eprintln!(
                                "nightjar: usb close gave up waiting after {} s: lane threads are left to finish (or not) detached; the device is closed once they end",
                                ABANDON_AFTER.as_secs()
                            );
                            break;
                        }
                        let (guard, _) = cvar
                            .wait_timeout(finished, deadline - now)
                            .unwrap_or_else(|poison| {
                                let (guard, result) = poison.into_inner();
                                (guard, result)
                            });
                        finished = guard;
                    }
                }
                Err(error) => {
                    // The handles drop with this frame: detached, not joined. With no
                    // waiter to defer to, the device is closed here as before.
                    eprintln!(
                        "nightjar: usb close could not start its waiter thread ({error}); lane threads detached"
                    );
                }
            }
        }
        if !was_closed && !waiter_owns_close {
            self.inner.device.close();
        }
    }
}

impl<D: BlockingDevice> Drop for Blocking<D> {
    fn drop(&mut self) {
        UsbDevice::close(self);
    }
}
