//! Where a launch's time went: on the host from the request to the first picture that left, on the
//! client from Play to the first frame its decoder took. Each side logs one line per stream, so a
//! slow start shows which step was slow, and two builds can be compared step by step.

use std::{
    fmt::Write as _,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Steps kept per launch. A launch has about 25; a client that repeats its handshake adds more.
const STEPS: usize = 64;

#[derive(Debug)]
struct Step {
    name: &'static str,
    at: Duration,
    took: Took,
}

#[derive(Clone, Copy, Debug)]
enum Took {
    /// Something that happened, such as a request's arrival.
    Moment,
    Running,
    For(Duration),
}

#[derive(Debug)]
struct Inner {
    began: Instant,
    steps: Vec<Step>,
    finished: bool,
}

/// One launch's steps. Shared by the threads that work on it; steps may overlap.
#[derive(Debug)]
pub struct Timeline(Mutex<Inner>);

impl Default for Timeline {
    fn default() -> Self {
        Self::since(Instant::now())
    }
}

impl Timeline {
    /// A timeline whose launch request arrived at `began`.
    pub fn since(began: Instant) -> Self {
        Self(Mutex::new(Inner {
            began,
            steps: Vec::new(),
            finished: false,
        }))
    }

    /// How long ago the launch request arrived.
    pub fn elapsed(&self) -> Duration {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .began
            .elapsed()
    }

    /// The step's place in the list, if it was taken.
    fn add(&self, name: &'static str, began: Instant, took: Took) -> Option<usize> {
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.finished || inner.steps.len() >= STEPS {
            return None;
        }
        let at = began.saturating_duration_since(inner.began);
        inner.steps.push(Step { name, at, took });
        Some(inner.steps.len() - 1)
    }

    /// Runs `work` as the step `name`. The first picture may come before it ends.
    pub fn step<T>(&self, name: &'static str, work: impl FnOnce() -> T) -> T {
        let began = Instant::now();
        let place = self.add(name, began, Took::Running);
        let result = work();
        let took = began.elapsed();
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // `finish` empties the list for good.
        if let Some(step) = place.and_then(|place| inner.steps.get_mut(place)) {
            step.took = Took::For(took);
        }
        drop(inner);
        result
    }

    /// A step that began at `began` and took `took`, measured by its caller.
    pub fn took(&self, name: &'static str, began: Instant, took: Duration) {
        self.add(name, began, Took::For(took));
    }

    /// Something that happened now.
    pub fn mark(&self, name: &'static str) {
        self.add(name, Instant::now(), Took::Moment);
    }

    /// The host finishes this launch only once a first picture has left
    /// the video sender. Starting a worker or accepting PLAY is not enough.
    pub fn first_picture_sent(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .finished
    }

    /// The first picture is out: the milliseconds since the start, and the steps in the order
    /// they began, as `name=at+took`, `name=at+running` or `name=at`, in milliseconds. `None`
    /// when it was before.
    pub fn finish(&self) -> Option<(u64, String)> {
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if std::mem::replace(&mut inner.finished, true) {
            return None;
        }
        let total = inner.began.elapsed().as_millis() as u64;
        let mut steps = std::mem::take(&mut inner.steps);
        drop(inner);
        steps.sort_by_key(|step| step.at);
        let mut line = String::new();
        for step in steps {
            if !line.is_empty() {
                line.push(' ');
            }
            let _ = write!(
                line,
                "{}={}",
                step.name.replace(' ', "_"),
                step.at.as_millis()
            );
            let _ = match step.took {
                Took::Moment => Ok(()),
                Took::Running => write!(line, "+running"),
                Took::For(took) => write!(line, "+{}", took.as_millis()),
            };
        }
        Some((total, line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn overlapping_steps_are_listed_in_the_order_they_began() {
        let began = Instant::now();
        let timeline = Timeline::since(began);
        // The display ends, and so is recorded, before the limiter that began first.
        timeline.took("display", began + ms(4), ms(300));
        timeline.took("frame limiter", began + ms(3), ms(389));
        timeline.add("play", began + ms(500), Took::Moment);
        let (_, line) = timeline.finish().unwrap();
        assert_eq!(line, "frame_limiter=3+389 display=4+300 play=500");
    }

    #[test]
    fn a_step_the_first_picture_overtakes_is_listed_as_running() {
        let timeline = Timeline::since(Instant::now() + ms(60_000));
        timeline.step("frame limiter", || {
            timeline.step("display", || ());
            assert_eq!(
                timeline.finish().unwrap().1,
                "frame_limiter=0+running display=0+0"
            );
        });
        assert!(timeline.0.lock().unwrap().steps.is_empty());
    }

    #[test]
    fn a_launch_is_reported_once_and_takes_nothing_after_it() {
        let timeline = Timeline::default();
        assert_eq!(timeline.step("reply", || 7), 7);
        assert!(!timeline.first_picture_sent());
        assert!(timeline.finish().is_some());
        assert!(timeline.first_picture_sent());
        // A stream runs for hours after its first picture.
        timeline.mark("teardown");
        assert!(timeline.finish().is_none());
        assert!(timeline.0.lock().unwrap().steps.is_empty());
    }

    #[test]
    fn a_client_that_repeats_requests_cannot_grow_it_without_end() {
        let timeline = Timeline::default();
        for _ in 0..1000 {
            timeline.mark("describe");
        }
        let (_, line) = timeline.finish().unwrap();
        assert_eq!(line.split(' ').count(), STEPS);
    }

    #[test]
    fn a_step_older_than_the_request_counts_from_it() {
        let began = Instant::now();
        let timeline = Timeline::since(began + ms(50));
        timeline.took("early", began, ms(10));
        assert_eq!(timeline.finish().unwrap().1, "early=0+10");
    }
}
