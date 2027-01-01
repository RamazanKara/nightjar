//! What Nightjar Root, the app for rooted TVs, does more than Nightjar (`docs/webos.md`, the Cargo
//! feature `root`): the larger receive buffer (`root_tune`) and TV game mode (`game_mode`).
//!
//! All of it happens on one thread of its own, one thing after the other, so neither a start nor
//! the interface ever waits for it. Only the thread that takes a stream down waits, for a moment:
//! the TV takes an HDR picture mode only while its decoder still shows HDR.
//!
//! The ordinary app is built without the feature: it has the same calls, which do nothing, and none
//! of the code behind them. `scripts/check_webos_package.py` checks that of both packages.

#[cfg(not(feature = "root"))]
pub use ordinary::{Rooted, Stream, access, take_over};
#[cfg(feature = "root")]
pub use worker::{Rooted, Stream, access, take_over};

/// What the thread tells the app.
#[cfg(any(feature = "root", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// Whether Homebrew Channel lets the app act as root; settings say so where it does not.
    Access(bool),
    /// TV game mode is off, but an interrupted stream left something on the TV.
    OfferRestore,
}

#[cfg(not(feature = "root"))]
mod ordinary {
    use std::path::Path;
    use std::time::Instant;

    use nightjar_desktop_config::config::Settings;
    use nightjar_desktop_ui::platform_hooks::TvRoot;

    use crate::app::Event;

    pub fn access() -> TvRoot {
        TvRoot::NotThisApp
    }

    pub fn take_over() {}

    pub struct Rooted;

    impl Rooted {
        pub fn start(_: &Path, _: &Settings, _: &std::sync::mpsc::Sender<Event>) -> Self {
            Self
        }
        pub fn settings_saved(&mut self, _: &Settings) {}
        pub fn stream(&self, _: &Settings, _: bool) -> Stream {
            Stream
        }
        pub fn no_stream_follows(&self) {}
        pub fn restore(&self) {}
        pub fn discard(&self) {}
        pub fn finish(&self, _: Instant) {}
    }

    #[derive(Default)]
    pub struct Stream;

    impl Stream {
        pub fn hdr(&mut self, _: bool) {}
        pub fn reconnects(&self) {}
        pub fn ending(&mut self) {}
        pub fn before_unload(&mut self) {}
        pub fn unloaded(&mut self) {}
    }
}

#[cfg(any(feature = "root", test))]
#[cfg_attr(not(feature = "root"), allow(dead_code))]
mod worker {
    use std::collections::VecDeque;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::time::{Duration, Instant};

    use nightjar_core::http::ClientIdentity;
    use nightjar_desktop_config::config::Settings;
    use nightjar_desktop_config::config::backup::{self, Contents};
    use nightjar_desktop_ui::platform_hooks::TvRoot;

    use super::News;
    use crate::app::{Event, send_event};
    use crate::game_mode::{GameMode, Range};
    use crate::homebrew::{self, Tv};
    use crate::root_tune::{self, PROC};
    use crate::{logf, paths};

    /// Homebrew Channel's service may still be starting, or not yet run as root, right after the TV
    /// was turned on.
    const ASK_AGAIN: [Duration; 3] = [
        Duration::from_secs(2),
        Duration::from_secs(5),
        Duration::from_secs(15),
    ];
    /// The TV follows its decoder into another picture range within a second or so. One short
    /// question each, as below.
    const RANGE_CHECKS: u32 = 15;
    const RANGE_CHECK: Duration = Duration::from_millis(150);
    /// webOS 6 and later go on to a range for low latency once the decoder plays, a moment after
    /// the stream started.
    const LOW_LATENCY_CHECKS: u32 = 5;
    const LOW_LATENCY_CHECK: Duration = Duration::from_secs(1);
    /// Looks for a change that went without an answer and came late after all.
    const LATE_CHECKS: u32 = 4;
    const LATE_CHECK: Duration = Duration::from_secs(10);
    /// The longest the end of a stream waits before its decoder stops, for what the TV only takes
    /// until then. The next start waits as well, so a stream with nothing of the kind doesn't.
    const BEFORE_UNLOAD: Duration = Duration::from_millis(1200);
    /// The longest the end of the app does, for what can only go back after that.
    const BEFORE_EXIT: Duration = Duration::from_millis(1500);

    enum Job {
        /// The player changed one.
        Switches(Switches),
        /// A stream runs with TV game mode on, and shows HDR or not.
        Stream {
            hdr: bool,
        },
        /// It ends; the TV still shows its range.
        Ending(Sender<()>),
        /// Its decoder let go of the picture, so the rest can go back.
        PutBack,
        /// A stream runs with TV game mode off. It may show the range that something the player
        /// wants back had to wait for.
        WithoutGameMode,
        /// The player's answers to [`News::OfferRestore`].
        Restore,
        Discard,
        /// The app closes and waits a moment for what is under way.
        Finish(Sender<()>),
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Switches {
        tune: bool,
        game_mode: bool,
    }

    impl Switches {
        fn of(settings: &Settings) -> Self {
            Self {
                tune: settings.webos_root_tune,
                game_mode: settings.webos_game_mode,
            }
        }
    }

    struct Jobs {
        incoming: Receiver<Job>,
        waiting: VecDeque<Job>,
    }

    impl Jobs {
        fn next(&mut self) -> Option<Job> {
            self.waiting
                .pop_front()
                .or_else(|| self.incoming.recv().ok())
        }

        /// Whether something else is to be done now, so that what is being done should stop. The
        /// switches and the end of the app wait for it instead.
        fn superseded(&mut self) -> bool {
            self.waiting.extend(self.incoming.try_iter());
            self.waiting
                .iter()
                .any(|job| !matches!(job, Job::Switches(_) | Job::Finish(_)))
        }

        fn finishing(&self) -> bool {
            self.waiting.iter().any(|job| matches!(job, Job::Finish(_)))
        }

        /// Waits `long`; false once superseded.
        fn pause(&mut self, long: Duration) -> bool {
            let until = Instant::now() + long;
            while !self.superseded() {
                match self
                    .incoming
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                {
                    Ok(job) => self.waiting.push_back(job),
                    Err(RecvTimeoutError::Timeout) => return true,
                    Err(RecvTimeoutError::Disconnected) => return false,
                }
            }
            false
        }
    }

    struct Worker {
        tv: Box<dyn Tv + Send>,
        jobs: Jobs,
        game: GameMode,
        root: Arc<AtomicBool>,
        tell: Box<dyn Fn(News) + Send>,
        /// As they are now.
        switches: Switches,
    }

    impl Worker {
        /// Asks Homebrew Channel unless it said yes before. A no is asked again the next time: it
        /// may have been installed, or have become root, since.
        fn has_root(&mut self) -> bool {
            if self.root.load(Ordering::Acquire) {
                return true;
            }
            let answer = homebrew::has_root(&*self.tv);
            let yes = answer == Some(true);
            let said = match answer {
                Some(true) => "runs as root",
                Some(false) => "is missing or has no root access",
                None => "did not answer",
            };
            logf!("root: Homebrew Channel {said}");
            self.root.store(yes, Ordering::Release);
            (self.tell)(News::Access(yes));
            if yes {
                self.begin();
            }
            yes
        }

        /// What is due as soon as the app can act as root.
        fn begin(&mut self) {
            if self.switches.tune {
                root_tune::apply(&*self.tv, &PROC);
            }
            // What the last run could not put back: it was closed or lost power mid-stream.
            if self.switches.game_mode || self.game.agreed() {
                self.game.restore(&*self.tv);
            } else {
                self.ask();
            }
        }

        /// With TV game mode off, what a stream left on the TV only goes back if the player says so.
        fn ask(&mut self) {
            if !self.game.agreed() && self.game.still_owes(&*self.tv) {
                (self.tell)(News::OfferRestore);
            }
        }

        fn run(mut self) {
            for wait in [Duration::ZERO].into_iter().chain(ASK_AGAIN) {
                if !self.jobs.pause(wait) || self.has_root() {
                    break;
                }
            }
            while let Some(job) = self.jobs.next() {
                self.work(job);
            }
        }

        fn work(&mut self, job: Job) {
            match job {
                Job::Switches(now) => {
                    let was = std::mem::replace(&mut self.switches, now);
                    let known = self.root.load(Ordering::Acquire);
                    if now.tune && !was.tune {
                        if known {
                            root_tune::apply(&*self.tv, &PROC);
                        } else {
                            self.has_root();
                        }
                    }
                    if known && was.game_mode && !now.game_mode {
                        self.ask();
                    }
                }
                Job::Stream { hdr } => self.stream(hdr),
                Job::Ending(done) => {
                    self.restore();
                    let _ = done.send(());
                }
                Job::PutBack => self.put_back(),
                Job::WithoutGameMode => {
                    if self.game.agreed() {
                        self.put_back();
                        for _ in 0..LOW_LATENCY_CHECKS {
                            if !self.game.owes()
                                || self.jobs.finishing()
                                || !self.jobs.pause(LOW_LATENCY_CHECK)
                                || !self.restore()
                            {
                                return;
                            }
                        }
                    }
                }
                Job::Restore => {
                    self.game.agree();
                    self.restore();
                }
                Job::Discard => self.game.discard(),
                Job::Finish(done) => {
                    let _ = done.send(());
                }
            }
        }

        fn stream(&mut self, hdr: bool) {
            // Already over: nothing to turn on.
            if self.jobs.superseded() || !self.has_root() {
                return;
            }
            for _ in 0..RANGE_CHECKS {
                // In HDR only the range for low latency will do, where the TV has one: from there it
                // goes back to SDR, so nothing could be put back in the range on the way there.
                let follows =
                    |range: &Range| range.hdr == hdr && (range.low_latency() || !range.hdr);
                if self.game.range(&*self.tv).is_some_and(follows) {
                    break;
                }
                if !self.jobs.pause(RANGE_CHECK) {
                    return;
                }
            }
            // A TV that never follows (an older webOS without that range, or HDR switched off in the
            // TV's own settings) gets Game mode for what it does show.
            self.turn_on();
            for _ in 0..LOW_LATENCY_CHECKS {
                if self.jobs.finishing() || !self.jobs.pause(LOW_LATENCY_CHECK) {
                    return;
                }
                if self.game.range(&*self.tv).is_some_and(Range::low_latency) {
                    self.turn_on();
                    return;
                }
            }
        }

        fn turn_on(&mut self) {
            let jobs = &mut self.jobs;
            self.game.apply(&*self.tv, &mut || !jobs.superseded());
        }

        /// Puts back what is in reach; true when something is left.
        fn restore(&mut self) -> bool {
            self.game.owes() && self.has_root() && self.game.restore(&*self.tv)
        }

        fn put_back(&mut self) {
            for _ in 0..RANGE_CHECKS {
                if !self.restore() || !self.jobs.pause(RANGE_CHECK) {
                    return;
                }
            }
            for _ in 0..LATE_CHECKS {
                if !self.game.in_doubt()
                    || self.jobs.finishing()
                    || !self.jobs.pause(LATE_CHECK)
                    || !self.restore()
                {
                    return;
                }
            }
        }
    }

    /// What the settings page says: 0 is not asked yet.
    static ACCESS: AtomicU8 = AtomicU8::new(0);

    pub fn access() -> TvRoot {
        match ACCESS.load(Ordering::Relaxed) {
            0 => TvRoot::Asking,
            1 => TvRoot::Refused,
            _ => TvRoot::Granted,
        }
    }

    pub struct Rooted {
        jobs: Sender<Job>,
        root: Arc<AtomicBool>,
        switches: Switches,
        /// [`GameMode::bound`].
        bound: Arc<AtomicBool>,
        /// A stream left the TV in Game mode for the one that follows it.
        left_on: Arc<AtomicBool>,
    }

    impl Rooted {
        pub fn start(folder: &Path, settings: &Settings, events: &Sender<Event>) -> Self {
            let events = events.clone();
            let tell = move |news| {
                if let News::Access(yes) = news {
                    ACCESS.store(1 + u8::from(yes), Ordering::Relaxed);
                }
                send_event(&events, Event::Rooted(news));
            };
            Self::with(Box::new(homebrew::Webos), folder, settings, Box::new(tell))
        }

        pub(crate) fn with(
            tv: Box<dyn Tv + Send>,
            folder: &Path,
            settings: &Settings,
            tell: Box<dyn Fn(News) + Send>,
        ) -> Self {
            let (jobs, incoming) = mpsc::channel();
            let root = Arc::new(AtomicBool::new(false));
            let game = GameMode::new(folder);
            let bound = Arc::clone(&game.bound);
            let worker = Worker {
                tv,
                jobs: Jobs {
                    incoming,
                    waiting: VecDeque::new(),
                },
                game,
                root: Arc::clone(&root),
                tell,
                switches: Switches::of(settings),
            };
            let started = std::thread::Builder::new()
                .name("root".into())
                .spawn(move || worker.run());
            if let Err(e) = started {
                logf!("root: its thread could not start: {e}");
            }
            Self {
                jobs,
                root,
                switches: Switches::of(settings),
                bound,
                left_on: Arc::default(),
            }
        }

        /// Turning the receive buffer on takes effect at once; off, when the TV restarts. TV game
        /// mode does with the next stream.
        pub fn settings_saved(&mut self, settings: &Settings) {
            let now = Switches::of(settings);
            if now != self.switches {
                self.switches = now;
                let _ = self.jobs.send(Job::Switches(now));
            }
        }

        /// A stream with a picture starts, with HDR on or off.
        pub fn stream(&self, settings: &Settings, hdr: bool) -> Stream {
            let on = settings.webos_game_mode;
            if on {
                self.left_on.store(false, Ordering::Release);
            }
            let playing = Playing {
                jobs: self.jobs.clone(),
                bound: Arc::clone(&self.bound),
                left_on: Arc::clone(&self.left_on),
                on,
                hdr,
                back: None,
            };
            playing.shows();
            Stream(Some(playing))
        }

        /// None runs and none starts: a reconnect that failed after all gives the TV back.
        pub fn no_stream_follows(&self) {
            if self.left_on.swap(false, Ordering::AcqRel) {
                let _ = self.jobs.send(Job::PutBack);
            }
        }

        pub fn restore(&self) {
            let _ = self.jobs.send(Job::Restore);
        }

        pub fn discard(&self) {
            let _ = self.jobs.send(Job::Discard);
        }

        /// Waits until the worker thread has finished every queued job.
        #[cfg(test)]
        pub(crate) fn idle(&self) {
            let (done, finished) = mpsc::channel();
            self.jobs.send(Job::Finish(done)).unwrap();
            finished.recv_timeout(Duration::from_secs(5)).expect("idle");
        }

        /// The app closes. Waits, at most until `until`, for what the last stream left to put back;
        /// what doesn't make it goes back at the next start.
        pub fn finish(&self, until: Instant) {
            self.no_stream_follows();
            if !self.root.load(Ordering::Acquire) {
                return;
            }
            let (done, finished) = mpsc::channel();
            let _ = self.jobs.send(Job::Finish(done));
            let left = until.saturating_duration_since(Instant::now());
            let _ = finished.recv_timeout(left.min(BEFORE_EXIT));
        }
    }

    /// What one stream does with the TV's settings; nothing before it started.
    #[derive(Default)]
    pub struct Stream(Option<Playing>);

    struct Playing {
        jobs: Sender<Job>,
        bound: Arc<AtomicBool>,
        left_on: Arc<AtomicBool>,
        /// Whether TV game mode is on for it.
        on: bool,
        hdr: bool,
        back: Option<Receiver<()>>,
    }

    impl Playing {
        fn shows(&self) {
            let hdr = self.hdr;
            let _ = self.jobs.send(if self.on {
                Job::Stream { hdr }
            } else {
                Job::WithoutGameMode
            });
        }
    }

    impl Stream {
        /// The stream shows HDR, or no longer does.
        pub fn hdr(&mut self, hdr: bool) {
            if let Some(playing) = &mut self.0
                && playing.hdr != hdr
            {
                playing.hdr = hdr;
                playing.shows();
            }
        }

        /// The same game goes on in a new stream: what this one changed stays, and neither waits.
        pub fn reconnects(&self) {
            if let Some(playing) = &self.0
                && playing.on
            {
                playing.left_on.store(true, Ordering::Release);
            }
        }

        /// The stream ends: the TV's settings start to go back beside the rest.
        pub fn ending(&mut self) {
            self.0
                .take_if(|playing| !playing.on || playing.left_on.load(Ordering::Acquire));
            if let Some(playing) = &mut self.0 {
                let (done, back) = mpsc::channel();
                let _ = playing.jobs.send(Job::Ending(done));
                playing.back = Some(back);
            }
        }

        /// Waits for that a moment, if something can only go back while the decoder still shows the
        /// stream's range.
        pub fn before_unload(&mut self) {
            if let Some(playing) = &mut self.0
                && playing.bound.load(Ordering::Acquire)
                && let Some(back) = playing.back.take()
                && back.recv_timeout(BEFORE_UNLOAD) == Err(RecvTimeoutError::Timeout)
            {
                logf!("game mode: the TV takes long to change back; the decoder stops now");
            }
        }

        /// The decoder let go of the picture: the rest can go back.
        pub fn unloaded(&mut self) {
            if let Some(playing) = self.0.take() {
                let _ = playing.jobs.send(Job::PutBack);
            }
        }
    }

    /// At the very first start, takes the PCs, their pairing and the settings over from Nightjar on
    /// this TV, if webOS lets this app read its folder. Otherwise the PCs are paired again.
    pub fn take_over() {
        let (from, to) = (Path::new(paths::ORDINARY_DATA), paths::data_dir());
        match take_over_from(from, &to) {
            Ok(true) => logf!("took the PCs and settings over from Nightjar"),
            Ok(false) => {}
            Err(e) => logf!("could not take the PCs and settings over from Nightjar: {e}"),
        }
    }

    /// As restoring a backup does: everything is checked first, and the files are set down whole or
    /// not at all. What a backup leaves out (the log, covers, a private network's sign-in) stays
    /// there, and so does everything that is there.
    fn take_over_from(from: &Path, to: &Path) -> Result<bool, String> {
        // One that lost power halfway has some of the files in place and the others still waiting.
        if backup::apply_pending(to).map_err(|e| e.why.to_string())? {
            return Ok(true);
        }
        let has = |folder: &Path, file: &str| folder.join(file).exists();
        if from == to
            || !has(from, "identity.json")
            || ["identity.json", "settings.json", "hosts.json"]
                .iter()
                .any(|file| has(to, file))
        {
            return Ok(false);
        }
        let backup = backup::collect(from, true, nightjar_desktop_config::VERSION, 0)
            .map_err(|e| e.to_string())?;
        let contents = Contents::parse(&backup, |identity| {
            ClientIdentity::from_pem(
                identity.unique_id.as_str(),
                &identity.certificate_pem,
                &identity.private_key_pem,
            )
            .is_ok()
        })
        .map_err(|e| format!("{e:?}"))?;
        contents.stage(to, true).map_err(|e| e.to_string())?;
        backup::apply_pending(to).map_err(|e| e.why.to_string())
    }

    #[cfg(test)]
    mod tests {
        use std::fs;
        use std::sync::mpsc::Receiver;

        use nightjar_policy::hosts::IdentityFile;
        use serde_json::json;

        use super::*;
        use crate::game_mode::fake::{FakeTv, Folder};

        fn start(
            tv: &FakeTv,
            folder: &Folder,
            game_mode: bool,
        ) -> (Rooted, Settings, Receiver<News>) {
            let settings = Settings {
                // `root_tune` has tests of its own; here it would act on this computer's /proc.
                webos_root_tune: false,
                webos_game_mode: game_mode,
                ..Settings::default()
            };
            let (tell, news) = mpsc::channel();
            let tell = Box::new(move |said| {
                let _ = tell.send(said);
            });
            let rooted = Rooted::with(Box::new(tv.clone()), &folder.0, &settings, tell);
            (rooted, settings, news)
        }

        fn soon(what: &str, is: impl Fn() -> bool) {
            let until = Instant::now() + Duration::from_secs(5);
            while !is() {
                assert!(Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn heard(news: &Receiver<News>) -> News {
            news.recv_timeout(Duration::from_secs(10))
                .expect("the thread tells the app")
        }

        /// Until the thread has nothing left to do.
        fn idle(rooted: &Rooted) {
            let (done, finished) = mpsc::channel();
            rooted.jobs.send(Job::Finish(done)).unwrap();
            finished.recv_timeout(Duration::from_secs(5)).expect("idle");
        }

        fn end(stream: &mut Stream) {
            stream.ending();
            stream.before_unload();
        }

        #[test]
        fn hdr_goes_back_before_the_decoder_stops_and_sdr_after() {
            let (folder, tv) = (Folder::new("worker"), FakeTv::new());
            let before = tv.all();
            let (rooted, settings, news) = start(&tv, &folder, true);
            assert_eq!(heard(&news), News::Access(true));
            let mut stream = rooted.stream(&settings, false);
            soon("SDR", || {
                tv.now().modes["sdr"] == "game" && tv.now().changes.len() == 3
            });
            stream.hdr(true);
            // The TV follows its decoder a little later.
            std::thread::sleep(Duration::from_millis(200));
            tv.show("hdr");
            soon("HDR", || tv.now().modes["hdr"] == "hdrGame");
            // Off and on again is no new stream: a range gets Game mode once.
            stream.hdr(false);
            tv.show("sdr");
            idle(&rooted);
            stream.hdr(true);
            tv.show("hdr");
            idle(&rooted);
            end(&mut stream);
            assert_eq!(
                tv.now().modes["hdr"],
                "hdrFilmMaker",
                "while HDR is still on"
            );
            assert_eq!(tv.now().sound, "standard");
            stream.unloaded();
            tv.show("sdr");
            rooted.finish(Instant::now() + Duration::from_secs(3));
            assert_eq!(tv.all(), before);
            assert!(!folder.file().exists());
        }

        #[test]
        fn a_stream_that_ends_at_once_leaves_the_tv_as_it_was() {
            let (folder, tv) = (Folder::new("short"), FakeTv::new());
            let before = tv.all();
            tv.now().takes = Duration::from_millis(30);
            let (rooted, settings, _news) = start(&tv, &folder, true);
            // The second one starts while the first one's settings still go back.
            for _ in 0..3 {
                let mut stream = rooted.stream(&settings, false);
                end(&mut stream);
                stream.unloaded();
            }
            idle(&rooted);
            assert_eq!(tv.all(), before);
            let mut stream = rooted.stream(&settings, false);
            soon("the last one", || tv.now().modes["sdr"] == "game");
            end(&mut stream);
            stream.unloaded();
            idle(&rooted);
            assert_eq!(tv.all(), before);
        }

        #[test]
        fn a_tv_without_root_streams_without_a_command_or_a_wait() {
            for root in [None, Some(false)] {
                let (folder, tv) = (Folder::new(&format!("none-{root:?}")), FakeTv::new());
                tv.now().root = root;
                // The fake TV fails the test on any command without root.
                let (rooted, settings, news) = start(&tv, &folder, true);
                assert_eq!(heard(&news), News::Access(false));
                tv.now().takes = Duration::from_secs(2);
                let started = Instant::now();
                let mut stream = rooted.stream(&settings, true);
                stream.hdr(false);
                end(&mut stream);
                stream.unloaded();
                rooted.finish(Instant::now() + Duration::from_secs(3));
                assert!(started.elapsed() < Duration::from_millis(500));
            }
        }

        #[test]
        fn root_that_comes_later_is_found_by_the_next_stream() {
            let (folder, tv) = (Folder::new("later"), FakeTv::new());
            tv.now().root = None;
            let (rooted, settings, news) = start(&tv, &folder, true);
            assert_eq!(heard(&news), News::Access(false));
            tv.now().root = Some(true);
            let _stream = rooted.stream(&settings, false);
            soon("Game mode", || tv.now().modes["sdr"] == "game");
            assert_eq!(heard(&news), News::Access(true));
        }

        #[test]
        fn a_slow_tv_holds_up_the_end_only_for_a_moment() {
            let (folder, tv) = (Folder::new("slow"), FakeTv::new());
            let (rooted, settings, news) = start(&tv, &folder, true);
            assert_eq!(heard(&news), News::Access(true));
            tv.show("hdrALLM");
            let mut stream = rooted.stream(&settings, true);
            soon("HDR", || tv.now().modes["hdrALLM"] == "hdrGame");
            tv.now().takes = Duration::from_millis(2500);
            let started = Instant::now();
            stream.ending();
            assert!(
                started.elapsed() < BEFORE_UNLOAD / 2,
                "these wait for nothing"
            );
            stream.before_unload();
            let took = started.elapsed();
            assert!(took >= BEFORE_UNLOAD, "it waited for the TV: {took:?}");
            assert!(took < BEFORE_UNLOAD * 2, "{took:?}");
            stream.unloaded();
            let started = Instant::now();
            rooted.finish(started + Duration::from_millis(300));
            assert!(started.elapsed() < Duration::from_millis(1000));
        }

        #[test]
        fn an_sdr_stream_ends_without_a_wait_for_a_slow_tv() {
            let (folder, tv) = (Folder::new("slow-sdr"), FakeTv::new());
            let before = tv.all();
            let (rooted, settings, _news) = start(&tv, &folder, true);
            let mut stream = rooted.stream(&settings, false);
            soon("Game mode", || tv.now().changes.len() == 3);
            tv.now().takes = Duration::from_millis(700);
            let started = Instant::now();
            end(&mut stream);
            assert!(started.elapsed() < Duration::from_millis(500));
            stream.unloaded();
            soon("all of it back", || !folder.file().exists());
            assert_eq!(tv.all(), before);
        }

        /// webOS goes on to it once the decoder plays, after the app heard that the stream started.
        #[test]
        fn a_range_for_low_latency_that_comes_a_moment_later_gets_game_mode() {
            let (folder, tv) = (Folder::new("allm"), FakeTv::new());
            let before = tv.all();
            let (rooted, settings, _news) = start(&tv, &folder, true);
            let mut stream = rooted.stream(&settings, false);
            soon("SDR", || tv.now().changes.len() == 3);
            tv.show("sdrALLM");
            soon("low latency", || tv.now().modes["sdrALLM"] == "game");
            end(&mut stream);
            assert_eq!(tv.now().modes["sdrALLM"], "vivid", "while it is still on");
            stream.unloaded();
            tv.show("sdr");
            idle(&rooted);
            assert_eq!(tv.all(), before);
        }

        /// The TV goes through the range before it, and back to SDR from the one for low latency. In
        /// the range before it nothing could be put back, after this stream or any other.
        #[test]
        fn hdr_only_changes_the_range_it_ends_in() {
            let (folder, tv) = (Folder::new("hdr-allm"), FakeTv::new());
            let before = tv.all();
            let (rooted, settings, _news) = start(&tv, &folder, true);
            let mut stream = rooted.stream(&settings, true);
            tv.show("hdr");
            std::thread::sleep(Duration::from_millis(400));
            tv.show("hdrALLM");
            soon("low latency", || tv.now().modes["hdrALLM"] == "hdrGame");
            end(&mut stream);
            stream.unloaded();
            tv.show("sdr");
            idle(&rooted);
            assert_eq!(tv.all(), before);
            assert!(!folder.file().exists());
        }

        #[test]
        fn turning_the_switch_off_leaves_what_is_left_to_the_player() {
            let (folder, tv) = (Folder::new("turned-off"), FakeTv::new());
            let before = tv.all();
            let (mut rooted, mut settings, news) = start(&tv, &folder, true);
            assert_eq!(heard(&news), News::Access(true));
            tv.show("hdrALLM");
            let mut stream = rooted.stream(&settings, true);
            soon("HDR", || tv.now().modes["hdrALLM"] == "hdrGame");
            // HDR goes off before the stream ends.
            tv.show("sdr");
            end(&mut stream);
            stream.unloaded();
            settings.webos_game_mode = false;
            rooted.settings_saved(&settings);
            assert_eq!(heard(&news), News::OfferRestore);
            let changes = tv.now().changes.len();
            tv.show("hdrALLM");
            let mut stream = rooted.stream(&settings, true);
            idle(&rooted);
            assert_eq!(tv.now().changes.len(), changes, "nothing without a yes");
            rooted.restore();
            idle(&rooted);
            assert_eq!(tv.all(), before);
            end(&mut stream);
        }

        #[test]
        fn a_reconnect_leaves_the_tv_in_game_mode_and_waits_for_nothing() {
            let (folder, tv) = (Folder::new("reconnect"), FakeTv::new());
            let before = tv.all();
            tv.show("hdrALLM");
            let (rooted, settings, _news) = start(&tv, &folder, true);
            let drops = |stream: &mut Stream| {
                tv.now().takes = Duration::from_millis(700);
                let started = Instant::now();
                stream.reconnects();
                end(stream);
                stream.unloaded();
                assert!(started.elapsed() < Duration::from_millis(500));
                tv.now().takes = Duration::ZERO;
            };
            let mut stream = rooted.stream(&settings, true);
            soon("HDR", || tv.now().changes.len() == 3);
            idle(&rooted);
            drops(&mut stream);
            let mut stream = rooted.stream(&settings, true);
            idle(&rooted);
            rooted.no_stream_follows();
            idle(&rooted);
            assert_eq!(tv.now().changes.len(), 3, "neither back nor on again");
            assert_eq!(tv.now().modes["hdrALLM"], "hdrGame");
            // The next one never comes back.
            drops(&mut stream);
            rooted.no_stream_follows();
            idle(&rooted);
            assert_eq!(tv.all(), before);
            assert!(!folder.file().exists());
        }

        #[test]
        fn with_the_switch_off_the_player_decides_about_what_was_left() {
            let left = |name: &str, range: &'static str| {
                let (folder, tv) = (Folder::new(name), FakeTv::new());
                tv.show(range);
                GameMode::new(&folder.0).apply(&tv, &mut || true);
                tv.restart();
                tv.now().changes.clear();
                (folder, tv)
            };
            let (folder, tv) = left("offer", "sdr");
            let (rooted, settings, news) = start(&tv, &folder, false);
            assert_eq!(heard(&news), News::Access(true));
            assert_eq!(heard(&news), News::OfferRestore);
            let mut stream = rooted.stream(&settings, false);
            end(&mut stream);
            stream.unloaded();
            idle(&rooted);
            assert!(tv.now().changes.is_empty(), "nothing without a yes");
            rooted.restore();
            idle(&rooted);
            assert_eq!(tv.now().modes["sdr"], "cinema");
            assert!(!folder.file().exists());

            let (folder, tv) = left("keep", "sdr");
            let (rooted, _, news) = start(&tv, &folder, false);
            assert_eq!(heard(&news), News::Access(true));
            assert_eq!(heard(&news), News::OfferRestore);
            rooted.discard();
            idle(&rooted);
            assert!(tv.now().changes.is_empty() && !folder.file().exists());

            // The player has put right what there was by hand: no question.
            let (folder, tv) = left("no-offer", "sdr");
            {
                let mut now = tv.now();
                now.modes.insert("sdr".into(), "game".into());
                now.sound = "music".into();
                now.processing
                    .values_mut()
                    .for_each(|value| *value = "low".into());
            }
            let file = json!({ "processing": { "game": { "noiseReduction": "high" } },
                "sound": "standard" });
            fs::write(folder.file(), file.to_string()).unwrap();
            let (rooted, _, news) = start(&tv, &folder, false);
            idle(&rooted);
            let said: Vec<_> = news.try_iter().collect();
            assert_eq!(said, [News::Access(true)]);
            assert!(!folder.file().exists());
        }

        /// HDR and low latency are out of the TV's reach in its menus. One yes is enough, also after
        /// the app was closed, and the next stream that shows the range gets it done.
        #[test]
        fn a_yes_also_counts_for_what_has_to_wait_for_a_stream() {
            for (range, hdr) in [("hdr", true), ("sdrALLM", false)] {
                let (folder, tv) = (Folder::new(&format!("yes-{range}")), FakeTv::new());
                // The player's own sound, so that nothing is left in the TV's reach.
                tv.now().sound = "game".into();
                let before = tv.all();
                tv.show(range);
                GameMode::new(&folder.0).apply(&tv, &mut || true);
                tv.restart();
                let (rooted, _, news) = start(&tv, &folder, false);
                assert_eq!(heard(&news), News::Access(true));
                assert_eq!(heard(&news), News::OfferRestore, "{range}");
                rooted.restore();
                idle(&rooted);
                assert!(folder.file().exists(), "{range} is out of reach");
                drop(rooted);
                let (rooted, settings, news) = start(&tv, &folder, false);
                idle(&rooted);
                let said: Vec<_> = news.try_iter().collect();
                assert_eq!(said, [News::Access(true)], "asked once");
                let _stream = rooted.stream(&settings, hdr);
                tv.show(range);
                soon("back while the stream runs", || !folder.file().exists());
                assert_eq!(tv.all(), before, "{range}");
            }
        }

        #[test]
        fn with_the_switch_on_an_interrupted_stream_is_put_right_at_the_next_start() {
            let (folder, tv) = (Folder::new("killed"), FakeTv::new());
            let before = tv.all();
            GameMode::new(&folder.0).apply(&tv, &mut || true);
            tv.restart();
            let (rooted, _, _news) = start(&tv, &folder, true);
            idle(&rooted);
            assert_eq!(tv.all(), before);
            assert!(!folder.file().exists());
        }

        fn nightjar(folder: &Folder) -> (ClientIdentity, String) {
            let identity = ClientIdentity::generate().unwrap();
            let file = IdentityFile {
                unique_id: identity.unique_id().to_owned(),
                certificate_pem: identity.certificate_pem().to_owned(),
                private_key_pem: identity.private_key_pem().to_owned(),
            };
            let file = serde_json::to_string(&file).unwrap();
            let hosts =
                json!([{ "unique_id": "pc", "name": "Den", "local_address": "192.168.1.2" }]);
            fs::write(folder.0.join("identity.json"), &file).unwrap();
            fs::write(folder.0.join("hosts.json"), hosts.to_string()).unwrap();
            fs::write(folder.0.join("settings.json"), r#"{"fps":90}"#).unwrap();
            fs::write(folder.0.join("nightjar.log"), "words").unwrap();
            (identity, file)
        }

        #[test]
        fn the_first_start_takes_pcs_and_settings_over_from_nightjar() {
            let (from, to) = (Folder::new("nightjar"), Folder::new("nightjar-root"));
            assert_eq!(
                take_over_from(&from.0, &to.0),
                Ok(false),
                "no Nightjar here"
            );
            let (_, key) = nightjar(&from);
            assert_eq!(take_over_from(&from.0, &to.0), Ok(true));
            let read = |folder: &Folder, file: &str| -> serde_json::Value {
                serde_json::from_slice(&fs::read(folder.0.join(file)).unwrap()).unwrap()
            };
            let key: serde_json::Value = serde_json::from_str(&key).unwrap();
            assert_eq!(read(&to, "identity.json"), key, "the PCs know the TV by it");
            assert_eq!(read(&to, "hosts.json")[0]["name"], "Den");
            assert_eq!(read(&to, "settings.json")["fps"], 90);
            assert!(!to.0.join("nightjar.log").exists());
            assert_eq!(read(&from, "identity.json"), key, "Nightjar keeps its own");
            // Never again: from here on this app has PCs and settings of its own.
            fs::write(to.0.join("settings.json"), r#"{"fps":60}"#).unwrap();
            fs::remove_file(to.0.join("identity.json")).unwrap();
            assert_eq!(take_over_from(&from.0, &to.0), Ok(false));
            assert_eq!(read(&to, "settings.json")["fps"], 60);
        }

        /// The files go into place one after the other. Without the key the PCs know the TV by, they
        /// would all have to be paired again.
        #[test]
        fn a_takeover_that_lost_power_halfway_is_finished_at_the_next_start() {
            let (from, to) = (Folder::new("cut"), Folder::new("cut-root"));
            let (_, key) = nightjar(&from);
            let backup = backup::collect(&from.0, true, "8.3.0", 0).unwrap();
            let contents = Contents::parse(&backup, |_| true).unwrap();
            contents.stage(&to.0, true).unwrap();
            fs::copy(from.0.join("hosts.json"), to.0.join("hosts.json")).unwrap();
            assert_eq!(take_over_from(&from.0, &to.0), Ok(true));
            let read = |name: &str| -> serde_json::Value {
                serde_json::from_slice(&fs::read(to.0.join(name)).unwrap()).unwrap()
            };
            let key: serde_json::Value = serde_json::from_str(&key).unwrap();
            assert_eq!(read("identity.json"), key);
            assert_eq!(read("settings.json")["fps"], 90);
            assert!(
                !to.0.join("restore-pending.json").exists(),
                "it has the key"
            );
        }

        #[test]
        fn a_damaged_nightjar_folder_is_not_taken_over() {
            let (from, to) = (Folder::new("damaged"), Folder::new("damaged-root"));
            nightjar(&from);
            let other = ClientIdentity::generate().unwrap();
            let mut file: serde_json::Value =
                serde_json::from_slice(&fs::read(from.0.join("identity.json")).unwrap()).unwrap();
            // A key that doesn't belong to its certificate would keep the app from starting.
            file["private_key_pem"] = json!(other.private_key_pem());
            fs::write(from.0.join("identity.json"), file.to_string()).unwrap();
            assert!(take_over_from(&from.0, &to.0).is_err());
            assert_eq!(fs::read_dir(&to.0).unwrap().count(), 0);
        }
    }
}
