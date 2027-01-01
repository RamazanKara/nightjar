//! An idle check and, after expiry and real input, one more. Launch never waits for either.

use super::*;
use nightjar_core::http::{
    AppControl, Feature, HostClientCanceller, native_api::auto_rate_check::FRESH,
};
use nightjar_policy::http::PERMISSION_LAUNCH;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

// The PC counts five seconds from arrival. Leave room for different transit times.
const COOLDOWN: Duration = Duration::from_millis(5_250);
const QUIET: Duration = Duration::from_millis(600);

#[derive(Default)]
struct Cancel {
    stopped: AtomicBool,
    finished: AtomicBool,
    http: OnceLock<HostClientCanceller>,
    requested: OnceLock<Instant>,
}

impl Cancel {
    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(client) = self.http.get() {
            client.cancel_nowait();
        }
    }
}

#[derive(Default)]
pub(crate) struct Page {
    screen: Option<Screen>,
    target: Option<(u64, Option<i32>)>,
    ready: Option<Instant>,
    spent: Option<Instant>,
    repeated: bool,
    retries: u8,
    retry_at: Option<Instant>,
    worker: Option<Arc<Cancel>>,
}

impl Drop for Page {
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.stop();
        }
    }
}

impl Page {
    pub(crate) fn interrupt(&mut self) {
        self.interrupt_at(Instant::now());
    }

    fn interrupt_at(&mut self, now: Instant) {
        self.ready = None;
        if let Some(worker) = self.worker.take() {
            // Stopping the request may itself wake the worker and mark it finished.
            let running = !worker.finished.load(Ordering::Acquire);
            worker.stop();
            // The next page may need a higher rate than a completed answer covers.
            // Carry the actual request deadline across navigation, even after success.
            self.retry_at = Some(worker.requested.get().copied().unwrap_or(now) + COOLDOWN);
            if self.retries < 2 && running {
                self.retries += 1;
                self.spent = None;
            }
        }
    }

    pub(crate) fn input(&mut self, now: Instant) {
        self.interrupt_at(now);
        if !self.repeated && self.spent.is_some_and(|at| now.duration_since(at) >= FRESH) {
            self.spent = None;
            self.repeated = true;
        }
    }

    pub(crate) fn limit_wait(&self, now: Instant, timeout_ms: i32) -> i32 {
        if self.spent.is_none()
            && let Some(due) = self.ready
            && due > now
        {
            timeout_ms.min((due - now).as_millis() as i32 + 1)
        } else {
            timeout_ms
        }
    }

    fn due(
        &mut self,
        now: Instant,
        screen: Screen,
        target: Option<(u64, Option<i32>)>,
        loading: bool,
    ) -> bool {
        let target = target.filter(|_| !loading);
        if self.screen != Some(screen) || self.target != target {
            self.interrupt_at(now);
            if self.screen != Some(screen) {
                self.spent = None;
                self.repeated = false;
                self.retries = 0;
            }
            self.screen = Some(screen);
            self.target = target;
        }
        let quiet = (now + QUIET).max(self.retry_at.unwrap_or(now));
        target.is_some() && self.spent.is_none() && now >= *self.ready.get_or_insert(quiet)
    }
}

impl App {
    pub(super) fn check_rate_when_idle(&mut self, available: bool) {
        let net = &self.launcher.network;
        let target = (available
            && !net.metered
            && !net.cellular
            && !net.data_saver
            && net.error.is_none()
            && net.unmetered_path.is_some())
        .then(|| self.launcher.rate_check_target())
        .flatten();
        let loading =
            target.is_some_and(|(id, _)| self.hosts.get(id).is_some_and(hosts::Host::library_busy));
        let now = Instant::now();
        if !self
            .rate_page
            .due(now, self.launcher.screen, target, loading)
        {
            return;
        }
        let Some((id, game)) = target else { return };
        let (Some(host), Some(identity)) = (self.hosts.get(id), self.hosts.identity()) else {
            return;
        };
        let Some(info) = host.info.as_ref() else {
            return;
        };
        if host.reach != hosts::Reach::Online
            || !host.paired()
            || host.record.https_port == 0
            || !info.capabilities.has(Feature::AutoRateCheck)
            || !info.capabilities.has_permission(PERMISSION_LAUNCH)
            || info.current_game != 0
            || info
                .current_game_uuid
                .as_ref()
                .is_some_and(|id| !id.is_empty())
        {
            return;
        }
        let game = if let Some(id) = game {
            let LaunchApp::Ready(app) = launch_target(host, id, false) else {
                return;
            };
            if app.control != AppControl::None {
                return;
            }
            Some(app)
        } else {
            None
        };
        let profiles = &self.launcher.profiles;
        let own = game
            .as_ref()
            .and_then(|app| host.record.app_profile(&app.uuid, app.id, &app.name));
        let base = profiles
            .for_game(own, None, net.kind(&profiles.home_wifi))
            .map(|p| p.apply(&self.launcher.settings));
        let mut settings = host
            .record
            .settings(base.as_ref().unwrap_or(&self.launcher.settings));
        if let Some(game) = game
            && let Some(own) = host.record.app_settings(&game.uuid, game.id)
        {
            settings = own.apply(&settings);
        }
        self.rate_page.spent = Some(now);
        if settings.bitrate_kbps != 0
            || settings.codec.is_pyrowave()
            || settings.lower_bitrate.keeps()
        {
            return;
        }
        let record = host.connect_record();
        let caps = info.capabilities.clone();
        let identity = identity.clone();
        let network = net.clone();
        let display = self.launcher.display;
        let worker = Arc::new(Cancel::default());
        self.rate_page.worker = Some(worker.clone());
        let _ = std::thread::Builder::new()
            .name("auto-bitrate".into())
            .spawn(move || {
                if let Some(plan) = stream::idle_auto_rate(&record, &settings, display, &network)
                    && !worker.stopped.load(Ordering::Acquire)
                    && let Ok(client) = stream::host_client_for(&identity, &record, &record.address)
                {
                    let _ = worker.http.set(client.canceller());
                    if !worker.stopped.load(Ordering::Acquire) {
                        let _ = worker.requested.set(Instant::now());
                        client.check_auto_rate(&caps, &plan);
                    }
                }
                worker.finished.store(true, Ordering::Release);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_game_one_second_later_waits_out_the_original_request_deadline() {
        for finished in [false, true] {
            let mut page = Page::default();
            let at = Instant::now();
            let pc = Screen::Home;
            let target = Some((1, Some(7)));
            assert!(!page.due(at, pc, target, false));
            let started = at + QUIET;
            assert!(page.due(started, pc, target, false));
            let job = Arc::new(Cancel::default());
            job.requested.set(started).unwrap();
            job.finished.store(finished, Ordering::Release);
            page.worker = Some(job);
            page.spent = Some(started);
            let open = started + Duration::from_secs(1);
            page.input(open);
            let game = Screen::Game { host: 1, app: 7 };
            assert!(!page.due(open, game, target, false));
            assert!(!page.due(started + Duration::from_millis(5_249), game, target, false));
            assert!(page.due(started + COOLDOWN, game, target, false));
            assert_eq!(page.retries, 0);
        }
    }

    #[test]
    fn touch_or_late_cover_during_the_worker_gives_back_at_most_two_tries() {
        let mut page = Page::default();
        let start = Instant::now();
        let pc = Screen::Apps(1);
        let target = Some((1, Some(7)));
        assert!(!page.due(start, pc, target, false));
        let mut now = start + QUIET;
        for attempt in 0..3 {
            assert!(page.due(now, pc, target, false));
            page.worker = Some(Arc::new(Cancel::default()));
            page.spent = Some(now);
            if attempt == 1 {
                assert!(!page.due(now, pc, target, true));
            } else {
                page.input(now);
            }
            assert!(!page.due(now, pc, target, false));
            now += COOLDOWN;
            assert!(!page.due(now - Duration::from_millis(1), pc, target, false));
        }
        assert!(!page.due(now + FRESH, pc, target, false));
    }

    #[test]
    fn library_traffic_delays_the_whole_quiet_window_and_preempts_a_worker() {
        let mut page = Page::default();
        let now = Instant::now();
        let pc = Screen::Apps(1);
        let game = Some((1, Some(7)));
        assert!(!page.due(now, pc, game, false));
        assert!(!page.due(now + QUIET, pc, game, true));
        let done = now + QUIET * 4;
        assert!(!page.due(done, pc, game, false));
        assert!(!page.due(done + QUIET - Duration::from_millis(1), pc, game, false));
        assert!(page.due(done + QUIET, pc, game, false));
        let worker = Arc::new(Cancel::default());
        page.worker = Some(worker.clone());
        page.spent = Some(done + QUIET);
        assert!(!page.due(done + QUIET, pc, game, true));
        assert!(worker.stopped.load(Ordering::Acquire));
    }

    #[test]
    fn only_real_input_after_expiry_allows_one_more_check() {
        let now = Instant::now();
        let pc = Screen::HostDetails(1);
        let target = Some((1, None));
        let mut page = Page::default();
        assert!(!page.due(now, pc, target, false));
        let first = now + QUIET;
        assert!(page.due(first, pc, target, false));
        page.spent = Some(first);
        page.input(first + FRESH - Duration::from_millis(1));
        page.interrupt(); // A refresh, redraw or focus change cannot re-arm it.
        let later = first + FRESH * 2;
        assert!(!page.due(later, pc, target, false));
        page.input(later);
        assert!(!page.due(later, pc, target, false));
        assert!(page.due(later + QUIET, pc, target, false));
        page.spent = Some(later + QUIET);
        page.input(later + FRESH * 2);
        assert!(!page.due(later + FRESH * 3, pc, target, false));
    }

    #[test]
    fn launch_cancels_the_worker_and_returning_to_the_same_pc_can_check_again() {
        let start = Instant::now();
        let mut page = Page::default();
        let pc = Screen::Apps(1);
        let target = Some((1, Some(7)));
        assert!(!page.due(start, pc, target, false));
        assert!(page.due(start + QUIET, pc, target, false));
        let running = Arc::new(Cancel::default());
        page.worker = Some(running.clone());
        page.spent = Some(start + QUIET);
        page = Page::default();
        assert!(running.stopped.load(Ordering::Acquire));
        let back = start + Duration::from_secs(90);
        assert!(!page.due(back, pc, target, false));
        assert!(page.due(back + QUIET, pc, target, false));
    }

    #[test]
    fn input_and_navigation_restart_the_delay_without_looping_on_a_spent_page() {
        let start = Instant::now();
        let mut page = Page::default();
        let pc = Screen::Apps(1);
        let target = Some((1, None));
        assert!(!page.due(start, pc, target, false));
        assert_eq!(
            page.limit_wait(start + Duration::from_millis(500), 250),
            101
        );
        assert!(!page.due(start + QUIET / 2, pc, target, false));
        page.interrupt();
        assert!(!page.due(start + QUIET, pc, target, false));
        assert!(page.due(start + QUIET * 2, pc, target, false));
        let worker = Arc::new(Cancel::default());
        worker.finished.store(true, Ordering::Release);
        page.worker = Some(worker.clone());
        page.spent = Some(start + QUIET);
        page.interrupt();
        assert!(worker.stopped.load(Ordering::Acquire));
        assert!(!page.due(start + QUIET * 3, pc, None, false));
        assert!(!page.due(start + Duration::from_secs(60), pc, target, false));
        assert!(!page.due(start + Duration::from_secs(120), pc, target, false));
        let next = Screen::HostDetails(2);
        let other = Some((2, None));
        assert!(!page.due(start + Duration::from_secs(121), next, other, false));
        assert!(page.due(start + Duration::from_secs(122), next, other, false));
    }
}
