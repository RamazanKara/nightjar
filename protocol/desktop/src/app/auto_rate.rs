//! One short check per visible page visit, independent of the client that starts the game.

use super::*;
use nightjar_core::http::{AppControl, Feature, HostClientCanceller};
use nightjar_policy::http::PERMISSION_LAUNCH;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

const QUIET: Duration = Duration::from_millis(600);

#[derive(Default)]
struct Cancel {
    stopped: AtomicBool,
    http: OnceLock<HostClientCanceller>,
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
    spent: bool,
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
        self.ready = None;
        if let Some(worker) = self.worker.take() {
            worker.stop();
        }
    }

    pub(crate) fn limit_wait(&self, now: Instant, timeout_ms: i32) -> i32 {
        if !self.spent
            && let Some(due) = self.ready
            && due > now
        {
            timeout_ms.min((due - now).as_millis() as i32 + 1)
        } else {
            timeout_ms
        }
    }

    fn due(&mut self, now: Instant, screen: Screen, target: Option<(u64, Option<i32>)>) -> bool {
        if self.screen != Some(screen) || self.target != target {
            self.interrupt();
            if self.screen != Some(screen) {
                self.spent = false;
            }
            self.screen = Some(screen);
            self.target = target;
        }
        target.is_some() && !self.spent && now >= *self.ready.get_or_insert(now + QUIET)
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
        if !self
            .rate_page
            .due(Instant::now(), self.launcher.screen, target)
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
        let mut settings = host
            .record
            .settings(&profiles.settings(&self.launcher.settings, net.kind(&profiles.home_wifi)));
        if let Some(game) = game
            && let Some(own) = host.record.app_settings(&game.uuid, game.id)
        {
            settings = own.apply(&settings);
        }
        self.rate_page.spent = true;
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
                let Some(plan) = stream::idle_auto_rate(&record, &settings, display, &network)
                else {
                    return;
                };
                if worker.stopped.load(Ordering::Acquire) {
                    return;
                }
                let Ok(client) = stream::host_client_for(&identity, &record, &record.address)
                else {
                    return;
                };
                let _ = worker.http.set(client.canceller());
                if !worker.stopped.load(Ordering::Acquire) {
                    client.check_auto_rate(&caps, &plan);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_cancels_the_worker_and_returning_to_the_same_pc_can_check_again() {
        let start = Instant::now();
        let mut page = Page::default();
        let pc = Screen::Apps(1);
        let target = Some((1, Some(7)));
        assert!(!page.due(start, pc, target));
        assert!(page.due(start + QUIET, pc, target));
        let running = Arc::new(Cancel::default());
        page.worker = Some(running.clone());
        page.spent = true;
        page = Page::default();
        assert!(running.stopped.load(Ordering::Acquire));
        let back = start + Duration::from_secs(90);
        assert!(!page.due(back, pc, target));
        assert!(page.due(back + QUIET, pc, target));
    }

    #[test]
    fn input_and_navigation_restart_the_delay_without_looping_on_a_spent_page() {
        let start = Instant::now();
        let mut page = Page::default();
        let pc = Screen::Apps(1);
        let target = Some((1, None));
        assert!(!page.due(start, pc, target));
        assert_eq!(
            page.limit_wait(start + Duration::from_millis(500), 250),
            101
        );
        assert!(!page.due(start + QUIET / 2, pc, target));
        page.interrupt();
        assert!(!page.due(start + QUIET, pc, target));
        assert!(page.due(start + QUIET * 2, pc, target));
        let worker = Arc::new(Cancel::default());
        page.worker = Some(worker.clone());
        page.spent = true;
        page.interrupt();
        assert!(worker.stopped.load(Ordering::Acquire));
        assert!(!page.due(start + QUIET * 3, pc, None));
        assert!(!page.due(start + Duration::from_secs(60), pc, target));
        assert!(!page.due(start + Duration::from_secs(120), pc, target));
        let next = Screen::HostDetails(2);
        let other = Some((2, None));
        assert!(!page.due(start + Duration::from_secs(121), next, other));
        assert!(page.due(start + Duration::from_secs(122), next, other));
    }
}
