//! Main-loop frame scheduling (`WaitSchedule`), egui frame draw dispatch, post-frame command
//! execution, and TV VRAM box-art LRU texture eviction.

use std::sync::Arc;
use std::time::{Duration, Instant};

use nightjar_desktop_config::strings::notice_shown;
use nightjar_desktop_ui::hosts_model::Art;
use nightjar_desktop_ui::ui::{Dialog, HdrCalibrationNotice, Screen, View, WakingView};
use nightjar_policy::http::AppRole;

use super::{App, MAX_COVER_TEXTURES, MAX_WIDE_TEXTURES};

impl<'a> App<'a> {
    fn wait_schedule(&self, now: Instant) -> WaitSchedule {
        WaitSchedule {
            background: self.background,
            dirty: self.dirty,
            has_input: !self.input.is_empty(),
            has_waker: crate::sdl::has_waker(),
            repaint_at: self.repaint_at,
            toast_until: self
                .overlay
                .toast
                .as_ref()
                .map(|(text, at)| *at + notice_shown(text)),
            shortcut_at: self.overlay.shortcut_held.as_ref().map(|p| p.deadline()),
            streaming: self.streaming(),
            launcher_awake_until: self.launcher_awake_until,
            in_controller_test: self.in_controller_test(),
            curtain_down: self.curtain_down(),
            streaming_input: self.streaming_input(),
            mouse_tick_in: self.pads.mouse_next_tick_in(now),
            combo_due_in: self.pads.combo_due_in(now),
            guide_check_until: self.guide_check_until,
            nav_repeat_in: self.nav_repeat.next(now),
            hold_ok_until: self.held_ok.until(),
            clock_probe_in: self.overlay.telemetry.as_ref().and_then(|_| {
                self.running
                    .as_ref()?
                    .media
                    .telemetry
                    .next_probe_in(nightjar_core::session::now_us())
            }),
            overlay_sampling: self.stream_shows.overlay || self.overlay.open,
            overlay_sample_at: self.overlay.sample.map(|(at, ..)| at),
            hdr_cal_flush_at: self.hdr_calibration_due(),
        }
    }

    /// How long the main loop may wait for an SDL event: computed from the nearest active
    /// deadline so idle launcher/streaming sleeps cleanly instead of polling at 250 Hz.
    pub fn wait_ms(&self) -> i32 {
        let now = Instant::now();
        self.wait_schedule(now).wait_ms(now)
    }

    /// Whether to draw this round: driven by dirty state, queued input, egui's scheduled
    /// `repaint_at` deadline, or an active Controller Test — never redrawing an idle launcher at
    /// 60 FPS or static overlays at 10 Hz.
    pub fn needs_frame(&mut self) -> bool {
        // There is no frame to consume pointer motion while another app covers us.
        if self.background {
            self.input.clear();
        }
        let in_controller_test = self.in_controller_test();
        should_draw_frame(
            self.background,
            &mut self.dirty,
            !self.input.is_empty(),
            &mut self.repaint_at,
            in_controller_test,
            Instant::now(),
        )
    }

    /// Whether the TV's video shows through the window. Remote Input has none; on-TV HDR
    /// calibration draws its 10-bit PQ test pattern on the NDL video plane underneath.
    pub fn transparent(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.role != AppRole::InputOnly)
            || self.hdr_cal.active()
    }

    /// The input gathered since the last frame.
    pub fn take_input(&mut self) -> Vec<egui::Event> {
        self.keyboard.take_pending();
        std::mem::take(&mut self.input)
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        nightjar_desktop_ui::theme::set_over_video(
            ui.ctx(),
            self.streaming() || self.hdr_cal.active(),
        );
        self.points_per_pixel = 1.0 / ui.ctx().pixels_per_point().max(0.01);
        if self.streaming() {
            self.draw_curtain(ui);
            self.draw_overlay(ui.ctx());
            return;
        }
        if self.launcher.screen == Screen::HdrCalibration && !self.hdr_cal.active() {
            if self.launcher.hdr_calibration_notice == HdrCalibrationNotice::None {
                crate::hdr_calibration::paint_waiting(ui.ctx());
            } else {
                let pattern = self.launcher.hdr_calibration.pattern();
                crate::hdr_calibration::paint_sdr_fallback(ui.ctx(), &pattern);
            }
        }
        let view = View {
            hosts: &self.model,
            pads: &self.pads_view,
            connecting: self.connecting.as_ref().map(|c| c.view.clone()),
            waking: self
                .waking
                .host()
                .map(|id| WakingView::new(self.host_name(id))),
        };
        self.launcher.reconnecting = self.connecting.as_ref().is_some_and(|c| c.recovering);
        self.launcher
            .set_pointer_context(ui.ctx(), Default::default());
        let previous = self.launcher.screen;
        let commands = self.launcher.ui(ui, view);
        if let nightjar_desktop_ui::ui::Screen::Apps(id) = previous
            && previous != self.launcher.screen
            && let Some(uuid) = self.uuid_of(id)
        {
            self.hosts.close_library(&uuid);
            use nightjar_desktop_ui::hosts_model::Apps;
            if let Some(host) = self.model.get_mut(id)
                && matches!(host.apps, Apps::Loading)
            {
                host.apps = Apps::NotLoaded;
            }
        }
        if self.launcher.clicked {
            // The stream's Control Center uses this same egui context.
            nightjar_desktop_ui::ui::safe_area::set_mobile_context(ui.ctx(), Default::default());
        }
        self.commands.extend(commands);
    }

    /// Carries out what the last frame's interface asked for, updates egui's next repaint
    /// deadline, and enforces the TV's VRAM cover texture cap.
    pub fn after_frame(&mut self, outcome: crate::gfx::FrameOutcome) {
        self.repaint_at = if outcome.repaint_delay > Duration::from_secs(3600) {
            None
        } else {
            Instant::now().checked_add(outcome.repaint_delay)
        };
        self.keyboard.after_frame(self.sdl, outcome.text_field);
        if !self.streaming() {
            self.art_frame += 1;
            for texture in nightjar_desktop_ui::hosts_model::covers_noted(&self.egui) {
                self.art_used.insert(texture, self.art_frame);
            }
            let wide_goes = nightjar_desktop_ui::hosts_model::wide_goes(&self.egui);
            if std::mem::take(&mut self.art_landed) || wide_goes {
                self.evict_covers(if wide_goes { 0 } else { MAX_WIDE_TEXTURES });
            }
        }
        let commands = std::mem::take(&mut self.commands);
        if !commands.is_empty() {
            self.dirty = true;
            for command in commands {
                self.command(command);
            }
        }
        if self.pending_replace.is_some()
            && !matches!(self.launcher.dialog, Dialog::ConfirmReplace { .. })
        {
            self.pending_replace = None;
        }
        self.sync_hdr_calibration();
    }

    /// Drops distant `Art::Ready` textures back to `Art::Dropped` when the TV holds more than
    /// [`MAX_COVER_TEXTURES`] covers or `most_wide` wide pictures.
    fn evict_covers(&mut self, most_wide: usize) {
        let mut covers = Vec::new();
        for (at, host) in self.model.list.iter().enumerate() {
            let own = host.art.iter().map(|art| (false, art));
            let cards = host.card_art.art.iter().map(|art| (true, art));
            for (card, (&app, art)) in own.chain(cards) {
                if let Art::Ready(texture) = art {
                    let used = self.art_used.get(&texture.id()).copied().unwrap_or(0);
                    covers.push((used, at, app, texture.id(), card));
                }
            }
        }
        let mut wide = Vec::new();
        for (at, host) in self.model.list.iter().enumerate() {
            for (&app, art) in host.hero_art.iter() {
                if let Art::Ready(texture) = art {
                    let used = self.art_used.get(&texture.id()).copied().unwrap_or(0);
                    wide.push((used, at, app, texture.id()));
                }
            }
        }
        let live_art: std::collections::HashSet<egui::TextureId> = covers
            .iter()
            .map(|c| c.3)
            .chain(wide.iter().map(|c| c.3))
            .collect();
        self.art_used.retain(|id, _| live_art.contains(id));
        if wide.len() > most_wide {
            wide.sort_unstable_by_key(|&(used, at, app, _)| (used, at, app));
            let most = wide.len() - most_wide;
            for (used, at, app, texture) in wide.into_iter().take(most) {
                if used >= self.art_frame {
                    break;
                }
                let host = &mut self.model.list[at];
                Arc::make_mut(&mut host.hero_art).insert(app, Art::Dropped);
                self.art_used.remove(&texture);
            }
        }
        if covers.len() > MAX_COVER_TEXTURES {
            covers.sort_unstable_by_key(|&(used, at, app, ..)| (used, at, app));
            let mut count = covers.len();
            for (used, at, app, texture, card) in covers {
                if count <= MAX_COVER_TEXTURES || used >= self.art_frame {
                    break;
                }
                let host = &mut self.model.list[at];
                let art = if card {
                    &mut host.card_art.art
                } else {
                    &mut host.art
                };
                Arc::make_mut(art).insert(app, Art::Dropped);
                self.art_used.remove(&texture);
                count -= 1;
            }
        }
        let mut live = std::collections::HashSet::new();
        for host in &self.model.list {
            let wide = host.hero_art.values().chain(host.card_art.art.values());
            for art in host.art.values().chain(wide) {
                if let Art::Ready(texture) = art {
                    live.insert(texture.id());
                }
            }
        }
        nightjar_desktop_ui::ambient::retain_covers(&self.egui, |id| live.contains(&id));
    }
}

/// Inputs driving the main loop's next sleep budget (`App::wait_ms`).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WaitSchedule {
    pub(super) background: bool,
    pub(super) dirty: bool,
    pub(super) has_input: bool,
    pub(super) has_waker: bool,
    pub(super) repaint_at: Option<Instant>,
    pub(super) toast_until: Option<Instant>,
    pub(super) shortcut_at: Option<Instant>,
    pub(super) streaming: bool,
    pub(super) launcher_awake_until: Option<Instant>,
    pub(super) in_controller_test: bool,
    pub(super) curtain_down: bool,
    pub(super) streaming_input: bool,
    /// Until the next 250 Hz controller-mouse tick, or `None` when inactive.
    pub(super) mouse_tick_in: Option<Duration>,
    /// Until a pending button-combination chord window or tap expires, or `None` when idle.
    pub(super) combo_due_in: Option<Duration>,
    pub(super) guide_check_until: Option<Instant>,
    /// Until a held direction steps again.
    pub(super) nav_repeat_in: Option<Duration>,
    pub(super) hold_ok_until: Option<Instant>,
    pub(super) clock_probe_in: Option<Duration>,
    pub(super) overlay_sampling: bool,
    pub(super) overlay_sample_at: Option<Instant>,
    pub(super) hdr_cal_flush_at: Option<Instant>,
}

impl WaitSchedule {
    pub(super) fn wait_ms(&self, now: Instant) -> i32 {
        let mut wait = if self.has_waker {
            Duration::from_millis(200)
        } else {
            Duration::from_millis(50)
        };
        if self.background {
            return duration_to_wait_ms(wait);
        }
        if self.dirty || self.has_input {
            return 0;
        }
        let mut cap = |d: Duration| wait = wait.min(d);
        if let Some(at) = self.repaint_at {
            cap(at.saturating_duration_since(now));
        }
        if let Some(until) = self.toast_until {
            cap(until.saturating_duration_since(now));
        }
        if let Some(until) = self.hold_ok_until {
            cap(until.saturating_duration_since(now));
        }
        if let Some(at) = self.shortcut_at {
            cap(at.saturating_duration_since(now));
        }
        if !self.streaming
            && let Some(until) = self.launcher_awake_until
        {
            cap(until.saturating_duration_since(now));
        }
        if let Some(next) = self.nav_repeat_in {
            cap(next);
        }
        if let Some(at) = self.hdr_cal_flush_at {
            cap(at.saturating_duration_since(now));
        }
        if self.in_controller_test {
            cap(Duration::from_millis(16));
        }
        if self.streaming {
            if self.curtain_down {
                cap(Duration::from_millis(50));
            }
            if self.streaming_input {
                if let Some(next) = self.mouse_tick_in {
                    // SDL waits whole milliseconds. Rounding 3.99 down to 3 would wake
                    // twice per tick, first too early to send any input.
                    cap(Duration::from_millis(
                        next.as_nanos().div_ceil(1_000_000) as u64
                    ));
                }
                if let Some(next) = self.combo_due_in {
                    cap(Duration::from_millis(
                        next.as_nanos().div_ceil(1_000_000) as u64
                    ));
                }
                if self.guide_check_until.is_some_and(|until| now < until) {
                    cap(Duration::from_millis(20));
                }
            }
            if let Some(next) = self.clock_probe_in {
                cap(Duration::from_millis(
                    next.as_nanos().div_ceil(1_000_000) as u64
                ));
            }
            if self.overlay_sampling {
                match self.overlay_sample_at {
                    Some(at) => {
                        cap(Duration::from_secs(1)
                            .saturating_sub(now.saturating_duration_since(at)));
                    }
                    None => cap(Duration::ZERO),
                }
            }
        }
        duration_to_wait_ms(wait)
    }
}

/// Decides whether the main loop should render a frame now, clearing `dirty` and `repaint_at`.
pub(super) fn should_draw_frame(
    background: bool,
    dirty: &mut bool,
    has_input: bool,
    repaint_at: &mut Option<Instant>,
    in_controller_test: bool,
    now: Instant,
) -> bool {
    if background {
        return false;
    }
    let repaint_due = repaint_at.is_some_and(|at| now >= at);
    if *dirty || has_input || repaint_due || in_controller_test {
        *dirty = false;
        *repaint_at = None;
        return true;
    }
    false
}

/// Converts a sleep duration to milliseconds for `SDL_WaitEventTimeout`, rounding sub-millisecond
/// non-zero durations up to 1 ms so timers never busy-spin for their final fraction of a ms.
pub(super) fn duration_to_wait_ms(d: Duration) -> i32 {
    if d.is_zero() {
        0
    } else {
        d.as_millis().clamp(1, i32::MAX as u128) as i32
    }
}

/// Only the launch curtain can still draw a poster, and with `wide` the wide art until
/// [`release_wide`]. Dropped entries keep their version so the launcher asks the disk cache
/// for just the pictures it shows on return.
pub(super) fn trim_stream_art(
    model: &mut super::UiHosts,
    ctx: &egui::Context,
    playing: (u64, i32),
    wide: bool,
) {
    let mut curtain = Vec::new();
    for host in &mut model.list {
        for (&app, art) in Arc::make_mut(&mut host.art) {
            if (host.id, app) == playing {
                if let Art::Ready(texture) = art {
                    curtain.push(texture.id());
                }
            } else if matches!(art, Art::Ready(_) | Art::Loading) {
                *art = Art::Dropped;
            }
        }
        for (&app, art) in Arc::make_mut(&mut host.hero_art) {
            if wide && (host.id, app) == playing {
                if let Art::Ready(texture) = art {
                    curtain.push(texture.id());
                }
            } else if matches!(art, Art::Ready(_) | Art::Loading) {
                *art = Art::Dropped;
            }
        }
        for art in Arc::make_mut(&mut host.card_art.art).values_mut() {
            if matches!(art, Art::Ready(_) | Art::Loading) {
                *art = Art::Dropped;
            }
        }
    }
    nightjar_desktop_ui::ambient::retain_covers(ctx, |id| curtain.contains(&id));
    nightjar_desktop_ui::ui::release_stage_art(ctx);
}

/// No curtain is down any more: gives up the wide art it stood on, also what is still on its way.
pub(super) fn release_wide(model: &mut super::UiHosts, ctx: &egui::Context, playing: (u64, i32)) {
    nightjar_desktop_ui::ui::release_stage_art(ctx);
    let Some(host) = model.get_mut(playing.0) else {
        return;
    };
    let Some(art) = Arc::make_mut(&mut host.hero_art).get_mut(&playing.1) else {
        return;
    };
    if let Art::Ready(texture) = art {
        let id = texture.id();
        nightjar_desktop_ui::ambient::retain_covers(ctx, |kept| kept != id);
    } else if !matches!(art, Art::Loading) {
        return;
    }
    *art = Art::Dropped;
}

#[cfg(test)]
mod art_tests {
    use super::*;
    use nightjar_desktop_ui::{ambient, hosts_model::Hosts};

    #[test]
    fn wait_schedule_wakes_for_pending_button_combo_deadline() {
        let now = Instant::now();
        let idle = WaitSchedule {
            has_waker: true,
            streaming: true,
            streaming_input: true,
            ..Default::default()
        };
        assert_eq!(idle.wait_ms(now), 200);

        let waiting = WaitSchedule {
            combo_due_in: Some(Duration::from_millis(50)),
            ..idle
        };
        assert_eq!(waiting.wait_ms(now), 50);
    }

    #[test]
    fn stream_releases_posters_except_the_curtain_and_back_can_read_the_same_versions() {
        let ctx = egui::Context::default();
        let mut model = Hosts::without_discovery(
            vec![Default::default(), Default::default()],
            Arc::new(|| {}),
        );
        let image = egui::ColorImage::filled([32, 48], egui::Color32::RED);
        let texture = || {
            let handle = ctx.load_texture("cover", image.clone(), egui::TextureOptions::LINEAR);
            ambient::register_prepared(
                &ctx,
                handle.id(),
                ambient::PreparedCover::from_cover(&image),
            );
            Art::Ready(handle)
        };
        for host in &mut model.list {
            host.begin_art(1, "poster");
            Arc::make_mut(&mut host.art).insert(1, texture());
            host.begin_hero_art(1, "wide");
            Arc::make_mut(&mut host.hero_art).insert(1, texture());
            host.card_art.begin(1, "card", false);
            Arc::make_mut(&mut host.card_art.art).insert(1, texture());
            host.begin_art(2, "pending");
        }
        let Art::Ready(other) = &model.list[1].art[&1] else {
            unreachable!()
        };
        let other = other.id();
        let soft = ambient::soft_texture(&ctx, other).unwrap().id();
        let playing = model.list[0].id;
        trim_stream_art(&mut model, &ctx, (playing, 1), false);
        assert!(matches!(model.list[0].art[&1], Art::Ready(_)));
        assert!(ctx.tex_manager().read().meta(other).is_none());
        assert!(ctx.tex_manager().read().meta(soft).is_none());
        assert!(ambient::soft_texture(&ctx, other).is_none());
        assert_eq!(model.list[1].begin_art(1, "").as_deref(), Some("poster"));
        for host in &mut model.list {
            assert_eq!(host.begin_art(2, "").as_deref(), Some("pending"));
            assert_eq!(host.begin_hero_art(1, "").as_deref(), Some("wide"));
            assert_eq!(host.card_art.begin(1, "", false).as_deref(), Some("card"));
        }
    }

    /// The wide art of the game that starts is there while the curtain is down and gone from the memory with it.
    #[test]
    fn wide_art_stays_for_the_curtain_and_goes_as_it_lifts() {
        let ctx = egui::Context::default();
        let mut model = Hosts::without_discovery(vec![Default::default()], Arc::new(|| {}));
        let image = egui::ColorImage::filled([64, 20], egui::Color32::RED);
        let host = &mut model.list[0];
        let id = host.id;
        let mut textures = Vec::new();
        for app in [1, 2] {
            let handle = ctx.load_texture("wide", image.clone(), egui::TextureOptions::LINEAR);
            let prepared = ambient::PreparedCover::from_cover(&image);
            ambient::register_prepared(&ctx, handle.id(), prepared);
            textures.push(handle.id());
            host.begin_hero_art(app, "wide");
            Arc::make_mut(&mut host.hero_art).insert(app, Art::Ready(handle));
        }
        let held = |at: usize| ctx.tex_manager().read().meta(textures[at]).is_some();
        trim_stream_art(&mut model, &ctx, (id, 1), true);
        assert!(matches!(model.list[0].hero_art[&1], Art::Ready(_)));
        assert!(held(0) && !held(1));
        assert!(ambient::soft_texture(&ctx, textures[0]).is_some());
        release_wide(&mut model, &ctx, (id, 1));
        assert!(matches!(model.list[0].hero_art[&1], Art::Dropped));
        assert!(!held(0));
        assert!(ambient::soft_texture(&ctx, textures[0]).is_none());

        // What comes in after the curtain has lifted is not taken.
        Arc::make_mut(&mut model.list[0].hero_art).insert(1, Art::Loading);
        trim_stream_art(&mut model, &ctx, (id, 1), true);
        assert!(matches!(model.list[0].hero_art[&1], Art::Loading));
        release_wide(&mut model, &ctx, (id, 1));
        assert!(matches!(model.list[0].hero_art[&1], Art::Dropped));
    }
}
