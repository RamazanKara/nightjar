//! The calling thread’s CPU time for receive benchmarks.
use std::time::Duration;

#[cfg(not(windows))]
pub fn thread_time() -> Duration {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a valid timespec.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) },
        0
    );
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

/// From the thread's cycle count, which is exact where GetThreadTimes only samples, in
/// nanoseconds at the counter's rate measured once.
#[cfg(windows)]
pub fn thread_time() -> Duration {
    use std::sync::OnceLock;
    use std::time::Instant;
    static PER_NS: OnceLock<f64> = OnceLock::new();
    let per_ns = *PER_NS.get_or_init(|| {
        let (start, cycles) = (Instant::now(), cycles());
        while start.elapsed() < Duration::from_millis(200) {
            std::hint::spin_loop();
        }
        (self::cycles() - cycles) as f64 / start.elapsed().as_nanos() as f64
    });
    Duration::from_nanos((cycles() as f64 / per_ns) as u64)
}

#[cfg(windows)]
fn cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn QueryThreadCycleTime(thread: isize, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0;
    // SAFETY: the current thread's pseudo handle and a valid out pointer.
    assert_ne!(
        unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) },
        0
    );
    cycles
}
