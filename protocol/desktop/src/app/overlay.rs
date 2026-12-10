//! What egui draws over the picture: the launch curtain while the game starts (`ui::launch_curtain`),
//! the stream's HUD (the statistics capsule, the toasts and the prompts of a stream without a
//! picture, `ui::stream_hud`), the Session and graphics page, the sheet of shortcuts, and the
//! Control Center (`control_center.rs` hosts it).

use super::*;

pub(crate) type AudioDeviceEntry = (SDL_AudioDeviceID, String);

/// Cached DualSense USB audio device lists for the Control Center fold so expanding it never
/// enumerates OS audio endpoints on every rendered video frame.
pub(crate) struct ControllerAudioCache {
    outputs: Vec<AudioDeviceEntry>,
    inputs: Vec<AudioDeviceEntry>,
    dirty: bool,
    open_last_frame: bool,
}

impl Default for ControllerAudioCache {
    fn default() -> Self {
        Self {
            outputs: Vec::new(),
            inputs: Vec::new(),
            dirty: true,
            open_last_frame: false,
        }
    }
}

impl ControllerAudioCache {
    /// Marks cached audio endpoints stale after an SDL audio hotplug event.
    pub(crate) fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Marks the fold closed so the next open refreshes the cached lists once.
    pub(crate) fn on_fold_closed(&mut self) {
        self.open_last_frame = false;
    }

    /// Returns cached `(outputs, inputs)`, refreshing only when the fold transitions from closed
    /// to open or after [`Self::invalidate`].
    pub(crate) fn devices(&mut self) -> (&[AudioDeviceEntry], &[AudioDeviceEntry]) {
        self.devices_with(controller_audio::outputs, controller_audio::inputs)
    }

    pub(crate) fn devices_with(
        &mut self,
        fetch_outputs: impl FnOnce() -> Vec<AudioDeviceEntry>,
        fetch_inputs: impl FnOnce() -> Vec<AudioDeviceEntry>,
    ) -> (&[AudioDeviceEntry], &[AudioDeviceEntry]) {
        if self.dirty || !self.open_last_frame {
            self.outputs = fetch_outputs();
            self.inputs = fetch_inputs();
            self.dirty = false;
        }
        self.open_last_frame = true;
        (&self.outputs, &self.inputs)
    }
}

/// Resets cached host covers and launcher textures (`hosts` covers/ambients and `launcher`
/// logo/backdrop) after the GUI released or changed renderers.
pub(crate) fn reset_launcher_textures(hosts: &mut Hosts, launcher: &mut Launcher, ctx: &egui::Context) {
    hosts.renderer_changed();
    launcher.renderer_changed(ctx);
    #[cfg(feature = "demo-library")]
    {
        let mut hosts_view = hosts.ui_view();
        ui::demo::covers(&mut hosts_view, ctx);
        hosts.apply_ui_demo(hosts_view);
    }
}

/// Switches `gui` textures between the main window `main_renderer` and a stream overlay plane
/// `renderer` (`kms_scanout`), returning whether textures were released and owners must reset.
pub(crate) fn switch_overlay_target(
    gui_overlay: &mut *mut SDL_Renderer,
    main_renderer: *mut SDL_Renderer,
    renderer: *mut SDL_Renderer,
    gui: &mut Gui,
    overlay: &mut StreamOverlay,
) -> bool {
    let target = if renderer == main_renderer { std::ptr::null_mut() } else { renderer };
    if target == *gui_overlay {
        return false;
    }
    gui.release_renderer();
    gui.renderer_changed();
    overlay.curtain_art = None;
    *gui_overlay = target;
    true
}

/// Moves `gui`, `hosts` covers, and `launcher` textures off an overlay plane renderer back onto
/// the main window's renderer (`kms_scanout`).
pub(crate) fn overlay_back_to_main(
    gui_overlay: &mut *mut SDL_Renderer,
    gui: &mut Gui,
    hosts: &mut Hosts,
    launcher: &mut Launcher,
) -> bool {
    if gui_overlay.is_null() {
        return false;
    }
    gui.release_renderer();
    gui.renderer_changed();
    reset_launcher_textures(hosts, launcher, &gui.ctx);
    *gui_overlay = std::ptr::null_mut();
    true
}

/// UI-owned in-stream menu/overlay state lifted off [`stream::Streaming`].
#[derive(Default)]
pub(crate) struct StreamOverlay {
    /// The Control Center's module and focus, kept while the stream runs.
    pub(crate) center: nightjar_desktop_ui::ui::control_center::State,
    /// What was in the hand last while the Control Center was open: its hints name that device.
    pub(crate) input: input_source::InputSource,
    pub(crate) triggers: control_center::Triggers,
    pub(crate) controller_audio: ControllerAudioCache,
    pub(crate) menu_focus: Option<egui::Id>,
    pub(crate) session_page: Option<session_page::Page>,
    pub(crate) session_link: String,
    pub(crate) session_page_requested: bool,
    pub(crate) pending_exit: Option<session_page::HostExit>,
    pub(crate) hints: session_page::Hints,
    pub(crate) menu_page: stream_menu::Page,
    pub(crate) menu_hotkey: Option<nightjar_policy::stream_menu::Hotkey>,
    /// The held buttons while the menu is open, for its show/hide combo (`menu_combo::Gate`).
    pub(crate) menu_gate: nightjar_policy::controller::menu_combo::Gate,
    pub(crate) menu_hotkeys: Vec<nightjar_policy::stream_menu::Hotkey>,
    /// The game's cover from the launcher's PC, while the launch curtain is down.
    pub(crate) curtain_art: Option<nightjar_desktop_ui::hosts::Art>,
    /// Whether the previous overlay pass had the Control Center open, so closing it flushes
    /// egui's platform cursor reset once instead of leaving `PointingHand` stuck.
    pub(crate) menu_was_visible: bool,
    /// Offered host update version for the streaming PC when it advertises `Feature::HostUpdate`.
    pub(crate) host_update_version: Option<String>,
    /// Set when the player confirms an in-stream host update from the Control Center; consumed on stream end.
    pub(crate) install_host_update: bool,
    /// Launcher UI zoom and Control Center scale in percent (0 = Auto), synced from launcher settings.
    pub(crate) ui_zoom: u32,
    pub(crate) control_center_scale: u32,
    /// Optional draggable translucent ruby orb that opens the Control Center on click.
    pub(crate) floating_orb: ui::stream_hud::FloatingOrbState,
    /// Touch finger currently owning a floating orb press/drag so secondary fingers do not steal it.
    pub(crate) floating_orb_finger: Option<SDL_FingerID>,
    /// Per-frame cached iOS display metrics populated in `App::stream_frame`.
    pub(crate) cached_ios_info: Option<ios_bridge::DisplayInfo>,
    /// Interactive in-stream On-Screen Controls Layout Editor state.
    pub(crate) osc_editor: ui::onscreen_pad::EditorState,
    /// Translucent On-Screen PC Keyboard overlay state.
    pub(crate) pc_keyboard: ui::pc_keyboard::PcKeyboardState,
    /// Opens the system soft keyboard right after Control Center closes.
    pub(crate) open_soft_keyboard: bool,
    /// Set when the player edits or resets the on-screen virtual gamepad layout.
    pub(crate) osc_layout_dirty: bool,
}

impl StreamOverlay {
    pub(crate) fn close_session_page(&mut self, streaming: &mut Streaming) {
        if self.session_page.as_ref().is_some_and(session_page::Page::busy) {
            return;
        }
        self.session_page = None;
        streaming.session_page_open = false;
        streaming.session_page_busy = false;
        streaming.needs_redraw = true;
    }

    pub(crate) fn sync_to_stream(&mut self, streaming: &mut Streaming) {
        if !streaming.menu_visible {
            self.session_page = None;
            self.pending_exit = None;
            self.session_page_requested = false;
            self.menu_page = stream_menu::Page::Grid;
            self.menu_hotkey = None;
            self.menu_gate = Default::default();
            streaming.pending_command = None;
            self.controller_audio.on_fold_closed();
            // Closed: the next frame the Control Center draws is an opening, back where it was left.
            self.center.closed();
        }
        streaming.session_page_open = self.session_page.is_some();
        streaming.session_page_busy = self.session_page.as_ref().is_some_and(session_page::Page::busy);
    }
}

/// Whether a stream with `settings` goes on video planes, drawing straight to the display
/// (`kms_scanout::planned`).
#[cfg(target_os = "linux")]
pub(crate) fn kms_planned(settings: &config::Settings, renderer: *mut SDL_Renderer) -> bool {
    stream::kms_scanout::planned(settings, &sdl::renderer_name(renderer)).is_ok()
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn kms_planned(_settings: &config::Settings, _renderer: *mut SDL_Renderer) -> bool {
    false
}

/// Whether the display Nightjar draws straight to takes HDR10 (`kms_scanout::display_hdr`).
#[cfg(target_os = "linux")]
pub(crate) fn kms_display_hdr(window: *mut SDL_Window) -> bool {
    match stream::kms_scanout::display_hdr(window) {
        Ok(()) => true,
        Err(why) => {
            eprintln!("nightjar: kms: no HDR on video planes: {why}");
            false
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn kms_display_hdr(_window: *mut SDL_Window) -> bool {
    false
}

/// Loads stream-overlay fonts while preserving every non-Latin fallback script already active in
/// `ctx` (from the launcher) and unioning any scripts present in `app_name` / `host_name` so
/// entering or leaving a stream never wipes fallback fonts or rebuilds the font atlas.
pub(crate) fn ensure_overlay_fonts(ctx: &egui::Context, lang: strings::Lang, app_name: &str, host_name: &str) {
    let mut scripts = theme::ScriptSet::current(ctx);
    scripts.merge(theme::ScriptSet::from_text(app_name));
    scripts.merge(theme::ScriptSet::from_text(host_name));
    theme::fonts_for_scripts(ctx, lang, scripts);
}

pub(crate) fn draw_overlay(gui: &mut Gui, window: *mut SDL_Window, renderer: *mut SDL_Renderer, s: &mut Streaming, overlay: &mut StreamOverlay, pads: &mut Gamepads, shortcuts: &mut shortcuts::Shortcuts) -> bool {
    // Glass holds nothing while a stream plays, and draws no live blur over its video.
    gui.set_over_video(true);
    // A stream started from the command line never drew the launcher, which loads these too.
    ensure_overlay_fonts(&gui.ctx, strings::current(), &s.facts.app_name, &s.facts.host_name);
    gui.follow_overlay_zoom(window, s.menu_visible, overlay.ui_zoom, overlay.control_center_scale);
    s.mobile.ui_zoom_factor = gui.ctx.zoom_factor().max(0.1);
    ui::safe_area::set_mobile_context(
        &gui.ctx,
        startup::mobile_context_with_info(window, gui.ctx.zoom_factor(), overlay.cached_ios_info),
    );
    let mut shortcuts_changed = false;
    // While the game is paused on the PC, its line shows where a toast does.
    let toast = s.toast.as_ref().map(|(t, _)| t.clone()).or_else(|| s.quick_suspend.banner().map(str::to_owned));
    let input_only = s.facts.role == nightjar_core::http::AppRole::InputOnly;
    let small_stream = s.small_stream_input_only();
    let mic_only = s.mic_only();
    if !s.menu_visible {
        s.settle_bitrate_slider(nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(&gui.ctx));
    }
    if s.menu_visible || !s.is_focused() {
        let mut released = Vec::new();
        overlay.pc_keyboard.release_modifiers(&mut released);
        if !released.is_empty() {
            let keys: Vec<(u16, bool, u8, u8)> = released
                .iter()
                .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
                .collect();
            s.send_pc_keys(&keys);
        }
    }
    let curtain = s.curtain_view();
    let osc_visible = cfg!(target_os = "ios")
        && nightjar_policy::onscreen_pad::should_show_onscreen_pad(
            s.settings.show_onscreen_controls,
            s.settings.osc_auto_hide,
            s.settings.osc_only_l3_r3,
            pads.connected_count() > 0,
        )
        && s.sends_controllers()
        && !s.menu_visible
        && curtain.is_none()
        && !mic_only
        && !overlay.osc_editor.active;
    if s.mobile.osc_was_active && !osc_visible {
        s.release_virtual_pad(pads);
    }
    s.mobile.osc_was_active = osc_visible;
    let floating_orb_shown = !overlay.osc_editor.active
        && ui::stream_hud::floating_button_visible_for(
            cfg!(target_os = "ios"),
            s.floating_button_enabled(),
            s.is_captured_relative(),
            s.is_focused(),
            s.menu_visible,
            curtain.is_some(),
            mic_only,
        );
    if !floating_orb_shown {
        overlay.floating_orb.dragging = false;
        overlay.floating_orb.last_rect = None;
        overlay.floating_orb_finger = None;
    }
    if !s.overlay_visible && toast.is_none() && !input_only && !s.menu_visible
        && curtain.is_none()
        && !mic_only
        && !floating_orb_shown
        && !osc_visible
        && !overlay.osc_editor.active
        && !overlay.pc_keyboard.visible
    {
        if std::mem::take(&mut overlay.menu_was_visible) {
            gui.platform(window, &egui::PlatformOutput::default());
        }
        if std::mem::take(&mut overlay.open_soft_keyboard) {
            s.open_screen_keyboard(window);
        }
        s.kms_overlay_hidden();
        return false;
    }
    let mode = s.overlay_mode;
    let (anchor, offset) = overlay_anchor(s.overlay_corner);
    let visible = s.overlay_visible;
    let title = format!("{} · {}", s.facts.app_name, s.facts.host_name);
    // Screen readers get the menu and the Remote Input screen, not every frame of the overlay.
    gui.set_readable(s.menu_visible || input_only);
    // The menu and the screens that take input always run egui. The overlay repaints the shapes it
    // drew while what it shows is unchanged: its lines change once a second, not every present.
    let live = s.menu_visible
        || mic_only
        || input_only
        || curtain.is_some()
        || overlay.floating_orb.dragging
        || overlay.osc_editor.active
        || overlay.pc_keyboard.visible;
    let compact_device_line = (s.overlay_visible
        && mode == config::OverlayMode::Compact
        && s.compact_overlay_device_info()
        && !s.overlay.compact.text.is_empty())
    .then(|| compact_with_device_info(s));
    let digest = overlay_digest(
        s,
        mode,
        live,
        &title,
        toast.as_deref(),
        gui.surface(window, renderer),
        compact_device_line.as_ref(),
        floating_orb_shown,
        (overlay.floating_orb.norm_x, overlay.floating_orb.norm_y),
        osc_visible,
    );
    if !gui::overlay_must_run(gui.overlay_shown(), digest, live, gui.input_pending(), gui.animating()) {
        if std::mem::take(&mut overlay.menu_was_visible) {
            gui.platform(window, &egui::PlatformOutput::default());
        }
        if !s.kms_overlay_keeps_frame() {
            s.kms_clear_overlay_canvas();
            gui.overlay_repaint(renderer);
            s.kms_overlay_drawn(gui.overlay_bounds());
        }
        return false;
    }
    let output = gui.run(window, renderer, |ui| {
        let ctx = ui.ctx().clone();
        // The curtain in the root layer, opaque over the picture; the menu and the toasts draw over it.
        if let Some(view) = &curtain {
            let go_hint = overlay.input.go(pads.swap_face_buttons);
            let cancel_hint = overlay.input.back(pads.swap_face_buttons);
            let scene = ui::launch_curtain::Scene {
                game: &s.facts.app_name,
                pc: &s.facts.host_name,
                host_id: s.host_id,
                app_id: s.app().id,
                art: overlay.curtain_art.as_ref(),
                view,
                go_hint: &go_hint,
                cancel_hint: &cancel_hint,
            };
            match ui::launch_curtain::show(ui, &scene) {
                Some(ui::launch_curtain::Pressed::ShowScreen) => s.curtain_show_screen(pads),
                Some(ui::launch_curtain::Pressed::Cancel) => s.curtain_cancel(),
                None => {}
            }
        }
        // The prompts of a stream without a picture stand on the HUD's surface, as the statistics do.
        if mic_only {
            ui::stream_hud::prompt(&ctx, "mic-only", |ui| {
                ui::stream_hud::heading(ui, tr(mic_only_title(s.microphone_muted, s.microphone_unavailable, s.microphone_busy())));
                ui::stream_hud::line(ui, &s.facts.host_name);
                ui.horizontal(|ui| {
                    // Unmuting also tries an unavailable microphone again.
                    let mute = if s.microphone_muted { tr("Unmute") } else { tr("Mute") };
                    if ui.button(mute).clicked() {
                        let muted = !s.microphone_muted;
                        s.mute_microphone(muted, pads);
                        s.needs_redraw = true;
                    }
                    if ui.button(tr("Stop")).clicked() {
                        s.exit = Some(Exit::User);
                    }
                });
            });
        } else if input_only {
            ui::stream_hud::prompt(&ctx, "input-only", |ui| {
                ui::stream_hud::heading(ui, tr("Remote Input connected"));
                ui::stream_hud::line(ui, &title);
                ui::stream_hud::line(ui, tr("Keyboard, mouse and controllers control the PC."));
                if let Some(keys) = shortcuts::chord_for(Scope::Stream, Action::Disconnect) {
                    ui::stream_hud::line(ui, &trf("{} disconnects", &[&keys.text()]));
                }
                if small_stream {
                    let mbps = format!("{:.1}", f64::from(nightjar_policy::launch::estimated_kbps()) / 1000.0);
                    ui::stream_hud::line(ui, &trf("The PC still streams small video (about {} Mbit/s); it isn’t shown.", &[&mbps]));
                }
            });
        }
        if s.menu_visible && overlay.session_page.is_some() {
            // The page stands in the Control Center's frame, as a page a card opened does.
            let lines = page_hosts::connection_lines(s, &overlay.session_link);
            let hints = overlay.hints;
            let mut outcome = session_ui::Outcome::Stay;
            if let Some(mut page) = overlay.session_page.take() {
                control_center::show_page(&ctx, s, overlay, pads, shortcuts.data.len(), tr("Session and graphics"), &title, |ui| {
                    outcome = session_ui::show(ui, &mut page, &lines, hints);
                });
                overlay.session_page = Some(page);
            }
            match outcome {
                session_ui::Outcome::Stay => {}
                session_ui::Outcome::Resume => s.toggle_menu(window, pads),
                session_ui::Outcome::HostMenu => page_hosts::open_host_menu(s, window, pads),
                session_ui::Outcome::Back => {
                    overlay.close_session_page(s);
                    // Back on the module's page, the card that opened this one has the focus again.
                    overlay.center.restore_focus(&ctx);
                }
                session_ui::Outcome::Disconnect | session_ui::Outcome::Leave => s.exit = Some(Exit::User),
            }
        }
        if s.menu_visible && overlay.session_page.is_none() && s.shortcut_sheet.is_some() {
            let from_menu = s.shortcut_sheet == Some(stream::Sheet::FromMenu);
            let style = glyphs::Style::of_brands(pads.pads.iter().map(gamepad::Pad::brand));
            let offered = s.controller_mouse_offered(pads);
            let (quit, menu, back_opens) = (pads.quit_combo(), pads.menu_combo(), pads.back_opens_menu());
            let mut back = false;
            control_center::show_page(&ctx, s, overlay, pads, shortcuts.data.len(), tr("Shortcuts & help"), &title, |ui| {
                back = menu_style::sheet(ui, style, quit, menu, back_opens, offered, from_menu);
            });
            if back {
                s.close_shortcut_sheet(window, pads);
                if from_menu {
                    overlay.center.restore_focus(&ctx);
                }
            }
        } else if s.menu_visible && overlay.session_page.is_none() {
            let renderer_name = sdl::renderer_name(renderer);
            shortcuts_changed |= control_center::show(&ctx, window, &renderer_name, s, overlay, pads, shortcuts, &title);
        } else {
            s.settle_bitrate_slider(nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(&ctx));
        }
        // The HUD: shapes on `SURFACE_HUD_*`, no blur and no shadow, under the Control Center.
        if visible {
            let stats = if mode == config::OverlayMode::Micro {
                let line = &s.overlay.micro;
                ui::stream_hud::Stats::Micro { mark: line.health.glyph(), health: stream::overlay::health_rgb(line.health), text: &line.text, notice: s.overlay.notice.as_deref() }
            } else if mode == config::OverlayMode::Compact {
                let line = compact_device_line.as_ref().unwrap_or(&s.overlay.compact);
                ui::stream_hud::Stats::Compact { mark: line.health.glyph(), health: stream::overlay::health_rgb(line.health), text: &line.text, notice: s.overlay.notice.as_deref() }
            } else {
                ui::stream_hud::Stats::Lines { title: &title, lines: s.overlay.lines(mode) }
            };
            let (panel, text) = (nightjar_policy::overlay::panel_alpha(s.overlay_opacity), nightjar_policy::overlay::text_alpha(s.overlay_opacity));
            ui::stream_hud::stats_at(&ctx, anchor, offset, stats, panel, text);
        }
        if let Some(text) = &toast {
            ui::stream_hud::toast(&ctx, text);
        }
        if osc_visible || overlay.osc_editor.active {
            let screen = ctx.content_rect();
            let safe = ui::safe_area::safe_area(&ctx);
            let usable = safe.inset_rect(screen);
            let bounds = nightjar_policy::onscreen_pad::PadBounds {
                x: usable.left(),
                y: usable.top(),
                w: usable.width().max(1.0),
                h: usable.height().max(1.0),
            };
            let portrait = screen.height() > screen.width();
            let global_scale = (s.settings.osc_scale.clamp(60, 160) as f32) / 100.0;
            let face_style = match s.settings.emulated_controller.as_str() {
                "ps4" | "ps5" | "playstation" => ui::onscreen_pad::FaceGlyphStyle::PlayStation,
                "nintendo" | "switch" => ui::onscreen_pad::FaceGlyphStyle::Nintendo,
                _ => ui::onscreen_pad::FaceGlyphStyle::Xbox,
            };
            if overlay.osc_editor.active {
                let layout = s.mobile.active_layout_mut(portrait);
                match ui::onscreen_pad::draw_editor(
                    &ctx,
                    bounds,
                    layout,
                    global_scale,
                    s.settings.osc_opacity,
                    face_style,
                    s.settings.swap_face_buttons,
                    &mut overlay.osc_editor,
                ) {
                    ui::onscreen_pad::EditorAction::Changed => {
                        overlay.osc_layout_dirty = true;
                    }
                    ui::onscreen_pad::EditorAction::Reset => {
                        *layout = if portrait {
                            nightjar_policy::onscreen_pad::PadLayout::default_portrait()
                        } else {
                            nightjar_policy::onscreen_pad::PadLayout::default_landscape()
                        };
                        overlay.osc_layout_dirty = true;
                    }
                    ui::onscreen_pad::EditorAction::Done => {
                        overlay.osc_layout_dirty = true;
                        s.needs_redraw = true;
                    }
                    ui::onscreen_pad::EditorAction::None => {}
                }
            } else {
                let layout = s.mobile.active_layout(portrait);
                ui::onscreen_pad::draw_overlay(
                    &ctx,
                    bounds,
                    layout,
                    &s.mobile.pad_runtime,
                    s.settings.osc_opacity,
                    global_scale,
                    s.settings.osc_only_l3_r3,
                    face_style,
                    s.settings.swap_face_buttons,
                );
            }
        }
        if overlay.pc_keyboard.visible {
            let events = ui::pc_keyboard::draw(&ctx, &mut overlay.pc_keyboard);
            if !events.is_empty() {
                let keys: Vec<(u16, bool, u8, u8)> = events
                    .iter()
                    .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
                    .collect();
                s.send_pc_keys(&keys);
            }
        }
        if floating_orb_shown
            && ui::stream_hud::floating_orb(&ctx, &mut overlay.floating_orb)
                == ui::stream_hud::FloatingButtonAction::OpenControlCenter
        {
            overlay.floating_orb.reset_interaction();
            s.toggle_menu(window, pads);
        }
    });
    if (!floating_orb_shown && overlay.floating_orb.reset_interaction())
        || std::mem::take(&mut overlay.floating_orb.clear_hover_after_snap)
    {
        gui.pointer_gone();
        s.needs_redraw = true;
    }
    if s.menu_visible || overlay.menu_was_visible {
        gui.platform(window, &output.platform_output);
    }
    if std::mem::take(&mut overlay.open_soft_keyboard) {
        s.open_screen_keyboard(window);
    }
    overlay.menu_was_visible = s.menu_visible;
    if s.kms_overlay_engaged() {
        // egui ran (input, layout and the pointer stay live), but the software canvas repaints
        // only when the shapes changed: an open, untouched menu keeps the plane's buffer.
        let keeps = s.kms_overlay_keeps_frame();
        if gui.overlay_paint_unchanged(renderer, output, digest, keeps, || s.kms_clear_overlay_canvas()) {
            s.kms_overlay_drawn(gui.overlay_bounds());
        }
    } else {
        s.kms_clear_overlay_canvas();
        gui.overlay_paint(renderer, output, digest);
        s.kms_overlay_drawn(gui.overlay_bounds());
    }
    shortcuts_changed
}

fn compact_with_device_info(s: &Streaming) -> stream::overlay::Compact {
    let clock = crate::startup::local_clock_hh_mm();
    s.overlay.compact.with_device_info(
        stream::overlay::battery_percent(),
        (!clock.is_empty()).then_some(clock.as_str()),
    )
}

/// Digests what the overlay pass draws: the stream's overlay state, the title and toast, the
/// language, the size and scale it draws at (`surface`) and whether a live screen is up. Equal
/// digests draw the same shapes, so `gui::overlay_must_run` can repaint them.
#[allow(clippy::too_many_arguments)]
fn overlay_digest(
    s: &Streaming,
    mode: config::OverlayMode,
    live: bool,
    title: &str,
    toast: Option<&str>,
    surface: ((i32, i32), f32),
    compact_line: Option<&stream::overlay::Compact>,
    floating_orb_shown: bool,
    floating_orb_pos: (f32, f32),
    osc_visible: bool,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    live.hash(&mut hasher);
    osc_visible.hash(&mut hasher);
    if osc_visible {
        let st = s.mobile.pad_runtime.state;
        st.buttons.hash(&mut hasher);
        st.left_trigger.hash(&mut hasher);
        st.right_trigger.hash(&mut hasher);
        st.left_stick_x.hash(&mut hasher);
        st.left_stick_y.hash(&mut hasher);
        st.right_stick_x.hash(&mut hasher);
        st.right_stick_y.hash(&mut hasher);
        s.settings.osc_opacity.hash(&mut hasher);
        s.settings.osc_scale.hash(&mut hasher);
        s.settings.osc_only_l3_r3.hash(&mut hasher);
    }
    floating_orb_shown.hash(&mut hasher);
    if floating_orb_shown {
        floating_orb_pos.0.to_bits().hash(&mut hasher);
        floating_orb_pos.1.to_bits().hash(&mut hasher);
    }
    std::mem::discriminant(&mode).hash(&mut hasher);
    std::mem::discriminant(&s.overlay_corner).hash(&mut hasher);
    s.overlay_visible.hash(&mut hasher);
    strings::current().hash(&mut hasher);
    surface.0.hash(&mut hasher);
    surface.1.to_bits().hash(&mut hasher);
    title.hash(&mut hasher);
    toast.hash(&mut hasher);
    for (key, value) in s.overlay.lines(mode) {
        key.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    let compact = compact_line.unwrap_or(&s.overlay.compact);
    compact.text.hash(&mut hasher);
    std::mem::discriminant(&compact.health).hash(&mut hasher);
    s.overlay.micro.text.hash(&mut hasher);
    std::mem::discriminant(&s.overlay.micro.health).hash(&mut hasher);
    s.overlay_opacity.hash(&mut hasher);
    s.overlay.notice.hash(&mut hasher);
    hasher.finish()
}

/// Where the overlay sits: its corner, 16 points in from both edges.
pub(crate) fn overlay_anchor(corner: config::OverlayCorner) -> (egui::Align2, egui::Vec2) {
    use config::OverlayCorner;
    match corner {
        OverlayCorner::TopLeft => (egui::Align2::LEFT_TOP, egui::vec2(16.0, 16.0)),
        OverlayCorner::TopRight => (egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 16.0)),
        OverlayCorner::BottomLeft => (egui::Align2::LEFT_BOTTOM, egui::vec2(16.0, -16.0)),
        OverlayCorner::BottomRight => (egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0)),
    }
}

/// What a key or button does while the stream menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuStep {
    /// Not the menu's: egui or the controller navigation gets it.
    Pass,
    /// A held key's repeat of a toggle: holding it doesn't flip the menu open and shut.
    Swallow,
    ToggleSheet,
    CloseSessionPage,
    CloseSheet,
    /// Back from a page a tile opened to the grid.
    ClosePage,
    CloseMenu,
}

/// The step for a stream chord (`action`), Escape or B (`back`), with the menu's pages. Back acts
/// on what is drawn: the Session page first (the sheet never draws over it), then the sheet, then
/// a page a tile opened (`page`).
pub(crate) fn menu_step(action: Option<Action>, back: bool, repeat: bool, sheet: bool, session_page: bool, page: bool) -> MenuStep {
    let controls = action == Some(Action::StreamControls);
    if action != Some(Action::StreamShortcuts) && !back && !controls {
        return MenuStep::Pass;
    }
    if repeat {
        return MenuStep::Swallow;
    }
    if action == Some(Action::StreamShortcuts) {
        MenuStep::ToggleSheet
    } else if session_page {
        MenuStep::CloseSessionPage
    } else if back && sheet {
        MenuStep::CloseSheet
    } else if back && page {
        MenuStep::ClosePage
    } else {
        MenuStep::CloseMenu
    }
}

#[cfg(test)]
mod overlay_font_tests {
    use super::*;

    fn wait_for_scripts(ctx: &egui::Context, expected: theme::ScriptSet, mut poll: impl FnMut()) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            poll();
            if theme::ScriptSet::current(ctx) == expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for scripts {expected:?}, got {:?}",
                theme::ScriptSet::current(ctx)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn ensure_overlay_fonts_preserves_loaded_scripts_and_unions_stream_title() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let initial = theme::ScriptSet::from_text("ゼルダの伝説");
        wait_for_scripts(&ctx, initial, || {
            theme::fonts_for_scripts(&ctx, strings::Lang::En, initial);
        });
        assert_eq!(theme::ScriptSet::current(&ctx), initial);

        // Entering an ASCII stream must synchronously keep the launcher's already-loaded
        // Japanese fallback scripts without resetting the font atlas.
        ensure_overlay_fonts(&ctx, strings::Lang::En, "Desktop", "Gaming PC");
        assert_eq!(
            theme::ScriptSet::current(&ctx),
            initial,
            "entering an ASCII stream must not wipe previously loaded non-Latin fallback scripts"
        );

        // Entering a stream whose title introduces another script unions it without dropping prior scripts.
        let mut expected = initial;
        expected.merge(theme::ScriptSet::from_text("Ведьмак"));
        wait_for_scripts(&ctx, expected, || {
            ensure_overlay_fonts(&ctx, strings::Lang::En, "Ведьмак", "PC");
        });
        assert_eq!(theme::ScriptSet::current(&ctx), expected);
    }
}
