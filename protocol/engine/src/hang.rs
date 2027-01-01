//! Names the part of a stream's end that hangs. A call into a driver, an audio service or the
//! system cannot be cut short from outside, so [`HangWatch`] writes which one has not come back
//! while it is still running (nightjar#414), and [`join_within`] leaves a thread behind that
//! nothing needs any more.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long one part of a stream's end may take before the log names it. Each takes milliseconds
/// on a healthy system.
pub const SLOW_PART: Duration = Duration::from_secs(3);

type Log = Arc<dyn Fn(&str) + Send + Sync>;

struct State {
    part: String,
    since: Instant,
    /// The log already names `part`.
    told: bool,
    done: bool,
}

/// Watches work that runs on the thread that made it, until dropped: each part that takes longer
/// than the limit gets one line while it hangs and one if it ends after all.
pub struct HangWatch {
    state: Arc<(Mutex<State>, Condvar)>,
    log: Log,
}

impl HangWatch {
    /// Watches from `part` on, with [`SLOW_PART`] for each part.
    pub fn start(part: impl Into<String>, log: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self::with_limit(part, SLOW_PART, log)
    }

    pub fn with_limit(
        part: impl Into<String>,
        limit: Duration,
        log: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        let log: Log = Arc::new(log);
        let state = Arc::new((
            Mutex::new(State {
                part: part.into(),
                since: Instant::now(),
                told: false,
                done: false,
            }),
            Condvar::new(),
        ));
        let (watched, watch_log) = (state.clone(), log.clone());
        let spawned = std::thread::Builder::new()
            .name("nightjar-hang-watch".into())
            .spawn(move || watch(&watched, limit, &watch_log));
        if let Err(e) = spawned {
            log(&format!("No thread to watch the end of the stream: {e}"));
        }
        Self { state, log }
    }

    /// The part before ended and `part` begins.
    pub fn next(&self, part: impl Into<String>) {
        self.end_part(Some(part.into()));
    }

    fn end_part(&self, next: Option<String>) {
        let mut state = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        let late = state.told.then(|| {
            format!(
                "{} ended after {} ms",
                state.part,
                state.since.elapsed().as_millis()
            )
        });
        match next {
            Some(part) => {
                *state = State {
                    part,
                    since: Instant::now(),
                    told: false,
                    done: false,
                }
            }
            None => state.done = true,
        }
        drop(state);
        self.state.1.notify_all();
        if let Some(line) = late {
            (self.log)(&line);
        }
    }
}

impl Drop for HangWatch {
    fn drop(&mut self) {
        self.end_part(None);
    }
}

fn watch(state: &(Mutex<State>, Condvar), limit: Duration, log: &Log) {
    let (lock, wake) = state;
    let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
    while !state.done {
        if state.told {
            state = wake.wait(state).unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        let left = limit.saturating_sub(state.since.elapsed());
        if !left.is_zero() {
            state = wake
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        }
        state.told = true;
        let line = format!(
            "SEVERE: {} has not ended after {} ms and holds up the end of the stream",
            state.part,
            state.since.elapsed().as_millis()
        );
        drop(state);
        log(&line);
        state = lock.lock().unwrap_or_else(PoisonError::into_inner);
    }
}

/// Joins `thread` for at most `limit`. One still running then is named in the log and left to end
/// on its own, so it may hold only what it owns or shares. True once it has ended.
pub fn join_within(
    thread: JoinHandle<()>,
    name: &str,
    limit: Duration,
    log: impl Fn(&str),
) -> bool {
    let deadline = Instant::now() + limit;
    while !thread.is_finished() {
        if Instant::now() >= deadline {
            log(&format!(
                "SEVERE: {name} did not end within {} ms; it is left behind",
                limit.as_millis()
            ));
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    if thread.join().is_err() {
        log(&format!("{name} panicked"));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_part_that_hangs_is_named_while_it_hangs_and_when_it_ends() {
        let (tell, told) = mpsc::channel();
        let watch =
            HangWatch::with_limit("a quick part", Duration::from_millis(200), move |line| {
                let _ = tell.send(line.to_owned());
            });
        watch.next("closing the decoder");
        let hanging = told.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            hanging.contains("closing the decoder has not ended"),
            "{hanging}"
        );
        watch.next("the sound");
        let ended = told.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            ended.starts_with("closing the decoder ended after"),
            "{ended}"
        );
        drop(watch);
    }

    #[test]
    fn parts_that_end_in_time_leave_no_line() {
        let (tell, told) = mpsc::channel();
        let watch = HangWatch::with_limit("one", Duration::from_secs(60), move |line| {
            let _ = tell.send(line.to_owned());
        });
        watch.next("two");
        drop(watch);
        // The channel closes once the watch's thread is gone too.
        assert_eq!(
            told.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_thread_that_does_not_end_is_named_and_left() {
        let (release, released) = mpsc::channel::<()>();
        let stuck = std::thread::spawn(move || {
            let _ = released.recv();
        });
        let lines = std::cell::RefCell::new(Vec::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_owned());
        assert!(!join_within(
            stuck,
            "the clock sampler",
            Duration::from_millis(30),
            log
        ));
        assert!(lines.borrow()[0].contains("the clock sampler did not end"));
        drop(release);
        assert!(join_within(
            std::thread::spawn(|| {}),
            "a quick one",
            Duration::from_secs(10),
            log
        ));
        assert_eq!(lines.borrow().len(), 1);
    }
}
