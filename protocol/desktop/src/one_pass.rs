//! The passes of the main loop that iOS and tvOS start themselves. SDL runs the loop once per screen
//! refresh there, from a display link. A decoded picture or controller input would wait for the next
//! one, so while a stream runs it queues a pass on the main queue, never more than one at a time.
//! The display link's passes go on beside them, for menus, animations and whatever else has no wake.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether a pass is queued, and whether one may be.
pub(crate) struct OnePass {
    /// A stream is running and the app is in front.
    open: AtomicBool,
    queued: AtomicBool,
    /// A pass found another one under way, which it may have come too late for.
    missed: AtomicBool,
}

impl OnePass {
    pub(crate) const fn new() -> Self {
        Self {
            open: AtomicBool::new(false),
            queued: AtomicBool::new(false),
            missed: AtomicBool::new(false),
        }
    }

    /// Something waits for a pass: whether the caller has to queue one. From any thread, after what
    /// waits is where the pass finds it.
    pub(crate) fn request(&self) -> bool {
        self.open.load(Ordering::Acquire) && !self.queued.swap(true, Ordering::AcqRel)
    }

    /// The queued pass starts. What asks from here on gets another one, since this one may be past
    /// the place that looks for it. False when the stream ended or the app left the front since.
    pub(crate) fn begin(&self) -> bool {
        self.queued.swap(false, Ordering::AcqRel);
        self.open.load(Ordering::Acquire)
    }

    /// A pass came while another one ran: a system dialog, for instance, runs the main run loop inside
    /// a pass.
    pub(crate) fn missed(&self) {
        self.missed.store(true, Ordering::Release);
    }

    /// A pass of either kind ended, with a stream still running and in front or not: whether the
    /// caller has to queue one for a pass that came while it ran.
    pub(crate) fn ended(&self, open: bool) -> bool {
        self.open.store(open, Ordering::Release);
        self.missed.swap(false, Ordering::AcqRel) && self.request()
    }

    /// The app leaves the front, or ends: nothing is queued any more, and a queued pass does nothing.
    pub(crate) fn close(&self) {
        self.open.store(false, Ordering::Release);
    }
}

/// A system dialog can run another pass before the current one releases the app. Keep the
/// suspension pending until we can release held input, even if the app is already back in front.
pub(crate) fn suspend_if_pending<T>(
    app: &std::cell::RefCell<T>,
    pending: &AtomicBool,
    suspend: impl FnOnce(&mut T),
) {
    if pending.load(Ordering::SeqCst)
        && let Ok(mut app) = app.try_borrow_mut()
        && pending.swap(false, Ordering::SeqCst)
    {
        suspend(&mut app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn a_nested_pass_cannot_consume_the_outer_passes_suspension() {
        let app = std::cell::RefCell::new(0);
        let pending = AtomicBool::new(true);
        let drain = || suspend_if_pending(&app, &pending, |count| *count += 1);
        let outer = app.borrow_mut();
        drain();
        drain();
        drop(outer);
        drain();
        drain();
        assert_eq!(*app.borrow(), 1);
    }

    fn streaming() -> OnePass {
        let pass = OnePass::new();
        assert!(!pass.ended(true));
        pass
    }

    #[test]
    fn ten_wake_ups_before_a_pass_cause_one_pass() {
        let pass = streaming();
        let queued = (0..10).filter(|_| pass.request()).count();
        assert_eq!(queued, 1);
        assert!(pass.begin());
        assert!(!pass.ended(true), "nothing came meanwhile");
    }

    #[test]
    fn wake_ups_during_a_pass_cause_one_more() {
        let pass = streaming();
        assert!(pass.request());
        assert!(pass.begin());
        assert_eq!((0..10).filter(|_| pass.request()).count(), 1);
        assert!(!pass.ended(true), "it is queued already");
        assert!(pass.begin());
    }

    #[test]
    fn a_pass_that_came_while_another_ran_runs_once_after_it() {
        let pass = streaming();
        // The display link's pass runs. The queued one comes inside it, twice even.
        assert!(pass.request());
        assert!(pass.begin());
        pass.missed();
        pass.missed();
        assert!(pass.ended(true), "one more");
        assert!(!pass.request(), "that one is queued");
        assert!(pass.begin());
        assert!(!pass.ended(true), "and no other after it");
    }

    #[test]
    fn a_queued_pass_does_nothing_once_the_stream_ended_or_the_app_left_the_front() {
        let pass = OnePass::new();
        assert!(
            !pass.request(),
            "no stream yet: the display link's passes do"
        );
        assert!(!pass.ended(true));
        assert!(pass.request());
        pass.close();
        assert!(!pass.request(), "in the background");
        assert!(!pass.begin(), "queued before it left the front");
        pass.missed();
        assert!(!pass.ended(false), "the stream ended in this pass");
        assert!(!pass.ended(true), "back in front");
        assert!(pass.request(), "and woken again");
    }

    /// The decoder's thread and the controllers' ask while passes run: what was put down before a
    /// request is always seen by a pass that begins after it, and never are two queued.
    #[test]
    fn no_wake_up_is_lost_between_threads() {
        const ROUNDS: u32 = 20_000;
        let (pass, waiting, queued) = (streaming(), AtomicU32::new(0), AtomicU32::new(0));
        let mut taken = 0;
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..ROUNDS {
                        waiting.fetch_add(1, Ordering::Relaxed);
                        if pass.request() {
                            assert_eq!(queued.fetch_add(1, Ordering::AcqRel), 0, "two queued");
                        }
                    }
                });
            }
            while taken < 2 * ROUNDS {
                if queued.load(Ordering::Acquire) == 0 {
                    std::thread::yield_now();
                    continue;
                }
                queued.fetch_sub(1, Ordering::AcqRel);
                assert!(pass.begin());
                taken += waiting.swap(0, Ordering::Relaxed);
            }
        });
        assert_eq!(taken, 2 * ROUNDS);
    }
}
