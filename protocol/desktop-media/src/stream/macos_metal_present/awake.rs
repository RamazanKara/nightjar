//! Keeps one processor core lightly awake while a Mac's display follows a Real VRR stream.
//!
//! Between two pictures the cores of a quiet Mac doze, and how soon a picture is on the screen then
//! depends on how soon they wake: at 60 fps nine in ten came 3.3 to 5.0 ms after their present with a
//! median of 3.9 ms, and 2.6 to 2.8 ms with one core awake (M4 Max, 48-180 Hz display). The GPU took its
//! 0.2 ms either way. Small work every half millisecond, work on an efficiency core and timed presents
//! (`presentDrawable:atTime:`) did not help.
//!
//! The thread here waits for the processor's event tick (`wfe`). To the system it runs, so its core
//! stays awake, yet it does next to nothing: 0.6 to 1.0 W by the system's own count, where a spinning
//! one took 9.9 W. Activity Monitor shows it as a busy core all the same. It rests as soon as no more pictures are presented, on battery and when the Mac is hot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::thread;
use std::time::Duration;

use nightjar_policy::power::Heat;

use crate::stream::{env_flag, macos_activity, session};

/// The core stays awake this long after a present (us): longer than the gaps of a slow game.
const HOLD_US: u64 = 100_000;

/// How often battery and heat are looked at (us).
const LOOK_US: u64 = 5_000_000;

/// Event ticks, about a microsecond each, between two looks at the clock.
const TICKS: u32 = 500;

/// Whether a core may stay awake for the picture's sake.
fn may(on_battery: bool, heat: Heat) -> bool {
    !on_battery && heat != Heat::Hot
}

#[derive(Default)]
struct Shared {
    /// Until when the core stays awake (session clock, us).
    until_us: AtomicU64,
    /// The thread is parked and waits for the next present.
    rests: AtomicBool,
    ends: AtomicBool,
}

pub struct Awake {
    /// Off by default (`mac_vrr_awake_core`), on an Intel Mac (which has no such wait), or when
    /// overridden via `NIGHTJAR_MAC_AWAKE`.
    off: bool,
    shared: Arc<Shared>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Awake {
    pub fn new(enabled: bool) -> Self {
        Self {
            off: !cfg!(target_arch = "aarch64")
                || !env_flag("NIGHTJAR_MAC_AWAKE").unwrap_or(enabled),
            shared: Arc::default(),
            thread: None,
        }
    }

    /// A Real VRR picture was presented.
    pub fn presented(&mut self, now_us: u64) {
        if self.off {
            return;
        }
        self.shared
            .until_us
            .store(now_us.saturating_add(HOLD_US), SeqCst);
        if let Some(thread) = &self.thread {
            if self.shared.rests.load(SeqCst) {
                thread.thread().unpark();
            }
            return;
        }
        let shared = Arc::clone(&self.shared);
        match thread::Builder::new()
            .name("nightjar-awake".into())
            .spawn(move || stay(&shared))
        {
            Ok(thread) => self.thread = Some(thread),
            Err(error) => {
                eprintln!("nightjar: Real VRR: no thread to keep a core awake: {error}");
                self.off = true;
            }
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.shared.ends.store(true, SeqCst);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn stay(shared: &Shared) {
    // Lowest priority on the performance cores, below the stream's and other interactive work.
    // SAFETY: a plain call for this thread; relative priority -15 is QOS_MIN_RELATIVE_PRIORITY.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, -15);
    }
    let (mut looked_us, mut allowed) = (None, false);
    while !shared.ends.load(SeqCst) {
        let now_us = session::now_us();
        if now_us >= shared.until_us.load(SeqCst) {
            shared.rests.store(true, SeqCst);
            // A present in between has not seen that it rests.
            if now_us >= shared.until_us.load(SeqCst) && !shared.ends.load(SeqCst) {
                thread::park();
            }
            shared.rests.store(false, SeqCst);
            continue;
        }
        if looked_us.is_none_or(|looked_us: u64| now_us >= looked_us.saturating_add(LOOK_US)) {
            let first = looked_us.replace(now_us).is_none();
            let was = allowed;
            allowed = may(macos_activity::battery().on_battery, macos_activity::heat());
            if first || was != allowed {
                eprintln!(
                    "nightjar: Real VRR: {}",
                    if allowed {
                        "one processor core stays lightly awake between pictures, so they reach the display evenly"
                    } else {
                        "on battery or hot, so the processor may doze between pictures"
                    }
                );
            }
        }
        if allowed {
            for _ in 0..TICKS {
                wait_for_tick();
                #[cfg(not(target_arch = "aarch64"))]
                if shared.ends.load(SeqCst) {
                    break;
                }
            }
        } else {
            thread::park_timeout(Duration::from_micros(LOOK_US));
        }
    }
}

/// Waits about a microsecond with the core awake.
fn wait_for_tick() {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: waits for an event, which macOS has the timer send; touches nothing.
    unsafe {
        std::arch::asm!("wfe", options(nomem, nostack, preserves_flags));
    }
    #[cfg(not(target_arch = "aarch64"))]
    thread::sleep(Duration::from_millis(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_core_stays_awake_only_plugged_in_and_cool() {
        assert!(may(false, Heat::Normal) && may(false, Heat::Warm));
        assert!(!may(true, Heat::Normal));
        assert!(!may(false, Heat::Hot));
    }

    #[test]
    fn the_core_rests_once_the_pictures_end_and_wakes_with_the_next() {
        let mut awake = Awake {
            off: false,
            shared: Arc::default(),
            thread: None,
        };
        let rests_within = |awake: &Awake, rests: bool| {
            (0..400).any(|_| {
                thread::sleep(Duration::from_millis(5));
                awake.shared.rests.load(SeqCst) == rests
            })
        };
        for _ in 0..2 {
            // A time long gone: the thread has nothing to stay awake for.
            awake.presented(0);
            assert!(rests_within(&awake, true));
            awake.presented(session::now_us() + 60_000_000);
            assert!(rests_within(&awake, false));
        }
        let shared = Arc::clone(&awake.shared);
        drop(awake);
        assert!(shared.ends.load(SeqCst));
        assert_eq!(
            Arc::strong_count(&shared),
            1,
            "drop must wake and join the awake thread before returning"
        );
    }

    #[test]
    fn drop_joins_even_while_parked() {
        let mut awake = Awake {
            off: false,
            shared: Arc::default(),
            thread: None,
        };
        awake.presented(0);
        assert!((0..400).any(|_| {
            thread::sleep(Duration::from_millis(5));
            awake.shared.rests.load(SeqCst)
        }));
        let shared = Arc::clone(&awake.shared);
        drop(awake);
        assert!(shared.ends.load(SeqCst));
        assert_eq!(Arc::strong_count(&shared), 1);
    }

    #[test]
    fn the_switch_keeps_every_core_free() {
        let mut awake = Awake {
            off: true,
            shared: Arc::default(),
            thread: None,
        };
        awake.presented(session::now_us());
        assert!(awake.thread.is_none());
    }

    #[test]
    fn new_respects_enabled_setting_by_default() {
        let mut off = Awake::new(false);
        off.presented(session::now_us());
        assert!(off.thread.is_none(), "off by default keeps every core free");

        let mut on = Awake::new(true);
        assert_eq!(on.off, !cfg!(target_arch = "aarch64"));
        on.presented(0);
        assert_eq!(on.thread.is_some(), cfg!(target_arch = "aarch64"));
    }
}
