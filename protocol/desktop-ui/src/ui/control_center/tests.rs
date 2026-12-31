//! Tests of the Control Center: the row and its question, the tuning line, More and the modules' pages, how
//! they look over a bright and a dark game, and screenshots. [`Demo`] hosts it as the app does.

use super::*;
use crate::menu_style;
use crate::session_page::HostExit;
use crate::shortcuts::Shortcuts;
use crate::stream_menu::{self, Available, Chosen, Page};
use crate::theme::{self, Look};
use crate::ui::control_center_cards as cards;
use crate::ui::safe_area;
use nightjar_policy::control_center::{Gates, Placement};
use nightjar_policy::launch::Leaving;
use nightjar_policy::overlay::Health;
use nightjar_policy::viewport_scale::FormFactor;

mod dropdown;
mod layout;
mod line;
mod look;
mod pages;
mod row;
mod shots;

/// A stream that offers everything the desktop can offer.
fn everything() -> Available {
    Available {
        keyboard: false,
        mouse: Some(false),
        overlay: true,
        shortcuts: true,
        microphone: Some(true),
        quality: true,
        clipboard: true,
        image_clipboard: true,
        commands: true,
        session: true,
        host_audio: true,
        controller_audio: true,
        usb: true,
        controller_settings: true,
        guests: true,
        split_screen: false,
        suspend: Some(false),
        dvr: None,
        party_audio: false,
        exits: vec![HostExit::End, HostExit::QuitApp],
        ..Default::default()
    }
}

/// The picture's settings as the tuning line shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Picture {
    kbps: u32,
    auto: bool,
    scaling: usize,
    frames: usize,
}

/// The Control Center as the app hosts it, with stand-ins for what the app draws and does.
struct Demo {
    favorites: String,
    editing_favorites: bool,
    /// Seconds the next frame comes later than usual.
    later: f64,
    state: State,
    available: Available,
    saved: Shortcuts,
    surface: Surface,
    input: InputSource,
    size: egui::Vec2,
    ppp: f32,
    form: FormFactor,
    /// What the device keeps at its edges.
    safe: safe_area::SafeAreaInsets,
    fold: Option<safe_area::Duo>,
    /// A sub-page's title, when one is up.
    sub_page: Option<&'static str>,
    /// A question before something that ends the stream or the game.
    asked: Option<Page>,
    notice: Option<&'static str>,
    host_update: Option<&'static str>,
    vitals: Vitals,
    muted: bool,
    kbps: u32,
    scaling: usize,
    frames: usize,
    /// How the picture stood when the tuning line came up.
    before: Option<Picture>,
    desktop_demo: bool,
    leaving: Leaving,
    night_mode: bool,
    headphone_surround: bool,
    adaptive_bitrate: bool,
    keep_bitrate: bool,
    /// The app's row right under the bitrate, when it has one.
    bitrate_row: Option<&'static str>,
    picture_modes: bool,
    audio_surround_row: bool,
    usb_panel: Option<crate::stream_overlay_widgets::UsbPanelView>,
    controller_settings_note: bool,
    guests: nightjar_policy::http::SessionGuests,
    lang: Option<crate::strings::Lang>,
    chosen: Option<Chosen>,
    /// More's grid has the tile that leaves for the settings.
    settings_tile: bool,
    shown: Shown,
    /// The tiles that were pressed, and what the last question was answered with.
    pressed: Vec<&'static str>,
    answer: Option<Answer>,
    /// Back or Return to stream was pressed on the row.
    resumed: bool,
    /// Split screen: the side shown, and the switch.
    sides: Option<(Side, SideSwitch<'static>)>,
    /// Drawn under the Control Center: the video.
    video: Option<(egui::TextureId, Color32)>,
    /// Every frame's texture changes, for the canvas.
    textures: egui::TexturesDelta,
}

impl Drop for Demo {
    fn drop(&mut self) {
        self.textures.clear();
    }
}

impl Demo {
    fn new() -> Self {
        let mut saved = Shortcuts::default();
        for (name, keys) in [
            ("Task view", &["WIN", "TAB"][..]),
            ("Snip", &["WIN", "SHIFT", "S"][..]),
        ] {
            saved
                .save(
                    None,
                    name,
                    &keys.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
                    "desktop",
                )
                .unwrap();
        }
        Self {
            favorites: String::new(),
            editing_favorites: false,
            later: 0.0,
            state: State::default(),
            available: everything(),
            saved,
            surface: Surface::Baked,
            input: InputSource::Keyboard,
            size: vec2(1280.0, 800.0),
            ppp: 1.0,
            form: FormFactor::Desktop,
            safe: safe_area::SafeAreaInsets::ZERO,
            fold: None,
            sub_page: None,
            asked: None,
            notice: None,
            host_update: None,
            vitals: Vitals {
                health: Health::Good,
                battery: None,
                can_ease: false,
            },
            muted: false,
            kbps: 40_000,
            scaling: 0,
            frames: 0,
            before: None,
            desktop_demo: false,
            leaving: Leaving::Game,
            night_mode: true,
            headphone_surround: false,
            adaptive_bitrate: false,
            keep_bitrate: true,
            bitrate_row: None,
            picture_modes: false,
            audio_surround_row: false,
            usb_panel: None,
            controller_settings_note: false,
            guests: Default::default(),
            lang: None,
            chosen: None,
            settings_tile: false,
            shown: Shown::default(),
            pressed: Vec::new(),
            answer: None,
            resumed: false,
            sides: None,
            video: None,
            textures: Default::default(),
        }
    }

    /// A TV's picture of 1080 lines at the size its menus have.
    fn tv() -> Self {
        let mut demo = Self::new();
        (demo.size, demo.form) = (vec2(960.0, 540.0), FormFactor::Tv);
        demo.input = InputSource::Remote;
        demo
    }

    /// With every tile the row can have.
    fn full(mut self, lang: crate::strings::Lang) -> Self {
        self.lang = Some(lang);
        self.available.pc_keyboard = true;
        self.available.dvr = Some(false);
        self.desktop_demo = true;
        self.picture_modes = true;
        self.kbps = 110_000;
        self
    }

    /// The page of `module`, as a shortcut opens it.
    fn on(&mut self, ctx: &Context, module: Module) {
        self.state.select(ctx, module);
    }

    fn dock(&self) -> Dock {
        let gates = Gates {
            stream_dvr: self.available.dvr.is_some(),
            party_audio: self.available.party_audio,
            quick_suspend: self.available.suspend.is_some(),
            ..Gates::default()
        };
        let mut buttons = nightjar_policy::stream_menu::Buttons::default();
        for hotkey in [
            nightjar_policy::stream_menu::Hotkey::Lb,
            nightjar_policy::stream_menu::Hotkey::Rb,
        ] {
            buttons.insert(hotkey, nightjar_policy::stream_menu::NO_TILE.into());
        }
        stream_menu::dock(&self.available, self.saved.data.len(), &buttons, &gates)
    }

    fn frame(
        &mut self,
        ctx: &Context,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        if let Some(lang) = self.lang {
            theme::fonts_for(ctx, lang);
            return crate::strings::with_lang(lang, || self.frame_inner(ctx, events));
        }
        self.frame_inner(ctx, events)
    }

    fn frame_inner(
        &mut self,
        ctx: &Context,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events,
            time: (self.later > 0.0)
                .then(|| ctx.input(|i| i.time) + std::mem::take(&mut self.later)),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.ppp);
        safe_area::set_tv(ctx, self.form == FormFactor::Tv);
        safe_area::set_mobile_context(
            ctx,
            safe_area::MobileContext {
                form: self.form,
                safe: self.safe,
                duo: self.fold,
                ..Default::default()
            },
        );
        let mut state = std::mem::take(&mut self.state);
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            if let Some((texture, tint)) = self.video {
                let screen = ctx.content_rect();
                egui::Image::from_texture((texture, screen.size()))
                    .uv(Rect::from_min_max(pos2(0.0, 0.3), pos2(1.0, 0.75)))
                    .tint(tint)
                    .paint_at(ui, screen);
            }
            self.shown = self.draw(&ctx, &mut state);
            self.drive(&ctx, &mut state);
        });
        self.state = state;
        self.textures
            .append(std::mem::take(&mut output.textures_delta));
        output.shapes
    }

    fn draw(&mut self, ctx: &Context, state: &mut State) -> Shown {
        let dock = self.dock();
        let back = match self.input {
            InputSource::Pad(_) => Some("B"),
            InputSource::Keyboard => Some("Esc"),
            InputSource::None | InputSource::Remote => None,
        };
        let game = if self.desktop_demo {
            "Desktop · DEMO"
        } else {
            "Open World"
        };
        let title = match (self.sub_page, state.view()) {
            (Some(title), _) => title,
            (None, View::More) => tr("More"),
            (None, View::Module) => tab_label(state.tab),
            (None, View::Row | View::Tune) => game,
        };
        let frame = Frame {
            title,
            line: if self.sub_page.is_some() {
                "Open World · Living Room PC"
            } else {
                "120 fps · 4 ms · HEVC 10-bit · 2560 × 1440"
            },
            telemetry_dot: self.sub_page.is_none().then_some(match self.vitals.health {
                Health::Poor => [0xFF, 0x6B, 0x6B],
                Health::Fair => [0xF2, 0xC1, 0x4E],
                Health::Good | Health::Unknown => [0x45, 0xE0, 0xA0],
            }),
            surface: self.surface,
            input: self.input,
            sub_page: self.sub_page.is_some(),
            side: self.sides.map(|(current, _)| half(self.size, current)),
            sides: self.sides.map(|(_, switch)| switch),
        };
        if let Some(page) = &self.asked {
            let question = page.question(self.leaving).expect("a page that asks");
            let (shown, answer) = question_of(ctx, state, &frame, &question, back);
            self.answer = answer;
            return shown;
        }
        match state.view() {
            _ if self.sub_page.is_some() => page(ctx, state, &dock, &frame, back, |ui, _| {
                crate::gui::follow_focus_under(ui, "control-center-demo", 0.0);
                let focus_first = ctx.memory(|m| m.focused().is_none());
                if self.sub_page == Some(HELP) {
                    let quit = crate::config::GamepadQuitCombo::default();
                    let style = glyphs::Style::Xbox;
                    menu_style::sheet(ui, style, quit, Default::default(), true, true, true);
                } else {
                    stream_menu::shortcuts_page(ui, &self.saved, focus_first);
                }
            }),
            View::Row => {
                let state_of = |muted| if muted { tr("Muted") } else { "75%" };
                let now = stream_menu::Now {
                    sound: Some((self.muted, state_of(self.muted).to_owned())),
                    screenshot: true,
                    picture: Some(self.editor().standing(self.kbps)),
                };
                let tiles = Row {
                    notice: self.notice,
                    vitals: self.vitals,
                    ..stream_menu::row(ctx, &dock, &now, self.leaving, back, &self.favorites)
                };
                row(ctx, state, &frame, &tiles)
            }
            View::Tune => {
                let before = *self.before.get_or_insert(self.picture());
                let tuning = Tuning {
                    settings: &[
                        ("bitrate", tr("Bitrate")),
                        ("scaling", tr("Video scaling")),
                        ("frames", tr("Frame generation")),
                    ],
                    can_undo: before != self.picture(),
                    undo: matches!(self.input, InputSource::Pad(_)).then_some("X"),
                    back,
                    notice: self.notice,
                    vitals: self.vitals,
                };
                line(ctx, state, &frame, &tuning, |ui, id, focus_first| {
                    self.setting(ui, id, focus_first);
                })
            }
            View::More => page(ctx, state, &dock, &frame, back, |ui, _| {
                let opened = grid(ui, &dock, self.settings_tile, |module| match module {
                    Module::Picture => Some(self.editor().standing(self.kbps).into()),
                    Module::Audio => Some("75%".into()),
                    _ => None,
                });
                match opened {
                    Some(Opened::Module(module)) => self.chosen = Some(Chosen::Tile(module.key())),
                    Some(Opened::Settings) => self.pressed.push(SETTINGS),
                    None => {}
                }
            }),
            View::Module => page(ctx, state, &dock, &frame, back, |ui, tab| {
                if self.editing_favorites {
                    let id = ui.make_persistent_id("edit-control-center");
                    let mut disclosure =
                        egui::collapsing_header::CollapsingState::load_with_default_open(
                            ui.ctx(),
                            id,
                            true,
                        );
                    disclosure.set_open(true);
                    disclosure.store(ui.ctx());
                    stream_menu::favorites::quick_editor(ui, &mut self.favorites);
                } else {
                    self.module(ui, &dock, tab);
                }
            }),
        }
    }

    /// What the app does with what was pressed.
    fn drive(&mut self, ctx: &Context, state: &mut State) {
        if let Some(answer) = self.answer.take_if(|_| self.asked.is_some()) {
            self.asked = None;
            self.answer = Some(answer);
            state.restore_focus(ctx);
            self.resumed |= answer == Answer::Resume;
            return;
        }
        if state.view() == View::More
            && let Some(Chosen::Tile(key)) = self.chosen.take()
            && let Some(module) = Module::ALL.into_iter().find(|module| module.key() == key)
        {
            state.select(ctx, module);
        }
        match self.shown.press {
            Some(Press::Resume) => self.resumed = true,
            Some(Press::Back) => self.back(ctx, state),
            Some(Press::Health) => state.select(ctx, Module::Picture),
            Some(Press::Notice) => state.select(ctx, Module::Quick),
            Some(Press::AutoBitrate) => self.adaptive_bitrate = true,
            Some(Press::Undo) => {
                let before = self.before.expect("the line was up");
                (self.kbps, self.adaptive_bitrate) = (before.kbps, before.auto);
                (self.scaling, self.frames) = (before.scaling, before.frames);
            }
            Some(Press::Item(id)) => {
                self.pressed.push(id);
                match id {
                    stream_menu::MORE => state.go(ctx, View::More),
                    stream_menu::PICTURE => {
                        self.before = None;
                        state.go(ctx, View::Tune);
                    }
                    stream_menu::MUTE_AUDIO => self.muted = !self.muted,
                    "disconnect" => self.ask(ctx, Page::ConfirmDisconnect),
                    "quit_game" => self.ask(ctx, Page::Confirm(HostExit::QuitApp)),
                    _ => {}
                }
            }
            None => {}
        }
    }

    fn ask(&mut self, ctx: &Context, page: Page) {
        surrender(ctx);
        self.asked = Some(page);
    }

    /// Back, as the app takes it from a key, a controller or the header.
    fn back(&mut self, ctx: &Context, state: &mut State) {
        if self.asked.take().is_some() || self.sub_page.take().is_some() {
            state.restore_focus(ctx);
        } else {
            self.resumed |= !state.back(ctx);
        }
    }

    fn picture(&self) -> Picture {
        Picture {
            kbps: self.kbps,
            auto: self.adaptive_bitrate,
            scaling: self.scaling,
            frames: self.frames,
        }
    }

    fn editor(&self) -> crate::stream_overlay_widgets::live_bitrate::Editor<'static> {
        use nightjar_policy::stream_menu::BitrateEditor;
        let keep = self.picture_modes.then_some(self.keep_bitrate);
        crate::stream_overlay_widgets::live_bitrate::Editor {
            modes: BitrateEditor::new(self.picture_modes, self.adaptive_bitrate, keep),
            max_kbps: nightjar_policy::bitrate::MAX_BITRATE_KBPS,
            limit_kbps: 0,
            waiting: false,
            busy: false,
            start: self.bitrate_row,
        }
    }

    fn setting(&mut self, ui: &mut Ui, id: &str, focus_first: bool) {
        use crate::stream_overlay_widgets::live_bitrate::Action;
        use nightjar_policy::stream_menu::LiveBitrate;
        let named = |name| Value {
            name,
            enabled: true,
        };
        match id {
            "bitrate" => {
                let editor = self.editor();
                if let Some(Action::Mode(mode)) = editor.on_line(ui, &mut self.kbps, focus_first) {
                    self.adaptive_bitrate = mode == LiveBitrate::Auto;
                    self.keep_bitrate = mode == LiveBitrate::Keep;
                }
            }
            "scaling" => {
                let names = [tr("Fit"), tr("Fill (crop)"), tr("Stretch"), tr("Native")].map(named);
                if let Some(at) = values(ui, &names, self.scaling, true, focus_first) {
                    self.scaling = at;
                }
            }
            _ => {
                let names = [tr("Off"), tr("This device"), tr("The PC")].map(named);
                if let Some(at) = values(ui, &names, self.frames, false, focus_first) {
                    self.frames = at;
                }
            }
        }
    }

    /// A module's page, with stand-ins for the rows the app draws.
    fn module(&mut self, ui: &mut Ui, dock: &Dock, tab: Module) {
        let ctx = ui.ctx().clone();
        // As the app's page does: it scrolls to the row that takes the focus.
        crate::gui::follow_focus_under(ui, "control-center-demo", 0.0);
        let focus_first = ctx.memory(|m| m.focused().is_none());
        let gap = cards::GAP - ui.spacing().item_spacing.y;
        if tab == Module::Quick {
            if let Some(notice) = self.notice {
                cards::notice_row(ui, notice);
                ui.add_space(gap);
            }
            if let Some(ver) = self.host_update {
                let title = crate::strings::trf("Update host to {}", &[&ver]);
                let id = egui::Id::unique("control-center-host-update");
                let detail = tr("Ends stream and restarts the PC’s streaming app");
                cards::update_banner(ui, id, &title, detail);
                ui.add_space(gap);
            }
        }
        let tile = |id: &'static str, icon: glyphs::Icon, label: &'static str, on: Option<bool>| {
            stream_menu::AppTile {
                id,
                icon,
                label,
                state: on.map(|on| if on { tr("On") } else { tr("Off") }),
                on,
                enabled: true,
            }
        };
        let own = match tab {
            _ if !self.desktop_demo => Vec::new(),
            Module::Quick => vec![tile(
                "screenshot",
                glyphs::Icon::Image,
                tr("Screenshot"),
                None,
            )],
            Module::Audio => vec![tile(
                "mute_audio",
                glyphs::Icon::Speaker,
                tr("Mute audio"),
                Some(false),
            )],
            Module::Pc => vec![tile(
                "privacy_curtain",
                glyphs::Icon::Screen,
                tr("Privacy curtain"),
                Some(true),
            )],
            _ => Vec::new(),
        };
        // As the app's page: rows that do something at once are tiles.
        let app: Vec<_> = dock
            .page(tab)
            .into_iter()
            .flat_map(|page| page.rows.iter())
            .filter_map(|id| stream_menu::row_tile(id))
            .chain(own)
            .collect();
        if tab == Module::Picture && self.available.quality {
            use crate::stream_overlay_widgets::live_bitrate::Action;
            use nightjar_policy::stream_menu::LiveBitrate;
            let editor = self.editor();
            if let Some(Action::Mode(mode)) = editor.show(ui, &mut self.kbps, focus_first) {
                self.adaptive_bitrate = mode == LiveBitrate::Auto;
                self.keep_bitrate = mode == LiveBitrate::Keep;
            }
            if self.desktop_demo {
                menu_style::fold(ui, "rate-change", tr("Frame rate"), |_| {});
                menu_style::fold(
                    ui,
                    "stream-health",
                    tr("Why did my stream stutter?"),
                    |_| {},
                );
                menu_style::fold(ui, "stream-size", tr("Stream size"), |_| {});
            }
        }
        self.chosen = stream_menu::tab_cards_for_platform(
            ui,
            dock,
            tab,
            &self.saved,
            None,
            focus_first && ctx.memory(|m| m.focused().is_none()),
            nightjar_policy::http::HostPlatform::Windows,
            &app,
        );
        if tab == Module::Picture {
            if self.desktop_demo {
                menu_style::caption(ui, tr("Active monitor"));
                for (n, name) in [
                    "LG UltraGear OLED · 2560 × 1440",
                    "Dell 4K Studio · 3840 × 2160",
                ]
                .into_iter()
                .enumerate()
                {
                    let state = (n == 0).then(|| tr("Active"));
                    cards::option(ui, Id::unique(("monitor", n)), name, state, n == 0);
                }
            }
            cards::status_row(ui, tr("Video encoder"), "62%");
        }
        if tab == Module::Audio && self.desktop_demo {
            let mut volume = 75u32;
            cards::wide(ui, glyphs::Icon::Speaker, tr("Stream volume"), None, |ui| {
                theme::column_slider(
                    ui,
                    &mut volume,
                    0..=100,
                    5.0,
                    theme::percent,
                    |rail| rail,
                    |field| field.suffix("%"),
                );
            });
        }
        if tab == Module::Clips && self.desktop_demo {
            stream_menu::dvr::notes(
                ui,
                &[(
                    rubylight_protocol::stream_dvr::Op::SaveClip,
                    tr("Save clip"),
                    tr(
                        "Instant Replay is turned off on the host PC. Turn on “Instant replay & clips” in the host PC’s settings to save clips.",
                    ),
                    false,
                    true,
                )],
            );
        }
        let rows: Vec<&'static str> = dock
            .page(tab)
            .into_iter()
            .flat_map(|p| p.rows.iter().copied())
            .filter(|id| stream_menu::row_tile(id).is_none())
            .collect();
        if rows.is_empty() {
            return;
        }
        menu_style::group(ui, |ui| {
            for id in rows {
                match id {
                    "picture" => {
                        cards::choice(ui, tr("Performance overlay"), |ui, width| {
                            crate::ui::Combo::from_id_salt("stream-overlay")
                                .width(width)
                                .selected_text(tr("Off"))
                                .show_ui(ui, |_ui| {});
                        });
                        cards::choice(ui, tr("Video scaling"), |ui, width| {
                            crate::ui::Combo::from_id_salt("stream-scaling")
                                .width(width)
                                .selected_text(tr("Fit"))
                                .show_ui(ui, |_ui| {});
                        });
                    }
                    "night_mode" => {
                        menu_style::switch(
                            ui,
                            glyphs::Icon::Speaker,
                            tr("Night mode"),
                            &mut self.night_mode,
                        );
                        if self.audio_surround_row {
                            menu_style::switch(
                                ui,
                                glyphs::Icon::Speaker,
                                tr("Headphone surround"),
                                &mut self.headphone_surround,
                            );
                        }
                    }
                    "controller_audio" => {
                        menu_style::fold(
                            ui,
                            "controller-audio",
                            tr("DualSense USB audio and waveform haptics"),
                            |_ui| {},
                        );
                    }
                    "help" => {
                        menu_style::lead(
                            ui,
                            stream_menu::card_id("help"),
                            tr(HELP),
                            None,
                            Some(crate::shortcuts::Action::StreamShortcuts),
                        );
                    }
                    "usb_devices" => {
                        if let Some(panel) = &self.usb_panel {
                            let id = ui.make_persistent_id("usb");
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                ui.ctx(),
                                id,
                                true,
                            )
                            .store(ui.ctx());
                            menu_style::fold(ui, "usb", tr("USB devices"), |ui| {
                                crate::stream_overlay_widgets::usb_show(ui, panel);
                            });
                        } else {
                            menu_style::fold(ui, "usb", tr("USB devices"), |_| {});
                        }
                    }
                    "controller_settings" => {
                        if self.controller_settings_note {
                            menu_style::note(
                                ui,
                                tr(
                                    "Opening controller settings leaves the stream; the game keeps running on the PC.",
                                ),
                            );
                            menu_style::action(
                                ui,
                                glyphs::Icon::Controller,
                                tr("Leave and open controller settings"),
                                None,
                            );
                        } else {
                            menu_style::lead(
                                ui,
                                stream_menu::card_id("controller_settings"),
                                tr("Controller settings"),
                                None,
                                None,
                            );
                        }
                    }
                    "session" => {
                        menu_style::action(
                            ui,
                            glyphs::Icon::More,
                            tr("Session and graphics"),
                            None,
                        );
                    }
                    "guests" => {
                        crate::stream_overlay_widgets::show_guests(
                            ui,
                            &self.guests,
                            !self.guests.guests.is_empty(),
                            crate::stream_overlay_widgets::GuestsInviteView::None,
                        );
                    }
                    "split_screen" => {
                        crate::ui::split_screen::show_section(
                            ui,
                            &crate::ui::split_screen::CardView {
                                layout: Default::default(),
                                current: self.sides.map_or(Side::First, |(side, _)| side),
                                sides: ["Racing".to_owned(), "Puzzle".to_owned()],
                                share: 50,
                                audio_output: Some(String::new()),
                                microphone: Some("Headset".to_owned()),
                            },
                        );
                    }
                    other => panic!("unhandled Control Center row in Demo: {other}"),
                }
            }
        });
    }

    /// Frames until the layout rests (a page's height is one frame late) and what comes in is there.
    fn settle(&mut self, ctx: &Context) -> Vec<egui::epaint::ClippedShape> {
        self.frame(ctx, Vec::new());
        // Twice: a new height glides from the frame that first knew it.
        for _ in 0..2 {
            self.later = f64::from(spring::GLIDE_SECONDS);
            self.frame(ctx, Vec::new());
            self.frame(ctx, Vec::new());
        }
        self.frame(ctx, Vec::new())
    }

    /// One key, and frames until what it did is there.
    fn press(&mut self, ctx: &Context, k: Key) -> Vec<egui::epaint::ClippedShape> {
        self.frame(ctx, key(k, Modifiers::NONE));
        self.settle(ctx)
    }

    /// Escape or the controller's Back.
    fn go_back(&mut self, ctx: &Context) {
        let mut state = std::mem::take(&mut self.state);
        self.back(ctx, &mut state);
        self.state = state;
        self.settle(ctx);
    }

    fn click(&mut self, ctx: &Context, at: egui::Pos2) {
        for events in click(at) {
            self.frame(ctx, events);
        }
        self.settle(ctx);
    }
}

fn question_of(
    ctx: &Context,
    state: &mut State,
    frame: &Frame<'_>,
    question: &stream_menu::Question,
    back: Option<&str>,
) -> (Shown, Option<Answer>) {
    super::question(ctx, state, frame, &question.ask(back))
}

/// The modules the Control Center shows, in order.
fn demo_modules(demo: &Demo) -> Vec<Module> {
    demo.dock().pages.iter().map(|page| page.module).collect()
}

/// The half of a side-by-side window a side plays in.
fn half(size: egui::Vec2, side: Side) -> Rect {
    let w = size.x / 2.0;
    Rect::from_min_size(pos2(w * side.index() as f32, 0.0), vec2(w, size.y))
}

/// A split screen's Control Center on `current`'s side.
fn split(current: Side) -> Demo {
    let mut demo = Demo::new();
    demo.available.split_screen = true;
    show_side(&mut demo, current);
    demo
}

fn show_side(demo: &mut Demo, current: Side) {
    let sides = [("Left", "Racing"), ("Right", "Puzzle")];
    demo.sides = Some((current, SideSwitch { sides, current }));
}

fn context() -> Context {
    theme::own_palette();
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    ctx
}

fn key(key: Key, modifiers: Modifiers) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}

fn click(at: egui::Pos2) -> [Vec<egui::Event>; 3] {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    [
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
    ]
}

fn focused(ctx: &Context) -> Option<Id> {
    ctx.memory(|m| m.focused())
}

/// Everything that can take the focus on the Control Center, with where it shows.
fn targets(ctx: &Context) -> Vec<(Id, Rect)> {
    ctx.viewport(|v| {
        let layer = egui::LayerId::new(Order::Middle, area_id());
        let widgets = v.prev_pass.widgets.get_layer(layer);
        widgets
            .filter(|w| w.sense.is_focusable() && w.enabled && w.interact_rect.is_positive())
            .map(|w| (w.id, w.interact_rect))
            .collect()
    })
}

/// The surfaces that stood over the game in the last frame.
fn surfaces(ctx: &Context) -> Vec<Rect> {
    ctx.data(|d| d.get_temp(covered_id())).unwrap_or_default()
}

fn rect_of(ctx: &Context, id: Id) -> Rect {
    ctx.read_response(id).expect("it is there").rect
}

/// Every text drawn, with its ink.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, Color32)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Color32)>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
            egui::Shape::Text(text) => {
                let ink = text
                    .override_text_color
                    .or_else(|| {
                        text.galley
                            .job
                            .sections
                            .first()
                            .map(|section| section.format.color)
                    })
                    // The shared buttons lay their words out without a colour.
                    .filter(|ink| *ink != Color32::PLACEHOLDER)
                    .unwrap_or(text.fallback_color);
                out.push((text.galley.text().to_owned(), ink));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    shapes
        .iter()
        .for_each(|clipped| walk(&clipped.shape, &mut out));
    out
}

/// Every text drawn, with where it stands.
fn texts_at(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
            egui::Shape::Text(t) => {
                out.push((t.galley.text().to_owned(), t.visual_bounding_rect()));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out
}

const HELP: &str = "Help";

fn paint(ctx: &Context, demo: &mut Demo) -> crate::shot::Canvas {
    let mut shapes = Vec::new();
    for _ in 0..5 {
        shapes = demo.frame(ctx, Vec::new());
    }
    let primitives = ctx.tessellate(shapes, demo.ppp);
    let mut canvas = crate::shot::Canvas::new(
        (demo.size.x * demo.ppp) as usize,
        (demo.size.y * demo.ppp) as usize,
    );
    canvas.update_textures(&demo.textures);
    canvas.paint(&primitives, demo.ppp);
    canvas
}

fn sample_guests() -> nightjar_policy::http::SessionGuests {
    use nightjar_policy::http::{GUEST_CONTROLLER, GUEST_KEYBOARD_MOUSE, SessionGuest};
    let guest = |id, name: &str, permission: &str, streaming| SessionGuest {
        id,
        name: name.into(),
        permission: permission.into(),
        streaming,
        since: 0,
        expires: None,
    };
    nightjar_policy::http::SessionGuests {
        manage: true,
        guests: vec![
            guest(2, "Mika’s laptop", GUEST_KEYBOARD_MOUSE, true),
            guest(3, "Living room TV", GUEST_CONTROLLER, false),
        ],
        keyboard_mouse: Some(2),
        ..Default::default()
    }
}

fn usb_panel() -> crate::stream_overlay_widgets::UsbPanelView {
    use crate::stream_overlay_widgets::{UsbDeviceView, UsbPanelView};
    UsbPanelView {
        devices: vec![
            UsbDeviceView {
                busid: "3-2".into(),
                vid: 0x054c,
                pid: 0x0ce6,
                name: "Sony Interactive Entertainment DualSense Wireless Controller".into(),
                blocked_message: Some(
                    "Reenviar este dispositivo necesita tu contraseña del sistema, pero no hay ningún indicador gráfico de contraseña disponible aquí."
                        .into(),
                ),
                usbipd: false,
                can_auto: true,
                auto_on: false,
                ignored: false,
                opening: false,
                active: None,
            },
            UsbDeviceView {
                busid: "1-4".into(),
                vid: 0x046d,
                pid: 0xc52b,
                name: "Logitech, Inc. Unifying Receiver".into(),
                blocked_message: None,
                usbipd: false,
                can_auto: true,
                auto_on: true,
                ignored: false,
                opening: false,
                active: None,
            },
        ],
        helper_installed: true,
        ..Default::default()
    }
}
