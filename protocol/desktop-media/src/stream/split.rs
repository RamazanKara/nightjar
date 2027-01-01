//! A stream's part in split screen (`nightjar_policy::split_screen`, `docs/split-screen.md`): two
//! streams from two PCs in one window, each drawn straight into its half of the window's back
//! buffer, and the window presented once.
//!
//! One side presents: its [`Streaming::present`] runs as it does alone, with its pacing, V-Sync or
//! VRR, phase lock, Frame Warp and the checks around the present. The other side draws inside that
//! present, after the first side's picture and before the overlay ([`Streaming::draw_split_side`]),
//! through the same drawing as a stream alone ([`Streaming::draw_picture`]): its own plane pass,
//! upscaler, 3D LUT and HDR conversion, into its own half. Nothing is copied that a stream alone
//! would not copy, and the window stays one opaque image the size of the screen, which a
//! compositor can scan out as it would one stream's.
//!
//! The side that presents draws a frame whenever either side has a picture due
//! ([`Streaming::split_due`]), so each side's picture goes out at the first present after it is
//! due, as a stream's alone does. Each side reports its phase against the one display, so two PCs
//! that take phase lock both time their frames to the same refresh.

use super::render::Shown;
use super::*;

/// Where a side of a split screen draws, set by the app before each frame.
#[derive(Clone, Copy, PartialEq)]
pub struct SplitView {
    /// The side's half of the window, in the window's pixels (`split_screen::side_rects`).
    pub area: SDL_FRect,
    /// For the side that draws second: whether the frame the presenting side cleared writes PQ
    /// (`present::VideoOnly`), which its plane pass then writes too.
    pub pq_target: bool,
    /// For the side that presents: whether the other side's picture draws with the plane pass, so
    /// the frame may still be video only.
    pub other_draws_planes_direct: bool,
    /// This side presents the window.
    pub presents: bool,
    /// For the side that does not present: when the presenting side's next present is due and
    /// how far apart they come, µs and ns, which its phase lock aims at under VRR
    /// ([`Streaming::split_clock`]).
    pub clock: Option<(i64, i64)>,
}

/// A side's split screen state.
#[derive(Default)]
pub(super) struct SplitState {
    pub(super) view: Option<SplitView>,
    /// A split screen panel over the streams (the screen selector) takes the keys and controllers:
    /// nothing goes to this side's PC until it closes ([`Streaming::set_split_input_held`]).
    pub(super) input_held: bool,
    /// The Control Center shows this side while the other side's controllers drive it: this
    /// side's controllers play on ([`Streaming::set_split_pads_play`]).
    pub(super) pads_play: bool,
    /// The picture this side drew into the presenting side's frame, until that present went out
    /// ([`Streaming::split_presented`]).
    frame: Option<present::Pending>,
    /// When this side began drawing it.
    begin_us: u64,
    /// The presenting side's last present: when it went out and came back, or None if it was
    /// refused (the last one still waited for the display).
    pub(super) last_flip: Option<Option<(u64, u64)>>,
    /// The side that presents: the other side has not shown its first picture yet, so a frame is
    /// drawn for it even while the window is minimized.
    pub(super) other_waits: bool,
    /// Display planes (KMS): how the screen is cut and this side's half, while this side presents
    /// and its planes may hold both sides (`kms_scanout::SplitWish`).
    pub(super) planes: Option<(
        nightjar_policy::split_screen::Layout,
        nightjar_policy::split_screen::Side,
    )>,
}

/// A side's half of the CRTC of `area`, with its picture fitted into it as `viewport` fits a
/// picture into a screen: the planes' viewport for a split screen side.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn half_viewport(
    picture: (i32, i32),
    area: (i32, i32),
    (layout, side): (
        nightjar_policy::split_screen::Layout,
        nightjar_policy::split_screen::Side,
    ),
    scaling: config::VideoScaling,
    top: bool,
) -> (f32, f32, f32, f32) {
    let r = nightjar_policy::split_screen::side_rects(area, layout)[side.index()];
    let v = viewport(picture, (r.w, r.h), scaling, top);
    (v.x + r.x as f32, v.y + r.y as f32, v.w, v.h)
}

/// Where a stream's picture fits in an `output` of the window's size: the whole window, or the
/// side's half. Its origin, then its size.
pub(super) fn area(state: Option<&SplitState>, output: (i32, i32)) -> ((f32, f32), (i32, i32)) {
    match state.and_then(|state| state.view) {
        Some(view) => (
            (view.area.x, view.area.y),
            (view.area.w.round() as i32, view.area.h.round() as i32),
        ),
        None => ((0.0, 0.0), output),
    }
}

/// The window's rectangle for a side's half, as SDL draws into it.
pub fn view_rect(rect: nightjar_policy::split_screen::Rect) -> SDL_FRect {
    SDL_FRect {
        x: rect.x as f32,
        y: rect.y as f32,
        w: rect.w as f32,
        h: rect.h as f32,
    }
}

/// What split screen decides about a side's stream, in place of its settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub size: (u32, u32),
    pub native_scale: u32,
    pub bitrate_kbps: u32,
    /// The player set that bitrate in the stream ([`super::LaunchPlan::bitrate_before_manual`]).
    pub bitrate_before_manual: Option<u32>,
    pub window_mode: config::WindowMode,
}

impl Shape {
    /// A stream of `size` pixels at 100%.
    pub fn new(size: (u32, u32), bitrate_kbps: u32, window_mode: config::WindowMode) -> Self {
        Self {
            size,
            native_scale: 100,
            bitrate_kbps,
            bitrate_before_manual: None,
            window_mode,
        }
    }

    /// What `settings` stream with.
    pub fn of(settings: &config::Settings) -> Self {
        Self {
            size: (settings.width, settings.height),
            native_scale: settings.native_scale,
            bitrate_kbps: settings.bitrate_kbps,
            bitrate_before_manual: None,
            window_mode: settings.window_mode,
        }
    }

    /// What a stream started with `plan` has, to give it back later.
    pub fn of_plan(plan: &super::LaunchPlan) -> Self {
        Self {
            bitrate_before_manual: plan.bitrate_before_manual,
            ..Self::of(&plan.settings)
        }
    }

    /// Every other setting stays the side's own.
    pub fn give(self, settings: &mut config::Settings) {
        (settings.width, settings.height) = self.size;
        settings.native_scale = self.native_scale;
        settings.bitrate_kbps = self.bitrate_kbps;
        settings.window_mode = self.window_mode;
    }
}

impl super::LaunchPlan {
    /// A reconnect with another shape: a bitrate or a quality step carried over from the stream
    /// before was for the old one, and so was a bitrate the player set in it.
    pub fn take_shape(&mut self, shape: Shape) {
        shape.give(&mut self.settings);
        self.bitrate_before_manual = shape.bitrate_before_manual;
        self.resume_bitrate_kbps = None;
        self.resume_quality = None;
    }
}

/// The window mode for two sides that share the window: Fullscreen would take the display to the
/// mode nearest one side's half.
pub fn shared_window_mode(mode: config::WindowMode) -> config::WindowMode {
    match mode {
        config::WindowMode::Fullscreen => config::WindowMode::Borderless,
        mode => mode,
    }
}

impl Streaming {
    /// Split screen on display planes (KMS): this side presents in its half (`layout`, `side`)
    /// and its planes may take the other side's pictures too; None for a side that does not
    /// present, or a stream alone. Planes held for another arrangement let the display go, and
    /// the renderer draws until the next picture takes them again.
    pub fn set_split_planes(
        &mut self,
        renderer: *mut SDL_Renderer,
        planes: Option<(
            nightjar_policy::split_screen::Layout,
            nightjar_policy::split_screen::Side,
        )>,
    ) {
        if let Some(state) = self.split.as_mut() {
            state.planes = planes;
        }
        #[cfg(target_os = "linux")]
        {
            let wish = planes.map(|(layout, side)| kms_scanout::SplitWish { layout, side });
            let was = self.kms_engaged();
            if let Some(kms) = self.kms.as_mut() {
                kms.set_split(wish);
            }
            if was && !self.kms_engaged() {
                self.scanout_changed(renderer, true);
                self.needs_redraw = true;
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = renderer;
    }

    /// This side's planes arrangement, while it presents on display planes.
    pub(super) fn split_planes(
        &self,
    ) -> Option<(
        nightjar_policy::split_screen::Layout,
        nightjar_policy::split_screen::Side,
    )> {
        self.split.as_ref().and_then(|state| state.planes)
    }

    /// Split screen on display planes: the other side's newest due picture goes on this side's
    /// second plane, in the next commit, instead of being drawn. Returns whether the planes hold
    /// the other side (then nothing draws it); false leaves it to be drawn by the renderer.
    #[cfg(target_os = "linux")]
    pub fn split_planes_peer(&mut self, other: &mut Streaming) -> bool {
        let Some((layout, side)) = self.split_planes() else {
            return false;
        };
        if !self
            .kms
            .as_ref()
            .is_some_and(kms_scanout::Scanout::takes_peer)
        {
            return false;
        }
        let now = session::now_us();
        let overdue = other.skipped.take_due(now);
        let (picture, mut dropped) = other.pacer.take_due(now);
        let (picture, replaced) =
            present::take_over_kept(picture, &mut other.skipped_picture, overdue);
        dropped += replaced;
        other.window.dropped_pacing += dropped;
        other
            .shared
            .counters
            .replaced
            .fetch_add(u64::from(dropped), Ordering::Relaxed);
        let Some(p) = picture.filter(|p| !p.decoded.picture.is_taken()) else {
            // Nothing new: the plane keeps the picture it shows.
            return true;
        };
        let hdr = other
            .texture
            .scanout_hdr(&p.decoded)
            .is_ok_and(|hdr| hdr.is_some());
        let (scaling, top) = (other.settings.video_scaling, other.settings.align_video_top);
        let ready_us = p.decoded.ready_us;
        let Some(kms) = self.kms.as_mut() else {
            return false;
        };
        let result = kms.prepare_peer(p, hdr, |picture, area| {
            half_viewport(picture, area, (layout, side.other()), scaling, top)
        });
        match result {
            Ok(()) => {
                other.unshown.shown();
                other.first_frame = true;
                other.window.shown += 1;
                other.doctor.shown(0, ready_us, now);
                self.needs_redraw = true;
                true
            }
            Err(_) => {
                self.add_toast(tr("Video planes are unavailable; the stream is drawn by the renderer. The log says why."));
                self.needs_redraw = true;
                false
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn split_planes_peer(&mut self, _other: &mut Streaming) -> bool {
        false
    }

    /// Puts this stream in its half of a split screen, or (None) back over the whole window.
    pub fn set_split_view(&mut self, view: Option<SplitView>) {
        let current = self.split.as_ref().and_then(|state| state.view);
        let moved = current.map(|v| v.area) != view.map(|v| v.area);
        match (&mut self.split, view) {
            (Some(state), Some(view)) => state.view = Some(view),
            (slot @ None, Some(view)) => {
                *slot = Some(SplitState {
                    view: Some(view),
                    ..SplitState::default()
                })
            }
            (slot, None) => {
                if let Some(frame) = slot.take().and_then(|state| state.frame) {
                    self.skipped_picture.get_or_insert(frame);
                }
            }
        }
        if view.is_some()
            && let Some(sync) = self.clipboard_sync.as_mut()
        {
            sync.beside_another_pc();
        }
        if moved {
            // The picture moves or grows: draw it again where it now is, and let input follow it.
            self.mobile.last_video_rect = None;
            self.needs_redraw = true;
        }
    }

    /// While the window is minimized or hidden both sides rest together (`render::unseen`): this
    /// one, which presents, draws no frame that could take the other's pictures. Returns whether
    /// they do.
    pub fn split_rests(&mut self, renderer: *mut SDL_Renderer, other: &mut Streaming) -> bool {
        if let Some(state) = self.split.as_mut() {
            state.other_waits = !other.first_frame;
        }
        other.rests_unseen(renderer, self.draws_unseen())
    }

    /// While the screen selector is up it takes the keys and controllers: they wait for the main
    /// loop instead of leaving for this side's PC from the input filter.
    pub fn set_split_input_held(&mut self, held: bool) {
        self.split.get_or_insert_with(Default::default).input_held = held;
        if held {
            self.close_remote_pointer();
        }
    }

    /// Whether a split screen panel holds this side's input ([`Self::set_split_input_held`]).
    pub fn split_input_held(&self) -> bool {
        self.split.as_ref().is_some_and(|state| state.input_held)
    }

    /// The Control Center shows this side, opened and driven by the other side's controllers:
    /// this side's own keep playing meanwhile, where a menu of its own would hold them.
    pub fn set_split_pads_play(&mut self, play: bool) {
        if play || self.split.is_some() {
            self.split.get_or_insert_with(Default::default).pads_play = play;
        }
    }

    /// Whether this side's controllers play on under the Control Center
    /// ([`Self::set_split_pads_play`]).
    pub fn split_pads_play(&self) -> bool {
        self.split.as_ref().is_some_and(|state| state.pads_play)
    }

    /// Split screen's one Control Center goes from this side to `other`, open throughout: this
    /// side's menu ends and the other's begins, without giving the pointer back to a game between
    /// the two, which would hide the cursor that clicked and move it. The pointer goes back where
    /// it was before the Control Center opened once it closes. False while a page that waits for
    /// this side's PC keeps it here.
    pub fn hand_menu_to(&mut self, other: &mut Streaming, window: *mut SDL_Window) -> bool {
        if !self.menu_visible || self.session_page_busy {
            return false;
        }
        self.menu_visible = false;
        self.end_menu_pages(window);
        self.text_field.apply(window, false);
        let captured = self
            .overlay_capture
            .set_menu(false, false, self.curtain_down())
            .unwrap_or(false);
        // The menu that stands in for this PC's cursor is gone: it draws its own again.
        self.sync_cursor_mode(window);
        other.menu_visible = true;
        other.menu_turn.goes_on(&mut self.menu_turn);
        other.refresh_host_audio();
        other.text_field.apply(window, true);
        // Only what was captured before is kept: nothing is captured while the menu is up.
        let _ = other
            .overlay_capture
            .set_menu(true, captured, other.curtain_down());
        self.needs_redraw = true;
        other.needs_redraw = true;
        true
    }

    /// Split screen takes this side's input for the selector or a question, or its keyboard for the
    /// other side's Control Center: nothing stays pressed on its PC, whose releases it would not
    /// hear of. `pads`: the controllers too.
    pub fn split_let_go(&mut self, pads: Option<&mut Gamepads>) {
        match pads {
            Some(pads) => {
                self.raise_all_keys_with_pad_mask(pads.active_mask());
                if !self.audio_only() {
                    self.session.input(|q| pads.release(q));
                }
            }
            None => self.raise_all_keys(),
        }
    }

    /// The window's focus, for the side that does not present, as the window's own events tell
    /// the one that does: its sound follows it, and its controllers let go without it.
    pub fn split_follow_focus(&mut self, focused: bool, pads: &mut Gamepads) {
        if std::mem::replace(&mut self.focused, focused) != focused {
            self.audio_follows_focus(focused);
            if !focused {
                self.controllers_lost(pads);
            }
        }
        // As `sync_deck_imu` does for the side that presents, also after a menu or a pause.
        pads.set_feedback_allowed(self.rumble_allowed());
    }

    /// The other side's stream ended on the window both share, and this one plays on beside its
    /// reconnect: what a stream's end lets go of ([`Streaming::finish`]) is still this stream's.
    /// `captured`: the keyboard and mouse were in this side's game.
    pub fn keep_window(&mut self, window: *mut SDL_Window, captured: bool) {
        crate::sdl::alt_f4_to_host(!self.facts.controllers_only);
        crate::sdl::keep_screen_awake(true);
        // The end took an HDR stream's metadata off the window: this one's goes out again.
        #[cfg(target_os = "linux")]
        {
            self.swapchain_hdr_metadata = None;
        }
        if captured {
            // SAFETY: a live window.
            let focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
            if focused {
                self.set_capture(window, true);
            } else {
                self.capture_on_focus();
            }
        }
        self.needs_redraw = true;
    }

    /// The half this stream draws in, if it shares the window.
    pub fn split_view(&self) -> Option<SplitView> {
        self.split.as_ref().and_then(|state| state.view)
    }

    /// Whether this side has a picture due or a redraw to make, so the presenting side draws a
    /// frame for it now.
    pub fn split_due(&self, now_us: u64) -> bool {
        self.needs_redraw
            || self.skipped_picture.is_some()
            || self.pacer.next_due().is_some_and(|due| due <= now_us)
            || self.skipped.due_us().is_some_and(|due| due <= now_us)
    }

    /// The presenting side's present clock, for the other side's phase lock: its next picture's
    /// due time (or a frame after its last present) and its frame period.
    pub fn split_clock(&self) -> Option<(i64, i64)> {
        let period_us = self.pacer.frame_us();
        if period_us == 0 {
            return None;
        }
        let next = self
            .pacer
            .next_due()
            .or_else(|| self.flip_guard.last_flip_us.map(|at| at + period_us))?;
        Some((next as i64, period_us as i64 * 1000))
    }

    /// Whether this side's current picture draws with the plane pass.
    pub fn split_draws_planes_direct(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.texture.draws_planes_direct();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Whether the frame this side cleared writes PQ (`present::VideoOnly`).
    pub fn split_pq_target(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.texture.pq_target();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Draws this side's newest due picture, or its last one again, into its half of the frame
    /// the other side presents: taken from its pacer, uploaded and drawn as a stream alone draws
    /// it, but without a present of its own. Called from the presenting side's overlay pass, after
    /// its picture and before the overlay. Returns whether it drew.
    pub fn draw_split_side(&mut self, renderer: *mut SDL_Renderer) -> bool {
        if self.split_view().is_none() || self.exit.is_some() || self.check_render_device_lost() {
            return false;
        }
        // The planes are the presenting side's: the renderer shows this side's pictures.
        if self.reported_on_planes != self.kms_usable() {
            self.send_display_caps(renderer);
        }
        let now = session::now_us();
        let overdue = self.skipped.take_due(now);
        let (picture, mut dropped) = self.pacer.take_due(now);
        let (mut picture, replaced) =
            present::take_over_kept(picture, &mut self.skipped_picture, overdue);
        dropped += replaced;
        self.window.dropped_pacing += dropped;
        self.shared
            .counters
            .replaced
            .fetch_add(u64::from(dropped), Ordering::Relaxed);
        let will_freshly_upload = picture.as_ref().is_some_and(|p| {
            let already_uploaded =
                p.uploaded && self.uploaded_epoch == self.texture.destroy_epoch();
            !already_uploaded && !p.decoded.picture.is_taken()
        });
        self.prepare_color_lut(
            renderer,
            will_freshly_upload
                .then(|| picture.as_ref().map(|p| &p.decoded))
                .flatten(),
            false,
            will_freshly_upload,
        );
        let mut fresh = false;
        let mut failed = false;
        if let Some(p) = &mut picture {
            self.sample_phase(renderer, p, now);
            if p.uploaded && self.uploaded_epoch != self.texture.destroy_epoch() {
                p.uploaded = false;
            }
            if p.uploaded {
                self.unshown.shown();
            } else if p.decoded.picture.is_taken() {
                failed = true;
            } else if self.texture.upload_take(renderer, &mut p.decoded) {
                p.uploaded = true;
                self.uploaded_epoch = self.texture.destroy_epoch();
                self.frame_gen_uploaded(p.decoded.number);
                fresh = true;
                self.unshown.shown();
                self.first_frame = true;
            } else {
                failed = true;
                if let Some(p) = picture.take() {
                    self.handle_upload_failure(&p);
                }
            }
        }
        if failed {
            picture = None;
        }
        let refresh_hz = self.active_refresh_hz();
        if let Some(warp) = self.frame_warp.as_mut() {
            if let Some(p) = &picture {
                warp.picture(p.decoded.number, p.decoded.ready_us);
            }
            warp.set_refresh_hz(refresh_hz);
            self.texture.warp = warp.draw();
        }
        self.needs_redraw = false;
        // SAFETY: the presenting side's renderer, live on this thread, mid-frame.
        unsafe { self.draw_picture(renderer, fresh, false) };
        if let Some(state) = self.split.as_mut() {
            if let Some(stale) = state.frame.take() {
                // A frame drawn into a present that never told us how it went.
                self.skipped_picture.get_or_insert(stale);
            }
            state.frame = picture;
            state.begin_us = now;
        }
        true
    }

    /// Around the other side's present: this side's controllers are read, and leave from the
    /// input filter, as they do around a stream's own present (`direct_motion`), by this side's
    /// rules. Its controllers are on loan to the filter for that time.
    pub fn split_beside(&self, window: *mut SDL_Window, presenting: bool) {
        self.direct_motion
            .presenting(presenting.then(|| self.direct_rules(window)));
    }

    /// The presenting side's last present, for the other side's [`Streaming::split_presented`]:
    /// when it went out and came back, or None if the display refused it.
    pub fn split_last_flip(&mut self) -> Option<Option<(u64, u64)>> {
        self.split.as_mut().and_then(|state| state.last_flip.take())
    }

    /// After the present that carried this side's picture: counts it as shown, or keeps it to
    /// show at the next present when the display refused that one.
    pub fn split_presented(&mut self, flip: Option<(u64, u64)>) {
        let Some(state) = self.split.as_mut() else {
            return;
        };
        let Some(p) = state.frame.take() else {
            return;
        };
        let begin_us = state.begin_us;
        match flip {
            Some((issued_us, returned_us)) => self.record_shown(
                p,
                Shown {
                    begin_us,
                    issued_us,
                    returned_us,
                    scan: None,
                    flip: Default::default(),
                    to_glass: false,
                    kms_displayed: false,
                },
            ),
            None => self.skipped_picture = Some(p),
        }
    }
}

impl Streaming {
    /// The bitrate split screen gives this side, as the share slider moves: asked of the PC at
    /// once where it changes the bitrate during a stream, and kept for a reconnect either way.
    pub fn set_split_bitrate(&mut self, kbps: u32) {
        self.plan.settings.bitrate_kbps = kbps;
        self.settings.bitrate_kbps = kbps;
        if self.bitrate_kbps != kbps {
            self.bitrate_kbps = kbps;
            self.set_bitrate(kbps);
        }
    }

    /// Another sound output for this side, by its name (empty: the system's default). The sound
    /// moves there at once, and stays there when the side reconnects.
    pub fn set_audio_output(&mut self, name: &str) {
        for settings in [&mut self.plan.settings, &mut self.settings] {
            settings.audio_output_device = name.to_owned();
        }
        self.output_picked(name);
        *lock(&self.shared.audio_output_picked) = Some(name.to_owned());
    }

    /// Another microphone for this side, by its name (empty: the system's default). A muted one
    /// stays muted: the new one opens once it is not.
    pub fn set_microphone_device(&mut self, name: &str, pads: &mut Gamepads) {
        for settings in [&mut self.plan.settings, &mut self.settings] {
            settings.mic_input_device = name.to_owned();
        }
        self.mute_microphone(self.microphone_muted, pads);
    }

    /// Split screen began beside this stream: it reconnects in its half, at its share of the
    /// bitrate, with every other setting as it streamed.
    pub fn take_split_size(&mut self, shape: Shape) {
        self.take_shape(shape);
        self.exit = Some(Exit::Reconnect);
    }

    /// The other side ended: this one reconnects with the whole screen, and every other setting
    /// as it streamed.
    pub fn take_whole_screen(&mut self, shape: Shape) {
        self.take_shape(shape);
        self.set_split_view(None);
        self.exit = Some(Exit::Reconnect);
    }

    /// What this side reconnects with, once it does.
    pub fn take_shape(&mut self, shape: Shape) {
        self.plan.take_shape(shape);
        shape.give(&mut self.settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neither_side_takes_the_display_to_a_mode_for_half_a_screen() {
        use config::WindowMode as M;
        assert_eq!(shared_window_mode(M::Fullscreen), M::Borderless);
        for kept in [M::Borderless, M::Windowed, M::Space] {
            assert_eq!(shared_window_mode(kept), kept);
        }
    }

    #[test]
    fn the_side_left_gets_the_whole_screen_and_keeps_the_rest() {
        let half = config::Settings {
            width: 958,
            height: 1080,
            native_scale: 50,
            bitrate_kbps: 10_000,
            fps: 90,
            window_mode: config::WindowMode::Borderless,
            ..Default::default()
        };
        let mut whole = half.clone();
        Shape::new((1920, 1080), 20_000, config::WindowMode::Fullscreen).give(&mut whole);
        assert_eq!((whole.width, whole.height), (1920, 1080));
        assert_eq!((whole.native_scale, whole.bitrate_kbps), (100, 20_000));
        assert_eq!(whole.window_mode, config::WindowMode::Fullscreen);
        assert_eq!(whole.fps, half.fps);
        // And back to what it was, its scale too.
        Shape::of(&half).give(&mut whole);
        assert_eq!(Shape::of(&whole), Shape::of(&half));
    }

    #[test]
    fn a_stream_alone_fits_the_whole_window() {
        assert_eq!(area(None, (1920, 1080)), ((0.0, 0.0), (1920, 1080)));
        let empty = SplitState::default();
        assert_eq!(area(Some(&empty), (1920, 1080)), ((0.0, 0.0), (1920, 1080)));
    }

    #[test]
    fn a_sides_picture_fits_its_half_of_the_planes() {
        use nightjar_policy::split_screen::{Layout, Side};
        let (x, y, w, h) = half_viewport(
            (958, 1080),
            (1920, 1080),
            (Layout::SideBySide, Side::Second),
            config::VideoScaling::default(),
            false,
        );
        assert_eq!((x, y, w, h), (962.0, 0.0, 958.0, 1080.0));
        let (x, y, w, h) = half_viewport(
            (1920, 538),
            (1920, 1080),
            (Layout::TopBottom, Side::First),
            config::VideoScaling::default(),
            false,
        );
        assert_eq!((x, y, w, h), (0.0, 0.0, 1920.0, 538.0));
    }

    #[test]
    fn a_side_fits_its_half() {
        use nightjar_policy::split_screen::{Layout, side_rects};
        let [_, second] = side_rects((3840, 2160), Layout::SideBySide);
        let state = SplitState {
            view: Some(SplitView {
                area: view_rect(second),
                pq_target: false,
                other_draws_planes_direct: false,
                presents: false,
                clock: None,
            }),
            ..SplitState::default()
        };
        assert_eq!(
            area(Some(&state), (3840, 2160)),
            ((1924.0, 0.0), (1916, 2160))
        );
    }
}
