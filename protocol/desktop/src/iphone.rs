//! iPhone and iPad launcher integration and private Live Activity status.

use std::time::{Duration, Instant};

use crate::apple_page_link::Destination;

/// Auto tracks Dynamic Type in UIKit points. Leave room for the narrow launcher layout and
/// landscape controls. Explicit Interface size still wins in Launcher::zoom_now.
fn text_scale(body: f32, width: f32, height: f32) -> Option<u32> {
    if ![body, width, height]
        .iter()
        .all(|n| n.is_finite() && *n > 0.0)
    {
        return None;
    }
    let fits = (width / 290.0).min(height / 260.0).clamp(1.0, 1.8);
    Some(((body / 17.0).clamp(0.85, fits) * 100.0).round() as u32)
}

/// Values shared with StreamAttributes.ContentState in Activity.swift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
enum Status {
    Idle = 0,
    Playing = 1,
    Reconnecting = 2,
    Background = 3,
}

#[derive(Default)]
pub(crate) struct Phone {
    last: Option<(Status, Instant)>,
    pub(crate) in_stream: bool,
    // Only the in-process Swift bridge can put Continue here. A URL only opens a page.
    shortcut: Option<Destination>,
}

impl Phone {
    fn receive(&mut self, number: i32, busy: bool) -> bool {
        if busy {
            self.shortcut = None;
            return false;
        }
        self.shortcut = Some(match number {
            1 => Destination::Continue,
            2 => Destination::Games,
            3 => Destination::Pcs,
            _ => return false,
        });
        true
    }

    fn take_ready(&mut self, link_waiting: bool, ready: bool) -> Option<Destination> {
        if link_waiting {
            self.shortcut = None;
        }
        ready.then(|| self.shortcut.take()).flatten()
    }

    /// Refresh the three-minute stale date sparingly while running. Neither a connection
    /// attempt nor a background callback starts an activity. The first idle clears orphans.
    fn report(&mut self, status: Status, private: bool, now: Instant) -> Option<Status> {
        self.in_stream = status != Status::Idle;
        let status = if private { Status::Idle } else { status };
        if let Some((last, sent)) = self.last
            && last == status
            && (matches!(last, Status::Idle | Status::Background)
                || now.duration_since(sent) < Duration::from_secs(60))
        {
            return None;
        }
        self.last = Some((status, now));
        Some(status)
    }
}

#[cfg(target_os = "ios")]
impl crate::App {
    /// Drain even while playing. No request should start a second stream after this one ends.
    pub(crate) fn take_shortcut(&mut self) {
        let busy = self.apple_page_link_blocked() || self.busy_for_play_link();
        if self
            .iphone
            .receive(crate::ios_bridge::take_shortcut(), busy)
        {
            self.links.take();
            self.open_play.cancel_unarmed(&mut self.launcher.dialog);
        }
    }

    /// The app PIN and any existing dialog come first. A newer link replaces the request.
    pub(crate) fn open_waiting_shortcut(&mut self) {
        if self.iphone.shortcut.is_none() {
            return;
        }
        let ready = self.launcher.can_open_link() && !self.busy_for_play_link();
        if let Some(page) = self
            .iphone
            .take_ready(self.links.waits_with(|_| true), ready)
        {
            self.open_apple_page(page);
            if page == Destination::Continue {
                self.continue_last_game();
            }
            self.window_changed = true;
        }
    }

    fn phone_status(&mut self, state: Status) {
        let private = self.launcher.pin.as_ref().is_some_and(|pin| pin.lock_on());
        if let Some(change) = self.iphone.report(state, private, Instant::now()) {
            crate::ios_bridge::launcher::stream_activity(change as i32);
        }
    }

    pub(crate) fn phone_away(&mut self, quitting: bool) {
        // Time spent suspended cannot count towards the player's chance to cancel.
        self.iphone.shortcut = None;
        self.open_play.cancel_shortcut(&mut self.launcher.dialog);
        crate::ios_bridge::launcher::detach();
        // A transfer can start in the same pass that presents the system picker.
        crate::ios_bridge::finish_in_background(!quitting && self.launcher.transfer_needs_screen());
        self.phone_status(if !quitting && self.iphone.in_stream {
            Status::Background
        } else {
            Status::Idle
        });
    }

    pub(crate) fn phone_step(&mut self) {
        use crate::ios_bridge::launcher;
        use crate::ui::Dialog;

        if let Some((stream, _)) = self.streaming.as_mut()
            && stream.mobile.awaiting_picture
            && !stream.network_lost
            && stream
                .mobile
                .resumed_at
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(1))
            && stream.toast.is_none()
        {
            stream.show_toast(crate::strings::tr("Reconnecting…"));
        }
        let status = match self.streaming.as_ref() {
            Some((stream, _)) if stream.network_lost || stream.mobile.awaiting_picture => {
                Status::Reconnecting
            }
            Some(_) => Status::Playing,
            None if self
                .attempts
                .current()
                .is_some_and(|c| c.plan().reconnecting) =>
            {
                Status::Reconnecting
            }
            None => Status::Idle,
        };
        if status != Status::Idle {
            if !self.iphone.in_stream {
                launcher::detach();
            }
            self.phone_status(status);
            return;
        }
        self.phone_status(status);
        let ready = !self.launch_pending() && !self.launcher.locked();
        let back = ready
            && self.launcher.screen != self.launcher.root()
            && matches!(self.launcher.dialog, Dialog::None)
            && !self.launcher.controllers_captured()
            && !self.gui.ctx.text_edit_focused();
        let menu = ready
            && matches!(self.launcher.dialog, Dialog::GameMenu { .. })
            && self.launcher.uses_touch_menus();
        let view = launcher::update(self.window, back, menu);
        if view.went_back && back {
            self.gui.queue_launcher_nav(egui::Key::Escape);
            self.gui.ctx.request_repaint();
        }
        let scale = text_scale(view.body, view.width, view.height);
        if scale != self.launcher.auto_zoom {
            self.launcher.auto_zoom = scale;
            self.gui.ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_foreground_shortcut_can_continue_once_after_unlock() {
        let mut phone = Phone::default();
        assert!(!phone.receive(0, false));
        assert!(phone.receive(1, false));
        assert_eq!(phone.take_ready(false, false), None);
        assert!(phone.receive(1, false));
        assert_eq!(phone.take_ready(false, true), Some(Destination::Continue));
        assert_eq!(phone.take_ready(false, true), None);
        assert!(phone.receive(1, false));
        assert!(phone.receive(2, false));
        assert_eq!(phone.take_ready(false, true), Some(Destination::Games));
        assert!(phone.receive(3, false));
        assert_eq!(phone.take_ready(false, true), Some(Destination::Pcs));
        assert!(phone.receive(1, false));
        assert_eq!(phone.take_ready(true, true), None);
        assert!(!phone.receive(1, true));
        assert_eq!(phone.take_ready(false, true), None);
        assert_eq!(Destination::parse("continue the last game"), None);
    }

    #[test]
    fn dynamic_type_tracks_the_system_and_fits_the_current_orientation() {
        assert_eq!(text_scale(17.0, 393.0, 852.0), Some(100));
        assert_eq!(text_scale(15.0, 393.0, 852.0), Some(88));
        assert_eq!(text_scale(20.0, 393.0, 852.0), Some(118));
        assert_eq!(text_scale(42.0, 320.0, 568.0), Some(110));
        assert_eq!(text_scale(42.0, 568.0, 320.0), Some(123));
        assert_eq!(text_scale(42.0, 1024.0, 768.0), Some(180));
        assert_eq!(text_scale(0.0, 0.0, 0.0), None);
    }

    #[test]
    fn background_never_heartbeats_and_disconnect_ends_even_while_reconnecting() {
        use Status::*;
        let mut phone = Phone::default();
        let now = Instant::now();
        let later = now + Duration::from_secs(181);
        assert_eq!(phone.report(Playing, false, now), Some(Playing));
        assert_eq!(phone.report(Background, false, now), Some(Background));
        assert_eq!(phone.report(Background, false, later), None);
        assert_eq!(phone.report(Reconnecting, false, later), Some(Reconnecting));
        assert_eq!(phone.report(Idle, false, later), Some(Idle));
        assert!(!phone.in_stream);
    }

    #[test]
    fn activity_follows_one_stream_and_ends_on_leave_or_pin_lock() {
        use Status::*;
        let mut phone = Phone::default();
        let start = Instant::now();
        assert_eq!(phone.report(Idle, false, start), Some(Idle));
        assert_eq!(phone.report(Idle, false, start), None);
        assert_eq!(phone.report(Playing, false, start), Some(Playing));
        assert_eq!(phone.report(Playing, false, start), None);
        let later = start + Duration::from_secs(60);
        assert_eq!(phone.report(Playing, false, later), Some(Playing));
        for change in [Reconnecting, Playing, Background, Playing, Idle] {
            assert_eq!(phone.report(change, false, later), Some(change));
        }
        assert!(!phone.in_stream);
        assert_eq!(phone.report(Playing, true, later), None);
        assert!(phone.in_stream);
        assert_eq!(phone.report(Playing, false, later), Some(Playing));
        assert_eq!(phone.report(Playing, true, later), Some(Idle));
    }
}
