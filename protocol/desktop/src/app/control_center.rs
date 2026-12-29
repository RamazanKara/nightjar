//! The Control Center over a stream: what the stream offers goes to `stream_menu::dock`, the
//! frame is `nightjar_desktop_ui::ui::control_center`, and this file runs the ways out and keeps
//! the page between frames. `pages.rs` draws the pages and runs what is chosen on them.
//!
//! `draw_overlay` calls it only while the stream's menu is up, so a closed Control Center costs
//! the stream nothing. Open, it stands on the baked panel (solid black in high contrast): no
//! presenter hands its frame to a blur pass, so the video is never sampled.

use super::*;
use nightjar_desktop_ui::ui::control_center as center;
use nightjar_policy::control_center::{Dock, Gates, Live, Surface};
use nightjar_policy::stream_menu::Hotkey;
use stream_menu::{Leave, Page};

mod pages;
pub(crate) use pages::run_action;

/// Only streams with an actual picture and a place to save it offer a screenshot.
pub(crate) fn screenshot_available(s: &Streaming) -> bool {
    s.facts.role != nightjar_core::http::AppRole::InputOnly
        && !s.audio_only()
        && nightjar_desktop_ui::device::HAS_FILES
}

/// Drawer navigation lives for one stream. Only a confirmation opened from a sub-page
/// needs to keep another page alive (for example a partly written shortcut).
#[derive(Default)]
pub(crate) struct Navigation {
    pub(crate) center: center::State,
    pub(crate) page: Page,
    pub(crate) more: bool,
    focus: Option<egui::Id>,
    before_exit: Option<Box<Page>>,
    hotkey: Option<Hotkey>,
    hotkeys: Vec<Hotkey>,
    triggers: Triggers,
}

impl Navigation {
    fn title(&self, disconnect_quits: bool) -> &'static str {
        if self.page == Page::ConfirmDisconnect && disconnect_quits {
            tr("Quit game")
        } else {
            self.page.title()
        }
    }

    pub(crate) fn closed(&mut self) {
        self.page = Page::Grid;
        self.more = false;
        self.before_exit = None;
        self.focus = None;
        self.hotkey = None;
        self.center.closed();
    }

    pub(crate) fn button(&mut self, button: SDL_GamepadButton) -> bool {
        if let Some(key) =
            stream_menu::offered_hotkey(hotkey_sdl::menu_nav_button(button), &self.hotkeys)
        {
            self.hotkey = Some(key);
            return true;
        }
        false
    }

    pub(crate) fn trigger(&mut self, right: bool, value: i16, covered: bool) -> bool {
        if let Some(forward) = self.triggers.pull(right, value)
            && !covered
            && self.page == Page::Grid
        {
            self.more = true;
            self.center.request_step(forward);
            return true;
        }
        false
    }

    /// Split screen: the left stick's click shows the other side, on the first page only.
    pub(crate) fn other_side(&mut self, button: SDL_GamepadButton) -> bool {
        let asked = button == SDL_GAMEPAD_BUTTON_LEFT_STICK && self.page == Page::Grid;
        if asked {
            self.center.request_other_side();
        }
        asked
    }

    fn change(&mut self, ctx: &egui::Context, next: Page) {
        if next == Page::Grid {
            self.center.restore_focus(ctx);
        } else {
            ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
        }
        self.page = next;
    }

    /// A shortcut can open a particular module without first visiting More.
    pub(crate) fn select(
        &mut self,
        ctx: &egui::Context,
        module: nightjar_policy::control_center::Module,
    ) {
        self.more = true;
        self.center.set_primary(ctx, false);
        self.center.select(ctx, module);
    }

    pub(crate) fn back_from_page(
        &mut self,
        ctx: &egui::Context,
        pending_command: &mut Option<usize>,
    ) {
        if let Some(previous) = self.before_exit.take() {
            self.change(ctx, *previous);
        } else if self.page == Page::Grid && self.more {
            self.more = false;
            self.center.set_primary(ctx, true);
        } else if let Some(next) = back(&self.page, pending_command) {
            self.change(ctx, next);
        }
    }
}

/// LT and RT while the Control Center is open: one step along the rail for each pull.
#[derive(Default)]
struct Triggers {
    held: [bool; 2],
}

impl Triggers {
    /// Past this a trigger counts as pulled.
    const PULLED: i16 = 16000;
    /// Under this it was let go, and the next pull counts again.
    const RELEASED: i16 = 8000;

    /// The left or the `right` trigger now reads `value`: Some(forward) the moment it is pulled.
    fn pull(&mut self, right: bool, value: i16) -> Option<bool> {
        let held = &mut self.held[usize::from(right)];
        if !*held && value > Self::PULLED {
            *held = true;
            return Some(right);
        }
        if value < Self::RELEASED {
            *held = false;
        }
        None
    }

    /// On opening: a trigger already pulled on any controller counts as held, so it steps only once
    /// let go and pulled again; one let go while the menu was closed steps with its next pull.
    fn prime(&mut self) {
        let mut held = [false; 2];
        // SAFETY: SDL gamepad queries on the main thread; the list SDL hands out is freed here.
        unsafe {
            let mut count = 0;
            let ids = SDL_GetGamepads(&mut count);
            if !ids.is_null() {
                for &id in std::slice::from_raw_parts(ids, usize::try_from(count).unwrap_or(0)) {
                    let pad = SDL_GetGamepadFromID(id);
                    if !pad.is_null() {
                        held[0] |=
                            SDL_GetGamepadAxis(pad, SDL_GAMEPAD_AXIS_LEFT_TRIGGER) > Self::RELEASED;
                        held[1] |= SDL_GetGamepadAxis(pad, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER)
                            > Self::RELEASED;
                    }
                }
                SDL_free(ids.cast());
            }
        }
        self.held = held;
    }
}

/// What the open Control Center is painted on.
fn surface(ctx: &egui::Context) -> Surface {
    let live = Live {
        tier: nightjar_desktop_ui::live_glass::tier(ctx),
        // No presenter hands its frame to a blur pass: nothing samples the video, open or closed.
        blur_available: false,
        power_save: false,
        thermal_severe: false,
        high_contrast: theme::high_contrast(),
    };
    nightjar_policy::control_center::surface(true, &live).unwrap_or(Surface::Baked)
}

/// What the stream offers for the tiles in the Hold Start wheel's places; nothing is asked for a
/// wheel without tiles, as it is until the player changes it.
pub(crate) fn wheel_offers(
    s: &Streaming,
    overlay: &StreamOverlay,
    pads: &Gamepads,
) -> Vec<nightjar_policy::stream_menu::Offer> {
    use nightjar_policy::{radial_wheel::Place, wheel_slots::Slot};
    if Place::ALL
        .into_iter()
        .any(|place| matches!(overlay.wheel.slot(place), Slot::Tile(_)))
    {
        stream_menu::offers(&available_now(s, overlay, pads))
    } else {
        Vec::new()
    }
}

/// The tile of `offers` that the wheel's tile `id` runs now, if the stream has it: Quit game is
/// Close game where the PC tells the two apart, as for the Control Center's buttons.
pub(crate) fn wheel_tile(
    offers: &[nightjar_policy::stream_menu::Offer],
    id: &str,
) -> Option<&'static str> {
    nightjar_policy::stream_menu::offered_choice(offers, id)
}

/// What this stream offers the Control Center now.
fn available_now(
    s: &Streaming,
    overlay: &StreamOverlay,
    pads: &Gamepads,
) -> stream_menu::Available {
    // The touch screen's own tiles: iPhone and iPad, not an Apple TV.
    let is_ios = cfg!(target_os = "ios");
    let accepts_keyboard =
        s.facts.role != nightjar_core::http::AppRole::RemoteMonitor && !s.audio_only();
    stream_menu::Available {
        keyboard: is_ios,
        pc_keyboard: accepts_keyboard || overlay.pc_keyboard.visible,
        system_keys: s.system_keys_offered().then(|| s.system_keys_go_out()),
        touch_mode: is_ios,
        zoom: (s.mobile.zoom_scale > 1.01).then_some(true),
        // Nothing points at a TV's picture, or at one on a connected monitor.
        magnifier: (s.facts.role != nightjar_core::http::AppRole::InputOnly
            && !s.on_monitor()
            && !s.audio_only()
            && !cfg!(target_os = "tvos"))
        .then_some(overlay.magnifier.is_open()),
        onscreen_controls: is_ios.then_some(s.settings.show_onscreen_controls),
        controls_layout: is_ios,
        flip_screen: is_ios.then_some(s.settings.flip_screen),
        audio_haptics: is_ios.then_some(s.settings.audio_haptics),
        video_output: s.monitor_offered().then(|| s.on_monitor()),
        mouse: s
            .controller_mouse_offered(pads)
            .then(|| pads.mouse_active()),
        remote_pointer: s.remote_pointer_offered().then(|| s.remote_pointer_on()),
        overlay: s.overlay_visible,
        shortcuts: s.facts.role != nightjar_core::http::AppRole::RemoteMonitor,
        microphone: (nightjar_desktop_ui::device::HAS_MICROPHONE && s.microphone_available())
            .then_some(!s.microphone_muted),
        quality: s.facts.runtime_bitrate
            || s.rate_change.is_some()
            || s.menu_controls().size_editor
            || s.facts.role != nightjar_core::http::AppRole::InputOnly,
        clipboard: nightjar_desktop_ui::device::HAS_CLIPBOARD && s.facts.clipboard,
        image_clipboard: nightjar_desktop_ui::device::HAS_CLIPBOARD && s.facts.image_clipboard,
        // Only commands with a name are listed: none leaves the page with Back alone.
        commands: s.facts.server_commands.iter().any(|name| !name.is_empty()),
        session: s.session_page_available(),
        host_audio: !s.host_audio.switches().is_empty()
            || s.host_audio.problem().is_some()
            || !s.spatial_sound_text().is_empty(),
        controller_audio: s.controller_audio_available(),
        usb: s.usb.is_some() || s.usb_refused.is_some(),
        controller_settings: !s.closes_app,
        frame_generation: overlay.frame_generation.shown(),
        guests: s.guests.shown(),
        split_screen: overlay.split_card.is_some() || overlay.split_add.is_some(),
        suspend: s.quick_suspend.tile(),
        dvr: s
            .dvr_menu()
            .map(|[_, record]| record.op == rubylight_protocol::stream_dvr::Op::StopRecord),
        party_audio: s.party_audio_available(),
        color_lut: s.color_lut_toggle_available().map(|(_, enabled)| enabled),
        exits: page_hosts::game_exits(s, &overlay.session_snapshot),
    }
}

/// Asks the stream's PC about generated frames, for [`frame_generation::Control`]'s worker.
///
/// [`frame_generation::Control`]: nightjar_desktop_ui::ui::frame_generation::Control
fn ask_frame_generation(
    client: std::sync::Arc<nightjar_core::http::HostClient>,
) -> nightjar_desktop_ui::ui::frame_generation::Ask {
    Box::new(move |request| {
        match request {
            Some(request) => client.set_frame_generation(&request),
            None => client.frame_generation(),
        }
        .map_err(|error| error.to_string())
    })
}

/// The modules and cards the stream offers now, with `saved` shortcuts of the user's own.
fn dock_now(
    s: &Streaming,
    overlay: &StreamOverlay,
    pads: &Gamepads,
    saved: usize,
) -> nightjar_policy::control_center::Dock {
    let available = available_now(s, overlay, pads);
    // Instant Replay's cards on Clips and Party Audio on Audio: gated by host capabilities.
    let gates = Gates {
        stream_dvr: available.dvr.is_some(),
        party_audio: available.party_audio,
        quick_suspend: s.facts.quick_suspend,
        ..Gates::default()
    };
    let mut offers = stream_menu::offers(&available);
    if let Some(recording) = available.dvr {
        offers.push(nightjar_policy::stream_menu::Offer::action("save_clip"));
        offers.push(nightjar_policy::stream_menu::Offer::switch(
            "record", recording,
        ));
    }
    if available.party_audio {
        offers.push(nightjar_policy::stream_menu::Offer::action("party_mix"));
    }
    if s.local_audio_available() {
        offers.push(nightjar_policy::stream_menu::Offer::action("stream_volume"));
    }
    if s.facts.role == nightjar_core::http::AppRole::Stream {
        if s.plan
            .info
            .capabilities
            .has(nightjar_core::http::Feature::MonitorSwitch)
        {
            offers.push(nightjar_policy::stream_menu::Offer::action(
                "monitor_switch",
            ));
        }
        if s.plan
            .info
            .capabilities
            .has(nightjar_core::http::Feature::PrivacyCurtain)
        {
            offers.push(nightjar_policy::stream_menu::Offer::action(
                "privacy_curtain",
            ));
        }
    }
    nightjar_policy::control_center::dock(
        &offers,
        available.shortcuts.then_some(saved),
        pads.menu_buttons(),
        &gates,
    )
    .expect("the desktop offers only tiles the model knows")
}

/// Builds the compact live telemetry line from structured `Measures` fields and optional health dot.
fn telemetry_header(s: &Streaming, mode_line: &str) -> (String, Option<[u8; 3]>) {
    let compact = s.overlay.compact.text.trim();
    if compact.is_empty() {
        return (mode_line.to_owned(), None);
    }
    let dot = Some(stream::overlay::health_rgb(s.overlay.compact.health));
    let m = &s.last_measures;
    let mut parts = vec![compact.to_owned()];
    if let Some(codec) = m.codec {
        let mut tag = codec.to_owned();
        if let Some(depth) = m.bit_depth.filter(|&d| d > 8) {
            tag.push(' ');
            tag.push_str(&trf("{}-bit", &[&depth]));
        }
        if !compact.contains(&tag) {
            parts.push(tag);
        }
    }
    if let Some(chroma) = m.chroma.filter(|c| !c.is_empty() && *c != "4:2:0") {
        parts.push(tr(chroma).to_owned());
    }
    if s.decoder_fallback_notice().is_some() || m.decoder_sw == Some(true) {
        parts.push(tr("SW decode").to_owned());
    }
    (parts.join(" · "), dot)
}

/// Split screen: the half of the window of the side whose Control Center is open, in points.
fn split_side(ctx: &egui::Context, s: &Streaming) -> Option<egui::Rect> {
    s.split_view()
        .map(|view| super::overlay::split_half_points(ctx, view.area))
}

/// A page of the Control Center that no module draws (Session and graphics, Help):
/// it stands in the dock's frame without the modules, as a page a card opened does, and brings
/// its own ways back, so no footer is pinned under it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_page(
    ctx: &egui::Context,
    s: &Streaming,
    overlay: &mut StreamOverlay,
    pads: &Gamepads,
    saved: usize,
    title: &str,
    line: &str,
    page: impl FnOnce(&mut egui::Ui),
) {
    let dock = dock_now(s, overlay, pads, saved);
    let frame = center::Frame {
        title,
        line,
        telemetry_dot: None,
        surface: surface(ctx),
        input: overlay.input,
        sub_page: true,
        side: split_side(ctx, s),
        sides: overlay.split_card.as_ref().map(|card| card.switch()),
    };
    let menu_focus = &mut overlay.menu.focus;
    center::show(
        ctx,
        &mut overlay.menu.center,
        &dock,
        &frame,
        |ui, _| {
            gui::follow_focus(ui, menu_focus);
            page(ui);
        },
        |_| {},
    );
}

/// One frame of the open Control Center. True when a shortcut was saved or deleted in it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ctx: &egui::Context,
    window: *mut SDL_Window,
    renderer_name: &str,
    s: &mut Streaming,
    overlay: &mut StreamOverlay,
    pads: &mut Gamepads,
    shortcuts: &mut shortcuts::Shortcuts,
    title: &str,
) -> bool {
    if !overlay.menu.center.is_open() {
        overlay.menu.triggers.prime();
        if s.facts.role == nightjar_core::http::AppRole::Stream
            && let Some(client) = s.host_client()
        {
            let waker = s.shared.waker();
            if s.plan
                .info
                .capabilities
                .has(nightjar_core::http::Feature::PrivacyCurtain)
            {
                overlay
                    .privacy_curtain
                    .refresh(client.clone(), waker.clone());
            }
            if s.plan
                .info
                .capabilities
                .has(nightjar_core::http::Feature::MonitorSwitch)
            {
                overlay
                    .monitor_switch
                    .refresh(client.clone(), waker.clone());
            }
            if s.plan
                .info
                .capabilities
                .has(nightjar_core::http::Feature::FrameGeneration)
            {
                overlay
                    .frame_generation
                    .refresh(ask_frame_generation(client), waker);
            }
        }
    }
    if let Some(toast) = overlay.privacy_curtain.poll() {
        s.show_toast(toast);
    }
    if let Some(toast) = overlay.monitor_switch.poll() {
        s.show_toast(toast);
    }
    if let Some(Some(toast)) = overlay.frame_generation.poll() {
        s.show_toast(toast);
    }
    let dock = dock_now(s, overlay, pads, shortcuts.data.len());
    let was_party_audio = overlay.menu.page == stream_menu::Page::PartyAudio;
    let (heading, line, telemetry_dot) = if overlay.menu.page == stream_menu::Page::Grid {
        let (h, mode_line) = s.menu_header();
        let (telemetry, dot) = telemetry_header(s, &mode_line);
        (h, telemetry, dot)
    } else {
        (
            overlay.menu.title(overlay.disconnect_quits).to_owned(),
            title.to_owned(),
            None,
        )
    };
    let frame = center::Frame {
        title: &heading,
        line: &line,
        telemetry_dot,
        surface: surface(ctx),
        input: overlay.input,
        sub_page: overlay.menu.page != stream_menu::Page::Grid,
        side: split_side(ctx, s),
        sides: overlay.split_card.as_ref().map(|card| card.switch()),
    };
    let mut side_chosen = None;
    let swap = overlay
        .split_driver
        .map_or(pads.swap_face_buttons, |hands| hands.swap_face_buttons);
    let mut host = pages::Host {
        ctx,
        window,
        renderer_name,
        s: &mut *s,
        pads: &mut *pads,
        shortcuts: &mut *shortcuts,
        controller_audio: &mut overlay.controller_audio,
        command_focus: &mut overlay.command_focus,
        session_page_requested: &mut overlay.session_page_requested,
        host_update: overlay.host_update_version.as_deref(),
        install_host_update: &mut overlay.install_host_update,
        stats_on: overlay
            .stats_on
            .unwrap_or_else(|| ui::viewport_scale::overlay_size_here(ctx, false)),
        osc_editor: &mut overlay.osc_editor,
        pc_keyboard: &mut overlay.pc_keyboard,
        magnifier: &mut overlay.magnifier,
        open_soft_keyboard: &mut overlay.open_soft_keyboard,
        privacy_curtain: &mut overlay.privacy_curtain,
        monitor_switch: &mut overlay.monitor_switch,
        frame_generation: &mut overlay.frame_generation,
        screenshot_after_menu: &mut overlay.screenshot_after_menu,
        split_card: overlay.split_card.as_ref(),
        split_add: overlay.split_add.as_mut(),
        split_action: &mut overlay.split_action,
        next: None,
        select: None,
        shortcuts_changed: false,
        slider_drawn: false,
        audio_fold_drawn: false,
    };
    let leave = drawer(
        ctx,
        &dock,
        &frame,
        &mut overlay.menu,
        swap,
        overlay.disconnect_quits,
        &mut side_chosen,
        |ui, input| {
            host.page(ui, input);
            host.next.take()
        },
    );
    let (select, shortcuts_changed, slider_drawn, audio_fold_drawn) = (
        host.select,
        host.shortcuts_changed,
        host.slider_drawn,
        host.audio_fold_drawn,
    );
    if let Some(side) = side_chosen {
        overlay.split_action = Some(nightjar_desktop_ui::ui::split_screen::CardAction::ShowSide(
            side,
        ));
        s.needs_redraw = true;
    }
    if !audio_fold_drawn {
        overlay.controller_audio.on_fold_closed();
    }
    if !slider_drawn {
        // The slider left the screen with a change still waiting: it goes out now.
        s.settle_bitrate_slider(
            nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(ctx),
        );
    }
    match leave {
        Some(stream_menu::Leave::Close) => s.toggle_menu(window, pads),
        Some(stream_menu::Leave::Disconnect) => s.exit = Some(Exit::User),
        Some(stream_menu::Leave::Exit(exit)) => {
            // A failed host action can return to this menu. Discard any command it covered.
            s.pending_command = None;
            overlay.command_focus = None;
            end_game(s, overlay, exit);
        }
        None => {}
    }
    if let Some(module) = select {
        overlay.menu.select(ctx, module);
    }
    if was_party_audio && (!s.menu_visible || overlay.menu.page != stream_menu::Page::PartyAudio) {
        s.flush_party_audio();
    }
    overlay.sync_to_stream(s);
    shortcuts_changed
}

/// Runs a way out that ends the PC's session or game, once the player confirmed it: on the Session
/// page, which shows the PC's answer, or as this device's own quit where the PC has no such page.
/// The Control Center has to be open.
pub(crate) fn end_game(
    s: &mut Streaming,
    overlay: &mut StreamOverlay,
    exit: session_page::HostExit,
) {
    if !page_hosts::game_exits(s, &overlay.session_snapshot).contains(&exit) {
        return;
    }
    if s.session_page_available() {
        overlay.pending_exit = Some(page_hosts::PendingExit::new(&s.shared, exit));
        overlay.session_page_requested = true;
    } else {
        s.quit_app_and_leave();
    }
}

/// Pointer Back, Escape and controller Back all dismiss just the innermost step.
fn back(page: &Page, pending_command: &mut Option<usize>) -> Option<Page> {
    if pending_command.take().is_some() && *page == Page::Commands {
        None
    } else if matches!(page, Page::Editor(_)) {
        Some(Page::Shortcuts)
    } else {
        Some(Page::Grid)
    }
}

/// Draw the live menu and apply navigation before returning a confirmed way out to the session.
/// The caller supplies the stream's cards and rows, never the confirmation handling.
#[allow(clippy::too_many_arguments)]
fn drawer(
    ctx: &egui::Context,
    dock: &Dock,
    frame: &center::Frame<'_>,
    menu: &mut Navigation,
    swap: bool,
    disconnect_quits: bool,
    side_chosen: &mut Option<nightjar_policy::split_screen::Side>,
    body: impl FnOnce(&mut egui::Ui, pages::Input<'_>) -> Option<Page>,
) -> Option<Leave> {
    menu.hotkeys.clear();
    menu.hotkeys.extend(dock.buttons.keys().copied());
    let page = &mut menu.page;

    let on_module = *page == Page::Grid;
    let question = matches!(
        page,
        Page::Confirm(_) | Page::ConfirmDisconnect | Page::ConfirmUpdateHost { .. }
    );
    let pressed = menu.hotkey.take().filter(|_| on_module);
    let button = pressed.and_then(|key| stream_menu::dock_button_leave(dock, key));
    // Both a queued shortcut and an open question can outlive the permission for that exit.
    let permits = |exit| {
        let id = stream_menu::exit_id(exit);
        dock.footer.contains(&id) || dock.pages.iter().any(|page| page.rows.contains(&id))
    };
    if on_module
        && ctx.input(|i| {
            i.events.iter().any(|event| matches!(
        event,
        egui::Event::Key { key: egui::Key::Tab, pressed: true, modifiers, .. } if modifiers.ctrl
    ))
        })
    {
        menu.more = true;
    }
    if let Some((module, index)) = pressed.and_then(|key| dock.hotkey(key)) {
        let cell = dock.page(module).and_then(|page| page.cards.get(index));
        if menu.more || cell.is_some_and(|cell| !dock.primary.contains(cell)) {
            menu.more = true;
            menu.center.set_primary(ctx, false);
            menu.center.select(ctx, module);
        }
        if let Some(nightjar_policy::stream_menu::Cell::Tile { id, .. }) = cell
            && *id != stream_menu::SLIDER
        {
            ctx.memory_mut(|m| m.request_focus(stream_menu::card_id(id)));
        }
    }
    let primary = !menu.more;
    menu.center.set_primary(ctx, primary);
    let back = glyphs::spoken(&frame.input.back(swap));
    let back = (!back.is_empty()).then_some(back.as_str());
    let mut next = None;
    let mut confirmed = None;
    let mut clicked = None;
    let shown = center::show(
        ctx,
        &mut menu.center,
        dock,
        frame,
        |ui, tab| {
            gui::follow_focus(ui, &mut menu.focus);
            let focus_first = ctx.memory(|m| m.focused().is_none());
            let answer = match page {
                Page::Confirm(exit) => {
                    if permits(*exit) {
                        stream_menu::confirm(ui, *exit, focus_first)
                            .map(|yes| (yes, Leave::Exit(*exit)))
                    } else {
                        Some((false, Leave::Exit(*exit)))
                    }
                }
                Page::ConfirmDisconnect => {
                    stream_menu::confirm_disconnect(ui, disconnect_quits, focus_first)
                        .map(|yes| (yes, Leave::Disconnect))
                }
                _ => {
                    let back_from_more =
                        on_module && !primary && menu_style::back(ui, tr("Back"), back).clicked();
                    next = body(
                        ui,
                        pages::Input {
                            dock,
                            primary,
                            tab,
                            page,
                            pressed,
                            focus_first,
                            back,
                        },
                    );
                    if back_from_more {
                        next = Some(Page::Grid);
                    }
                    None
                }
            };
            if let Some((yes, way)) = answer {
                confirmed = yes.then_some(way);
                next = Some(Page::Grid);
            }
        },
        |ui| {
            clicked = if question {
                menu_style::primary(ui, tr("Return to stream"), None)
                    .clicked()
                    .then_some(Leave::Close)
            } else {
                stream_menu::dock_footer_with_policy(
                    ui,
                    dock,
                    back.filter(|_| on_module && primary),
                    disconnect_quits,
                )
            };
        },
    );
    *side_chosen = shown.side;
    let clicked = clicked.or(shown.scrim_clicked.then_some(Leave::Close));
    // Controller shortcuts always ask, as does any disconnect that would quit the game.
    match clicked.or(button) {
        Some(Leave::Disconnect) if disconnect_quits || clicked.is_none() => {
            next = Some(Page::ConfirmDisconnect)
        }
        Some(Leave::Exit(exit)) => next = Some(Page::Confirm(exit)),
        Some(way) => confirmed = Some(way),
        None => {}
    }
    if let Some(mut next) = next {
        if let Page::Confirm(exit) = &next
            && !permits(*exit)
        {
            return None;
        }
        if on_module && next == Page::Grid {
            // More and its Back button are the only links between the two grid levels.
            menu.more = !menu.more;
            menu.center.set_primary(ctx, !menu.more);
        } else if question {
            if let Some(previous) = menu.before_exit.take()
                && confirmed.is_none()
            {
                next = *previous;
            }
        } else if !on_module && matches!(next, Page::Confirm(_) | Page::ConfirmDisconnect) {
            menu.before_exit = Some(Box::new(std::mem::take(page)));
        }
        menu.change(ctx, next);
    }
    confirmed
}

#[cfg(test)]
mod journey;

#[cfg(test)]
mod tests {
    use super::Triggers;

    /// A pull steps once however long it is held, and a trigger let go half way does not count
    /// as a second pull; each trigger keeps its own count.
    #[test]
    fn a_trigger_steps_once_for_each_pull() {
        let mut triggers = Triggers::default();
        assert_eq!(triggers.pull(true, 4000), None, "resting");
        assert_eq!(triggers.pull(true, 20000), Some(true), "RT steps forward");
        assert_eq!(triggers.pull(true, 32767), None, "held");
        assert_eq!(triggers.pull(true, 12000), None, "not let go yet");
        assert_eq!(triggers.pull(true, 30000), None, "the same pull");
        assert_eq!(
            triggers.pull(false, 32767),
            Some(false),
            "LT steps back while RT is held"
        );
        assert_eq!(triggers.pull(true, 0), None, "let go");
        assert_eq!(
            triggers.pull(true, 32767),
            Some(true),
            "a digital trigger's next pull"
        );
        assert_eq!(triggers.pull(false, 0), None);
        assert_eq!(triggers.pull(false, 17000), Some(false));
    }

    #[test]
    fn controller_audio_cache_refreshes_only_on_open_hotplug_or_reopen() {
        use super::overlay::ControllerAudioCache;
        use sdl3_sys::everything::SDL_AudioDeviceID;

        let mut cache = ControllerAudioCache::default();
        let mut out_calls = 0usize;
        let mut in_calls = 0usize;

        // Opening the fold enumerates once.
        let (outs, ins) = cache.devices_with(
            || {
                out_calls += 1;
                vec![(SDL_AudioDeviceID(1), "DualSense Out".into())]
            },
            || {
                in_calls += 1;
                vec![(SDL_AudioDeviceID(2), "DualSense Mic".into())]
            },
        );
        assert_eq!((out_calls, in_calls), (1, 1));
        assert_eq!(outs.len(), 1);
        assert_eq!(ins.len(), 1);

        // Staying open across subsequent frames must NOT re-enumerate.
        for _ in 0..10 {
            let (outs, ins) = cache.devices_with(
                || {
                    out_calls += 1;
                    vec![]
                },
                || {
                    in_calls += 1;
                    vec![]
                },
            );
            assert_eq!((outs.len(), ins.len()), (1, 1));
        }
        assert_eq!((out_calls, in_calls), (1, 1));

        // Audio hotplug event invalidates the cache so the next frame refreshes once.
        cache.invalidate();
        let (outs, _) = cache.devices_with(
            || {
                out_calls += 1;
                vec![(SDL_AudioDeviceID(3), "DualSense Edge".into())]
            },
            || {
                in_calls += 1;
                vec![]
            },
        );
        assert_eq!((out_calls, in_calls), (2, 2));
        assert_eq!(outs[0].1, "DualSense Edge");

        // Closing and reopening the fold refreshes once again.
        cache.on_fold_closed();
        let _ = cache.devices_with(
            || {
                out_calls += 1;
                vec![]
            },
            || {
                in_calls += 1;
                vec![]
            },
        );
        assert_eq!((out_calls, in_calls), (3, 3));
    }
}
