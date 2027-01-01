//! Permission timers count sleep. Wall time is only a starting point for audit timestamps.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug)]
pub struct Clock {
    boot: Option<u64>,
    awake: Instant,
}

impl Clock {
    pub fn start() -> Self {
        Self {
            boot: boot_ms(),
            awake: Instant::now(),
        }
    }

    pub fn elapsed_ms(self) -> u64 {
        Self::elapsed(
            self.boot,
            boot_ms(),
            self.awake.elapsed().as_millis() as u64,
        )
    }

    fn elapsed(start: Option<u64>, now: Option<u64>, awake: u64) -> u64 {
        // A missing or reset boot clock must never lengthen an existing permission.
        now.zip(start)
            .and_then(|(now, start)| now.checked_sub(start))
            .map_or(u64::MAX, |all| all.max(awake))
    }
}

pub fn unix_ms() -> u64 {
    static START: std::sync::OnceLock<(Clock, u64)> = std::sync::OnceLock::new();
    let (at, base) = START.get_or_init(|| {
        (
            Clock::start(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
        )
    });
    base.saturating_add(at.elapsed_ms())
}

#[cfg(windows)]
fn boot_ms() -> Option<u64> {
    // SAFETY: no parameters or shared memory. The counter includes suspended time.
    Some(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() })
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn boot_ms() -> Option<u64> {
    #[cfg(target_vendor = "apple")]
    let clock = libc::CLOCK_MONOTONIC_RAW;
    #[cfg(not(target_vendor = "apple"))]
    let clock = libc::CLOCK_BOOTTIME;
    let mut stamp = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the OS writes to our live, uniquely borrowed timespec only on success.
    if unsafe { libc::clock_gettime(clock, &mut stamp) } != 0 {
        return None;
    }
    Some(
        u64::try_from(stamp.tv_sec).ok()?.checked_mul(1000)?
            + u64::try_from(stamp.tv_nsec).ok()? / 1_000_000,
    )
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
)))]
fn boot_ms() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn assistant_permissions_count_suspend_and_expire_on_a_lost_clock() {
        let start = Some(12_000);
        let sleep = 8 * 60 * 60 * 1000;
        assert_eq!(Clock::elapsed(start, Some(12_000 + sleep), 12), sleep);
        assert_eq!(Clock::elapsed(start, Some(12_000), 301_000), 301_000);
        assert_eq!(Clock::elapsed(start, None, 12), u64::MAX);
        assert_eq!(Clock::elapsed(start, Some(400), 12), u64::MAX);
    }
}
