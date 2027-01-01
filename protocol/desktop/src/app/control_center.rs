//! The Control Center over a stream: what the stream offers goes to `stream_menu::dock`, the
//! frame is `nightjar_desktop_ui::ui::control_center`, and this file runs the ways out and keeps
//! the page between frames. `pages.rs` draws the pages and runs what is chosen on them.
//!
//! `draw_overlay` calls it only while the stream's menu is up, so a closed Control Center costs
//! the stream nothing. Open, it stands on the baked panel (solid black in high contrast): no
//! presenter hands its frame to a blur pass, so the video is never sampled.

use super::*;
use nightjar_desktop_ui::ui::control_center as center;
use nightjar_policy::control_center::{Dock, Gates, Live, Module, Surface};
use nightjar_policy::launch::Leaving;
use nightjar_policy::stream_menu::Hotkey;
use stream_menu::{Chosen, Leave, Page};

mod pages;
mod tuning;
pub(crate) use pages::run_action;

/// Only streams with an actual picture and a place to save it offer a screenshot.
pub(crate) fn screenshot_available(s: &Streaming) -> bool {
    s.facts.role != nightjar_core::http::AppRole::InputOnly
        && !s.audio_only()
        && nightjar_desktop_ui::device::HAS_FILES
}

/// Drawer navigation lives for one stream.
#[derive(Default)]
pub(crate) struct Navigation {
    pub(crate) center: center::State,
    pub(crate) page: Page,
    focus: Option<egui::Id>,
    hotkey: Option<Hotkey>,
    hotkeys: Vec<Hotkey>,
    triggers: Triggers,
    /// What the player changed on the tuning line, for Undo.
    edits: tuning::Edits,
    /// The PC was asked about its displays, its curtain and its game's frames since the menu opened over its
    /// stream ([`Navigation::asks`]).
    asked: bool,
}

impl Navigation {
    fn title(&self, leaving: Leaving) -> &'static str {
        if self.page == Page::ConfirmDisconnect && leaving == Leaving::QuitsGame {
            tr("Quit game")
        } else {
            self.page.title()
        }
    }

    pub(crate) fn closed(&mut self) {
        self.page = Page::Grid;
        self.focus = None;
        self.hotkey = None;
        self.another_pc();
        self.center.closed();
    }

    /// The stream under the menu is another one, whether the menu stays open or not: its PC has yet to be
    /// asked, and Undo is not for what was changed on the one before.
    pub(crate) fn another_pc(&mut self) {
        self.asked = false;
        self.edits = tuning::Edits::default();
    }

    /// Whether the PC is to be asked how it stands: once as the menu opens, and once for each side of split
    /// screen that it turns to while it stays open.
    fn asks(&mut self) -> bool {
        !std::mem::replace(&mut self.asked, true)
    }

    /// Whether Back leads to another step of the menu instead of the stream.
    pub(crate) fn is_nested(&self) -> bool {
        self.page != Page::Grid || self.center.view() != center::View::Row
    }

    pub(crate) fn button(&mut self, button: SDL_GamepadButton) -> bool {
        if self.center.view() == center::View::Tune {
            // The line has one button of its own; no tile's button leaves it by accident.
            if button == SDL_GAMEPAD_BUTTON_WEST {
                self.center.request_undo();
            }
            return button == SDL_GAMEPAD_BUTTON_WEST;
        }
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

    /// The list of USB devices, where a question about one leads.
    pub(crate) fn show_usb(&mut self, ctx: &egui::Context) {
        self.change(ctx, Page::UsbDevices);
    }

    /// A shortcut can open a particular module without first visiting More.
    pub(crate) fn select(&mut self, ctx: &egui::Context, module: Module) {
        self.center.select(ctx, module);
    }

    /// The picture's settings on the tuning line, or their page where none can be tuned on it.
    pub(crate) fn tune(&mut self, ctx: &egui::Context) {
        self.center.go(ctx, center::View::Tune);
    }

    pub(crate) fn back_from_page(
        &mut self,
        ctx: &egui::Context,
        pending_command: &mut Option<usize>,
    ) {
        if self.page == Page::Grid {
            self.center.back(ctx);
        } else if let Some(next) = back(&self.page, pending_command) {
            self.change(ctx, next);
        }
    }
}

/// LT and RT while the Control Center is open: one step for each pull.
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

/// The page of the menu that the wheel's tile `id` opens, the one its card leads to.
pub(crate) fn wheel_page(id: &'static str) -> Option<Page> {
    match pages::Choice::of(stream_menu::Chosen::Tile(id)) {
        pages::Choice::Open(page) => Some(page),
        _ => None,
    }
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
        controls_below: s.settings.osc_below,
        controls_layout: is_ios,
        flip_screen: is_ios.then_some(s.settings.flip_screen),
        audio_haptics: is_ios.then_some(s.settings.audio_haptics),
        home_screen: is_ios && !crate::config::APP_STORE,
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

/// Builds the compact live telemetry line from structured `Measures` fields and optional health dot,
/// in the colour of `health`.
fn telemetry_header(
    s: &Streaming,
    mode_line: &str,
    health: nightjar_policy::overlay::Health,
) -> (String, Option<[u8; 3]>) {
    let compact = s.overlay.compact.text.trim();
    if compact.is_empty() {
        return (mode_line.to_owned(), None);
    }
    let dot = Some(stream::overlay::health_rgb(health));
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
    if overlay.menu.asks() {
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
    let was_party_audio = overlay.menu.page == Page::PartyAudio;
    let mut vitals = center::Vitals::new(
        s.overlay.compact.health,
        &s.pc_problems(pads).problems,
        s.battery_percent(),
        tuning::can_ease(s),
    );
    vitals.pad_battery = pads.battery_percent();
    let (heading, line, telemetry_dot) = if overlay.menu.page == Page::Grid {
        let (game, mode_line) = s.menu_header();
        let (telemetry, dot) = telemetry_header(s, &mode_line, vitals.health);
        let heading = match overlay.menu.center.view() {
            center::View::More => tr("More").to_owned(),
            center::View::Module => center::tab_label(overlay.menu.center.tab).to_owned(),
            center::View::Row | center::View::Tune => game,
        };
        (heading, telemetry, dot)
    } else {
        (
            overlay.menu.title(overlay.leaving).to_owned(),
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
        sub_page: overlay.menu.page != Page::Grid,
        side: split_side(ctx, s),
        sides: overlay.split_card.as_ref().map(|card| card.switch()),
    };
    let swap = overlay
        .split_driver
        .map_or(pads.swap_face_buttons, |hands| hands.swap_face_buttons);
    let settings = tuning::settings(s, &overlay.frame_generation, &dock);
    let mut edits = std::mem::take(&mut overlay.menu.edits);
    let around = Around {
        favorites: s.settings.control_center_favorites.clone(),
        curtain: s
            .settings
            .control_center_favorites
            .contains("privacy_curtain")
            .then(|| {
                pages::curtain_pin(
                    overlay.privacy_curtain.status.as_ref(),
                    overlay.privacy_curtain.loading,
                    overlay.privacy_curtain.toggling,
                    overlay.privacy_curtain.error.is_some(),
                )
            }),
        now: now(s),
        // They cannot open over split screen's other side, which plays on.
        app_settings: cfg!(target_os = "ios") && !s.closes_app && overlay.split_card.is_none(),
        vitals,
        notice: notice(ctx, s, pads, overlay.host_update_version.as_deref()),
        settings: &settings,
        can_undo: edits.any_left(s, &overlay.frame_generation),
        swap,
        leaving: overlay.leaving,
    };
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
        edits: &mut edits,
        screenshot_after_menu: &mut overlay.screenshot_after_menu,
        split_card: overlay.split_card.as_ref(),
        split_add: overlay.split_add.as_mut(),
        split_action: &mut overlay.split_action,
        usb: &overlay.usb,
        saved_sound_destination: overlay.saved_sound_destination,
        next_sound_destination: &mut overlay.next_sound_destination,
        next: None,
        select: None,
        shortcuts_changed: false,
        slider_drawn: false,
        audio_fold_drawn: false,
    };
    let done = drawer(
        ctx,
        &dock,
        &frame,
        &mut overlay.menu,
        &around,
        |ui, part| host.draw(ui, part),
    );
    if let Some(act) = done.act {
        host.act(act);
    }
    if done.back {
        let pending = &mut host.s.pending_command;
        overlay.menu.back_from_page(ctx, pending);
    }
    let (next, select, shortcuts_changed, slider_drawn, audio_fold_drawn) = (
        host.next.take(),
        host.select,
        host.shortcuts_changed,
        host.slider_drawn,
        host.audio_fold_drawn,
    );
    if let Some(next) = next {
        overlay.menu.change(ctx, next);
    }
    if let Some(side) = done.side {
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
    match done.leave {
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
    // Leaving the line keeps what was changed on it: the next visit starts anew.
    if overlay.menu.center.view() == center::View::Tune {
        overlay.menu.edits = edits;
    }
    if was_party_audio && (!s.menu_visible || overlay.menu.page != Page::PartyAudio) {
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

/// How the row's tiles stand that only the app knows.
fn now(s: &Streaming) -> stream_menu::Now {
    stream_menu::Now {
        sound: s.local_audio_available().then(|| {
            let muted = s.stream_muted();
            let state = if muted {
                tr("Muted").to_owned()
            } else {
                theme::percent(f64::from(s.stream_volume()) * 100.0)
            };
            (muted, state)
        }),
        screenshot: screenshot_available(s),
        picture: tuning::bitrate_standing(s),
    }
}

/// What the stream or the PC has to say that still holds, the most pressing first: Quick has all of it, with
/// what can be done about it.
fn notice(
    ctx: &egui::Context,
    s: &mut Streaming,
    pads: &Gamepads,
    host_update: Option<&str>,
) -> Option<String> {
    use nightjar_desktop_ui::ui::doctor_card::copy;
    // A still picture draws no frames of its own: the row asks for the next look.
    ctx.request_repaint_after(stream::doctor_v2::PROBLEMS_EVERY);
    let page = s.pc_problems(pads);
    let from_pc = || {
        let problems = page.problems.iter();
        problems
            .filter_map(|&problem| copy::problem(problem))
            .next()
    };
    s.problems_here(pads)
        .into_iter()
        .next()
        .or_else(|| from_pc().map(str::to_owned))
        .or_else(|| s.launch_notice().map(str::to_owned))
        .or_else(|| host_update.map(|version| trf("Update host to {}", &[&version])))
}

/// What the drawer shows around the pages, from the stream as it is now.
struct Around<'a> {
    favorites: String,
    curtain: Option<(stream_menu::AppTile<'static>, Option<String>)>,
    now: stream_menu::Now,
    vitals: center::Vitals,
    /// More offers Nightjar's settings.
    app_settings: bool,
    notice: Option<String>,
    /// What the tuning line can set.
    settings: &'a [(&'static str, &'static str)],
    can_undo: bool,
    swap: bool,
    leaving: Leaving,
}

/// What the drawer asks its caller to draw.
enum Part<'a> {
    /// A page, in its panel.
    Page(pages::Input<'a>),
    /// The control of a setting, on the tuning line.
    Setting(&'static str, bool),
}

/// What was pressed that is for the stream to do.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Act {
    Card(Chosen),
    AutoBitrate,
    Undo,
    InstallUpdate,
}

/// What one frame of the drawer led to.
#[derive(Default)]
struct Done {
    /// A way out, confirmed where it asks first.
    leave: Option<Leave>,
    act: Option<Act>,
    /// One step back, as the controller's own Back.
    back: bool,
    side: Option<nightjar_policy::split_screen::Side>,
}

/// Draw the live menu and apply navigation before returning a confirmed way out to the session.
/// The caller supplies the stream's pages and settings, never the confirmation handling.
fn drawer(
    ctx: &egui::Context,
    dock: &Dock,
    frame: &center::Frame<'_>,
    menu: &mut Navigation,
    around: &Around<'_>,
    draw: impl FnOnce(&mut egui::Ui, Part<'_>),
) -> Done {
    menu.hotkeys.clear();
    menu.hotkeys.extend(dock.buttons.keys().copied());
    let leaving = around.leaving;
    let back = glyphs::spoken(&frame.input.back(around.swap));
    let back = (!back.is_empty()).then_some(back.as_str());
    // Both a queued shortcut and an open question can outlive the permission for that exit.
    let permits = |exit| {
        let id = stream_menu::exit_id(exit);
        dock.footer.contains(&id) || dock.pages.iter().any(|page| page.rows.contains(&id))
    };
    let mut done = Done::default();

    if let Page::Confirm(exit) = menu.page
        && !permits(exit)
    {
        menu.back_from_page(ctx, &mut None);
        ctx.request_repaint();
        return done;
    }
    if let Some(question) = menu.page.question(leaving) {
        let (shown, answer) = center::question(ctx, &mut menu.center, frame, &question.ask(back));
        done.side = shown.side;
        match answer {
            Some(center::Answer::Yes) => {
                match &menu.page {
                    Page::Confirm(exit) => done.leave = Some(Leave::Exit(*exit)),
                    Page::ConfirmDisconnect => done.leave = Some(Leave::Disconnect),
                    Page::ConfirmSettings => {
                        done.act = Some(Act::Card(Chosen::Tile(center::SETTINGS)));
                    }
                    _ => done.act = Some(Act::InstallUpdate),
                }
                menu.change(ctx, Page::Grid);
            }
            Some(center::Answer::No) => menu.back_from_page(ctx, &mut None),
            Some(center::Answer::Resume) => done.leave = Some(Leave::Close),
            None => {}
        }
        return done;
    }

    let on_module = menu.page == Page::Grid;
    let pressed = menu.hotkey.take().filter(|_| on_module);
    // A controller's button always asks, as does any way out that would quit the game.
    let button = pressed.and_then(|key| stream_menu::dock_button_leave(dock, key));
    let mut asked = button.map(|way| (way, true));
    if menu.center.view() == center::View::Tune && around.settings.is_empty() {
        menu.center.back(ctx);
        menu.select(ctx, Module::Picture);
    }
    if let Some((module, index)) = pressed.and_then(|key| dock.hotkey(key)) {
        let cell = dock.page(module).and_then(|page| page.cards.get(index));
        if menu.center.view() == center::View::Row {
            done.act = cell.map(|cell| Act::Card(stream_menu::chosen(cell)));
        } else {
            menu.select(ctx, module);
            if let Some(nightjar_policy::stream_menu::Cell::Tile { id, .. }) = cell
                && *id != stream_menu::SLIDER
            {
                ctx.memory_mut(|m| m.request_focus(stream_menu::card_id(id)));
            }
        }
    }
    let mut next = None;
    let shown = match menu.center.view() {
        center::View::Row if on_module => {
            let mut row = stream_menu::row(ctx, dock, &around.now, leaving, back, &around.favorites);
            if let Some((card, coverage)) = &around.curtain
                && let Some(pin) = row
                    .left
                    .iter_mut()
                    .chain(&mut row.right)
                    .find(|pin| pin.id == card.id)
            {
                pin.label = card.label;
                pin.enabled = card.enabled;
                pin.state = coverage.as_deref().or(card.state).map(Into::into);
                pin.on = card.on;
            }
            row.notice = around.notice.as_deref();
            row.vitals = around.vitals;
            center::row(ctx, &mut menu.center, frame, &row)
        }
        center::View::Tune if on_module => {
            let undo = match frame.input {
                input_source::InputSource::Pad(style) => {
                    Some(style.face(nightjar_policy::input_glyphs::Face::West))
                }
                _ => None,
            };
            let tuning = center::Tuning {
                settings: around.settings,
                can_undo: around.can_undo,
                undo,
                back,
                notice: around.notice.as_deref(),
                vitals: around.vitals,
            };
            center::line(
                ctx,
                &mut menu.center,
                frame,
                &tuning,
                |ui, id, focus_first| {
                    draw(ui, Part::Setting(id, focus_first));
                },
            )
        }
        center::View::More if on_module => {
            let mut opened = None;
            let shown = center::page(ctx, &mut menu.center, dock, frame, back, |ui, _| {
                opened = center::grid(ui, dock, around.app_settings, |module| match module {
                    Module::Picture => around.now.picture.as_deref().map(Into::into),
                    Module::Audio => {
                        let sound = around.now.sound.as_ref();
                        sound.map(|(_, state)| state.as_str().into())
                    }
                    _ => None,
                });
            });
            match opened {
                Some(center::Opened::Module(module)) => menu.select(ctx, module),
                Some(center::Opened::Settings) => next = Some(Page::ConfirmSettings),
                None => {}
            }
            shown
        }
        _ => {
            let (page, focus, state) = (&mut menu.page, &mut menu.focus, &mut menu.center);
            center::page(ctx, state, dock, frame, back, |ui, tab| {
                gui::follow_focus(ui, focus);
                let focus_first = ctx.memory(|m| m.focused().is_none());
                let input = pages::Input {
                    dock,
                    tab,
                    page,
                    pressed,
                    focus_first,
                };
                draw(ui, Part::Page(input));
            })
        }
    };
    done.side = shown.side;
    match shown.press {
        Some(center::Press::Resume) => done.leave = Some(Leave::Close),
        Some(center::Press::Back) => done.back = true,
        Some(center::Press::Health) => next = Some(Page::Overlay),
        Some(center::Press::Notice) => menu.select(ctx, Module::Quick),
        Some(center::Press::AutoBitrate) => done.act = Some(Act::AutoBitrate),
        Some(center::Press::Undo) => done.act = Some(Act::Undo),
        Some(center::Press::Item(stream_menu::PICTURE)) if around.settings.is_empty() => {
            menu.select(ctx, Module::Picture);
        }
        Some(center::Press::Item(stream_menu::PICTURE)) => menu.tune(ctx),
        Some(center::Press::Item(stream_menu::MORE)) => menu.center.go(ctx, center::View::More),
        Some(center::Press::Item(id)) => match stream_menu::row_leave(id) {
            Some(way) => asked = Some((way, leaving == Leaving::QuitsGame)),
            None => done.act = Some(Act::Card(Chosen::Tile(id))),
        },
        None => {}
    }
    if shown.scrim_clicked {
        done.leave = Some(Leave::Close);
    }
    match asked {
        Some((Leave::Disconnect, true)) => next = Some(Page::ConfirmDisconnect),
        Some((Leave::Exit(exit), _)) => next = Some(Page::Confirm(exit)),
        Some((way, _)) => done.leave = Some(way),
        None => {}
    }
    if let Some(next) = next
        && !matches!(&next, Page::Confirm(exit) if !permits(*exit))
    {
        menu.change(ctx, next);
    }
    done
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

    /// Every Control Center tile the wheel's editor offers does something from the wheel: these lead to
    /// their page, the others have their action in `run_action`, `run_wheel_tile` or `leave_by_wheel`.
    #[test]
    fn each_tile_the_wheel_can_hold_has_an_action() {
        use super::{stream_menu, stream_menu::Page, wheel_page};
        let (mut pages, mut actions) = (Vec::new(), Vec::new());
        for tile in nightjar_policy::wheel_slots::tiles() {
            if !stream_menu::ASSIGNABLE.iter().any(|(id, _)| *id == tile.id) {
                continue;
            }
            match wheel_page(tile.id) {
                Some(page) => pages.push((tile.id, page)),
                None => actions.push(tile.id),
            }
        }
        assert_eq!(
            pages,
            [
                ("shortcuts", Page::Shortcuts),
                ("overlay_page", Page::Overlay)
            ]
        );
        assert_eq!(
            actions,
            [
                "bitrate",
                "magnifier",
                "clipboard_send",
                "clipboard_receive",
                "native_page",
                "quit_game"
            ]
        );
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
