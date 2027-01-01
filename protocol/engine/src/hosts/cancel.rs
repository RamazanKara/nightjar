//! Cancellation scopes shared by host polling and Internet Play.
use crate::http::HostClientCanceller;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct PollCancelState {
    next_id: u64,
    cancellers: Vec<(u64, HostClientCanceller)>,
    wakers: Vec<(u64, Box<dyn FnOnce() + Send>)>,
}

#[derive(Default)]
struct PollCancelInner {
    cancelled: AtomicBool,
    state: Mutex<PollCancelState>,
}

/// Thread-safe cancellation scope tracking active [`HostClientCanceller`]s for a poll pass.
#[derive(Clone, Default)]
pub struct PollCancel(Arc<PollCancelInner>);

/// RAII guard unregistering a [`HostClientCanceller`] or wake callback from [`PollCancel`] on drop.
pub struct PollCancelGuard {
    inner: Arc<PollCancelInner>,
    id: u64,
}

impl Drop for PollCancelGuard {
    fn drop(&mut self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cancellers.retain(|(id, _)| *id != self.id);
        state.wakers.retain(|(id, _)| *id != self.id);
    }
}

impl PollCancel {
    /// Creates an uncancelled [`PollCancel`] scope.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether [`Self::cancel`] has been called on this scope.
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    #[doc(hidden)]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Registers `canceller` until the returned guard is dropped, or cancels immediately if already
    /// cancelled.
    pub fn register(&self, canceller: HostClientCanceller) -> Option<PollCancelGuard> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.0.cancelled.load(Ordering::Acquire) {
            drop(state);
            canceller.cancel();
            return None;
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        state.cancellers.push((id, canceller));
        Some(PollCancelGuard {
            inner: Arc::clone(&self.0),
            id,
        })
    }

    /// Registers a non-blocking wake callback invoked once if this scope is cancelled.
    #[doc(hidden)]
    pub fn register_wake(
        &self,
        wake: impl FnOnce() + Send + 'static,
    ) -> Option<PollCancelGuard> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.0.cancelled.load(Ordering::Acquire) {
            drop(state);
            wake();
            return None;
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        state.wakers.push((id, Box::new(wake)));
        Some(PollCancelGuard {
            inner: Arc::clone(&self.0),
            id,
        })
    }

    /// Marks this scope cancelled and aborts every currently registered [`HostClientCanceller`].
    ///
    /// Holds the registration mutex across `canceller.cancel()` so a finishing worker's
    /// [`PollCancelGuard::drop`] cannot return its client to the pool until cancellation finishes.
    /// Registered cancellers must be fast and non-blocking (never wait on the worker thread).
    pub fn cancel(&self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        self.0.cancelled.store(true, Ordering::Release);
        for (_, canceller) in state.cancellers.drain(..) {
            canceller.cancel();
        }
        for (_, wake) in state.wakers.drain(..) {
            wake();
        }
    }
}
