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

/// Decision for a Live Activity "Leave" intent carrying `token`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeaveDecision {
    /// Invalid (zero) token: ignore completely.
    Ignore,
    /// Stale activity, stream already ended, killed/fresh process, or a later stream:
    /// only dismiss the matching activity and leave Nightjar untouched.
    EndActivityOnly,
    /// Matches the active stream: leave the stream (keeping the game running) and end its activity.
    LeaveStream,
}

#[cfg(target_os = "ios")]
fn random_stream_token() -> u64 {
    loop {
        let token = u64::from_ne_bytes(nightjar_core::http::crypto::random::<8>());
        if token != 0 {
            return token;
        }
    }
}

#[derive(Default)]
pub(crate) struct Phone {
    last: Option<(Status, Instant)>,
    pub(crate) in_stream: bool,
    /// Fresh random non-zero token for the current stream's Live Activity.
    /// Carries no game title, PC name, pairing data or identifier.
    active_token: Option<u64>,
    /// Previous stream's token, so the next stream never collides with it.
    previous_token: u64,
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
    #[cfg(target_os = "ios")]
    fn report(&mut self, status: Status, private: bool, now: Instant) -> Option<(Status, u64)> {
        self.report_with(status, private, now, random_stream_token)
    }

    fn report_with(
        &mut self,
        status: Status,
        private: bool,
        now: Instant,
        mut next_token: impl FnMut() -> u64,
    ) -> Option<(Status, u64)> {
        self.in_stream = status != Status::Idle;
        let status = if private { Status::Idle } else { status };
        if status == Status::Idle {
            if let Some(old) = self.active_token.take() {
                self.previous_token = old;
            }
            if self.last.is_some_and(|(last, _)| last == Status::Idle) {
                return None;
            }
            self.last = Some((Status::Idle, now));
            return Some((Status::Idle, 0));
        }
        if self.active_token.is_none() && status == Status::Playing {
            let mut token = next_token();
            while token == 0 || token == self.previous_token {
                token = next_token();
            }
            self.active_token = Some(token);
        }
        if let Some((last, sent)) = self.last
            && last == status
            && (matches!(last, Status::Idle | Status::Background)
                || now.duration_since(sent) < Duration::from_secs(60))
        {
            return None;
        }
        let token = self.active_token.unwrap_or(0);
        self.last = Some((status, now));
        Some((status, token))
    }

    /// Decide whether a Live Activity "Leave" press for `token` should end the running stream.
    pub(crate) fn decide_activity_leave(
        &mut self,
        token: u64,
        stale: bool,
        app_has_stream: bool,
        now: Instant,
    ) -> LeaveDecision {
        if token == 0 {
            return LeaveDecision::Ignore;
        }
        if stale || !app_has_stream || self.active_token != Some(token) {
            return LeaveDecision::EndActivityOnly;
        }
        self.previous_token = token;
        self.active_token = None;
        self.in_stream = false;
        self.last = Some((Status::Idle, now));
        LeaveDecision::LeaveStream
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
        if let Some((change, token)) = self.iphone.report(state, private, Instant::now()) {
            crate::ios_bridge::launcher::stream_activity(change as i32, token);
        }
    }

    /// Leave the stream matching `token` from the expanded Dynamic Island or Lock Screen.
    /// Returns true if a live stream or reconnect attempt was ended for this token.
    pub(crate) fn leave_from_activity(&mut self, token: u64, backgrounded: bool) -> bool {
        let has_stream = self.streaming.is_some()
            || self
                .attempts
                .current()
                .is_some_and(|c| c.plan().reconnecting);
        if self
            .iphone
            .decide_activity_leave(token, false, has_stream, Instant::now())
            != LeaveDecision::LeaveStream
        {
            return false;
        }
        if let Some((streaming, _)) = self.streaming.as_mut() {
            // The Live Activity button cannot ask before quitting the game, so it leaves the
            // stream and keeps the game running even if "Quit game when I leave" is on.
            streaming.keep_game_on_leave = true;
            self.finish_stream_exit(crate::stream::Exit::User);
        } else if self
            .attempts
            .current()
            .is_some_and(|c| c.plan().reconnecting)
        {
            self.command(crate::ui::Command::CancelConnect);
        }
        if backgrounded {
            self.ui_feedback.suspend_for_stream();
            crate::private_networks::background(
                self.streaming.is_some() || self.attempts.is_busy(),
            );
        }
        self.window_changed = true;
        true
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
        let (state, token) = phone.report_with(Playing, false, now, || 42).unwrap();
        assert_eq!((state, token), (Playing, 42));
        assert_eq!(
            phone.report_with(Background, false, now, || 99),
            Some((Background, 42))
        );
        assert_eq!(phone.report_with(Background, false, later, || 99), None);
        assert_eq!(
            phone.report_with(Reconnecting, false, later, || 99),
            Some((Reconnecting, 42))
        );
        assert_eq!(
            phone.report_with(Idle, false, later, || 99),
            Some((Idle, 0))
        );
        assert!(!phone.in_stream);
    }

    #[test]
    fn activity_follows_one_stream_and_ends_on_leave_or_pin_lock() {
        use Status::*;
        let mut phone = Phone::default();
        let start = Instant::now();
        let mut next = [0u64, 11, 11, 22, 33].into_iter();
        let mut next_token = || next.next().unwrap();
        assert_eq!(
            phone.report_with(Idle, false, start, &mut next_token),
            Some((Idle, 0))
        );
        assert_eq!(phone.report_with(Idle, false, start, &mut next_token), None);
        // Zero is skipped; the first stream gets 11.
        assert_eq!(
            phone.report_with(Playing, false, start, &mut next_token),
            Some((Playing, 11))
        );
        assert_eq!(
            phone.report_with(Playing, false, start, &mut next_token),
            None
        );
        let later = start + Duration::from_secs(60);
        assert_eq!(
            phone.report_with(Playing, false, later, &mut next_token),
            Some((Playing, 11))
        );
        for (change, want) in [
            (Reconnecting, 11),
            (Playing, 11),
            (Background, 11),
            (Playing, 11),
            (Idle, 0),
        ] {
            assert_eq!(
                phone.report_with(change, false, later, &mut next_token),
                Some((change, want))
            );
        }
        assert!(!phone.in_stream);
        assert_eq!(
            phone.report_with(Playing, true, later, &mut next_token),
            None
        );
        assert!(phone.in_stream);
        // Previous token 11 is skipped; the next stream gets 22.
        assert_eq!(
            phone.report_with(Playing, false, later, &mut next_token),
            Some((Playing, 22))
        );
        assert_eq!(
            phone.report_with(Playing, true, later, &mut next_token),
            Some((Idle, 0))
        );
    }

    #[test]
    fn activity_leave_only_ends_its_own_live_stream() {
        use LeaveDecision::*;
        use Status::*;
        let now = Instant::now();

        // Killed / freshly started app has no active stream: only dismiss the old activity.
        let mut fresh = Phone::default();
        assert_eq!(fresh.decide_activity_leave(0, false, false, now), Ignore);
        assert_eq!(
            fresh.decide_activity_leave(0x1234, false, false, now),
            EndActivityOnly
        );

        // First stream starts with token 101.
        let mut phone = Phone::default();
        let (_, t1) = phone.report_with(Playing, false, now, || 101).unwrap();
        assert_eq!(t1, 101);
        // Stale activity never ends a live stream.
        assert_eq!(
            phone.decide_activity_leave(t1, true, true, now),
            EndActivityOnly
        );
        assert!(phone.in_stream);
        // Wrong/old token never ends the current stream.
        assert_eq!(
            phone.decide_activity_leave(999, false, true, now),
            EndActivityOnly
        );
        assert!(phone.in_stream);
        // Matching live token leaves the stream once, and a repeat press is harmless.
        assert_eq!(
            phone.decide_activity_leave(t1, false, true, now),
            LeaveStream
        );
        assert!(!phone.in_stream);
        assert_eq!(
            phone.decide_activity_leave(t1, false, false, now),
            EndActivityOnly
        );

        // A second stream starts with a fresh token != t1; pressing the old t1 ends nothing.
        let mut seq = [101u64, 202].into_iter();
        let (_, t2) = phone
            .report_with(Playing, false, now, || seq.next().unwrap())
            .unwrap();
        assert_eq!(t2, 202);
        assert_eq!(
            phone.decide_activity_leave(t1, false, true, now),
            EndActivityOnly
        );
        assert!(phone.in_stream);
        // Reconnecting and background keep the same token t2 and still accept Leave.
        assert_eq!(
            phone.report_with(Background, false, now, || 303),
            Some((Background, t2))
        );
        assert_eq!(
            phone.report_with(Reconnecting, false, now, || 303),
            Some((Reconnecting, t2))
        );
        assert_eq!(
            phone.decide_activity_leave(t2, false, true, now),
            LeaveStream
        );
        assert!(!phone.in_stream);

        // Stream ended on its own before the press arrived: only dismiss the activity.
        let (_, t3) = phone.report_with(Playing, false, now, || 303).unwrap();
        assert_eq!(phone.report_with(Idle, false, now, || 404), Some((Idle, 0)));
        assert_eq!(
            phone.decide_activity_leave(t3, false, false, now),
            EndActivityOnly
        );
    }
}
