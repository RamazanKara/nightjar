//! egui on SDL3: SDL events become egui input, and egui's triangles are drawn with
//! `SDL_RenderGeometryRaw` on the same renderer that shows the video, so the launcher, the
//! stream and its overlay share one window and one swap chain.

mod ime;
mod overlay_bounds;
mod stage;

use std::collections::HashMap;
use std::ffi::CString;
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, TextureId, Vec2};
use sdl3_sys::everything::*;

#[cfg(test)]
use crate::live_glass::{Stage, LIVE_BACKDROP};
use crate::live_glass::{self, Chain, Glass, Tier};

pub struct Gui {
    pub ctx: egui::Context,
    textures: HashMap<TextureId, *mut SDL_Texture>,
    /// Queried once per renderer, including when switching between the launcher and a stream.
    max_texture_side: Option<usize>,
    events: Vec<Event>,
    modifiers: Modifiers,
    start: Instant,
    xy: Vec<f32>,
    colors: Vec<SDL_FColor>,
    cursor: Option<egui::CursorIcon>,
    cursors: HashMap<i32, *mut SDL_Cursor>,
    focused: bool,
    ime_composing: bool,
    ime_area: Option<([i32; 4], i32)>,
    /// Screen readers, once attached to the window (a11y.rs).
    a11y: Option<crate::a11y::Accessibility>,
    /// Whether the coming passes are worth a screen reader's tree (see [`Self::set_readable`]).
    readable: bool,
    /// When the last pass ran and when egui wants the next one (see [`Self::repaint_in`]).
    ran: Instant,
    repaint_delay: Duration,
    /// Which tier glass lands on, and the render targets of its live blur.
    glass: Glass,
    chain: Chain,
    /// The tier the context holds, so a stream's frames do not write it again.
    tier_set: Option<Tier>,
    no_output_said: bool,
    /// The render state the meshes drawn into the window's target take (`set_window_state`); null
    /// for SDL's own.
    window_state: *mut SDL_GPURenderState,
    /// The print of what the window shows; None after a frame that was not the launcher's.
    on_screen: Option<u64>,
    /// The stream overlay's last pass (see [`Self::overlay_paint`]).
    overlay: OverlayShown,
    /// SDL touch finger IDs currently pressed on the touchscreen.
    active_fingers: Vec<u64>,
    /// True while SDL's synthetic touch-mouse primary button (`SDL_TOUCH_MOUSEID`) is held.
    touch_button_down: bool,
    /// True after `SDL_EVENT_MOUSE_BUTTON_UP(SDL_TOUCH_MOUSEID)` already emitted `PointerGone`
    /// in the current event batch, so a trailing `SDL_EVENT_FINGER_UP` (real SDL3 ordering)
    /// does not emit a duplicate `PointerGone`.
    touch_cleared_this_release: bool,
    /// Set when the last finger lifts without a preceding `SDL_TOUCH_MOUSEID` button-up so
    /// `PointerGone` is appended when draining events.
    touch_release_pending: bool,
    /// Touch-start events deferred by one pass after emitting `PointerGone` to clear a stale
    /// prior pointer position before a touch press begins (nightjar#333).
    deferred_events: Vec<Event>,
    /// True while routing the current touch-down batch into `deferred_events`.
    deferring_touch_frame: bool,
}

/// What a stream overlay pass drew: the digest of its inputs, and the shapes themselves.
#[derive(Default)]
struct OverlayShown {
    digest: Option<u64>,
    primitives: Vec<egui::epaint::ClippedPrimitive>,
    ppp: f32,
    bounds: Option<[i32; 4]>,
    /// `live_glass::frame_print` of the shapes, kept only by [`Gui::overlay_paint_unchanged`].
    print: Option<u64>,
}

/// Whether an overlay pass runs egui, or repaints the shapes the last pass drew. Egui runs when a
/// screen that takes input is up (`live`), when input reached egui, when egui asked for another
/// pass, or when what the pass draws (`digest`, against `shown`) differs from the last one's.
pub fn overlay_must_run(shown: Option<u64>, digest: u64, live: bool, input: bool, animating: bool) -> bool {
    live || input || animating || shown != Some(digest)
}

/// Whether a pass that ran egui can skip painting because the KMS overlay plane already shows
/// exactly these shapes: the plane keeps its frame, the shapes print as before, no texture changed.
pub fn overlay_paint_skippable(keeps_frame: bool, shown: Option<u64>, print: u64, textures: bool) -> bool {
    keeps_frame && !textures && shown == Some(print)
}

/// The system clipboard's text, or None when it holds none.
pub fn clipboard_text() -> Option<String> {
    // SAFETY: SDL is initialised before the launcher runs; the string SDL returns is freed here.
    unsafe {
        let text = SDL_GetClipboardText();
        if text.is_null() {
            return None;
        }
        let pasted = std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned();
        SDL_free(text.cast());
        Some(pasted).filter(|t| !t.is_empty())
    }
}

/// Window scale: egui points to pixels, and window coordinates to pixels.
#[derive(Clone, Copy, Debug)]
pub struct Scale {
    pub pixels_per_point: f32,
    pub density: f32,
    /// The client area in window coordinates, which SDL's mouse positions and its touches
    /// normalized to 0...1 are measured in.
    pub size: Vec2,
}

impl Scale {
    pub fn of(window: *mut SDL_Window) -> Self {
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live window.
        let (display, density) = unsafe {
            SDL_GetWindowSize(window, &mut w, &mut h);
            (SDL_GetWindowDisplayScale(window), SDL_GetWindowPixelDensity(window))
        };
        let density = if density > 0.0 { density } else { 1.0 };
        let pixels_per_point = if display > 0.0 { display } else { density };
        Self {
            pixels_per_point,
            density,
            size: Vec2::new(w.max(0) as f32, h.max(0) as f32),
        }
    }

    /// Window coordinates to egui points.
    pub fn point(&self, x: f32, y: f32) -> Pos2 {
        let f = self.density / self.pixels_per_point;
        Pos2::new(x * f, y * f)
    }
}

/// The monitor's size in egui points (the OS scale divided out): Auto's zoom follows it, and it
/// is read every frame, so docking or undocking changes the zoom without a restart.
fn monitor_size(window: *mut SDL_Window, scale: &Scale) -> Option<Vec2> {
    // SAFETY: a live window; the mode pointer is owned by SDL.
    unsafe {
        let mode = SDL_GetCurrentDisplayMode(SDL_GetDisplayForWindow(window));
        if mode.is_null() {
            return None;
        }
        let mode = &*mode;
        let density = if mode.pixel_density > 0.0 { mode.pixel_density } else { 1.0 };
        let points = if scale.pixels_per_point > 0.0 { scale.pixels_per_point } else { 1.0 };
        Some(Vec2::new(mode.w.max(0) as f32 * density / points, mode.h.max(0) as f32 * density / points))
    }
}

pub(crate) fn premultiplied_blend() -> SDL_BlendMode {
    SDL_ComposeCustomBlendMode(
        SDL_BLENDFACTOR_ONE,
        SDL_BLENDFACTOR_ONE_MINUS_SRC_ALPHA,
        SDL_BLENDOPERATION_ADD,
        SDL_BLENDFACTOR_ONE_MINUS_DST_ALPHA,
        SDL_BLENDFACTOR_ONE,
        SDL_BLENDOPERATION_ADD,
    )
}

fn key_of(code: SDL_Keycode) -> Option<Key> {
    Some(match code {
        SDLK_LEFT => Key::ArrowLeft,
        SDLK_RIGHT => Key::ArrowRight,
        SDLK_UP => Key::ArrowUp,
        SDLK_DOWN => Key::ArrowDown,
        SDLK_RETURN | SDLK_KP_ENTER => Key::Enter,
        SDLK_ESCAPE => Key::Escape,
        SDLK_TAB => Key::Tab,
        SDLK_BACKSPACE => Key::Backspace,
        SDLK_DELETE => Key::Delete,
        SDLK_HOME => Key::Home,
        SDLK_END => Key::End,
        SDLK_PAGEUP => Key::PageUp,
        SDLK_PAGEDOWN => Key::PageDown,
        SDLK_SPACE => Key::Space,
        SDLK_INSERT => Key::Insert,
        SDLK_F1 => Key::F1,
        SDLK_F2 => Key::F2,
        SDLK_F10 => Key::F10,
        SDLK_F11 => Key::F11,
        SDLK_EQUALS => Key::Equals,
        SDLK_PLUS | SDLK_KP_PLUS => Key::Plus,
        SDLK_MINUS | SDLK_KP_MINUS => Key::Minus,
        SDLK_KP_0 => Key::Num0,
        SDLK_KP_1 => Key::Num1,
        SDLK_KP_2 => Key::Num2,
        SDLK_KP_3 => Key::Num3,
        SDLK_KP_4 => Key::Num4,
        SDLK_KP_5 => Key::Num5,
        SDLK_KP_6 => Key::Num6,
        SDLK_KP_7 => Key::Num7,
        SDLK_KP_8 => Key::Num8,
        SDLK_KP_9 => Key::Num9,
        // Shift and the key with ? on it (SDL's key codes follow the layout and Shift).
        SDLK_QUESTION => Key::Questionmark,
        _ => {
            let c = char::from_u32(code.0)?;
            if c.is_ascii_alphabetic() {
                return Key::from_name(&c.to_ascii_uppercase().to_string());
            }
            if c.is_ascii_digit() {
                return Key::from_name(&c.to_string());
            }
            return None;
        }
    })
}

fn modifiers_of(m: SDL_Keymod) -> Modifiers {
    let has = |flag: SDL_Keymod| m.0 & flag.0 != 0;
    let ctrl = has(SDL_KMOD_CTRL);
    Modifiers {
        alt: has(SDL_KMOD_ALT),
        ctrl,
        shift: has(SDL_KMOD_SHIFT),
        mac_cmd: cfg!(any(target_os = "macos", target_os = "ios")) && has(SDL_KMOD_GUI),
        command: if cfg!(any(target_os = "macos", target_os = "ios")) { has(SDL_KMOD_GUI) } else { ctrl },
    }
}

/// A synthetic key press and release, for gamepad navigation.
pub fn tap(key: Key) -> [Event; 2] {
    let event = |pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    [event(true), event(false)]
}

/// Scrolls the enclosing scroll area to the keyboard-focused widget when focus moves. egui
/// does not do this itself, so on a gamepad the stream menu's lower rows took focus out of sight.
/// Call it first in the scroll area's content, with the id it returned last time.
pub fn follow_focus(ui: &mut egui::Ui, last: &mut Option<egui::Id>) {
    follow_focus_inset(ui, last, 0.0);
}

/// [`follow_focus`] for content that scrolls beneath chrome: the widget comes to rest `top_inset`
/// below the area's top edge.
fn follow_focus_inset(ui: &mut egui::Ui, last: &mut Option<egui::Id>, top_inset: f32) {
    let focused = ui.ctx().memory(|m| m.focused());
    if focused == *last {
        return;
    }
    *last = focused;
    if let Some(response) = focused.and_then(|id| ui.ctx().read_response(id))
        && holds(ui, &response) {
            ui.scroll_to_rect(response.rect.with_min_y(response.rect.top() - top_inset), None);
        }
}

/// Whether the scroll area whose content `ui` is holds the widget: not a header or a side list
/// beside it. A widget still showing is clipped to its own area, so one showing outside this
/// area's view is another's. One out of sight (clipped away) is this area's when it lies in its
/// content: that starts at the area's top edge less the scroll offset, nothing of it above or beside.
fn holds(ui: &egui::Ui, response: &egui::Response) -> bool {
    // Chrome floats in its own layer, over the area and out of its hands.
    if response.layer_id != ui.layer_id() {
        return false;
    }
    if response.interact_rect.is_positive() {
        return ui.clip_rect().contains_rect(response.interact_rect);
    }
    let (rect, content) = (response.rect, ui.max_rect());
    content.x_range().contains(rect.center().x) && rect.center().y >= content.top()
}

impl Gui {
    /// Sizes the stream overlay pass for the current window and Control Center scale: while the
    /// Control Center is open with its own scale (`control_center_scale != 0`), that scale applies
    /// without resizing the stream or launcher; otherwise `ui_zoom` (including Auto for the active
    /// display mode) applies.
    pub(crate) fn follow_overlay_zoom(
        &self,
        window: *mut SDL_Window,
        menu_visible: bool,
        ui_zoom: u32,
        control_center_scale: u32,
    ) {
        let scale = Scale::of(window);
        let height = monitor_size(window, &scale).map(|size| size.y);
        let zoom = nightjar_desktop_ui::ui::viewport_scale::overlay_zoom_percent(
            menu_visible,
            ui_zoom,
            control_center_scale,
            height,
            scale.pixels_per_point,
        ) as f32
            / 100.0;
        if (self.ctx.zoom_factor() - zoom).abs() > f32::EPSILON {
            self.ctx.set_zoom_factor(zoom);
        }
    }

    pub fn new() -> Self {
        let ctx = egui::Context::default();
        // The UI zoom is ours (85-250 % steps, saved in the settings); egui's own Ctrl+=/-/0 would
        // zoom outside those steps and never be saved.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        Self {
            ctx,
            textures: HashMap::new(),
            max_texture_side: None,
            events: Vec::new(),
            modifiers: Modifiers::NONE,
            start: Instant::now(),
            xy: Vec::new(),
            colors: Vec::new(),
            cursor: None,
            cursors: HashMap::new(),
            focused: true,
            ime_composing: false,
            ime_area: None,
            a11y: None,
            readable: true,
            ran: Instant::now(),
            repaint_delay: Duration::MAX,
            glass: {
                let glass = Glass::new(live_glass::forced_by(std::env::var("NIGHTJAR_GLASS").ok().as_deref()));
                // The probe's result and crash guard live beside the settings; tests keep theirs in memory.
                #[cfg(not(test))]
                let glass = glass.remembering(nightjar_desktop_ui::live_glass::Memory::in_config_dir());
                glass
            },
            chain: Chain::default(),
            tier_set: None,
            no_output_said: false,
            window_state: std::ptr::null_mut(),
            on_screen: None,
            overlay: OverlayShown::default(),
            active_fingers: Vec::new(),
            touch_button_down: false,
            touch_cleared_this_release: false,
            touch_release_pending: false,
            deferred_events: Vec::new(),
            deferring_touch_frame: false,
        }
    }

    /// Frees everything made on the renderer, which is about to go. egui keeps no images, so the
    /// textures' owners make theirs again after [`Self::renderer_changed`].
    pub fn release_renderer(&mut self) {
        self.chain.release();
        self.overlay.digest = None;
        for (_, texture) in self.textures.drain() {
            // SAFETY: textures we created, on the renderer still alive.
            unsafe { SDL_DestroyTexture(texture) };
        }
    }

    /// A new renderer: egui sends the font atlas whole on the next frame ([`resend_fonts`]), and
    /// the next frame is drawn whole, glass tried and measured again on it, as at start.
    pub fn renderer_changed(&mut self) {
        self.max_texture_side = None;
        self.overlay.digest = None;
        resend_fonts(&self.ctx);
        self.glass.renderer_changed();
        self.on_screen = None;
        self.repaint_delay = Duration::ZERO;
    }

    /// Whether the next frame may time live glass's chain, which reads back from the GPU renderer
    /// (`live_glass::Glass::timing`): that frame stays in the back buffer (`sdl::read_back_frames`).
    pub fn glass_timing(&self) -> bool {
        self.glass.timing()
    }

    /// The display's refresh rate: live glass has to fit its frame.
    pub fn set_refresh(&mut self, hz: f32) {
        self.glass.set_refresh(hz);
    }

    /// Whether the coming frames draw over a stream's video. Stream frames call this first thing,
    /// also those that draw nothing else: from then on there is no chain and no live glass.
    pub fn set_over_video(&mut self, over_video: bool) {
        if self.glass.set_over_video(over_video) {
            self.chain.release();
            self.clear_touch_state();
        }
        // The stream menu and overlay keep the night look in every theme.
        crate::theme::set_over_video(&self.ctx, over_video);
        // The motors and the speakers belong to the game while it is on screen.
        nightjar_desktop_ui::ui::feedback_hook::set_stream_active(&self.ctx, over_video);
    }

    /// Tells this pass's glass its tier.
    fn prepare_glass(&mut self) {
        let tier = self.glass.pass_tier();
        if self.tier_set != Some(tier) {
            self.tier_set = Some(tier);
            live_glass::set_tier(&self.ctx, tier);
        }
    }

    /// How long until egui wants its next pass, at most one per `frame` after the last: hover
    /// fades, smooth scrolling, an opening list or a layout settling after a click ask for frames
    /// of their own, without any input arriving. None while nothing animates.
    pub fn repaint_in(&self, frame: Duration) -> Option<Duration> {
        if self.repaint_delay == Duration::MAX {
            return None;
        }
        let due = self.ran + self.repaint_delay.max(frame);
        Some(due.saturating_duration_since(Instant::now()))
    }

    /// Gives screen readers the launcher and the stream menu. Call before the window is shown.
    pub fn attach_accessibility(&mut self, window: *mut SDL_Window, wake: crate::hosts::Waker) -> Result<(), String> {
        self.a11y = Some(crate::a11y::Accessibility::attach(window, wake)?);
        Ok(())
    }

    /// The launcher and a stream's menu are read to screen readers; a stream's frames without its
    /// menu (the overlay, toasts) build no tree, which would cost every frame at the stream's rate.
    pub fn set_readable(&mut self, readable: bool) {
        self.readable = readable;
    }

    pub fn push(&mut self, event: Event) {
        self.events.push(event);
    }

    fn push_event(&mut self, event: Event) {
        if self.deferring_touch_frame {
            self.deferred_events.push(event);
        } else {
            self.events.push(event);
        }
    }

    /// Emits `PointerGone` on the current pass and routes the new touch press to the immediate
    /// next pass whenever egui still holds a previous pointer position (e.g. from a mouse hover).
    /// Prevents `PointerState::delta` from jumping from the old cursor to the new touch point and
    /// snapping `ScrollArea` / `ComboBox` offsets on touch-down (nightjar#333).
    fn begin_touch_clear_if_needed(&mut self) {
        if !self.deferring_touch_frame
            && self.ctx.input(|i| i.pointer.latest_pos()).is_some()
            && !matches!(self.events.last(), Some(Event::PointerGone))
        {
            self.events.push(Event::PointerGone);
            self.deferring_touch_frame = true;
        }
    }

    pub(crate) fn clear_touch_state(&mut self) {
        self.active_fingers.clear();
        self.touch_button_down = false;
        self.touch_cleared_this_release = false;
        self.touch_release_pending = false;
    }

    /// Drains queued events for one egui pass, appending `PointerGone` if a touch ended without
    /// a matching `SDL_TOUCH_MOUSEID` button release.
    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        let mut events = std::mem::take(&mut self.events);
        if self.touch_release_pending && !self.deferring_touch_frame {
            events.push(Event::PointerGone);
            self.touch_release_pending = false;
        }
        self.touch_cleared_this_release = false;
        self.deferring_touch_frame = false;
        events
    }

    /// Promotes any touch-press events deferred past a `PointerGone` clear into `self.events`
    /// and schedules an immediate next pass.
    pub(crate) fn promote_deferred_events(&mut self) -> bool {
        if self.deferred_events.is_empty() {
            return false;
        }
        self.events.append(&mut self.deferred_events);
        self.repaint_delay = Duration::ZERO;
        true
    }

    /// Tells egui a touch screen is here before the first finger. A scroll area offers drag-to-scroll
    /// only once egui has seen a touch (`InputState::has_touch_screen`), and the area a first finger
    /// presses has to exist a frame before that press, so one touch that starts and ends at once is
    /// announced. Call it before the first frame when SDL reports a touch screen.
    pub fn prime_touch(&mut self, present: bool) {
        if !present {
            return;
        }
        let touch = |phase| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos: Pos2::ZERO,
            force: None,
        };
        self.events.push(touch(egui::TouchPhase::Start));
        self.events.push(touch(egui::TouchPhase::End));
    }

    /// Clears egui pointer hover/tooltip state (for example when pointer routing leaves the
    /// floating Control Center orb during an active stream).
    pub fn pointer_gone(&mut self) {
        self.clear_touch_state();
        self.events.push(Event::PointerGone);
    }

    /// Takes an SDL event. Returns whether egui used it.
    pub fn handle(&mut self, event: &SDL_Event, scale: Scale) -> bool {
        // Points are the zoomed ones: egui's pixels per point is the display's times the zoom.
        let zoom = self.ctx.zoom_factor();
        let point = |x: f32, y: f32| {
            let p = scale.point(x, y);
            Pos2::new(p.x / zoom, p.y / zoom)
        };
        // SAFETY: the union member read matches the event type.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            match kind {
                SDL_EVENT_MOUSE_MOTION => {
                    let m = event.motion;
                    if m.which == SDL_TOUCH_MOUSEID {
                        // In real SDL3 (`SDL_touch.c`), touch-down emits `MOUSE_MOTION(TOUCH)`
                        // right BEFORE `MOUSE_BUTTON_DOWN(TOUCH)` and `FINGER_DOWN`, while
                        // touch-up emits `MOUSE_BUTTON_UP(TOUCH)` BEFORE `FINGER_UP`. Drop only
                        // stray post-release touch motion; allow touch-down positioning through
                        // the `PointerGone` clear guard so the press frame has zero delta.
                        if self.touch_cleared_this_release
                            && !self.touch_button_down
                            && self.active_fingers.is_empty()
                        {
                            return false;
                        }
                        if !self.touch_button_down && self.active_fingers.is_empty() {
                            self.begin_touch_clear_if_needed();
                        }
                    } else if self.touch_button_down && !self.active_fingers.is_empty() {
                        // Suppress stray OS/virtual mouse cursor jitter while an active touch
                        // drag is underway. Real mouse clicks, focus loss, and mode switches
                        // always clear touch state so mouse input can never get stuck.
                        return false;
                    } else {
                        self.clear_touch_state();
                    }
                    self.push_event(Event::PointerMoved(point(m.x, m.y)));
                }
                SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                    let b = event.button;
                    let button = match i32::from(b.button) {
                        SDL_BUTTON_LEFT => PointerButton::Primary,
                        SDL_BUTTON_RIGHT => PointerButton::Secondary,
                        SDL_BUTTON_MIDDLE => PointerButton::Middle,
                        _ => return false,
                    };
                    if b.which == SDL_TOUCH_MOUSEID {
                        if b.down {
                            self.touch_button_down = true;
                            self.touch_cleared_this_release = false;
                            self.touch_release_pending = false;
                            self.begin_touch_clear_if_needed();
                        } else {
                            self.touch_button_down = false;
                        }
                    } else {
                        self.clear_touch_state();
                    }
                    self.push_event(Event::PointerButton {
                        pos: point(b.x, b.y),
                        button,
                        pressed: b.down,
                        modifiers: self.modifiers,
                    });
                    // Clear touch pointer presence AFTER the button release so egui computes click
                    // and flick velocity first, then resets `latest_pos = None` before the next
                    // touch begins elsewhere (prevents ScrollArea/ComboBox jumping, nightjar#333).
                    if !b.down && b.which == SDL_TOUCH_MOUSEID {
                        self.push_event(Event::PointerGone);
                        self.touch_release_pending = false;
                        self.touch_cleared_this_release = true;
                    }
                }
                SDL_EVENT_MOUSE_WHEEL => {
                    let w = event.wheel;
                    let (x, y) = crate::sdl::wheel_turn(&w);
                    // egui scrolls what is under the pointer it last heard of: a turn with no
                    // motion before it (the window just opened, a stream just ended, a touchpad's
                    // two fingers that move no pointer) scrolled nothing until the pointer moved.
                    self.push_event(Event::PointerMoved(point(w.mouse_x, w.mouse_y)));
                    self.push_event(Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta: Vec2::new(x, y),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: self.modifiers,
                    });
                }
                SDL_EVENT_WINDOW_MOUSE_LEAVE => self.push_event(Event::PointerGone),
                // SDL also sends the virtual mouse a touch makes (`SDL_TOUCH_MOUSEID`), and that
                // is what egui's pointer sees, as a mouse's would: a tap clicks and a drag scrolls
                // a scroll area, whose drag-to-scroll egui turns on once a touch has been seen.
                // The finger itself is the touch egui tracks for that, never a second pointer.
                SDL_EVENT_FINGER_DOWN | SDL_EVENT_FINGER_MOTION | SDL_EVENT_FINGER_UP | SDL_EVENT_FINGER_CANCELED => {
                    let f = event.tfinger;
                    let phase = match kind {
                        SDL_EVENT_FINGER_DOWN => {
                            let id = f.fingerID.0;
                            if !self.active_fingers.contains(&id) {
                                self.active_fingers.push(id);
                            }
                            self.touch_cleared_this_release = false;
                            self.touch_release_pending = false;
                            if self.active_fingers.len() == 1 && !self.touch_button_down {
                                self.begin_touch_clear_if_needed();
                            }
                            egui::TouchPhase::Start
                        }
                        SDL_EVENT_FINGER_UP => egui::TouchPhase::End,
                        SDL_EVENT_FINGER_CANCELED => egui::TouchPhase::Cancel,
                        _ => egui::TouchPhase::Move,
                    };
                    self.push_event(Event::Touch {
                        device_id: egui::TouchDeviceId(f.touchID.0),
                        id: egui::TouchId(f.fingerID.0),
                        phase,
                        pos: point(f.x * scale.size.x, f.y * scale.size.y),
                        force: Some(f.pressure.clamp(0.0, 1.0)),
                    });
                    if matches!(kind, SDL_EVENT_FINGER_UP | SDL_EVENT_FINGER_CANCELED) {
                        self.active_fingers.retain(|&fid| fid != f.fingerID.0);
                        if self.active_fingers.is_empty() && !self.touch_button_down {
                            if self.touch_cleared_this_release {
                                // `MOUSE_BUTTON_UP(SDL_TOUCH_MOUSEID)` already emitted `PointerGone`.
                            } else if kind == SDL_EVENT_FINGER_CANCELED {
                                self.push_event(Event::PointerGone);
                                self.touch_release_pending = false;
                                self.touch_cleared_this_release = true;
                            } else {
                                self.touch_release_pending = true;
                            }
                        }
                    }
                }
                SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
                    let k = event.key;
                    self.sync_modifiers(modifiers_of(k.r#mod));
                    if let Some(key) = key_of(k.key) {
                        if k.down {
                            let paste = (key == Key::V && self.modifiers.command)
                                || (key == Key::Insert
                                    && self.modifiers.shift
                                    && !self.modifiers.command
                                    && !self.modifiers.ctrl);
                            let cut = (key == Key::X && self.modifiers.command)
                                || (key == Key::Delete
                                    && self.modifiers.shift
                                    && !self.modifiers.command
                                    && !self.modifiers.ctrl);
                            let copy = (key == Key::C && self.modifiers.command)
                                || (key == Key::Insert
                                    && self.modifiers.ctrl
                                    && !self.modifiers.shift
                                    && !self.modifiers.alt);
                            if paste {
                                if let Some(pasted) = clipboard_text() {
                                    self.events.push(Event::Paste(pasted));
                                }
                            } else if cut {
                                self.events.push(Event::Cut);
                            } else if copy {
                                self.events.push(Event::Copy);
                            }
                        }
                        self.events.push(Event::Key {
                            key,
                            physical_key: None,
                            pressed: k.down,
                            repeat: k.repeat,
                            modifiers: self.modifiers,
                        });
                    }
                }
                SDL_EVENT_TEXT_EDITING => ime::handle_text_editing(&mut self.ime_composing, &mut self.events, &event.edit),
                SDL_EVENT_TEXT_INPUT => {
                    if !ime::handle_text_input(&mut self.ime_composing, &mut self.events, &event.text) {
                        return false;
                    }
                }
                SDL_EVENT_WINDOW_FOCUS_GAINED => {
                    self.focused = true;
                    if let Some(a11y) = &mut self.a11y { a11y.focus(true); }
                    self.sync_modifiers(modifiers_of(SDL_GetModState()));
                    self.events.push(Event::WindowFocused(true));
                }
                SDL_EVENT_WINDOW_FOCUS_LOST => {
                    self.focused = false;
                    self.clear_touch_state();
                    self.deferred_events.clear();
                    self.deferring_touch_frame = false;
                    if let Some(a11y) = &mut self.a11y { a11y.focus(false); }
                    self.sync_modifiers(Modifiers::NONE);
                    ime::clear_composition(&mut self.ime_composing, &mut self.events);
                    self.events.push(Event::WindowFocused(false));
                }
                SDL_EVENT_RENDER_TARGETS_RESET => {
                    self.glass.invalidate();
                    return false;
                }
                SDL_EVENT_RENDER_DEVICE_RESET | SDL_EVENT_RENDER_DEVICE_LOST => {
                    self.glass.invalidate();
                    self.chain.release();
                    return false;
                }
                _ => return false,
            }
        }
        true
    }

    fn sync_modifiers(&mut self, modifiers: Modifiers) {
        if modifiers != self.modifiers {
            self.modifiers = modifiers;
            self.events.push(Event::ModifiersChanged(modifiers));
        }
    }

    /// Runs one egui pass over the window.
    pub fn run(
        &mut self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        ui: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let scale = Scale::of(window);
        let monitor = monitor_size(window, &scale);
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live renderer.
        unsafe { SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h) };
        // The UI zoom multiplies the display scale; egui lays out in points of the product.
        let ppp = scale.pixels_per_point * self.ctx.zoom_factor();
        if let Some(a11y) = &mut self.a11y {
            a11y.begin_pass(&self.ctx, &mut self.events, self.readable);
        }
        let pointer = software_pointer(renderer);
        if pointer {
            self.sync_pointer(&scale);
        }
        let max_texture_side = *self.max_texture_side.get_or_insert_with(|| {
            // SAFETY: the live renderer owns this property set for the duration of the query.
            let limit = unsafe {
                SDL_GetNumberProperty(
                    SDL_GetRendererProperties(renderer),
                    SDL_PROP_RENDERER_MAX_TEXTURE_SIZE_NUMBER,
                    0,
                )
            };
            font_atlas_side(limit)
        });
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(w as f32 / ppp, h as f32 / ppp),
            )),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: self.take_events(),
            focused: self.focused,
            max_texture_side: Some(max_texture_side),
            ..Default::default()
        };
        if let Some(viewport) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            viewport.native_pixels_per_point = Some(scale.pixels_per_point);
            viewport.monitor_size = monitor;
        } else {
            input.viewports.insert(
                egui::ViewportId::ROOT,
                egui::ViewportInfo {
                    native_pixels_per_point: Some(scale.pixels_per_point),
                    monitor_size: monitor,
                    focused: Some(self.focused),
                    ..Default::default()
                },
            );
        }
        self.prepare_glass();
        self.ran = Instant::now();
        let mut ui = ui;
        let output = self.ctx.run_ui(input, |root| {
            ui(root);
            if pointer {
                paint_pointer(root.ctx());
            }
        });
        self.note_repaint(&output);
        self.promote_deferred_events();
        output
    }

    /// Moves egui's pointer to where SDL has the mouse now, for the pointer the GUI draws
    /// (`software_pointer`): during a stream the mouse's motion goes to the PC, not to `handle`,
    /// so a menu opened over the stream would otherwise draw the arrow where egui last saw it.
    /// Without a mouse there is nothing to follow, and no arrow appears where none moved.
    fn sync_pointer(&mut self, scale: &Scale) {
        let (mut x, mut y) = (0.0f32, 0.0f32);
        // SAFETY: SDL's mouse state, on the main thread.
        unsafe {
            if !SDL_HasMouse() {
                return;
            }
            SDL_GetMouseState(&mut x, &mut y);
        }
        let zoom = self.ctx.zoom_factor();
        let p = scale.point(x, y);
        let live = Pos2::new(p.x / zoom, p.y / zoom);
        let seen = self.ctx.input(|input| input.pointer.latest_pos());
        if seen.is_none_or(|seen| seen.distance(live) > 0.5) {
            self.events.push(Event::PointerMoved(live));
        }
    }

    fn note_repaint(&mut self, output: &egui::FullOutput) {
        // egui says "never" with Duration::MAX; anything past a minute is the same here.
        self.repaint_delay = output.viewport_output.get(&egui::ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .filter(|d| *d < Duration::from_secs(60))
            .unwrap_or(Duration::MAX);
    }

    /// Applies platform requests: text input, clipboard, cursor, and the screen reader's tree.
    pub fn platform(&mut self, window: *mut SDL_Window, output: &egui::PlatformOutput) {
        if let (Some(a11y), Some(update)) = (&mut self.a11y, &output.accesskit_update) {
            a11y.update(window, update);
        }
        // SDL's own state, not a copy: a stream's text field starts and stops text input too.
        // The candidate rect is in window coordinates: egui points times the zoom, the display
        // scale and the inverse pixel density (as the mouse path's `density /
        // pixels_per_point` inverted); the zoom alone put it at the wrong place on HiDPI.
        let scale = Scale::of(window);
        let factor = self.ctx.zoom_factor() * scale.pixels_per_point / scale.density;
        // SAFETY: a live window.
        unsafe { ime::sync_platform_text_input(window, &mut self.ime_area, output.ime, factor) };
        for command in &output.commands {
            if let egui::OutputCommand::CopyText(text) = command
                && let Ok(text) = CString::new(text.as_str()) {
                    // SAFETY: a NUL-terminated string.
                    unsafe { SDL_SetClipboardText(text.as_ptr()) };
                }
        }
        if self.cursor != Some(output.cursor_icon) {
            self.cursor = Some(output.cursor_icon);
            let id = match output.cursor_icon {
                egui::CursorIcon::Text => SDL_SYSTEM_CURSOR_TEXT,
                egui::CursorIcon::PointingHand => SDL_SYSTEM_CURSOR_POINTER,
                egui::CursorIcon::ResizeHorizontal => SDL_SYSTEM_CURSOR_EW_RESIZE,
                _ => SDL_SYSTEM_CURSOR_DEFAULT,
            };
            let cursor = *self
                .cursors
                .entry(id.0)
                // SAFETY: creating a system cursor.
                .or_insert_with(|| unsafe { SDL_CreateSystemCursor(id) });
            if !cursor.is_null() {
                // SAFETY: a cursor we created.
                unsafe { SDL_SetCursor(cursor) };
            }
        }
    }

    /// The launcher's frame: drawn only when it differs from what the window shows, or `must_draw`
    /// (the window itself changed). `clear` runs just before drawing. False when nothing was
    /// drawn: the caller presents nothing, so a launcher at rest uses no GPU however often it wakes.
    /// The next frame runs the blur chain again, as a moving frame does.
    #[cfg(feature = "demo-library")]
    pub fn redo_glass(&mut self) {
        self.glass.invalidate();
    }

    /// The window's size in pixels and egui's points per pixel: what an overlay pass depends on
    /// besides its content.
    pub fn surface(&self, window: *mut SDL_Window, renderer: *mut SDL_Renderer) -> ((i32, i32), f32) {
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live renderer and two live integers.
        unsafe { SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h) };
        ((w, h), Scale::of(window).pixels_per_point * self.ctx.zoom_factor())
    }

    /// The digest of the overlay pass that drew last, if any.
    pub fn overlay_shown(&self) -> Option<u64> {
        self.overlay.digest
    }

    /// Pixel bounding box `[x0, y0, x1, y1]` of the shapes the last overlay pass drew, if any.
    pub fn overlay_bounds(&self) -> Option<[i32; 4]> {
        self.overlay.bounds
    }

    /// Whether input reached egui since its last pass.
    pub fn input_pending(&self) -> bool {
        !self.events.is_empty() || !self.deferred_events.is_empty() || self.touch_release_pending
    }

    /// Whether egui asked for another pass after its last one (an animation, a settling layout).
    pub fn animating(&self) -> bool {
        self.repaint_delay != Duration::MAX
    }

    /// The render state the passes painted from now on draw their meshes with on the window's
    /// target, until it is set to null again: a stream's video-only frame on a PQ output, where
    /// SDL drops its own draws and `stream::ui_pq` writes them as PQ. The state must outlive
    /// the frame's flush.
    pub fn set_window_state(&mut self, state: *mut SDL_GPURenderState) {
        self.window_state = state;
    }

    fn paint_stored_overlay(&mut self, renderer: *mut SDL_Renderer, output: egui::FullOutput) {
        let primitives = std::mem::take(&mut self.overlay.primitives);
        self.paint_tessellated(renderer, output, &primitives);
        self.overlay.primitives = primitives;
    }

    /// Repaints the shapes the last overlay pass drew, without running egui. Only valid while
    /// [`Self::overlay_shown`] is the digest of the frame being drawn.
    pub fn overlay_repaint(&mut self, renderer: *mut SDL_Renderer) {
        self.on_screen = None;
        let output = egui::FullOutput { pixels_per_point: self.overlay.ppp, ..Default::default() };
        self.paint_stored_overlay(renderer, output);
    }

    /// Draws a stream overlay pass that ran egui for `digest`, and keeps its shapes for
    /// [`Self::overlay_repaint`].
    pub fn overlay_paint(&mut self, renderer: *mut SDL_Renderer, mut output: egui::FullOutput, digest: u64) {
        self.on_screen = None;
        let ppp = output.pixels_per_point;
        let primitives = self.ctx.tessellate(std::mem::take(&mut output.shapes), ppp);
        let bounds = overlay_bounds::primitive_bounds(&primitives, ppp);
        self.overlay = OverlayShown { digest: Some(digest), primitives, ppp, bounds, print: None };
        self.paint_stored_overlay(renderer, output);
    }

    /// Like [`Self::overlay_paint`] for the KMS software canvas, where a repaint costs a full
    /// software rasterization on the present thread: when the plane keeps its frame and the shapes
    /// print as the last pass's, nothing is cleared or painted and false is returned. Otherwise
    /// `clear` runs, the shapes are painted and true is returned.
    pub fn overlay_paint_unchanged(
        &mut self,
        renderer: *mut SDL_Renderer,
        mut output: egui::FullOutput,
        digest: u64,
        keeps_frame: bool,
        clear: impl FnOnce(),
    ) -> bool {
        let ppp = output.pixels_per_point;
        let primitives = self.ctx.tessellate(std::mem::take(&mut output.shapes), ppp);
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live renderer and two live integers.
        unsafe { SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h) };
        let print = live_glass::frame_print(&primitives, ppp, (w, h));
        let skip = overlay_paint_skippable(keeps_frame, self.overlay.print, print, !output.textures_delta.is_empty());
        let bounds = if skip { self.overlay.bounds } else { overlay_bounds::primitive_bounds(&primitives, ppp) };
        self.overlay = OverlayShown { digest: Some(digest), primitives, ppp, bounds, print: Some(print) };
        if skip {
            return false;
        }
        self.on_screen = None;
        clear();
        let primitives = std::mem::take(&mut self.overlay.primitives);
        self.paint_tessellated(renderer, output, &primitives);
        self.overlay.primitives = primitives;
        true
    }

    pub fn paint_if_changed(&mut self, renderer: *mut SDL_Renderer, mut output: egui::FullOutput, must_draw: bool, clear: impl FnOnce()) -> bool {
        let ppp = output.pixels_per_point;
        let primitives = self.ctx.tessellate(std::mem::take(&mut output.shapes), ppp);
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live renderer and two live integers.
        unsafe { SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h) };
        let print = live_glass::frame_print(&primitives, ppp, (w, h));
        let textures = !output.textures_delta.is_empty();
        if !live_glass::frame_differs(self.on_screen, print, must_draw, textures) {
            return false;
        }
        self.on_screen = Some(print);
        clear();
        self.paint_tessellated(renderer, output, &primitives);
        true
    }

    /// Drops every texture, before the renderer goes away.
    pub fn destroy(&mut self) {
        // The subclassing adapter comes off the window before the window goes.
        self.a11y = None;
        self.chain.release();
        self.overlay.digest = None;
        for (_, texture) in self.textures.drain() {
            // SAFETY: textures we created.
            unsafe { SDL_DestroyTexture(texture) };
        }
        for (_, cursor) in self.cursors.drain() {
            // SAFETY: cursors we created.
            unsafe { SDL_DestroyCursor(cursor) };
        }
    }
}

/// egui allocates the full width immediately and requires at least 1024 pixels. Keep the
/// usual 8192 on large and unbounded renderers, but fit smaller ones (Rubylight #274).
fn font_atlas_side(limit: i64) -> usize {
    if limit <= 0 { 8192 } else { limit.clamp(1024, 8192) as usize }
}

/// Makes egui build its fonts again, so the next frame sends the font atlas whole instead of only
/// the glyphs added since. Nightjar installs no glyph rasterizers: setting none changes nothing else.
fn resend_fonts(ctx: &egui::Context) {
    ctx.set_glyph_rasterizers(Vec::new());
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod overlay_rerun_tests;

/// Whether the GUI draws the pointer itself: straight to the display (KMS) on the GPU renderer
/// the Vulkan driver holds DRM master, so SDL cannot put its cursor on the display's cursor plane,
/// and the pointer SDL would show is drawn here instead, as an arrow. SDL shows its cursor while
/// `SDL_CursorVisible` and the window is not in relative mouse mode, which hides it without
/// changing that flag (a stream's Captured mouse mode).
fn software_pointer(renderer: *mut SDL_Renderer) -> bool {
    if !crate::kms::active() || !crate::kms::sdl_cursor_hidden(&crate::sdl::renderer_name(renderer)) {
        return false;
    }
    // SAFETY: SDL's mouse state, on the main thread; a live renderer and its window.
    unsafe {
        let window = SDL_GetRenderWindow(renderer);
        SDL_CursorVisible() && (window.is_null() || !SDL_GetWindowRelativeMouseMode(window))
    }
}

/// An arrow at egui's pointer, over everything else, in points: white with a black outline.
fn paint_pointer(ctx: &egui::Context) {
    let Some(at) = ctx.input(|input| input.pointer.latest_pos()) else { return };
    if ctx.input(|input| input.pointer.is_moving()) {
        ctx.request_repaint();
    }
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("nightjar-kms-pointer")));
    let p = |x: f32, y: f32| at + Vec2::new(x, y);
    let white = egui::Color32::WHITE;
    let black = egui::Stroke::new(1.2, egui::Color32::BLACK);
    // The arrow is concave, so it is filled as convex pieces that stay inside its outline:
    // three triangles fanned from the tip, then the tail.
    let outline = [p(0.0, 0.0), p(0.0, 17.0), p(4.0, 12.5), p(7.5, 20.0), p(10.0, 19.0), p(6.5, 11.5), p(12.0, 12.0)];
    let [tip, left, notch_left, tail_left, tail_right, notch_right, right] = outline;
    for piece in [vec![tip, left, notch_left], vec![tip, notch_left, notch_right], vec![tip, notch_right, right], vec![notch_left, tail_left, tail_right, notch_right]] {
        painter.add(egui::Shape::convex_polygon(piece, white, egui::Stroke::NONE));
    }
    painter.add(egui::Shape::closed_line(outline.to_vec(), black));
}
