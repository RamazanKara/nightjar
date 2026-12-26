//! The Control Center's pages over a stream: a module's tiles (`stream_menu::tab_cards`) and the
//! app's own among them, the bitrate with the stream's quality rows, the rows the 6.x menu kept one
//! level down, and the pages a row opens (the shortcuts, their editor, the PC's commands and the
//! question before a way out). Every action is the one the 6.x stream menu ran, and each stands in
//! one module.

use nightjar_desktop_ui::glyphs::Icon;
use nightjar_desktop_ui::stream_menu::AppTile;
use nightjar_desktop_ui::ui::control_center_cards as cards;
use nightjar_policy::control_center::{Dock, Module};
use nightjar_policy::stream_menu::{Cell, Hotkey};

use super::*;

/// The app's own tiles, by what choosing one gives.
const SCREENSHOT: &str = "screenshot";
const MUTE_AUDIO: &str = "mute_audio";
const PRIVACY_CURTAIN: &str = "privacy_curtain";

/// Reconnect, a tile on Power and under a problem a reconnect solves.
fn reconnect(s: &mut Streaming) {
    s.exit = Some(Exit::Reconnect);
}

/// Frame generation on this device: the choice, what came of it on this stream, and the step it needs
/// before it works. `on_the_pc`: the PC generates frames too.
fn frame_generation_here(ui: &mut egui::Ui, s: &mut Streaming, on_the_pc: bool) {
    use config::FrameGeneration;
    use stream::frame_gen::setting::Step;
    if s.facts.role != nightjar_core::http::AppRole::Stream {
        return;
    }
    let before = s.settings.frame_generation;
    let mut choice = before;
    cards::choice(ui, tr("Frame generation on this device"), |ui, width| {
        Combo::from_id_salt("stream-frame-generation")
            .width(width)
            .selected_text(tr(choice.label()))
            .show_ui(ui, |ui| {
                for each in FrameGeneration::offered(before) {
                    ui.selectable_value(&mut choice, each, tr(each.label()));
                }
            });
    });
    if choice != before {
        s.set_frame_generation(choice);
        return;
    }
    let Some(says) = s.frame_generation_says() else {
        return;
    };
    menu_style::note(ui, &says.text);
    let step = says.step.map(|step| match step {
        Step::SwitchPacing => (step, tr("Switch to Balanced and reconnect")),
        Step::Reconnect => (step, tr("Reconnect")),
    });
    if let Some((step, label)) = step
        && menu_style::button(ui, label).clicked()
    {
        if step == Step::SwitchPacing {
            s.settings.pace_for_frame_generation();
        }
        reconnect(s);
    }
    if on_the_pc {
        menu_style::note(
            ui,
            tr(
                "The PC generates frames too. Small errors add up, so one of the two is usually enough.",
            ),
        );
    }
}

/// What a page needs of the app while it draws, and what it asks for.
pub(super) struct Host<'a> {
    pub(super) ctx: &'a egui::Context,
    pub(super) window: *mut SDL_Window,
    pub(super) renderer_name: &'a str,
    pub(super) s: &'a mut Streaming,
    pub(super) pads: &'a mut Gamepads,
    pub(super) shortcuts: &'a mut shortcuts::Shortcuts,
    pub(super) command_focus: &'a mut Option<egui::Id>,
    pub(super) controller_audio: &'a mut overlay::ControllerAudioCache,
    pub(super) session_page_requested: &'a mut bool,
    /// Offered host update version for the streaming PC, if `Feature::HostUpdate` is supported.
    pub(super) host_update: Option<&'a str>,
    /// Set to true when the player confirms installing the host update from the Control Center.
    pub(super) install_host_update: &'a mut bool,
    /// What the performance overlay's size follows on this screen: which sizes can be read here.
    pub(super) stats_on: nightjar_policy::overlay::SizeOn,
    /// On-screen virtual gamepad layout editor state.
    pub(super) osc_editor: &'a mut ui::onscreen_pad::EditorState,
    /// Translucent On-Screen PC Keyboard overlay state.
    pub(super) pc_keyboard: &'a mut ui::pc_keyboard::PcKeyboardState,
    pub(super) magnifier: &'a mut magnifier::StreamMagnifier,
    /// Deferred request to open the system soft keyboard after closing Control Center.
    pub(super) open_soft_keyboard: &'a mut bool,
    /// Async in-stream Privacy Curtain control (`Feature::PrivacyCurtain`).
    pub(super) privacy_curtain: &'a mut overlay::PrivacyCurtainControl,
    /// Async in-stream Monitor Switcher control (`Feature::MonitorSwitch`).
    pub(super) monitor_switch: &'a mut overlay::MonitorSwitchControl,
    /// Generated frames of the running game (`Feature::FrameGeneration`).
    pub(super) frame_generation: &'a mut nightjar_desktop_ui::ui::frame_generation::Control,
    /// Armed when Screenshot tile is clicked so capture runs on the next clean video frame.
    pub(super) screenshot_after_menu: &'a mut bool,
    /// Split screen's row (`ui::split_screen::show_section`), while both sides play.
    pub(super) split_card: Option<&'a ui::split_screen::CardView>,
    /// The form for adding a second PC, on a stream that is not split.
    pub(super) split_add: Option<&'a mut ui::split_screen::AddView>,
    /// What split screen's row asked for this frame.
    pub(super) split_action: &'a mut Option<ui::split_screen::CardAction>,
    /// The page to show from the next frame on.
    pub(super) next: Option<stream_menu::Page>,
    /// The module to turn to.
    pub(super) select: Option<Module>,
    /// A shortcut was saved or deleted.
    pub(super) shortcuts_changed: bool,
    /// The bitrate slider was drawn this frame.
    pub(super) slider_drawn: bool,
    /// The controller audio fold body ran this frame.
    pub(super) audio_fold_drawn: bool,
}

/// The drawer supplies the active page and the current device's Back hint.
pub(super) struct Input<'a> {
    pub(super) dock: &'a Dock,
    pub(super) tab: Module,
    pub(super) page: &'a mut Page,
    pub(super) pressed: Option<Hotkey>,
    pub(super) focus_first: bool,
    pub(super) back: Option<&'a str>,
}

/// The menu reads only the names and shortcuts it can show. A selection is handed back
/// to the live host for I/O after the controls have handled the input.
pub(super) struct Controls<'a> {
    pub(super) platform: nightjar_policy::http::HostPlatform,
    pub(super) shortcuts: &'a mut shortcuts::Shortcuts,
    pub(super) commands: &'a [String],
    /// What only the app can do, as tiles of the module shown.
    pub(super) tiles: &'a [AppTile<'a>],
    pub(super) command_focus: &'a mut Option<egui::Id>,
    pub(super) pending_command: &'a mut Option<usize>,
}

#[derive(Debug)]
pub(super) enum Choice {
    Stay,
    Open(stream_menu::Page),
    Card(stream_menu::Chosen),
    Run(usize),
    Send(shortcuts::Shortcut),
    Saved,
    InstallUpdate,
}

impl Controls<'_> {
    pub(super) fn page(&mut self, ui: &mut egui::Ui, input: Input<'_>) -> Choice {
        let Input {
            dock,
            tab,
            page,
            pressed,
            focus_first,
            back,
        } = input;
        use stream_menu::{Chosen, Edited, ShortcutChoice};

        let choice = match page {
            Page::Grid => {
                let chosen = stream_menu::tab_cards_for_platform(
                    ui,
                    dock,
                    tab,
                    self.shortcuts,
                    pressed,
                    focus_first,
                    self.platform,
                    self.tiles,
                );
                // A pointer activation does not give the card keyboard focus. Remember the
                // actual opener before the drawer falls back to focusing the active tab.
                if let Some(Chosen::Tile(
                    id @ ("shortcuts" | "server_commands" | "native_page" | "party_mix"),
                )) = chosen
                {
                    ui.ctx()
                        .memory_mut(|m| m.request_focus(stream_menu::card_id(id)));
                }
                return match chosen {
                    Some(Chosen::Tile("shortcuts")) => Choice::Open(Page::Shortcuts),
                    Some(Chosen::Tile("server_commands")) => Choice::Open(Page::Commands),
                    Some(chosen) => Choice::Card(chosen),
                    None => Choice::Stay,
                };
            }
            Page::Confirm(_) | Page::ConfirmDisconnect => unreachable!("answered by the drawer"),
            Page::ConfirmUpdateHost { version } => {
                return match stream_menu::confirm_update_host(ui, version, focus_first) {
                    Some(true) => Choice::InstallUpdate,
                    Some(false) => Choice::Open(Page::Grid),
                    None => Choice::Stay,
                };
            }
            Page::Shortcuts => match stream_menu::shortcuts_page_for_platform(
                ui,
                self.shortcuts,
                focus_first,
                self.platform,
            ) {
                Some(ShortcutChoice::Send(shortcut)) => Choice::Send(shortcut),
                Some(ShortcutChoice::Edit(index)) => Choice::Open(Page::Editor(
                    stream_menu::Draft::edit(&self.shortcuts.data[index]),
                )),
                Some(ShortcutChoice::Add) => {
                    Choice::Open(Page::Editor(stream_menu::Draft::default()))
                }
                None => Choice::Stay,
            },
            Page::Editor(draft) => match stream_menu::editor_for_platform(
                ui,
                draft,
                self.shortcuts,
                focus_first,
                self.platform,
            ) {
                Edited::Stay => Choice::Stay,
                Edited::Changed => Choice::Saved,
                Edited::Cancel => Choice::Open(Page::Shortcuts),
            },
            Page::Commands => self.commands(ui, focus_first),
            Page::PartyAudio => Choice::Stay,
        };
        ui.add_space(theme::space::M);
        if menu_style::back(ui, tr("Back"), back).clicked() {
            super::back(page, self.pending_command).map_or(Choice::Stay, Choice::Open)
        } else {
            choice
        }
    }

    fn commands(&mut self, ui: &mut egui::Ui, focus_first: bool) -> Choice {
        if let Some(index) = *self.pending_command {
            menu_style::question(ui, &trf("Run ‘{}’ on the PC?", &[&self.commands[index]]));
            let width = ((ui.available_width() - menu_style::TILE_GAP) / 2.0).floor();
            return ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = menu_style::TILE_GAP;
                    let cancel = menu_style::exit_button(
                        ui,
                        width,
                        None,
                        tr("Cancel"),
                        None,
                        ui::Tone::Quiet,
                    );
                    let run = menu_style::exit_button(
                        ui,
                        width,
                        None,
                        tr("Run command"),
                        None,
                        ui::Tone::Primary,
                    );
                    if focus_first {
                        cancel.request_focus();
                    }
                    if run.clicked() || cancel.clicked() {
                        *self.pending_command = None;
                    }
                    if run.clicked() {
                        Choice::Run(index)
                    } else {
                        Choice::Stay
                    }
                })
                .inner;
        }
        let restore = self.command_focus.take();
        let mut focus = focus_first && restore.is_none();
        for (index, name) in self
            .commands
            .iter()
            .enumerate()
            .filter(|(_, name)| !name.is_empty())
        {
            let response = menu_style::opens(ui, name, None);
            if focus || restore == Some(response.id) {
                response.request_focus();
                focus = false;
            }
            if response.clicked() {
                *self.command_focus = Some(response.id);
                *self.pending_command = Some(index);
                ui.ctx()
                    .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
            }
        }
        Choice::Stay
    }
}

impl Host<'_> {
    pub(super) fn page(&mut self, ui: &mut egui::Ui, input: Input<'_>) {
        let (dock, tab, on_module) = (input.dock, input.tab, *input.page == Page::Grid);
        if *input.page == Page::PartyAudio {
            self.party_audio(ui, input.focus_first);
        }
        if on_module && tab == Module::Quick {
            self.news(ui);
            self.problems(ui);
        }
        let tiles = if on_module {
            self.tiles(dock, tab)
        } else {
            Vec::new()
        };
        let choice = Controls {
            platform: self.s.facts.host_platform,
            shortcuts: self.shortcuts,
            commands: &self.s.facts.server_commands,
            tiles: &tiles,
            pending_command: &mut self.s.pending_command,
            command_focus: self.command_focus,
        }
        .page(ui, input);
        match choice {
            Choice::Stay => {}
            Choice::Open(next) => self.next = Some(next),
            Choice::Card(chosen) => self.chosen(Some(chosen)),
            Choice::Run(index) => self.s.server_command(index),
            Choice::Send(shortcut) => {
                self.s.toggle_menu(self.window, self.pads);
                self.s.send_shortcut(&shortcut);
            }
            Choice::Saved => {
                self.shortcuts_changed = true;
                self.next = Some(Page::Shortcuts);
            }
            Choice::InstallUpdate => {
                *self.install_host_update = true;
                self.s.exit = Some(Exit::User);
                self.next = Some(Page::Grid);
            }
        }
        if on_module {
            self.module_page(ui, dock, tab);
        }
    }

    /// What the stream or the PC has to say, over Quick's tiles: the notice from the start, and an
    /// update the PC offers.
    fn news(&mut self, ui: &mut egui::Ui) {
        let gap = cards::GAP - ui.spacing().item_spacing.y;
        if let Some(notice) = self.s.launch_notice() {
            cards::notice_row(ui, notice);
            ui.add_space(gap);
        }
        if let Some(version) = self.host_update {
            let title = trf("Update host to {}", &[&version]);
            if cards::update_banner(
                ui,
                egui::Id::unique("control-center-host-update"),
                &title,
                tr("Ends stream and restarts the PC’s streaming app"),
            )
            .clicked()
            {
                self.next = Some(stream_menu::Page::ConfirmUpdateHost {
                    version: version.to_owned(),
                });
            }
            ui.add_space(gap);
        }
    }

    /// The tiles only the app can draw on `module`: its rows that do something at once, then its own.
    fn tiles(&self, dock: &Dock, module: Module) -> Vec<AppTile<'static>> {
        let s = &*self.s;
        let own = match module {
            // The Control Center closes first, so the picture is the game alone.
            Module::Quick
                if s.facts.role != nightjar_core::http::AppRole::InputOnly
                    && !s.mic_only()
                    && nightjar_desktop_ui::device::HAS_FILES =>
            {
                vec![screenshot_tile()]
            }
            Module::Audio if s.local_audio_available() => vec![mute_tile(s.stream_muted())],
            Module::Pc if self.has_curtain() => vec![curtain_tile(
                self.privacy_curtain.status.as_ref(),
                self.privacy_curtain.loading,
                self.privacy_curtain.toggling,
                self.privacy_curtain.error.is_some(),
            )],
            _ => Vec::new(),
        };
        dock.page(module)
            .into_iter()
            .flat_map(|page| page.rows.iter())
            .filter_map(|id| stream_menu::row_tile(id))
            .chain(own)
            .collect()
    }

    fn has_curtain(&self) -> bool {
        self.has_stream_feature(nightjar_core::http::Feature::PrivacyCurtain)
    }

    /// Whether this stream shows a game or desktop and the PC has `feature`.
    fn has_stream_feature(&self, feature: nightjar_core::http::Feature) -> bool {
        self.s.facts.role == nightjar_core::http::AppRole::Stream
            && self.s.plan.info.capabilities.has(feature)
    }

    /// What this device and the PC say is wrong with the stream right now, each in a line, with
    /// Reconnect under them where a reconnect helps. The picture's colours come last, each with the
    /// button for the PC's remedy or its undo. A line goes with its cause: this device's at once,
    /// the PC's with its next answer.
    fn problems(&mut self, ui: &mut egui::Ui) {
        use nightjar_desktop_ui::ui::doctor_card::{colour_line, copy};
        for text in self.s.problems_here(self.pads) {
            cards::notice_row(ui, &text);
            ui.add_space(cards::GAP);
        }
        if self.s.controllers_off_here(self.pads).is_some() {
            let words = tr("Turn on controllers for this stream");
            if menu_style::action(ui, Icon::Controller, words, None).clicked() {
                self.s.turn_on_controllers(self.pads);
            }
            ui.add_space(cards::GAP);
        }
        let page = self.s.pc_problems(self.pads);
        // A still picture draws no frames of its own: the page asks for the next look.
        ui.ctx()
            .request_repaint_after(stream::doctor_v2::PROBLEMS_EVERY);
        for text in page
            .problems
            .iter()
            .filter_map(|&problem| copy::problem(problem))
        {
            cards::notice_row(ui, text);
            ui.add_space(cards::GAP);
        }
        if page.reconnect {
            if menu_style::action(ui, Icon::Reconnect, tr("Reconnect"), None).clicked() {
                reconnect(self.s);
            }
            ui.add_space(cards::GAP);
        }
        for line in &page.colour {
            cards::notice_row(ui, &copy::colour(line));
            ui.add_space(cards::GAP);
            if let Some(press) = colour_line(ui, line) {
                self.s.doctor_pick(stream::doctor_v2::Pick::Colour(press));
            }
            if line.press().is_some() {
                ui.add_space(cards::GAP);
            }
        }
    }

    fn party_audio(&mut self, ui: &mut egui::Ui, focus_first: bool) {
        use nightjar_desktop_ui::ui::party_audio::{self, Action as PartyAction};
        let s = &mut *self.s;
        let actions = party_audio::show(
            ui,
            s.party_audio_state(),
            s.party_audio_loading(),
            s.party_audio_error(),
            focus_first,
        );
        for action in actions {
            match action {
                PartyAction::SetOwnMix {
                    game_volume_pct,
                    voice_volume_pct,
                    ducking,
                    muted,
                    continuous,
                } => {
                    s.set_party_own_mix(
                        game_volume_pct,
                        voice_volume_pct,
                        ducking,
                        muted,
                        continuous,
                    );
                }
                PartyAction::SetGuestSlot {
                    slot_id,
                    muted_for_me,
                    volume_pct,
                    pan,
                    continuous,
                } => {
                    s.set_party_guest_slot(slot_id, muted_for_me, volume_pct, pan, continuous);
                }
                PartyAction::SetHostOutput { couch_mirror } => {
                    s.set_party_host_output(couch_mirror)
                }
            }
        }
    }

    /// What `module` shows under its tiles: its sliders and lists, what its tiles have to say, and
    /// its rows.
    fn module_page(&mut self, ui: &mut egui::Ui, dock: &Dock, module: Module) {
        match module {
            Module::Picture => {
                let has_slider_tile = dock.page(Module::Picture).is_some_and(|p| {
                    p.cards.iter().any(
                        |cell| matches!(cell, Cell::Tile { id, .. } if *id == stream_menu::SLIDER),
                    )
                });
                if has_slider_tile {
                    self.quality(ui);
                }
                if let Some(request) = self.frame_generation.show(ui)
                    && let Some(client) = self.s.host_client()
                {
                    self.frame_generation.change(
                        request,
                        super::ask_frame_generation(client),
                        self.s.shared.waker(),
                    );
                }
                self.monitors(ui);
                if let Some(load) = self.s.encoder_load() {
                    cards::status_row(ui, tr("Video encoder"), &load);
                }
            }
            Module::Audio if self.s.local_audio_available() => {
                let mut volume = self.s.stream_volume();
                if draw_stream_volume(ui, &mut volume, self.s.stream_muted()) {
                    self.s.set_stream_volume(volume);
                    if volume > 0.0 && self.s.stream_muted() {
                        self.s.set_stream_muted(false);
                    }
                }
            }
            Module::Clips => {
                if let Some(entries) = self.s.dvr_menu() {
                    let rows = entries.each_ref().map(|e| {
                        (
                            e.op,
                            e.label.as_str(),
                            e.detail.as_str(),
                            e.enabled,
                            e.problem,
                        )
                    });
                    stream_menu::dvr::notes(ui, &rows);
                }
            }
            Module::Pc if self.has_curtain() => curtain_notes(
                ui,
                self.privacy_curtain
                    .status
                    .as_ref()
                    .is_some_and(|status| status.emergency_dismissed),
                self.privacy_curtain.error.as_deref(),
            ),
            // Which controller is which player. A guest's number is the PC's to give.
            Module::Controller if !self.s.plan.join && self.s.sends_controllers() => {
                for line in &self.pads.player_lines() {
                    menu_style::note(ui, line);
                }
            }
            _ => {}
        }
        let rows: Vec<&'static str> = dock.page(module).map_or(Vec::new(), |p| {
            // The volume, the generated frames and the monitors stand above, the curtain and what is
            // done at once among the tiles.
            let drawn = |id: &str| {
                matches!(
                    id,
                    "stream_volume" | "frame_generation" | "monitor_switch" | PRIVACY_CURTAIN
                ) || stream_menu::row_tile(id).is_some()
            };
            p.rows.iter().copied().filter(|id| !drawn(id)).collect()
        });
        for id in rows {
            self.row(ui, id);
        }
    }

    /// The PC's monitors, where it can switch between two or more, or a tile to ask again when it did
    /// not answer.
    fn monitors(&mut self, ui: &mut egui::Ui) {
        if !self.has_stream_feature(nightjar_core::http::Feature::MonitorSwitch) {
            return;
        }
        if self.monitor_switch.can_show()
            && let Some(snapshot) = self.monitor_switch.snapshot.clone()
        {
            if let Some((display_name, friendly_label)) = draw_monitors(
                ui,
                &snapshot,
                self.monitor_switch.switching_to.as_deref(),
                self.monitor_switch.error.as_deref(),
            ) && let Some(client) = self.s.host_client()
            {
                self.monitor_switch.switch(
                    display_name,
                    friendly_label,
                    client,
                    self.s.shared.waker(),
                );
            }
        } else if self.monitor_switch.snapshot.is_none()
            && let Some(err) = self.monitor_switch.error.clone()
            && draw_monitors_error(ui, self.monitor_switch.loading, &err)
            && let Some(client) = self.s.host_client()
        {
            self.monitor_switch.refresh(client, self.s.shared.waker());
        }
    }

    /// The live bitrate's slider; returns true if `change_rates` should run.
    fn bitrate_card(&mut self, ui: &mut egui::Ui) -> bool {
        use nightjar_desktop_ui::stream_overlay_widgets::{bitrate_slider_bar_for, slider_ceiling};
        let s = &mut *self.s;
        let controls = s.menu_controls();
        let http = s.facts.runtime_bitrate && controls.http_bitrate;
        let rate_change = controls.rate_change && s.rate_change.is_some();
        if !http && !rate_change {
            return false;
        }
        let max_kbps = s.most_kbps();
        self.slider_drawn = true;
        let mut apply = false;
        cards::wide(ui, Icon::Gauge, tr("Bitrate"), None, |ui| {
            let ceiling = slider_ceiling(ui.ctx(), max_kbps, s.bitrate_kbps);
            if http
                && bitrate_slider_bar_for(
                    ui,
                    &mut s.bitrate_kbps,
                    ceiling,
                    // Usable while the PC answers: greyed out, it would drop the focus and blink at each step.
                    !s.adaptive_bitrate,
                )
            {
                s.set_bitrate(s.bitrate_kbps);
            }
            if let Some(rates) = s.rate_change.as_mut().filter(|_| rate_change) {
                let locked = rates.bitrate_locked();
                let ceiling = slider_ceiling(ui.ctx(), max_kbps, rates.menu_kbps);
                apply |= bitrate_slider_bar_for(ui, &mut rates.menu_kbps, ceiling, !locked);
            }
        });
        // Why the slider ends there: more is a matter of the limit, not of this stream.
        let limit = s.plan.bitrate_limit_kbps;
        if limit > 0 {
            let limit = nightjar_desktop_ui::stream_overlay_widgets::bitrate_label(limit);
            menu_style::note(ui, &format!("{}: {limit}", tr("Mobile data bitrate cap")));
        }
        // The row stays once pressed and says what it did, so the focus keeps its place.
        if let Some(kept) = s.start_bitrate() {
            let label = match kept {
                stream::StartBitrate::Offered => {
                    tr("Start with this bitrate from now on").to_owned()
                }
                stream::StartBitrate::Kept(kbps) => trf(
                    "The next stream starts with {}",
                    &[&nightjar_desktop_ui::stream_overlay_widgets::bitrate_label(
                        kbps,
                    )],
                ),
            };
            let pressed = menu_style::group(ui, |ui| {
                menu_style::action(ui, Icon::Gauge, &label, None).clicked()
            });
            if pressed {
                s.keep_start_bitrate();
            }
        }
        apply
    }

    /// Runs the card that was chosen, as the 6.x grid ran its tile.
    fn chosen(&mut self, chosen: Option<stream_menu::Chosen>) {
        let (window, s, pads) = (self.window, &mut *self.s, &mut *self.pads);
        match chosen {
            Some(stream_menu::Chosen::Tile(id)) => match id {
                "keyboard" => {
                    s.toggle_menu(window, pads);
                    *self.open_soft_keyboard = true;
                }
                "pc_keyboard" => {
                    s.release_virtual_pad(pads);
                    s.mobile.osc_was_active = false;
                    if self.pc_keyboard.visible {
                        let mut released = Vec::new();
                        self.pc_keyboard.close(&mut released);
                        if !released.is_empty() {
                            let keys: Vec<(u16, bool, u8, u8)> = released
                                .iter()
                                .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
                                .collect();
                            s.send_pc_keys(&keys);
                        }
                        s.dismiss_text_field();
                        // Closing VK while Control Center is still open preserves the unified
                        // pre-overlay capture state so `toggle_menu` restores it cleanly.
                        s.set_virtual_keyboard_open(window, false);
                        s.toggle_menu(window, pads);
                    } else {
                        // It is closed, so changing its keys lets go of nothing.
                        self.pc_keyboard.set_shown(
                            ui::pc_keyboard::KeyGroups::from_settings(&s.settings),
                            &mut Vec::new(),
                        );
                        self.pc_keyboard.open(false);
                        // Opening VK while Control Center is open keeps the pre-menu capture state
                        // intact; `toggle_menu` closes Control Center while leaving capture off.
                        s.set_virtual_keyboard_open(window, true);
                        s.toggle_menu(window, pads);
                    }
                    s.needs_redraw = true;
                }
                "system_keys" => s.toggle_system_keys(window),
                "touch_mode" => {
                    s.settings.touch_mode = s.settings.touch_mode.next();
                    let label = ui::touch_mode_name(s.settings.touch_mode);
                    s.show_toast(trf("Touch input: {}", &[&label]));
                    s.needs_redraw = true;
                }
                "zoom_reset" => {
                    s.mobile.touch_sm.reset_zoom();
                    s.mobile.zoom_scale = 1.0;
                    s.mobile.pan_x = 0.0;
                    s.mobile.pan_y = 0.0;
                    s.needs_redraw = true;
                }
                // Open, it is there to be moved: the panel would cover part of it.
                "magnifier" => {
                    if self.magnifier.toggle(s, window) {
                        s.toggle_menu(window, pads);
                    }
                }
                "onscreen_controls" => {
                    s.toggle_onscreen_controls(pads);
                }
                "controls_layout" => {
                    s.release_virtual_pad(pads);
                    s.mobile.osc_was_active = false;
                    s.toggle_menu(window, pads);
                    self.osc_editor.active = true;
                    s.needs_redraw = true;
                }
                "flip_screen" => {
                    s.settings.flip_screen = !s.settings.flip_screen;
                    s.needs_redraw = true;
                }
                "video_output" => {
                    // `follow_monitor` moves the picture on the next pass.
                    s.settings.external_display = !s.on_monitor();
                    s.needs_redraw = true;
                }
                "audio_haptics" => {
                    s.settings.audio_haptics = !s.settings.audio_haptics;
                    s.needs_redraw = true;
                }
                SCREENSHOT => {
                    s.toggle_menu(window, pads);
                    // The next picture is the one that is kept: nothing of the menu is in it.
                    s.menu_turn.is_gone();
                    *self.screenshot_after_menu = true;
                }
                MUTE_AUDIO => {
                    let muted = !s.stream_muted();
                    s.set_stream_muted(muted);
                }
                // Off, blank and poster in turn; without an answer yet it asks the PC again.
                PRIVACY_CURTAIN => {
                    if let Some(client) = s.host_client() {
                        if self.privacy_curtain.status.is_some() {
                            self.privacy_curtain.cycle(client, s.shared.waker());
                        } else {
                            self.privacy_curtain.refresh(client, s.shared.waker());
                        }
                    }
                }
                "controller_mouse" => s.toggle_controller_mouse(pads),
                "overlay" => s.overlay_visible = !s.overlay_visible,
                "microphone" => {
                    let muted = !s.microphone_muted;
                    s.mute_microphone(muted, pads);
                }
                // Its card is the slider on Picture: a button given to it turns the page there.
                "bitrate" => self.select = Some(Module::Picture),
                "clipboard_send" => s.clipboard(true),
                "clipboard_receive" => s.clipboard(false),
                "image_clipboard_send" => s.clipboard_image(true),
                "image_clipboard_receive" => s.clipboard_image(false),
                "native_page" => *self.session_page_requested = true,
                "reconnect" => reconnect(s),
                // On Power, not beside Disconnect: it reads too much like it. Asked first.
                "end_host_session" => {
                    self.next = Some(stream_menu::Page::Confirm(session_page::HostExit::End));
                }
                "suspend_game" | "resume_game" => s.quick_suspend_tile(id),
                // Save clip, then Start / Stop recording; one the host cannot take now says why below.
                "save_clip" | "record" => {
                    if let Some(entries) = s.dvr_menu() {
                        let entry = &entries[usize::from(id == "record")];
                        if entry.enabled {
                            s.dvr_request(entry.op);
                        }
                    }
                }
                "party_mix" => {
                    s.refresh_party_audio();
                    self.next = Some(stream_menu::Page::PartyAudio);
                }
                other => {
                    eprintln!("nightjar: the Control Center has no action for the card {other}")
                }
            },
            Some(stream_menu::Chosen::Shortcut(index)) => {
                let shortcut = self.shortcuts.data[index].clone();
                s.toggle_menu(window, pads);
                s.send_shortcut(&shortcut);
            }
            Some(stream_menu::Chosen::Add) => {
                self.next = Some(stream_menu::Page::Editor(stream_menu::Draft::default()))
            }
            None => {}
        }
    }

    /// The bitrate's slider, and under it what the 6.x Quality page held: the adaptive bitrate, Keep my bitrate, the rates, the stutter report and the stream's
    /// size.
    fn quality(&mut self, ui: &mut egui::Ui) {
        use nightjar_core::http::AppRole;
        let window = self.window;
        let mut apply = self.bitrate_card(ui);
        let s = &mut *self.s;
        let controls = s.menu_controls();
        let adaptive =
            s.facts.runtime_bitrate && s.facts.role == AppRole::Stream && !s.client_hint_active();
        let rate_change = controls.rate_change && s.rate_change.is_some();
        let most_kbps = s.most_kbps().max(500);
        let report = s.facts.role != AppRole::InputOnly;
        if adaptive || rate_change || report || controls.size_editor {
            menu_style::group(ui, |ui| {
                if adaptive {
                    let mut enabled = s.adaptive_bitrate;
                    if ui
                        .add_enabled_ui(!s.bitrate_busy, |ui| {
                            menu_style::switch(
                                ui,
                                Icon::Gauge,
                                tr("Adaptive bitrate"),
                                &mut enabled,
                            )
                        })
                        .inner
                        .changed()
                    {
                        s.enable_adaptive_bitrate(enabled);
                    }
                }
                // Keep my bitrate right under the bitrate, where a player who saw the bitrate fall looks.
                let kept = s.bitrate_kept();
                let mut keep_to = None;
                if let Some(rates) = s.rate_change.as_mut().filter(|_| rate_change) {
                    if let Some(mut keep) = kept
                        && menu_style::switch(ui, Icon::Gauge, tr("Keep my bitrate"), &mut keep)
                            .changed()
                    {
                        keep_to = Some(keep);
                    }
                    menu_style::fold(ui, "rate-change", tr("Change bitrate / frame rate"), |ui| {
                        let busy = rates.menu_busy();
                        ui.add_enabled_ui(!busy, |ui| {
                            // The dock is narrow: what does not fit beside the bitrate goes under it.
                            ui.horizontal_wrapped(|ui| {
                                ui.add_enabled_ui(!rates.bitrate_locked(), |ui| {
                                    theme::step_value(
                                        ui,
                                        &mut rates.menu_kbps,
                                        500..=most_kbps,
                                        1000.0,
                                        |d| d.speed(100).suffix(" kbps"),
                                    );
                                });
                                theme::step_value(
                                    ui,
                                    &mut rates.menu_fps,
                                    10.0..=500.0,
                                    1.0,
                                    |d| d.suffix(" fps").max_decimals(3),
                                );
                            });
                            apply |= menu_style::button(ui, tr("Apply bitrate and frame rate"))
                                .clicked();
                        });
                        if busy {
                            menu_style::text_block(ui, tr("Waiting for the PC…"));
                        }
                    });
                }
                if let Some(keep) = keep_to {
                    s.set_bitrate_kept(keep);
                }
                if report {
                    menu_style::fold(
                        ui,
                        "stream-health",
                        tr("Why did my stream stutter?"),
                        |ui| doctor(ui, s, window),
                    );
                }
                if controls.size_editor {
                    menu_style::fold(ui, "stream-size", tr("Stream size"), |ui| {
                        let mut quality = s.quality_mode;
                        Combo::from_id_salt("stream-quality")
                            .selected_text(tr(quality.label()))
                            .show_ui(ui, |ui| {
                                for mode in [
                                    config::QualityMode::Off,
                                    config::QualityMode::Motion,
                                    config::QualityMode::Detail,
                                    config::QualityMode::Battery,
                                ] {
                                    ui.selectable_value(&mut quality, mode, tr(mode.label()));
                                }
                            });
                        if quality != s.quality_mode {
                            s.set_quality(quality);
                        }
                        ui.add_enabled_ui(s.quality_mode == config::QualityMode::Off, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                theme::step_value(
                                    ui,
                                    &mut s.requested_mode.width,
                                    256..=8192,
                                    16.0,
                                    |d| d.speed(2),
                                );
                                ui.label("×");
                                theme::step_value(
                                    ui,
                                    &mut s.requested_mode.height,
                                    256..=8192,
                                    16.0,
                                    |d| d.speed(2),
                                );
                                // With 0x553C the rate is set above and the size keeps the current one.
                                if controls.size_editor_fps {
                                    let mut fps = s.requested_mode.fps_millihz as f64 / 1000.0;
                                    if theme::step_value(ui, &mut fps, 10.0..=500.0, 1.0, |d| {
                                        d.suffix(" fps").max_decimals(3)
                                    })
                                    .changed()
                                    {
                                        s.requested_mode.fps_millihz =
                                            (fps * 1000.0).round() as u32;
                                    }
                                }
                            });
                            let label = if controls.size_editor_fps {
                                tr("Apply stream size and rate")
                            } else {
                                tr("Apply stream size")
                            };
                            if menu_style::button(ui, label).clicked() {
                                s.set_mode(s.requested_mode);
                            }
                        });
                    });
                }
                if rate_change || controls.size_editor {
                    menu_style::note(
                        ui,
                        tr("The frame rate and size you set here are for this session only."),
                    );
                }
            });
        }
        if apply {
            s.change_rates();
        }
    }

    /// A row the 6.x menu kept under More, by its ID in the model's order
    /// (`nightjar_policy::stream_menu::TILES`): one row or group for each.
    fn row(&mut self, ui: &mut egui::Ui, id: &'static str) {
        // iPhone Duo: the touch rows, which do what their tiles do.
        let touched = match id {
            _ if !ios_bridge::known_foldable() => None,
            "flip_screen" => {
                let mut on = self.s.settings.flip_screen;
                Some(menu_style::switch(ui, Icon::Screen, tr("Flip screen"), &mut on).changed())
            }
            "audio_haptics" => {
                let mut on = self.s.settings.audio_haptics;
                Some(menu_style::switch(ui, Icon::Pulse, tr("Audio-to-haptics"), &mut on).changed())
            }
            "zoom_reset" => {
                Some(menu_style::action(ui, Icon::Screen, tr("Reset zoom"), None).clicked())
            }
            "controls_layout" => Some(
                menu_style::action(ui, Icon::Controller, tr("Controls layout"), None).clicked(),
            ),
            _ => None,
        };
        if let Some(chosen) = touched {
            if chosen {
                self.chosen(Some(stream_menu::Chosen::Tile(id)));
            }
            return;
        }
        let (ctx, s, pads, controller_audio, audio_fold_drawn) = (
            self.ctx,
            &mut *self.s,
            &mut *self.pads,
            &mut *self.controller_audio,
            &mut self.audio_fold_drawn,
        );
        match id {
            // A list stands beside its name, or under it where a language needs the room.
            "picture" => {
                cards::choice(ui, tr("Performance overlay"), |ui, width| {
                    let shown = if s.overlay_visible {
                        tr(s.overlay_mode.label())
                    } else {
                        tr("Off")
                    };
                    Combo::from_id_salt("stream-overlay")
                        .width(width)
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(!s.overlay_visible, tr("Off")).clicked() {
                                s.overlay_visible = false;
                            }
                            for mode in config::OverlayMode::ALL {
                                if ui
                                    .selectable_label(
                                        s.overlay_visible && s.overlay_mode == mode,
                                        tr(mode.label()),
                                    )
                                    .clicked()
                                {
                                    (s.overlay_visible, s.overlay_mode) = (true, mode);
                                }
                            }
                        });
                });
                if s.overlay_visible {
                    cards::stacked(ui, tr("Overlay opacity"), |ui, _| {
                        theme::column_slider(
                            ui,
                            &mut s.overlay_opacity,
                            nightjar_policy::overlay::OPACITY,
                            5.0,
                            theme::percent,
                            |rail| rail.step_by(5.0),
                            |field| field.suffix("%"),
                        );
                    });
                    cards::choice(ui, tr("Overlay size"), |ui, width| {
                        let list = Combo::from_id_salt("stream-overlay-size").width(width);
                        ui::overlay_size_list(ui, list, &mut s.overlay_size, self.stats_on);
                    });
                    cards::choice(ui, tr("Overlay position"), |ui, width| {
                        Combo::from_id_salt("stream-overlay-corner")
                            .width(width)
                            .selected_text(tr(s.overlay_corner.label()))
                            .show_ui(ui, |ui| {
                                for corner in config::OverlayCorner::ALL {
                                    ui.selectable_value(
                                        &mut s.overlay_corner,
                                        corner,
                                        tr(corner.label()),
                                    );
                                }
                            });
                    });
                }
                let current = s.video_scaling();
                let (mut scaling, top) = current;
                cards::choice(ui, tr("Video scaling"), |ui, width| {
                    Combo::from_id_salt("stream-scaling")
                        .width(width)
                        .selected_text(tr(scaling.label()))
                        .show_ui(ui, |ui| {
                            use config::VideoScaling;
                            for mode in [
                                VideoScaling::Fit,
                                VideoScaling::Fill,
                                VideoScaling::Stretch,
                                VideoScaling::Native,
                            ] {
                                ui.selectable_value(&mut scaling, mode, tr(mode.label()));
                            }
                        });
                });
                if scaling != current.0 {
                    s.set_video_scaling(scaling, top);
                }
                frame_generation_here(ui, s, self.frame_generation.on());
            }
            "color_lut" => {
                if let Some((label, enabled)) = s.color_lut_toggle_available() {
                    let mut on = enabled;
                    let label = label.to_owned();
                    if menu_style::switch(ui, Icon::Screen, tr("3D LUT color calibration"), &mut on)
                        .changed()
                    {
                        s.set_color_lut_session_enabled(on);
                    }
                    if !label.is_empty() {
                        menu_style::note(ui, &label);
                    }
                }
            }
            // The PC's night mode and headphone surround, as it answered when the Control Center opened.
            "night_mode" => {
                let spatial = s.spatial_sound_text();
                if !spatial.is_empty() {
                    menu_style::note(ui, tr(spatial));
                }
                for switch in s.host_audio.switches() {
                    // Placed twice, sound loses its direction.
                    if s.device_places_sound() && stream::menu_extras::places_sound(switch.id) {
                        continue;
                    }
                    let mut on = switch.on;
                    let label = stream::menu_extras::audio_label(switch.id);
                    if ui
                        .add_enabled_ui(switch.enabled, |ui| {
                            menu_style::switch(ui, Icon::Speaker, label, &mut on)
                        })
                        .inner
                        .changed()
                    {
                        s.set_host_audio(switch.id, on);
                    }
                    if let Some(note) = &switch.note {
                        menu_style::note(ui, note);
                    }
                }
                if let Some(problem) = s.host_audio.problem() {
                    menu_style::note(ui, problem);
                }
            }
            "controller_audio" => {
                menu_style::fold(
                    ui,
                    "controller-audio",
                    tr("DualSense USB audio and waveform haptics"),
                    |ui| {
                        *audio_fold_drawn = true;
                        let (outputs, inputs) = controller_audio.devices();
                        let mut selections = Vec::new();
                        let mut input_selections = Vec::new();
                        for pad in &mut pads.pads {
                            if !pad.supports_audio() {
                                continue;
                            }
                            let current = pad.audio.as_ref().map(|a| a.device);
                            let mut selected = current;
                            let label = current
                                .and_then(|id| outputs.iter().find(|(device, _)| *device == id))
                                .map_or(tr("Off"), |(_, name)| name.as_str());
                            Combo::from_id_salt(("controller-audio", pad.index))
                                .selected_text(trf(
                                    "Controller {}: {}",
                                    &[&(pad.index + 1), &label],
                                ))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut selected, None, tr("Off"));
                                    for (id, name) in outputs {
                                        ui.selectable_value(&mut selected, Some(*id), name);
                                    }
                                });
                            if selected != current {
                                selections.push((pad.index, selected));
                            }
                            if let Some(audio) = &mut pad.audio {
                                let mut input = audio.input;
                                let label = input
                                    .and_then(|id| inputs.iter().find(|(device, _)| *device == id))
                                    .map_or(tr("Off"), |(_, name)| name.as_str());
                                ui.add_enabled_ui(s.microphone_available(), |ui| {
                                    Combo::from_id_salt(("controller-microphone", pad.index))
                                        .selected_text(trf("Microphone: {}", &[&label]))
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut input, None, tr("Off"));
                                            for (id, name) in inputs {
                                                ui.selectable_value(&mut input, Some(*id), name);
                                            }
                                        });
                                });
                                if input != audio.input {
                                    input_selections.push((pad.index, input));
                                }
                                Combo::from_id_salt(("controller-headphones", pad.index))
                                    .selected_text(match audio.headphone_override {
                                        None => tr("Automatic headset detection"),
                                        Some(true) => tr("Headset"),
                                        Some(false) => tr("Controller speaker"),
                                    })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut audio.headphone_override,
                                            None,
                                            tr("Automatic headset detection"),
                                        );
                                        ui.selectable_value(
                                            &mut audio.headphone_override,
                                            Some(true),
                                            tr("Headset"),
                                        );
                                        ui.selectable_value(
                                            &mut audio.headphone_override,
                                            Some(false),
                                            tr("Controller speaker"),
                                        );
                                    });
                                if audio.headphone_override.is_none()
                                    && audio.detected_headphones.is_none()
                                {
                                    menu_style::note(
                                        ui,
                                        tr(
                                            "Headset detection unavailable. Select Headset when using the controller jack.",
                                        ),
                                    );
                                }
                            }
                        }
                        for (index, device) in selections {
                            match pads.set_audio(index, device) {
                                Ok(()) => s.session.input(|q| pads.announce_new(q)),
                                Err(error) => {
                                    s.show_toast(trf("Controller audio unavailable: {}", &[&error]))
                                }
                            }
                        }
                        for (index, device) in input_selections {
                            if let Err(error) = pads.set_audio_input(index, device) {
                                s.show_toast(error);
                            }
                        }
                    },
                );
            }
            "usb_devices" => {
                if let Some(panel) = s.usb.as_mut() {
                    // Devices usbipd-win still lends since Nightjar closed show without opening the fold.
                    let (left, giving_back) = panel.usbipd_left();
                    if nightjar_desktop_ui::stream_overlay_widgets::usb_leftover_notice(
                        ui,
                        left,
                        giving_back,
                    ) {
                        panel.give_back_usbipd();
                    }
                    menu_style::fold(ui, "usb", tr("USB devices"), |ui| {
                        show_usb_section(ui, panel)
                    });
                } else if let Some(why) = s.usb_refused {
                    // Why there are no devices shows without opening anything.
                    nightjar_desktop_ui::stream_overlay_widgets::usb_show_refusal(ui, why);
                }
            }
            // Settings cannot open over split screen's other side, which plays on.
            "controller_settings" if self.split_card.is_some() => {}
            // The controller editor is Settings' Controller section, which the launcher shows: the first choice
            // says that the stream ends and the game keeps running, the second leaves for it.
            "controller_settings" => {
                if s.settings_asked {
                    menu_style::note(
                        ui,
                        tr(
                            "Opening controller settings leaves the stream; the game keeps running on the PC.",
                        ),
                    );
                    if menu_style::action(
                        ui,
                        Icon::Controller,
                        tr("Leave and open controller settings"),
                        None,
                    )
                    .clicked()
                    {
                        s.settings_after = Some(strings::en("Controller"));
                        s.exit = Some(Exit::User);
                    }
                } else if menu_style::lead(
                    ui,
                    stream_menu::card_id("controller_settings"),
                    tr("Controller settings"),
                    None,
                    None,
                )
                .clicked()
                {
                    s.settings_asked = true;
                }
            }
            // The page is theirs alone: who waits to join and the guests show without a fold to open.
            "guests" => show_guests_section(ui, s),
            "split_screen" => {
                let action = match (self.split_card, self.split_add.as_deref_mut()) {
                    (Some(view), _) => ui::split_screen::show_section(ui, view),
                    (None, Some(add)) => ui::split_screen::show_add_section(ui, add),
                    (None, None) => None,
                };
                if let Some(action) = action {
                    *self.split_action = Some(action);
                }
            }
            // Copies need a clipboard and exports a place the player can open the file from: an
            // Apple TV has neither (the file would sit in the app's own container), so it keeps
            // only the diagnostics to read on screen.
            "export_statistics" => {
                use nightjar_desktop_ui::device::{HAS_CLIPBOARD, HAS_FILES};
                let renderer_name = self.renderer_name;
                menu_style::fold(
                    ui,
                    "stream-diagnostics",
                    tr("Stream & device diagnostics"),
                    |ui| {
                        let diag = s.diagnostics_text(VERSION, renderer_name);
                        let mut view = diag.as_str();
                        egui::ScrollArea::vertical()
                            .id_salt("stream-diagnostics-scroll")
                            .max_height(210.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut view)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(f32::INFINITY)
                                        .interactive(true)
                                        .lock_focus(false),
                                );
                            });
                        ui.add_space(theme::space::XS);
                        if HAS_CLIPBOARD && menu_style::button(ui, tr("Copy diagnostics")).clicked()
                        {
                            s.copy_report(&s.diagnostics_text(VERSION, renderer_name));
                        }
                    },
                );
                if HAS_CLIPBOARD
                    && menu_style::action(ui, Icon::ClipboardDown, tr("Copy stats"), None).clicked()
                {
                    let report = s.overlay_copy_text();
                    if !report.is_empty() {
                        s.copy_report(&report);
                    }
                }
                if HAS_FILES
                    && menu_style::action(
                        ui,
                        Icon::Download,
                        tr("Export statistics (last hour)"),
                        None,
                    )
                    .clicked()
                {
                    s.export_statistics = true;
                }
                if HAS_FILES
                    && menu_style::action(ui, Icon::File, tr("Report a problem"), None).clicked()
                {
                    s.export_problem_report = true;
                }
            }
            "help" => {
                if menu_style::lead(
                    ui,
                    stream_menu::card_id("help"),
                    tr("Help"),
                    None,
                    Some(shortcuts::Action::StreamShortcuts),
                )
                .clicked()
                {
                    s.shortcut_sheet = Some(stream::Sheet::FromMenu);
                    ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
                }
            }
            other => eprintln!("nightjar: the Control Center has no row for {other}"),
        }
    }
}

/// The Stream Doctor card inside its fold: the stream's look for this frame, which reads the PC's
/// doctor while the fold is open (and only then), and what the player picked on it.
fn doctor(ui: &mut egui::Ui, s: &mut Streaming, window: *mut SDL_Window) {
    // Not `Action`: `every_bound_key_has_a_handler` looks for shortcut actions by that name.
    use nightjar_desktop_ui::ui::doctor_card::{self, Action as Asked};
    use stream::doctor_v2::Pick;
    let (mut width, mut height) = (0, 0);
    // SAFETY: the stream's own window, alive while its Control Center draws.
    unsafe { SDL_GetWindowSizeInPixels(window, &mut width, &mut height) };
    let look = s.doctor_look((width.max(0) as u32, height.max(0) as u32));
    let view = doctor_card::View {
        diagnosis: &look.diagnosis,
        host: look.host.as_ref(),
        owner: look.owner,
        upscaler: look.upscaler,
        busy: look.busy,
        undo_bitrate: look.undo_bitrate,
        undo_wifi_keepawake: look.undo_wifi_keepawake,
        undo_resolution: look.undo_resolution,
        replaced: look.replaced,
        technical: &look.technical,
        extra_advice: &look.extra_advice,
        colour: &look.colour,
    };
    match doctor_card::show(ui, &view) {
        Some(Asked::Apply(remedy)) => s.doctor_pick(Pick::Apply(remedy)),
        Some(Asked::UndoBitrate) => s.doctor_pick(Pick::UndoBitrate),
        Some(Asked::UndoWifiKeepAwake) => s.doctor_pick(Pick::UndoWifiKeepAwake),
        Some(Asked::UndoResolution) => s.doctor_pick(Pick::UndoResolution),
        Some(Asked::Colour(press)) => s.doctor_pick(Pick::Colour(press)),
        Some(Asked::Copy) => s.copy_report(&doctor_card::report(&view)),
        None => {}
    }
}

fn show_guests_section(ui: &mut egui::Ui, s: &mut Streaming) {
    use nightjar_desktop_ui::stream_overlay_widgets::{
        GuestUiAction, GuestsInviteView, show_guests,
    };
    let Some(read) = s.guests.read().cloned() else {
        menu_style::note(ui, tr("Waiting for the PC…"));
        return;
    };
    let invite_view = match s.guests.invite() {
        stream::guests::Invite::None => GuestsInviteView::None,
        stream::guests::Invite::Making => GuestsInviteView::Making,
        stream::guests::Invite::Made(made) => GuestsInviteView::Made(made),
    };
    for action in show_guests(ui, &read, s.guests.may_invite(), invite_view) {
        match action {
            GuestUiAction::Guest(action) => s.guest_action(action),
            GuestUiAction::CreateInvite => s.create_invite(),
            GuestUiAction::ResetInvite => s.reset_invite(),
            GuestUiAction::Toast(msg) => s.show_toast(tr(msg)),
        }
    }
}

fn show_usb_section(ui: &mut egui::Ui, panel: &mut usb::Panel) {
    use nightjar_desktop_ui::stream_overlay_widgets::{
        UsbDeviceView, UsbFailedAttachment, UsbPanelView, UsbUiAction, usb_show,
    };
    if let Some(failed) = panel.take_opening_failed() {
        panel.error = Some(failed);
    }
    let local = panel.local().to_vec();
    let attachments = panel.attachments();
    let devices = local
        .iter()
        .map(|d| UsbDeviceView {
            busid: d.busid.clone(),
            vid: d.vid,
            pid: d.pid,
            name: d.name.clone(),
            blocked_message: usb::blocked_message(d),
            usbipd: d.usbipd.available(),
            can_auto: d.can_auto(panel.is_auto(d)),
            auto_on: panel.is_auto(d),
            ignored: panel.is_ignored(d),
            opening: panel.is_opening(d),
            active: panel
                .active(d)
                .map(|a| (a.request_id, usb::phase_label(&a.phase))),
        })
        .collect();
    let mut shown = std::collections::HashSet::new();
    let mut failed_attachments = Vec::new();
    for attachment in attachments.iter().rev() {
        if attachment.is_active()
            || !usb::phase_failed(&attachment.phase)
            || !shown.insert(attachment.busid.clone())
            || panel.active_busid(&attachment.busid)
        {
            continue;
        }
        failed_attachments.push(UsbFailedAttachment {
            busid: attachment.busid.clone(),
            name: attachment.name.clone(),
            phase_label: usb::phase_label(&attachment.phase),
        });
    }
    let (helper_installed, helper_removing) = panel.helper_installed();
    let view = UsbPanelView {
        devices,
        failed_attachments,
        error: panel.error.clone(),
        // Above the fold, where it shows without opening it.
        usbipd_left: 0,
        usbipd_giving_back: false,
        helper_installed,
        helper_removing,
    };
    for action in usb_show(ui, &view) {
        match action {
            UsbUiAction::Refresh => {
                panel.error = None;
                panel.refresh();
            }
            UsbUiAction::Attach(busid) => panel.attach_busid(&busid),
            UsbUiAction::AttachUsbipd(busid) => panel.attach_usbipd_busid(&busid),
            UsbUiAction::Detach(id) => panel.detach(id),
            UsbUiAction::SetAuto(busid, on) => panel.set_auto_busid(&busid, on),
            UsbUiAction::SetIgnored(busid, on) => panel.set_ignored_busid(&busid, on),
            UsbUiAction::GiveBackUsbipd => panel.give_back_usbipd(),
            UsbUiAction::RemoveHelper => panel.remove_helper(),
        }
    }
}

fn screenshot_tile() -> AppTile<'static> {
    AppTile {
        id: SCREENSHOT,
        icon: Icon::Image,
        label: tr(strings::en("Screenshot")),
        state: None,
        on: None,
        enabled: true,
    }
}

fn mute_tile(muted: bool) -> AppTile<'static> {
    AppTile {
        id: MUTE_AUDIO,
        icon: Icon::Speaker,
        label: tr(strings::en("Mute audio")),
        state: Some(if muted {
            tr(strings::en("Muted"))
        } else {
            tr("Off")
        }),
        on: Some(muted),
        enabled: true,
    }
}

/// The PC's privacy curtain: off, blank or poster in turn. It takes a press once the PC said how it
/// stands, or to ask again when it did not answer.
fn curtain_tile(
    status: Option<&nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainStatus>,
    loading: bool,
    toggling: bool,
    failed: bool,
) -> AppTile<'static> {
    use nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode;
    let retry = status.is_none() && failed;
    let state = if toggling {
        tr(strings::en("Updating…"))
    } else if let Some(status) = status {
        overlay::privacy_curtain_mode_label(status.mode)
    } else if retry && !loading {
        tr("Retry")
    } else {
        tr("Checking…")
    };
    AppTile {
        id: PRIVACY_CURTAIN,
        icon: Icon::Screen,
        label: tr(strings::en("Privacy curtain")),
        state: Some(state),
        on: status.map(|status| {
            status.active
                || matches!(
                    status.mode,
                    PrivacyCurtainMode::Blank | PrivacyCurtainMode::Poster
                )
        }),
        enabled: !toggling
            && if retry {
                !loading
            } else {
                status.is_some_and(|status| status.can_toggle)
            },
    }
}

/// What the curtain's tile has no room for.
fn curtain_notes(ui: &mut egui::Ui, dismissed: bool, error: Option<&str>) {
    if dismissed {
        menu_style::note(ui, tr(strings::en("Dismissed on the PC.")));
    }
    if let Some(error) = error {
        menu_style::problem(ui, error);
    }
}

/// The stream's volume on this device. True when it changed.
fn draw_stream_volume(ui: &mut egui::Ui, volume: &mut f32, muted: bool) -> bool {
    let mut pct = (*volume * 100.0).round().clamp(0.0, 100.0) as u32;
    let before = pct;
    cards::wide(
        ui,
        Icon::Speaker,
        tr(strings::en("Stream volume")),
        muted.then(|| tr(strings::en("Muted"))),
        |ui| {
            theme::column_slider(
                ui,
                &mut pct,
                0..=100,
                5.0,
                theme::percent,
                |rail| rail.step_by(5.0),
                |field| field.suffix("%"),
            );
        },
    );
    *volume = if pct == before {
        *volume
    } else {
        pct as f32 / 100.0
    };
    pct != before
}

/// The PC's monitors, the streamed one on the selected fill. The caller ensures
/// `Feature::MonitorSwitch` and at least two eligible ones. Answers the one picked.
fn draw_monitors(
    ui: &mut egui::Ui,
    snapshot: &nightjar_core::http::native_api::monitor_switch::StreamDisplaysResponse,
    switching_to: Option<&str>,
    error: Option<&str>,
) -> Option<(String, String)> {
    let mut picked = None;
    menu_style::caption(ui, tr(strings::en("Active monitor")));
    ui.add_enabled_ui(switching_to.is_none(), |ui| {
        for display in &snapshot.displays {
            let label = overlay::format_display_label(display);
            let state = if switching_to == Some(display.name.as_str()) {
                Some(tr(strings::en("Switching…")))
            } else {
                display.current.then(|| tr(strings::en("Active")))
            };
            let id = egui::Id::unique(("control-center-monitor-pill", &display.name));
            if cards::option(ui, id, &label, state, display.current).clicked() && !display.current {
                picked = Some((display.name.clone(), label));
            }
        }
    });
    if let Some(error) = error {
        menu_style::problem(ui, error);
    }
    picked
}

/// The PC did not say which monitors it has: a tile asks again. True when it was pressed.
fn draw_monitors_error(ui: &mut egui::Ui, loading: bool, error: &str) -> bool {
    let card = cards::Card {
        icon: Some(Icon::Screen),
        label: tr(strings::en("Active monitor")),
        state: Some(if loading {
            tr("Checking…")
        } else {
            tr("Retry")
        }),
        on: None,
        cap: None,
    };
    let clicked = ui
        .add_enabled_ui(!loading, |ui| {
            let id = egui::Id::unique("control-center-monitor-switch-retry");
            let width = ui.available_width();
            cards::card(ui, id, width, &card)
        })
        .inner
        .clicked();
    menu_style::problem(ui, error);
    clicked
}

#[cfg(test)]
mod control_center_80_shots {
    use super::*;
    use nightjar_core::http::native_api::monitor_switch::{
        StreamDisplayInfo, StreamDisplaysResponse,
    };
    use nightjar_core::http::native_api::privacy_curtain::{
        PrivacyCurtainMode, PrivacyCurtainStatus,
    };
    use nightjar_policy::control_center::{Gates, Surface};
    use nightjar_policy::stream_menu::Offer;

    /// Visual review screenshots of Desktop Control Center 8.0 features:
    /// `NIGHTJAR_SHOTS=/tmp/desktop-features-review cargo test -p nightjar-desktop control_center_80_features_screenshots -- --ignored`.
    #[test]
    #[ignore = "writes screenshots to NIGHTJAR_SHOTS"]
    fn control_center_80_features_screenshots() {
        let dir =
            std::path::PathBuf::from(std::env::var("NIGHTJAR_SHOTS").expect("NIGHTJAR_SHOTS"));
        std::fs::create_dir_all(&dir).expect("create screenshot dir");

        let offers = vec![
            Offer::action("pc_keyboard"),
            Offer::switch("controller_mouse", false),
            Offer::switch("overlay", true),
            Offer::action("shortcuts"),
            Offer::action("save_clip"),
            Offer::switch("record", false),
            Offer::action("bitrate"),
            Offer::action("picture"),
            Offer::action("monitor_switch"),
            Offer::switch("microphone", true),
            Offer::action("stream_volume"),
            Offer::action("native_page"),
            Offer::action("privacy_curtain"),
            Offer::action("reconnect"),
            Offer::action("disconnect"),
            Offer::action("quit_game"),
        ];
        let dock = nightjar_policy::control_center::dock(
            &offers,
            Some(2),
            &Default::default(),
            &Gates {
                stream_dvr: true,
                ..Gates::default()
            },
        )
        .unwrap();
        let displays = StreamDisplaysResponse {
            eligible: true,
            current_display: Some(r"\\.\DISPLAY1".into()),
            prepared_display: Some(r"\\.\DISPLAY1".into()),
            displays: vec![
                StreamDisplayInfo {
                    index: 1,
                    name: r"\\.\DISPLAY1".into(),
                    friendly_name: "LG UltraGear OLED".into(),
                    width: 2560,
                    height: 1440,
                    x: 0,
                    y: 0,
                    primary: true,
                    current: true,
                },
                StreamDisplayInfo {
                    index: 2,
                    name: r"\\.\DISPLAY2".into(),
                    friendly_name: "Dell 4K Studio".into(),
                    width: 3840,
                    height: 2160,
                    x: 2560,
                    y: 0,
                    primary: false,
                    current: false,
                },
            ],
        };
        let curtain = PrivacyCurtainStatus {
            mode: PrivacyCurtainMode::Blank,
            active: true,
            emergency_dismissed: false,
            can_toggle: true,
            monitors_covered: 2,
        };
        let shortcuts = shortcuts::Shortcuts::default();

        let tabs = [
            (Module::Quick, "control-center-quick-screenshot.png"),
            (Module::Picture, "control-center-picture-monitors.png"),
            (Module::Audio, "control-center-audio-volume.png"),
            (Module::Pc, "control-center-pc-privacy.png"),
        ];

        for (tab, file) in tabs {
            theme::own_look(theme::Look::Night);
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            theme::set_over_video(&ctx, true);
            let mut state = center::State::default();
            state.tab = tab;
            let frame = center::Frame {
                title: "Cyber Drift 2099",
                line: "120 FPS · 4.2 ms · HEVC 10-bit HDR",
                telemetry_dot: Some([0x22, 0xC5, 0x5E]),
                surface: Surface::Baked,
                input: input_source::InputSource::Pad(glyphs::Style::Xbox),
                sub_page: false,
                side: None,
                sides: None,
            };
            let mut volume = 0.75_f32;
            let size = egui::vec2(1280.0, 800.0);
            let mut textures = egui::TexturesDelta::default();
            let mut shapes = Vec::new();
            for _ in 0..4 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                let output = ctx.run_ui(raw, |ui| {
                    let rect = ui.ctx().content_rect();
                    ui.painter()
                        .rect_filled(rect, 0, egui::Color32::from_rgb(0x16, 0x1D, 0x2B));
                    let _ = center::show(
                        ui.ctx(),
                        &mut state,
                        &dock,
                        &frame,
                        |ui, active_tab| {
                            let tiles = match active_tab {
                                Module::Quick => vec![screenshot_tile()],
                                Module::Audio => vec![mute_tile(false)],
                                Module::Pc => {
                                    vec![curtain_tile(Some(&curtain), false, false, false)]
                                }
                                _ => Vec::new(),
                            };
                            let _ = stream_menu::tab_cards_for_platform(
                                ui,
                                &dock,
                                active_tab,
                                &shortcuts,
                                None,
                                false,
                                nightjar_policy::http::HostPlatform::Windows,
                                &tiles,
                            );
                            match active_tab {
                                Module::Picture => {
                                    let _ = draw_monitors(ui, &displays, None, None);
                                }
                                Module::Audio => {
                                    let _ = draw_stream_volume(ui, &mut volume, false);
                                }
                                _ => {}
                            }
                        },
                        |ui| {
                            let _ =
                                stream_menu::dock_footer_with_policy(ui, &dock, Some("B"), false);
                        },
                    );
                });
                textures.append(output.textures_delta);
                shapes = output.shapes;
            }
            let primitives = ctx.tessellate(shapes, 1.0);
            let mut canvas = nightjar_desktop_ui::shot::Canvas::new(1280, 800);
            canvas.update_textures(&textures);
            textures.clear();
            canvas.paint(&primitives, 1.0);
            canvas.save(&dir.join(file));
        }
        theme::own_palette();
    }
}
