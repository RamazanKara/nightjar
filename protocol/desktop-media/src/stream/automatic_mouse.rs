//! Automatic mouse mode's SDL side (docs/designs/30-automatic-mouse-mode.md §5.1). Once a pass it
//! applies the PC's cursor states with the window at hand and follows the PC's own moves of its
//! cursor with a warp; it switches between absolute and relative input
//! ([`Streaming::enter_relative`], [`Streaming::return_to_absolute`]), confines the local pointer
//! to the PC's clip and shows the OS cursor or the sprite as the state says. What needs no SDL is
//! `mouse_mode.rs`; the state machine is `nightjar_policy::cursor_mode`, shared with Android.
//!
//! The switch to relative input happens on the main loop, at the motion that makes it
//! (`input.rs`), never in `direct_motion`'s filter: that runs on SDL's raw input thread under its
//! filter lock, and `SDL_SetWindowRelativeMouseMode` starts and joins that thread.

use super::mouse_mode::{self, AutoMouse, Blocked, MouseLine, PointerMap, Queued, QueuedMotion};
use super::stick_mouse::{self, Reading, Seat, StickFacts};
use super::*;
use nightjar_policy::cursor_mode::{Decision, Mode, controller_follow_tolerance, echo_tolerance};
use nightjar_policy::stick_pointer::{StickPointer, position_at};

impl Streaming {
    /// Automatic mouse mode for this stream, with its setting on and a PC that reports its
    /// cursor's state on a stream that carries it; None keeps Captured (and today's toggle).
    pub(super) fn automatic_mouse_for(
        settings: &Settings,
        facts: &Facts,
        plan: &LaunchPlan,
        host_id: u64,
    ) -> Option<AutoMouse> {
        let lock = mouse_mode::take_carried_lock(host_id, plan.app.id, plan.recovery.is_some());
        let offered = settings.mouse_mode == MouseMode::Automatic
            && plan.info.capabilities.has(Feature::AutomaticMouse)
            && facts.cursor_shapes
            && facts.cursor_position
            && facts.role != AppRole::RemoteMonitor
            && !facts.controllers_only
            && plan.audio_only.is_none();
        offered.then(|| {
            let size = |v: i32| u32::try_from(v).unwrap_or(0);
            if let Some(lock) = lock {
                eprintln!("nightjar: automatic mouse: the reconnect keeps the {lock:?} lock");
            }
            AutoMouse::new((size(facts.width), size(facts.height)), lock)
        })
    }

    /// Points a notch scrolls on the PC while a flicked touch scroll may run on
    /// ([`nightjar_policy::touch_modes::TouchConfig::scroll_run_on`]).
    pub(super) fn scroll_run_on(&self) -> Option<f32> {
        let mac = self
            .plan
            .info
            .capabilities
            .evidence()
            .map(|e| e.scroll_points_per_notch as f32)
            .filter(|points| *points > 0.0);
        let held = self
            .mouse_auto
            .as_ref()
            .filter(|_| self.automatic_mouse_engaged())
            .map(|auto| auto.policy.host_wants_relative(recovery::now_ms()));
        let automatic = self.settings.mouse_mode == MouseMode::Automatic;
        mouse_mode::pointer_is_free(self.absolute, held, automatic && mac.is_some())
            .then(|| mac.unwrap_or(nightjar_policy::touch_modes::WINDOWS_POINTS_PER_NOTCH))
    }

    /// Whether automatic mode runs now: its request is on with the PC and the PC's first state
    /// came (the hotkeys lock its modes then; before, they keep their old meaning).
    pub(super) fn automatic_mouse_engaged(&self) -> bool {
        self.cursor.automatic
            && self
                .mouse_auto
                .as_ref()
                .is_some_and(|auto| auto.policy.decision().mode != Mode::Fallback)
    }

    /// Where the picture is in the window, for the pointer.
    pub(super) fn pointer_map(
        &self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) -> PointerMap {
        // SAFETY: a live window and its renderer, on the main thread.
        let (density, area, size) = unsafe {
            let mut area = (0, 0);
            SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
            let mut size = (0, 0);
            SDL_GetWindowSize(window, &mut size.0, &mut size.1);
            (SDL_GetWindowPixelDensity(window), area, size)
        };
        let picture = self.picture_size(area);
        #[cfg(target_os = "ios")]
        let rect = self
            .mobile
            .last_video_rect
            .map(|seen| self.mobile.picture_on_surface(seen, area).0)
            .unwrap_or_else(|| {
                // SAFETY: the live stream window, on the main thread.
                let safe = unsafe { self.mobile.safe_insets_for(window) };
                self.mobile
                    .video_rect(picture, area, density.clamp(1.0, 4.0), safe, &self.settings)
            });
        #[cfg(not(target_os = "ios"))]
        let rect = viewport(
            picture,
            area,
            self.settings.video_scaling,
            self.settings.align_video_top,
        );
        PointerMap {
            rect: (rect.x, rect.y, rect.w, rect.h),
            #[cfg(any(target_os = "ios", test))]
            flipped: cfg!(target_os = "ios") && self.flips_picture(),
            density: density.max(0.01),
            window: (size.0 as f32, size.1 as f32),
            picture: (
                u32::try_from(picture.0).unwrap_or(0),
                u32::try_from(picture.1).unwrap_or(0),
            ),
        }
    }

    /// The local pointer normalized like the PC's, in absolute input while it is over the picture.
    fn local_pointer(&self, window: *mut SDL_Window, map: &PointerMap) -> Option<(u16, u16)> {
        if !self.absolute || !self.focused {
            return None;
        }
        if cfg!(target_os = "tvos") {
            let (x, y) = self.tv_pointer_seed(*map);
            return map.local(x, y);
        }
        // SAFETY: SDL's mouse state, on the main thread.
        let (x, y, over) = unsafe {
            let (mut x, mut y) = (0.0, 0.0);
            SDL_GetMouseState(&mut x, &mut y);
            (x, y, SDL_GetMouseFocus() == window)
        };
        over.then(|| map.local(x, y)).flatten()
    }

    /// Start from the last real pointer position, then the PC's position if known.
    pub(super) fn tv_pointer_seed(&self, map: PointerMap) -> (f32, f32) {
        self.direct_motion.tracked_pointer().unwrap_or_else(|| {
            let normalized = self
                .mouse_auto
                .as_ref()
                .and_then(|auto| auto.policy.warp_target())
                .or_else(|| {
                    let host = self.cursor.host_position.filter(|at| at.visible)?;
                    Some((host.x_norm, host.y_norm))
                })
                .unwrap_or((u16::MAX / 2, u16::MAX / 2));
            map.window_point(normalized)
        })
    }

    /// The player switched between absolute and relative input: on Apple TV the PC's cursor moved on
    /// in relative input, so the pointer starts where the PC says rather than where it last was.
    pub(super) fn pointer_starts_at_pc(&self) {
        if self.cursor.overlay_only {
            self.direct_motion.forget_tracked_pointer();
        }
    }

    /// Apple TV shows no pointer of its own, so in absolute input the sprite follows this device's
    /// pointer, wherever it came from (the remote, a mouse, a stick, the PC's own moves). Once a
    /// pass before the present decides whether to draw. Until a pointer moved, and in relative
    /// input, the sprite stays at the PC's position.
    pub(super) fn follow_pointer_with_sprite(&mut self, renderer: *mut SDL_Renderer) {
        if !self.cursor.overlay_only {
            return;
        }
        let pointer = self
            .direct_motion
            .tracked_pointer()
            .filter(|_| self.absolute && self.cursor.enabled && !renderer.is_null());
        let at = pointer.map(|(x, y)| {
            // SAFETY: the stream's live renderer, on the main thread.
            let window = unsafe { SDL_GetRenderWindow(renderer) };
            self.pointer_map(window, renderer).nearest(x, y)
        });
        self.needs_redraw |= self.cursor.follow_local(at);
    }

    /// The positions the input filter sent during the present, before anything that comes after
    /// them: the PC's states that may already answer them, and a position the main loop sends.
    pub(super) fn note_filter_positions(&mut self) {
        let sent = self.direct_motion.take_sent_positions();
        if let Some(auto) = self.mouse_auto.as_mut() {
            for (x, y) in sent {
                auto.policy.note_sent(x, y);
            }
        }
    }

    /// Once a pass, right after the notices: asks again when the picture's path changed what can
    /// run (video planes engaging), applies the PC's states in order, follows a move the PC made
    /// itself, lets the recentring window run out, and keeps a controller's stick on the pointer.
    pub fn follow_mouse(&mut self, window: *mut SDL_Window) {
        self.note_filter_positions();
        self.follow_states(window);
        self.seat_stick(window);
        self.follow_stick(window);
    }

    fn follow_states(&mut self, window: *mut SDL_Window) {
        if self.mouse_auto.is_none() {
            if self.settings.pointer_region_lock || self.confined_rect.is_some() {
                self.sync_confinement(window);
            }
            return;
        }
        if self.captured && self.focused && self.cursor_request_changed(window) {
            self.set_capture(window, true);
        }
        if !self.cursor.automatic {
            // States of a request that is off are stale.
            if let Some(auto) = self.mouse_auto.as_mut() {
                auto.pending.clear();
            }
            if self.settings.pointer_region_lock || self.confined_rect.is_some() {
                self.sync_confinement(window);
            }
            return;
        }
        // SAFETY: a live window.
        let renderer = unsafe { SDL_GetRenderer(window) };
        if renderer.is_null() {
            return;
        }
        let map = self.pointer_map(window, renderer);
        let stick = self
            .stick_may_point()
            .then(|| self.direct_motion.stick().as_ref().map(StickPointer::at))
            .flatten();
        let local = self.local_pointer(window, &map);
        let over_picture = stick.or(local).is_some();
        let now = recovery::now_ms();
        // A press the input filter sent during the present is held already, though its event
        // waits for this pass's events, after the states: a camera drag never ends in a jump.
        let held = mouse_mode::buttons_held(
            !self.mouse_down.is_empty()
                || self.remote_pointer.held()
                || self.direct_motion.physical_left(),
            self.direct_motion.any_sent_button_down(),
        );
        let Some(auto) = self.mouse_auto.as_mut() else {
            return;
        };
        auto.policy.set_buttons_held(now, held);
        if map.picture.0 > 0 && map.picture.1 > 0 && map.picture != auto.picture {
            auto.picture = map.picture;
            auto.policy.set_picture(map.picture);
        }
        let reading = Reading {
            now,
            local,
            stick,
            controller_mouse: self.controller_mouse_active,
            tolerance: echo_tolerance(map.picture, map.stream_pixels_per_unit()),
            follow_tolerance: controller_follow_tolerance(map.picture),
        };
        let mut redraw = false;
        let cursor = &mut self.cursor;
        let moved = auto.read_states(reading, |state| redraw |= cursor.apply_state(state));
        if auto
            .policy
            .decision()
            .next_update_ms
            .is_some_and(|due| due <= now)
        {
            auto.policy.update(now);
        }
        if redraw {
            self.needs_redraw = true;
        }
        // If tvOS has yet to see a real pointer, seat it at the first visible PC position.
        // The policy can defer following that first state while it leaves fallback mode.
        let initial = if cfg!(target_os = "tvos")
            && over_picture
            && self.direct_motion.tracked_pointer().is_none()
        {
            auto.policy.warp_target()
        } else {
            None
        };
        // Followed only with the pointer over the picture, in a focused window.
        let moved = moved.filter(|_| over_picture);
        self.apply_mouse_decision(window, moved.map(|moved| moved.to).or(initial));
        if let Some(moved) = moved.filter(|moved| moved.send && self.absolute) {
            self.send_absolute_position(position_at(map.picture, moved.to));
        }
    }

    /// Brings input, the pointer and what is drawn in line with automatic mode's decision, and
    /// moves the pointer to `follow` (normalized) when the PC moved its cursor itself.
    pub(super) fn apply_mouse_decision(
        &mut self,
        window: *mut SDL_Window,
        follow: Option<(u16, u16)>,
    ) {
        let now = recovery::now_ms();
        let Some((decision, awaiting)) = self.mouse_auto.as_ref().map(|auto| {
            (
                mouse_mode::effective(auto.policy.decision(), auto.policy.locked(), auto.resume),
                auto.policy.awaiting_relative(now),
            )
        }) else {
            return;
        };
        if !self.cursor.automatic || !self.captured || !self.focused {
            return;
        }
        let absolute = decision.mode == Mode::Absolute;
        if absolute != self.absolute {
            if absolute {
                self.return_to_absolute(window, None);
            } else {
                self.enter_relative(window, None);
            }
        } else if let Some(target) = follow.filter(|_| absolute && !awaiting) {
            self.follow_host(window, target);
        }
        self.sync_confinement(window);
        self.sync_automatic_cursor();
    }

    /// The PC moved its cursor itself (a game placed it, someone at the PC, the controller
    /// mouse): the local pointer goes there, and nothing is sent.
    fn follow_host(&mut self, window: *mut SDL_Window, target: (u16, u16)) {
        // SAFETY: a live window.
        let renderer = unsafe { SDL_GetRenderer(window) };
        if renderer.is_null() {
            return;
        }
        let (x, y) = self.pointer_map(window, renderer).window_point(target);
        // SAFETY: SDL's event queue, on the main thread. Motion queued from before the PC moved
        // would send its cursor back.
        unsafe { SDL_FlushEvent(SDL_EVENT_MOUSE_MOTION.0) };
        self.warp_pointer(window, x, y);
        self.direct_motion.stick_goes_on_from(target);
    }

    /// Whether a controller's stick may move this device's pointer now: in absolute input, while
    /// the PC's cursor is drawn here as that pointer and goes along with it. Otherwise (a game
    /// hides, locks or keeps re-centring it, relative input, a PC that keeps its cursor in the
    /// video) the stick sends relative moves and the pointer follows the PC's states.
    pub(super) fn stick_may_point(&self) -> bool {
        let automatic = self.mouse_auto.as_ref().filter(|_| self.cursor.automatic);
        StickFacts {
            placeable: stick_mouse::can_place_pointer(
                self.confined_rect.is_some(),
                crate::sdl::video_driver,
            ),
            absolute_here: self.absolute
                && self.captured
                && self.focused
                && !self.menu_visible
                && !self.curtain_down(),
            automatic: automatic.map(|auto| auto.policy.stick_may_point(recovery::now_ms())),
            shown: self.pointer_shows_pc_cursor(),
        }
        .may_point()
    }

    /// Desktop pointer: the pointer is the PC's cursor, which the PC neither hides nor just hid
    /// ([`super::cursor::HIDE_DELAY`]).
    fn pointer_shows_pc_cursor(&self) -> bool {
        self.absolute
            && self.cursor.enabled
            && self.cursor.hide_in(Instant::now()).is_none()
            && if self.cursor.overlay_only {
                self.cursor.draws_overlay()
            } else {
                // SAFETY: SDL's cursor state, on the main thread.
                unsafe { SDL_CursorVisible() }
            }
    }

    /// The picture's lines the controller mouse's speed goes by ([`stick_mouse::mouse_lines`]).
    pub(super) fn mouse_lines(&self) -> i32 {
        let automatic = self.mouse_auto.as_ref().filter(|_| self.cursor.automatic);
        stick_mouse::mouse_lines(
            automatic.map(|auto| auto.policy.stick_moves_desktop(recovery::now_ms())),
            self.pointer_shows_pc_cursor(),
            self.picture_size((self.facts.width, self.facts.height)),
        )
    }

    /// What the controller mouse sent as relative moves since the last call, or None while it is
    /// off: whether the PC's cursor goes along with them decides if the stick gets the pointer.
    pub(super) fn note_stick_moves(&mut self, moved: Option<(i32, i32)>) {
        let Some(auto) = self.mouse_auto.as_mut() else {
            return;
        };
        match moved {
            Some((0, 0)) => {}
            Some((dx, dy)) => auto.policy.note_stick_move(recovery::now_ms(), dx, dy),
            None => auto.policy.forget_stick(),
        }
    }

    /// Gives a controller's stick the pointer while it may move it, where the pointer is, and
    /// takes it back when it may not.
    fn seat_stick(&mut self, window: *mut SDL_Window) {
        if !self.controller_mouse_active || !self.stick_may_point() {
            *self.direct_motion.stick() = None;
            return;
        }
        // SAFETY: a live window, on the main thread.
        let renderer = unsafe { SDL_GetRenderer(window) };
        let pointer = if cfg!(target_os = "tvos") {
            None
        } else {
            // SAFETY: SDL's mouse state, on the main thread.
            unsafe {
                let (mut x, mut y) = (0.0, 0.0);
                SDL_GetMouseState(&mut x, &mut y);
                (SDL_GetMouseFocus() == window).then_some((x, y))
            }
        };
        let map = (!renderer.is_null() && (cfg!(target_os = "tvos") || pointer.is_some()))
            .then(|| self.pointer_map(window, renderer));
        let Some(map) = map.filter(|map| map.picture.0 > 0 && map.picture.1 > 0) else {
            *self.direct_motion.stick() = None;
            return;
        };
        let auto = self.mouse_auto.as_ref().filter(|_| self.cursor.automatic);
        let at = Seat {
            pointer: pointer.unwrap_or_else(|| self.tv_pointer_seed(map)),
            warping: self.direct_motion.pending_warps().expected(Instant::now()),
            host: auto.and_then(|auto| auto.policy.warp_target()),
            clip: auto.and_then(|auto| auto.policy.confinement(recovery::now_ms())),
        };
        stick_mouse::seat(&mut self.direct_motion.stick(), &map, at);
    }

    /// Puts this device's pointer where a controller's stick moved it since the last call: once a
    /// pass, and right after the ticks that follow the pass's wait.
    pub fn follow_stick(&mut self, window: *mut SDL_Window) {
        if !self.stick_may_point() {
            return;
        }
        // The mouse moved too and its event is still to come: it decides where the pointer is.
        // SAFETY: a live window, on the main thread.
        let renderer = unsafe { SDL_GetRenderer(window) };
        if renderer.is_null() || direct_motion::mouse_motion_queued() {
            return;
        }
        let moved = self
            .direct_motion
            .stick()
            .as_mut()
            .and_then(StickPointer::take_moved);
        if let Some(at) = moved {
            let (x, y) = self.pointer_map(window, renderer).stick_point(at);
            self.warp_pointer(window, x, y);
        }
    }

    /// Return to the right press point after a camera drag, otherwise to the PC's
    /// newest visible cursor position.
    pub(super) fn return_to_absolute(
        &mut self,
        window: *mut SDL_Window,
        origin: Option<(f32, f32)>,
    ) {
        // SAFETY: a live window.
        let renderer = unsafe { SDL_GetRenderer(window) };
        let target = origin.or_else(|| {
            self.mouse_auto
                .as_ref()
                .and_then(|auto| auto.policy.warp_target())
                .and_then(|norm| {
                    (!renderer.is_null())
                        .then(|| self.pointer_map(window, renderer).window_point(norm))
                })
        });
        // No relative motion goes from here on: the raw input thread's would move the PC's cursor
        // away from where the pointer is about to appear.
        self.direct_motion
            .set_active(false, self.settings.mouse_speed);
        self.absolute = true;
        // Shown or hidden before relative mode ends, so it never flashes the wrong one.
        self.sync_automatic_cursor();
        // SDL puts the OS pointer at its position, then flushes the motion queued meanwhile.
        // SAFETY: a live window on the main thread.
        let leave = || unsafe { SDL_SetWindowRelativeMouseMode(window, false) };
        let warp = |(x, y)| {
            self.direct_motion.warp(x, y, || {
                // Still relative: the warp only moves SDL's own position, with no event.
                // SAFETY: as above.
                unsafe { SDL_WarpMouseInWindow(window, x, y) };
                leave()
            })
        };
        let left = match (origin, target) {
            (Some(at), _) => camera_switch(Some(at), || warp(at)),
            (None, Some(at)) => warp(at),
            (None, None) => {
                if cfg!(target_os = "tvos") {
                    self.direct_motion.forget_tracked_pointer();
                }
                leave()
            }
        };
        if !left {
            eprintln!(
                "nightjar: automatic mouse: could not leave relative mode: {}",
                crate::sdl::error()
            );
        }
        if let Some(auto) = self.mouse_auto.as_mut() {
            auto.after_clicks.clear();
        }
    }

    pub(super) fn camera_drag_enabled(&self) -> bool {
        cfg!(any(
            target_os = "windows",
            target_os = "linux",
            target_os = "macos"
        )) && self.settings.right_drag_camera
            && self
                .settings
                .camera_drag_available(cfg!(target_os = "macos"))
            && self.cursor.automatic
    }

    /// Keep a plain right click in place. Only the first real move starts capture.
    pub(super) fn start_camera_drag(
        &mut self,
        window: *mut SDL_Window,
        motion: &SDL_MouseMotionEvent,
    ) -> bool {
        if !self.camera_drag_enabled()
            || matches!(motion.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID)
        {
            return false;
        }
        let Some(auto) = self.mouse_auto.as_mut() else {
            return false;
        };
        if !matches!(auto.camera, mouse_mode::CameraDrag::Pressed(_)) {
            return false;
        }
        let Some(delta) = auto.start_drag(recovery::now_ms(), (motion.xrel, motion.yrel), || {
            // SAFETY: a live stream window on the main thread.
            let captured = camera_switch(None, || unsafe {
                SDL_SetWindowRelativeMouseMode(window, true)
            });
            if !captured {
                eprintln!(
                    "nightjar: could not capture the camera drag: {}",
                    crate::sdl::error()
                );
            }
            captured
        }) else {
            return false;
        };
        self.direct_motion.set_camera_drag(true);
        self.prepare_relative(window);
        self.send_relative(Some(delta));
        true
    }

    /// Restore both pointers after the release has reached the PC.
    pub(super) fn end_camera_drag(&mut self, window: *mut SDL_Window) {
        self.direct_motion.set_camera_drag(false);
        if let Some(press) = self
            .mouse_auto
            .as_mut()
            .and_then(|auto| auto.finish_drag(recovery::now_ms()))
        {
            self.restore_camera_drag(window, press.origin);
        }
    }

    pub(super) fn restore_camera_drag(&mut self, window: *mut SDL_Window, origin: (f32, f32)) {
        // SAFETY: a live stream window or null on the main thread. Never
        // warp into a different app or send it the old pointer position.
        if !self.focused
            || window.is_null()
            || unsafe { SDL_GetWindowFlags(window) } & SDL_WINDOW_INPUT_FOCUS == 0
        {
            self.direct_motion
                .set_active(false, self.settings.mouse_speed);
            self.absolute = true;
            return;
        }
        self.return_to_absolute(window, Some(origin));
        // SAFETY: a live stream window on the main thread.
        let renderer = unsafe { SDL_GetRenderer(window) };
        if self.captured && !self.menu_visible && !renderer.is_null() {
            self.absolute_position(origin.0, origin.1, window, renderer);
        }
        self.sync_confinement(window);
    }

    /// Absolute input to relative: the PC hides, locks or keeps re-centring its cursor and the
    /// mouse moved (`delta`, in window units, already summed with the motion SDL had queued), or
    /// the player locked Captured. The motion that switched goes out as relative motion.
    pub(super) fn enter_relative(&mut self, window: *mut SDL_Window, delta: Option<(f32, f32)>) {
        self.prepare_relative(window);
        // SAFETY: a live window on the main thread.
        if !unsafe { SDL_SetWindowRelativeMouseMode(window, true) } {
            eprintln!(
                "nightjar: automatic mouse: could not enter relative mode: {}",
                crate::sdl::error()
            );
        }
        self.send_relative(delta);
    }

    fn prepare_relative(&mut self, window: *mut SDL_Window) {
        self.absolute = false;
        self.direct_motion.clear_pending_warps();
        *self.direct_motion.stick() = None;
        self.sync_confinement(window);
        self.sync_automatic_cursor();
    }

    fn send_relative(&self, delta: Option<(f32, f32)>) {
        // That motion first, then the raw input thread's.
        if let Some((dx, dy)) = delta {
            self.direct_motion.send(dx, dy, self.settings.mouse_speed);
        }
        self.direct_motion
            .set_active(self.captured && self.focused, self.settings.mouse_speed);
    }

    /// The first motion after the PC hid, locked or kept re-centring its cursor: relative input
    /// starts before it goes, and it goes as relative motion (`delta`) with the motion SDL had
    /// queued ahead of any click; motion queued behind a click waits for it.
    pub(super) fn switch_on_motion(&mut self, window: *mut SDL_Window, delta: (f32, f32)) {
        // SAFETY: on the main thread, in the event loop.
        let queued = unsafe {
            take_queued_motion(
                super::input::suppress_touch_mouse(self.facts.touch),
                super::input::suppress_pen_mouse(self.facts.touch),
            )
        };
        self.enter_relative(
            window,
            Some((delta.0 + queued.first.0, delta.1 + queued.first.1)),
        );
        if let Some(auto) = self.mouse_auto.as_mut() {
            auto.after_clicks = queued.after_clicks.into();
        }
    }

    /// After the main loop handled `event`: when it is a click or wheel turn, the motion that was
    /// queued behind it as relative input started goes now, in relative input only.
    pub(super) fn motion_after_click(&mut self, event: &SDL_Event) {
        // SAFETY: every event starts with the common header.
        let (kind, at) = unsafe { (SDL_EventType(event.r#type), event.common.timestamp) };
        if !matches!(
            kind,
            SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP | SDL_EVENT_MOUSE_WHEEL
        ) {
            return;
        }
        let Some((dx, dy)) = self
            .mouse_auto
            .as_mut()
            .and_then(|auto| auto.motion_after_click(at))
        else {
            return;
        };
        if !self.absolute && self.captured && self.focused {
            self.direct_motion.send(dx, dy, self.settings.mouse_speed);
        }
    }

    /// Confines the local pointer in absolute input when either automatic mouse mode's host
    /// policy requests a clip or explicit `pointer_region_lock` is enabled; releases confinement
    /// cleanly on unfocus, Control Center, input release, relative mode, or stream exit.
    pub(super) fn sync_confinement(&mut self, window: *mut SDL_Window) {
        let active_absolute = self.captured
            && self.focused
            && !self.menu_visible
            && !self.curtain_down()
            && !self.audio_only()
            && self.absolute;
        let auto_clip = (active_absolute && self.cursor.automatic)
            .then(|| {
                self.mouse_auto
                    .as_ref()
                    .and_then(|auto| auto.policy.confinement(recovery::now_ms()))
            })
            .flatten();
        let rect = if active_absolute && (auto_clip.is_some() || self.settings.pointer_region_lock)
        {
            // SAFETY: a live window.
            let renderer = unsafe { SDL_GetRenderer(window) };
            (!renderer.is_null())
                .then(|| {
                    self.pointer_map(window, renderer).effective_confinement(
                        active_absolute,
                        auto_clip,
                        self.settings.pointer_region_lock,
                    )
                })
                .flatten()
        } else {
            None
        };
        if let Some(auto) = self.mouse_auto.as_mut() {
            auto.confined = rect;
        }
        if rect == self.confined_rect {
            return;
        }
        self.confined_rect = rect;
        // SAFETY: a live window; SDL copies the rectangle.
        let set = unsafe {
            match rect {
                Some((x, y, w, h)) => SDL_SetWindowMouseRect(window, &SDL_Rect { x, y, w, h }),
                None => SDL_SetWindowMouseRect(window, std::ptr::null()),
            }
        };
        if !set {
            eprintln!(
                "nightjar: pointer confinement: could not confine the pointer: {}",
                crate::sdl::error()
            );
        }
    }

    /// The OS cursor shows the PC's shape in absolute input while the PC shows its cursor apart
    /// from the video, and the sprite draws in relative input; neither otherwise. Where the system
    /// draws no pointer the sprite does both ([`super::cursor::Cursor::overlay_only`]).
    pub(super) fn sync_automatic_cursor(&mut self) {
        let Some(auto) = self.mouse_auto.as_ref() else {
            return;
        };
        if !self.cursor.automatic {
            return;
        }
        let on = self.captured && self.focused;
        // Before the PC's first state, a locked desktop pointer shows the PC's shape (or SDL's
        // arrow) as Desktop pointer does: nothing says yet that the PC hides its cursor.
        let waiting = auto.policy.decision().mode == Mode::Fallback;
        let os = on && self.absolute && (auto.policy.draws_local_cursor() || waiting);
        let sprite = on && !self.absolute && auto.policy.draws_sprite();
        if self.cursor.show_automatic(os, sprite) {
            self.needs_redraw = true;
        }
    }

    /// Local mouse motion in absolute input (`which`: not touch or a pen): true when automatic
    /// mode switches to relative input before this motion is sent.
    pub(super) fn motion_switches_to_relative(&mut self, which: SDL_MouseID) -> bool {
        if !self.cursor.automatic
            || !self.captured
            || !self.focused
            || matches!(which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID)
        {
            return false;
        }
        self.mouse_auto
            .as_mut()
            .is_some_and(|auto| auto.policy.on_local_motion(recovery::now_ms()))
    }

    /// After a button went to the PC: a return to absolute input waits until every button is up,
    /// so a camera drag never ends in a jump. Includes buttons the direct-input filter has already
    /// pressed during present even if dispatching an older queued release emptied `mouse_down`.
    pub(super) fn mouse_buttons_changed(&mut self, window: *mut SDL_Window) {
        if !self.cursor.automatic {
            return;
        }
        let held = mouse_mode::buttons_held(
            !self.mouse_down.is_empty()
                || self.remote_pointer.held()
                || self.direct_motion.physical_left(),
            self.direct_motion.any_sent_button_down(),
        );
        let Some(auto) = self.mouse_auto.as_mut() else {
            return;
        };
        let before = auto.policy.decision().mode;
        if auto.policy.set_buttons_held(recovery::now_ms(), held).mode != before {
            self.apply_mouse_decision(window, None);
        }
    }

    /// The mouse mode hotkey wherever automatic mode can run on this stream: the other mode,
    /// locked. While automatic mode runs, the other of its decision; before the PC's first state
    /// (or with input released), the other of the input now, which takes effect at once and
    /// holds when the state comes, so automatic mode engages locked and the lock hotkey unlocks
    /// it as usual. None where automatic mode cannot run (another setting, a PC that cannot
    /// report its cursor, Local cursor off, video planes): the hotkey toggles as it always has.
    pub(super) fn switch_mouse_lock(&mut self, window: *mut SDL_Window) -> Option<Mode> {
        let now = recovery::now_ms();
        if self.automatic_mouse_engaged() {
            let mode = self.mouse_auto.as_mut()?.policy.flip_and_lock(now)?;
            self.end_camera_drag(window);
            self.apply_mouse_decision(window, None);
            return Some(mode);
        }
        if mouse_mode::automatic_blocked(self.cursor_ask(window)).is_some() {
            return None;
        }
        let mode = if self.absolute {
            Mode::Relative
        } else {
            Mode::Absolute
        };
        self.mouse_auto.as_mut()?.policy.restore_lock(Some(mode));
        if self.cursor.automatic {
            // Captured, with no state yet: the input switches now.
            self.apply_mouse_decision(window, None);
        } else {
            // Released: the capture starts in that mode.
            self.absolute = mode == Mode::Absolute;
            self.pointer_starts_at_pc();
            self.reapply_capture(window);
        }
        Some(mode)
    }

    /// The lock hotkey while automatic mode runs: the mode it is in, locked, or automatic again.
    pub(super) fn toggle_mouse_lock(&mut self, window: *mut SDL_Window) -> Option<Decision> {
        if !self.automatic_mouse_engaged() {
            return None;
        }
        let decision = self
            .mouse_auto
            .as_mut()?
            .policy
            .toggle_lock(recovery::now_ms())?;
        self.end_camera_drag(window);
        self.apply_mouse_decision(window, None);
        Some(decision)
    }

    /// The automatic request went off (capture released, focus lost, the picture's path): the
    /// locked mode, else the mode it had when the player released the mouse, else Captured,
    /// until it is on again and a state comes.
    pub(super) fn automatic_mouse_ended(&mut self) {
        let released = !self.captured;
        let Some(auto) = self.mouse_auto.as_mut() else {
            return;
        };
        let last = auto.policy.decision().mode;
        auto.camera = mouse_mode::CameraDrag::Idle;
        self.direct_motion.set_camera_drag(false);
        auto.policy.set_unavailable(recovery::now_ms());
        auto.pending.clear();
        self.direct_motion.clear_pending_warps();
        *self.direct_motion.stick() = None;
        auto.resume = mouse_mode::resume_mode(released, last);
        self.absolute =
            mouse_mode::effective(auto.policy.decision(), auto.policy.locked(), auto.resume).mode
                == Mode::Absolute;
    }

    /// Taking the mouse back in desktop pointer (automatic mode's request on, before the PC's
    /// first state): the PC's cursor goes to where the pointer is, so the first click lands
    /// there and the pointer never jumps to where the PC's cursor was left.
    pub(super) fn pointer_to_pc(&mut self, window: *mut SDL_Window) {
        if !self.cursor.automatic || !self.captured || !self.focused || !self.absolute {
            return;
        }
        // SAFETY: a live window.
        let renderer = unsafe { SDL_GetRenderer(window) };
        if renderer.is_null() {
            return;
        }
        if cfg!(target_os = "tvos") {
            if let Some((x, y)) = self.direct_motion.tracked_pointer() {
                self.absolute_position(x, y, window, renderer);
            }
            return;
        }
        if let Some((x, y)) = recapture_position_split(
            window,
            self.camera_drag_enabled(),
            super::input::suppress_touch_mouse(self.facts.touch),
            super::input::suppress_pen_mouse(self.facts.touch),
            self.settings.mouse_nav_buttons,
        ) && self.pointer_map(window, renderer).local(x, y).is_some()
        {
            self.absolute_position(x, y, window, renderer);
        }
    }

    /// What the automatic request saw blocking it, for the overlay.
    pub(super) fn note_automatic_blocked(&mut self, why: Option<Blocked>) {
        if let Some(auto) = self.mouse_auto.as_mut() {
            auto.blocked = why;
        }
    }

    /// When the recentring window runs out, for the loop's wait.
    pub(super) fn mouse_update_in(&self) -> Option<Duration> {
        let due = self.mouse_auto.as_ref()?.policy.decision().next_update_ms?;
        Some(Duration::from_millis(
            due.saturating_sub(recovery::now_ms()),
        ))
    }

    /// The overlay's Mouse line, with the Automatic setting on.
    pub(super) fn mouse_overlay_line(&self) -> Option<MouseLine> {
        if self.settings.mouse_mode != MouseMode::Automatic || !self.takes_input() {
            return None;
        }
        let line = match &self.mouse_auto {
            None => MouseLine::Plain {
                absolute: self.absolute,
                why: Blocked::Pc,
            },
            Some(auto) if self.cursor.automatic => MouseLine::Automatic(mouse_mode::effective(
                auto.policy.decision(),
                auto.policy.locked(),
                auto.resume,
            )),
            Some(AutoMouse {
                blocked: Some(why), ..
            }) => MouseLine::Plain {
                absolute: self.absolute,
                why: *why,
            },
            // Released: it starts again with the capture, in the locked mode if any, else the
            // mode it had.
            Some(auto) => MouseLine::Automatic(mouse_mode::effective(
                Decision::FALLBACK,
                auto.policy.locked(),
                auto.resume,
            )),
        };
        Some(line)
    }
}

/// SDL's current pointer can be ahead of the first input after recapture.
/// A move positions itself. A click or wheel turn needs its own point first.
#[cfg(test)]
pub(super) fn recapture_position(
    window: *mut SDL_Window,
    camera: bool,
    touch: bool,
    nav_buttons: bool,
) -> Option<(f32, f32)> {
    recapture_position_split(window, camera, touch, touch, nav_buttons)
}

fn recapture_position_split(
    window: *mut SDL_Window,
    camera: bool,
    suppress_touch: bool,
    suppress_pen: bool,
    nav_buttons: bool,
) -> Option<(f32, f32)> {
    // SAFETY: a live stream window on the main thread. Read each event by type.
    unsafe {
        if SDL_GetMouseFocus() != window {
            return None;
        }
        if camera {
            let id = SDL_GetWindowID(window);
            for event in &queued_events() {
                match classify_pointer_event_split(
                    event,
                    suppress_touch,
                    suppress_pen,
                    cfg!(target_os = "tvos"),
                )
                .0
                {
                    Queued::Barrier => return None,
                    Queued::Motion(..) if event.motion.windowID == id => return None,
                    Queued::Click(_) if !direct_motion::sent(event) => {}
                    _ => continue,
                }
                if event.r#type == SDL_EVENT_MOUSE_WHEEL.0 {
                    let w = event.wheel;
                    if w.windowID == id {
                        return Some((w.mouse_x, w.mouse_y));
                    }
                } else {
                    let b = event.button;
                    if b.windowID == id
                        && !super::input::suppressed_synthetic_mouse(
                            b.which,
                            suppress_touch,
                            suppress_pen,
                        )
                        && super::input::mouse_button_code(b.button, nav_buttons).is_some()
                    {
                        return Some((b.x, b.y));
                    }
                }
            }
        }
        let (mut x, mut y) = (0.0, 0.0);
        SDL_GetMouseState(&mut x, &mut y);
        Some((x, y))
    }
}

/// SDL may already have regained focus and re-enabled relative mode while
/// the loss is waiting for dispatch. Releasing capture then flushes the new
/// owner's moves. Keep their exact positions without replaying the old drag.
pub(super) fn release_on_focus_loss(
    camera: Option<mouse_mode::CameraDrag>,
    release: impl FnOnce(),
) {
    let resume = match camera {
        Some(mouse_mode::CameraDrag::Captured(_)) => hold_motion(None),
        _ => None,
    };
    release();
    if let Some(resume) = resume {
        resume(false);
    }
}

pub(super) fn camera_switch(restore: Option<(f32, f32)>, switch: impl FnOnce() -> bool) -> bool {
    let Some(resume) = hold_motion(restore) else {
        // Leave absolute motion untouched if no event type could be reserved.
        return restore.is_some() && switch();
    };
    let changed = switch();
    resume(changed);
    changed
}

/// SDL flushes all mouse motion on either edge of relative mode. Temporarily
/// give the existing movements a private event type so they stay in their
/// exact queue slots, including behind keys, clicks and other ownership
/// changes. Motion generated by SDL's switch itself still gets flushed.
fn hold_motion(restore: Option<(f32, f32)>) -> Option<impl FnOnce(bool)> {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    static HELD: OnceLock<u32> = OnceLock::new();
    // SAFETY: SDL is running and this is the only use of this event type.
    let held = *HELD.get_or_init(|| unsafe { SDL_RegisterEvents(1) });
    if held == 0 {
        return None;
    }

    struct Rename {
        from: u32,
        to: u32,
        restore: Option<(f32, f32)>,
        preserved: bool,
    }

    unsafe extern "C" fn rename(data: *mut c_void, event: *mut SDL_Event) -> bool {
        // SAFETY: SDL_FilterEvents visits queued events synchronously under its
        // queue lock. The header is common to all events, and the payload stays put.
        unsafe {
            let rule = &mut *data.cast::<Rename>();
            let event = &mut *event;
            let kind = SDL_EventType(event.r#type);
            // On release, SDL's queued positions still include the camera's
            // displacement. Walk the pointer in order, never the keyboard:
            // a key may repeat or be rebound. Actual dispatch owns shortcuts.
            if direct_motion::is_barrier(kind)
                || matches!(kind, SDL_EVENT_QUIT | SDL_EVENT_WINDOW_CLOSE_REQUESTED)
            {
                rule.restore = None;
                rule.preserved = false;
            } else if let Some(at) = rule.restore.as_mut()
                && !direct_motion::sent(event)
            {
                match kind {
                    SDL_EVENT_MOUSE_MOTION
                        if !matches!(event.motion.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) =>
                    {
                        let m = &mut event.motion;
                        if m.reserved != direct_motion::PRESERVED_MOTION {
                            m.x = at.0 + m.xrel;
                            m.y = at.1 + m.yrel;
                            m.reserved = direct_motion::REBASED_MOTION;
                        }
                        *at = (m.x, m.y);
                    }
                    SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP
                        if !matches!(event.button.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) =>
                    {
                        event.button.x = at.0;
                        event.button.y = at.1;
                    }
                    SDL_EVENT_MOUSE_WHEEL => {
                        event.wheel.mouse_x = at.0;
                        event.wheel.mouse_y = at.1;
                    }
                    _ => {}
                }
            }
            if event.r#type == rule.from {
                event.r#type = rule.to;
                if rule.preserved && event.common.reserved == 0 {
                    event.common.reserved = direct_motion::PRESERVED_MOTION;
                }
            }
        }
        true
    }

    let apply = |mut rule: Rename| {
        // SAFETY: the filter retains no pointers after this call.
        unsafe { SDL_FilterEvents(Some(rename), std::ptr::from_mut(&mut rule).cast()) };
    };
    let motion = SDL_EVENT_MOUSE_MOTION.0;
    apply(Rename {
        from: motion,
        to: held,
        restore,
        preserved: false,
    });
    Some(move |preserved| {
        apply(Rename {
            from: held,
            to: motion,
            restore: None,
            preserved,
        });
    })
}

/// Classifies one queued SDL event for [`take_queued_motion`]. Returns the [`Queued`] item and
/// whether it is an `SDL_EVENT_MOUSE_MOTION` that must be removed from SDL's queue ahead of the
/// switch to relative mode. Focus-loss, minimize, hide and close events become [`Queued::Barrier`]
/// so motion generated after focus left the stream never leaks to the host.
#[cfg(test)]
pub(super) fn classify_queued_event(event: &SDL_Event, touch: bool) -> (Queued, bool) {
    classify_pointer_event(event, touch, cfg!(target_os = "tvos"))
}

#[cfg(test)]
pub(super) fn classify_pointer_event(
    event: &SDL_Event,
    touch: bool,
    apple_tv: bool,
) -> (Queued, bool) {
    classify_pointer_event_split(event, touch, touch, apple_tv)
}

fn classify_pointer_event_split(
    event: &SDL_Event,
    suppress_touch: bool,
    suppress_pen: bool,
    apple_tv: bool,
) -> (Queued, bool) {
    if super::input::remote_touch_mouse_event(apple_tv, event) {
        // Still count motion so SDL_GETEVENT removes the same prefix that we scanned.
        return (
            Queued::Other,
            unsafe { SDL_EventType(event.r#type) } == SDL_EVENT_MOUSE_MOTION,
        );
    }
    // SAFETY: union members read by event type.
    unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_MOUSE_MOTION => {
                let motion = event.motion;
                // Motion the input filter sent as a position is out already.
                let kind = if direct_motion::sent(event)
                    || super::input::suppressed_synthetic_mouse(
                        motion.which,
                        suppress_touch,
                        suppress_pen,
                    ) {
                    Queued::Other
                } else {
                    Queued::Motion(motion.xrel, motion.yrel)
                };
                (kind, true)
            }
            SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP | SDL_EVENT_MOUSE_WHEEL => {
                (Queued::Click(event.common.timestamp), false)
            }
            kind if direct_motion::is_barrier(kind)
                || matches!(kind, SDL_EVENT_WINDOW_CLOSE_REQUESTED | SDL_EVENT_QUIT) =>
            {
                (Queued::Barrier, false)
            }
            _ => (Queued::Other, false),
        }
    }
}

/// Read a snapshot without disturbing SDL's dispatch order.
fn queued_events() -> Vec<SDL_Event> {
    let (first, last) = (SDL_EVENT_FIRST.0, SDL_EVENT_LAST.0);
    // SAFETY: with no buffer SDL only counts the queued events.
    let count = unsafe { SDL_PeepEvents(std::ptr::null_mut(), 0, SDL_PEEKEVENT, first, last) };
    let mut queued = vec![SDL_Event::default(); usize::try_from(count).unwrap_or(0)];
    // SAFETY: `queued` holds as many as asked for.
    let peeked = unsafe {
        SDL_PeepEvents(
            queued.as_mut_ptr(),
            queued.len() as std::ffi::c_int,
            SDL_PEEKEVENT,
            first,
            last,
        )
    };
    queued.truncate(usize::try_from(peeked).unwrap_or(0));
    queued
}

/// Takes the motion events SDL has queued, which relative mode flushes as it starts, and adds up
/// their movement (touch and pens left out with `touch`), split at the clicks and wheel turns
/// queued between them and stopped at focus-loss/minimize/hide barriers: the motion ahead of the
/// first click goes with the switch, and the rest after the click it followed
/// ([`Streaming::motion_after_click`]), so no motion overtakes a click or crosses focus loss.
///
/// # Safety
/// On the main thread, which owns SDL's event queue.
unsafe fn take_queued_motion(suppress_touch: bool, suppress_pen: bool) -> QueuedMotion {
    let queued = queued_events();
    let mut motions = 0;
    let split = mouse_mode::split_queued_motion(queued.iter().map(|event| {
        let (kind, is_motion) = classify_pointer_event_split(
            event,
            suppress_touch,
            suppress_pen,
            cfg!(target_os = "tvos"),
        );
        if is_motion {
            motions += 1;
        }
        kind
    }));
    // The motion counted above (up to any focus-loss barrier) leaves the queue now, the first
    // `motions` of their type: whatever arrived since stays behind them, for relative mode to
    // flush.
    let mut taken = vec![SDL_Event::default(); motions];
    // SAFETY: the caller's; `taken` holds as many as asked for.
    unsafe {
        SDL_PeepEvents(
            taken.as_mut_ptr(),
            taken.len() as std::ffi::c_int,
            SDL_GETEVENT,
            SDL_EVENT_MOUSE_MOTION.0,
            SDL_EVENT_MOUSE_MOTION.0,
        );
    }
    split
}
