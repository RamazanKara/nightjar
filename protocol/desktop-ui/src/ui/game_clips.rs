//! Game pages and the return from a stream share the PC's clip browser. Looking fetches
//! summaries only. A press on an identified clip saves one local file for the system to share.

use super::*;
use nightjar_policy::http::Feature;
use rubylight_native_api::dvr::{ClipSummary, valid_clip_id};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The host gives the recording writer three seconds on shutdown. If the first page
/// still shows only earlier saves, request one fresh page after the writer's deadline.
const FINAL_LIST: Duration = Duration::from_secs(4);
const RETURN_WINDOW: Duration = Duration::from_secs(120);

pub(super) struct Returned {
    host: u64,
    uid: String,
    certificate: String,
    title: String,
    saved: Vec<String>,
    finishing: Option<(u64, u64, usize)>,
    retry_at: Option<f64>,
    returned: Instant,
}

impl Returned {
    fn includes(&self, clip: &ClipSummary) -> bool {
        valid_clip_id(&clip.id)
            && (self.saved.contains(&clip.id)
                || self.finishing.is_some_and(|(start, end, _)| {
                    !self.title.trim().is_empty()
                        && clip.app_title == self.title
                        && (start..=end).contains(&clip.created_unix_ms)
                }))
    }
}

/// Both the PC and the current device need to allow reading and downloading a clip.
fn offered(host: &Host) -> bool {
    host.reach == Reach::Online
        && host.paired()
        && host.native.error.is_none()
        && host.info.as_ref().is_some_and(|info| {
            info.capabilities.has(Feature::StreamDvr) && info.capabilities.has(Feature::DvrDownload)
        })
}

impl Launcher {
    /// Called on stream exit. No file or network IO runs on the stream thread. When a
    /// reconnect follows, the next stream can add its ids before the launcher returns.
    pub fn remember_clips(
        &mut self,
        host: u64,
        record: &crate::config::HostRecord,
        title: &str,
        ids: &[String],
        finishing: Option<(Duration, usize)>,
    ) {
        let previous = self.returned_clips.take();
        let uid = &record.unique_id;
        let Some(certificate) = &record.server_certificate else {
            return;
        };
        if !self.has_files() || uid.is_empty() || self.locked() {
            return;
        }
        let mut saved = previous
            .filter(|r| {
                r.host == host && r.uid == *uid && r.certificate == *certificate && r.title == title
            })
            .map(|r| r.saved)
            .unwrap_or_default();
        saved.extend(ids.iter().filter(|id| valid_clip_id(id)).cloned());
        let finishing = finishing.map(|(elapsed, expected)| {
            let end = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_millis() as u64);
            let start = end.saturating_sub(elapsed.as_millis() as u64);
            (start, end.saturating_add(5_000), expected)
        });
        if saved.is_empty() && finishing.is_none() {
            return;
        }
        if saved.len() > 12 {
            saved.drain(..saved.len() - 12);
        }
        self.returned_clips = Some(Returned {
            host,
            uid: uid.to_owned(),
            certificate: certificate.to_owned(),
            title: title.to_owned(),
            saved,
            finishing,
            retry_at: None,
            returned: Instant::now(),
        });
        self.dvr_clips.close();
    }

    /// The clip browser is also available on Host Details. A changed PC, revocation or lock
    /// discards a pending share before any asynchronous completion can open another app.
    pub(super) fn poll_game_clips(
        &mut self,
        ctx: &egui::Context,
        view: &View<'_>,
        details: Option<u64>,
        commands: &mut Vec<Command>,
    ) {
        if self.locked() || !self.has_files() {
            self.returned_clips = None;
            self.dvr_clips.close();
            return;
        }
        let selected = match self.screen {
            Screen::Home => self.work_host,
            Screen::Game { host, .. }
            | Screen::HostDetails(host)
            | Screen::Apps(host)
            | Screen::Files(host)
            | Screen::UsbDevices(host)
            | Screen::HostSettings(host)
            | Screen::AppSettings(host) => Some(host),
            _ => None,
        };
        if self.returned_clips.as_ref().is_some_and(|r| {
            r.returned.elapsed() > RETURN_WINDOW
                || selected.is_some_and(|id| id != r.host)
                || view
                    .connecting
                    .as_ref()
                    .is_some_and(|c| c.host_id != r.host || c.app != r.title)
        }) {
            self.returned_clips = None;
            self.dvr_clips.close();
        }
        if view.connecting.is_some() {
            self.dvr_clips.close();
            return;
        }
        let prompt = match &self.dialog {
            Dialog::NewClips { host, .. } => Some(*host),
            _ => None,
        };
        let game = if let Screen::Game { host, app } = self.screen
            && let Some(pc) = view.hosts.get(host)
            && library::has_list_access(pc)
            && pc
                .library()
                .is_some_and(|l| l.games.iter().any(|g| g.app_id == app))
        {
            Some(host)
        } else {
            None
        };
        let returned = self.returned_clips.as_ref().map(|r| r.host);
        let target = prompt.or(returned).or(game);
        let expected = match &self.dialog {
            Dialog::NewClips {
                uid, certificate, ..
            } => Some((uid, certificate)),
            _ => self
                .returned_clips
                .as_ref()
                .map(|r| (&r.uid, &r.certificate)),
        };
        let current = target
            .and_then(|id| view.hosts.get(id))
            .filter(|pc| offered(pc))
            .filter(|pc| {
                expected.is_none_or(|(uid, certificate)| {
                    *uid == pc.record.unique_id
                        && pc.record.server_certificate.as_ref() == Some(certificate)
                        && selected.is_none_or(|id| id == pc.id)
                })
            });
        if returned.is_some() && current.is_none() {
            self.returned_clips = None;
        }
        let page = if target.is_some() {
            current.map(|pc| pc.id)
        } else {
            details.filter(|id| view.hosts.get(*id).is_some_and(offered))
        };
        if let Some(toast) = self.dvr_clips.poll(page) {
            self.toast(toast);
        }
        let Some(pc) = current else { return };
        let host = pc.id;
        if !matches!(self.dialog, Dialog::None | Dialog::NewClips { .. }) {
            self.dvr_clips.forget_share(host);
            return;
        }
        if let Some(path) = self.dvr_clips.take_share(host) {
            commands.push(Command::ShareFile(path));
        }
        if self.dvr_clips.failure_for(host).is_some() {
            self.returned_clips = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let Some(open) = self.dvr_clips.state_for(host) else {
            if let Some(recent) = self.returned_clips.as_mut()
                && recent.finishing.is_some()
            {
                recent
                    .retry_at
                    .get_or_insert(now + FINAL_LIST.as_secs_f64());
            }
            commands.push(Command::DvrClips(host));
            return;
        };
        if open.loading {
            return;
        }
        let Some(recent) = self.returned_clips.as_mut() else {
            return;
        };
        let mut ids = Vec::new();
        for clip in open.clips.iter().filter(|clip| recent.includes(clip)) {
            if !ids.contains(&clip.id) {
                ids.push(clip.id.clone());
                if ids.len() == 3 {
                    break;
                }
            }
        }
        if let Some(retry) = recent.retry_at
            && let Some((_, _, expected)) = recent.finishing
            && ids.iter().filter(|id| !recent.saved.contains(id)).count() < expected
        {
            if now < retry {
                ctx.request_repaint_after(Duration::from_secs_f64(retry - now));
            } else {
                recent.retry_at = None;
                self.dvr_clips.list(false);
            }
            return;
        }
        if let Some(recent) = self.returned_clips.take()
            && open.error.is_none()
            && !ids.is_empty()
        {
            self.ask(Dialog::NewClips {
                host,
                uid: recent.uid,
                certificate: recent.certificate,
                ids,
            });
        }
    }

    /// On a game page the list is scoped to the exact title on this PC. On return it is
    /// scoped to the ids selected from this stream only.
    pub(super) fn clip_rows(
        &mut self,
        ui: &mut Ui,
        host: u64,
        matches: impl Fn(&ClipSummary) -> bool,
    ) {
        use super::pages::{item_row, name_for_item, progress_bar};
        use super::pcs::{format_clip_duration, format_clip_timestamp};
        let Some(open) = self.dvr_clips.state_for(host) else {
            return;
        };
        let mut clips = open
            .clips
            .iter()
            .filter(|clip| valid_clip_id(&clip.id) && matches(clip))
            .take(3)
            .peekable();
        if clips.peek().is_none() {
            return;
        }
        let mut share = None;
        if !self.ios {
            ui.label(
                RichText::new(tr(
                    "Share copies a clip so you can paste it into another app.",
                ))
                .color(ON_SURFACE_VARIANT),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        }
        for clip in clips {
            let duration = format_clip_duration(clip.duration_ms);
            let stamp = format_clip_timestamp(clip.created_unix_ms);
            let size = crate::folders_page::size_text(clip.size_bytes);
            let line = if stamp.is_empty() {
                format!("{duration} · {size}")
            } else {
                format!("{duration} · {stamp} · {size}")
            };
            let saving = open.downloading.as_ref().filter(|d| d.id == clip.id);
            let response = item_row(
                ui,
                &clip.app_title,
                &line,
                *ON_SURFACE_VARIANT,
                |ui| {
                    if let Some(job) = saving {
                        let (done, total) = job.progress.get();
                        progress_bar(ui, done, total);
                    }
                },
                |ui| {
                    ui.add_enabled_ui(open.downloading.is_none(), |ui| quiet_button(ui, "Share"))
                        .inner
                },
            );
            name_for_item(ui, &response, &format!("{} · {line}", clip.app_title));
            if clicked_for(&response, (host, &clip.id)) {
                share = Some(clip.id.clone());
            }
        }
        flush_group_run(ui.ctx());
        if open.action_error.is_some() {
            ui.label(RichText::new(tr("The clip could not be saved on this device.")).color(ERROR));
        }
        if let Some(id) = share {
            self.dvr_clips.share_clip(host, &id);
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmed_clip_needs_no_clock_but_a_recording_needs_the_game_and_time() {
        let recent = Returned {
            host: 7,
            uid: "desk".into(),
            certificate: "pem".into(),
            title: "Racing Game".into(),
            saved: vec!["clip-001".into()],
            finishing: Some((101, 200, 1)),
            retry_at: None,
            returned: Instant::now(),
        };
        let mut clip = ClipSummary {
            id: "clip-001".into(),
            ..Default::default()
        };
        assert!(recent.includes(&clip));
        clip.id = "clip-002".into();
        clip.created_unix_ms = 150;
        assert!(!recent.includes(&clip));
        clip.app_title = recent.title.clone();
        assert!(recent.includes(&clip));
        for time in [100, 201] {
            clip.created_unix_ms = time;
            assert!(!recent.includes(&clip));
        }
        clip.created_unix_ms = 150;
        clip.id = "bad/path".into();
        assert!(!recent.includes(&clip));
    }
}
