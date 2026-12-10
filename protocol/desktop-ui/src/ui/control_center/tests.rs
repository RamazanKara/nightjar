//! Tests of the Obsidian Ruby 4-tab Control Center drawer: placement, 4-pill top tab bar,
//! LB/RB & LT/RT & Ctrl+Tab stepping, focus memory, night lock, zero stream-time blur, contrast
//! over a white frame, and screenshots.

use super::*;
use crate::menu_style;
use crate::session_page::HostExit;
use crate::shortcuts::Shortcuts;
use crate::stream_menu::{self, Available, Chosen, Leave};
use crate::theme::{self, obsidian_ruby as ob, Look};
use crate::ui::control_center_cards as cards;
use nightjar_policy::control_center::Gates;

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
        suspend: Some(false),
        dvr: None,
        party_audio: false,
        exits: vec![HostExit::End, HostExit::QuitApp],
        ..Default::default()
    }
}

/// The Control Center as the app hosts it, with stand-ins for the rows the app draws.
struct Demo {
    state: State,
    available: Available,
    saved: Shortcuts,
    surface: Surface,
    input: InputSource,
    size: egui::Vec2,
    ppp: f32,
    /// A sub-page's title, when one is up.
    sub_page: Option<&'static str>,
    notice: Option<&'static str>,
    host_update: Option<&'static str>,
    confirm_host_update: Option<&'static str>,
    kbps: u32,
    night_mode: bool,
    headphone_surround: bool,
    adaptive_bitrate: bool,
    keep_bitrate: bool,
    picture_switches: bool,
    audio_surround_row: bool,
    usb_panel: Option<crate::stream_overlay_widgets::UsbPanelView>,
    controller_settings_note: bool,
    lang: Option<crate::strings::Lang>,
    chosen: Option<Chosen>,
    leave: Option<Leave>,
    shown: Shown,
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
        for (name, keys) in [("Task view", &["WIN", "TAB"][..]), ("Snip", &["WIN", "SHIFT", "S"][..])] {
            saved.save(None, name, &keys.iter().map(|k| k.to_string()).collect::<Vec<_>>(), "desktop").unwrap();
        }
        Self {
            state: State::default(),
            available: everything(),
            saved,
            surface: Surface::Baked,
            input: InputSource::Keyboard,
            size: vec2(1280.0, 800.0),
            ppp: 1.0,
            sub_page: None,
            notice: None,
            host_update: None,
            confirm_host_update: None,
            kbps: 40_000,
            night_mode: true,
            headphone_surround: false,
            adaptive_bitrate: false,
            keep_bitrate: true,
            picture_switches: false,
            audio_surround_row: false,
            usb_panel: None,
            controller_settings_note: false,
            lang: None,
            chosen: None,
            leave: None,
            shown: Shown::default(),
            video: None,
            textures: Default::default(),
        }
    }

    fn dock(&self) -> Dock {
        let gates = Gates {
            stream_dvr: self.available.dvr.is_some(),
            party_audio: self.available.party_audio,
            ..Gates::default()
        };
        let mut buttons = nightjar_policy::stream_menu::Buttons::default();
        buttons.insert(nightjar_policy::stream_menu::Hotkey::Lb, nightjar_policy::stream_menu::NO_TILE.into());
        buttons.insert(nightjar_policy::stream_menu::Hotkey::Rb, nightjar_policy::stream_menu::NO_TILE.into());
        stream_menu::dock(&self.available, self.saved.data.len(), &buttons, &gates)
    }

    fn frame(&mut self, ctx: &Context, events: Vec<egui::Event>) -> Vec<egui::epaint::ClippedShape> {
        if let Some(lang) = self.lang {
            theme::fonts_for(ctx, lang);
            return crate::strings::with_lang(lang, || self.frame_inner(ctx, events));
        }
        self.frame_inner(ctx, events)
    }

    fn frame_inner(&mut self, ctx: &Context, events: Vec<egui::Event>) -> Vec<egui::epaint::ClippedShape> {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.ppp);
        let dock = self.dock();
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            if let Some((texture, tint)) = self.video {
                let screen = ctx.content_rect();
                egui::Image::from_texture((texture, screen.size()))
                    .uv(Rect::from_min_max(pos2(0.0, 0.3), pos2(1.0, 0.75)))
                    .tint(tint)
                    .paint_at(ui, screen);
            }
            let frame = Frame {
                title: self.sub_page.unwrap_or("Open World"),
                line: if self.sub_page.is_some() {
                    "Open World · Living Room PC"
                } else {
                    "120 FPS · 4 ms · 1440p HEVC HDR"
                },
                telemetry_dot: self.sub_page.is_none().then_some([0x45, 0xE0, 0xA0]),
                surface: self.surface,
                input: self.input,
                sub_page: self.sub_page.is_some(),
            };
            let (saved, kbps, night_mode, headphone_surround, adaptive_bitrate, keep_bitrate, picture_switches, audio_surround_row, usb_panel, controller_settings_note, notice, host_update, confirm_host_update, sub_page) = (
                &self.saved,
                &mut self.kbps,
                &mut self.night_mode,
                &mut self.headphone_surround,
                &mut self.adaptive_bitrate,
                &mut self.keep_bitrate,
                self.picture_switches,
                self.audio_surround_row,
                self.usb_panel.as_ref(),
                self.controller_settings_note,
                self.notice,
                self.host_update,
                self.confirm_host_update,
                self.sub_page,
            );
            let (mut chosen, mut leave) = (None, None);
            self.shown = show(
                &ctx,
                &mut self.state,
                &dock,
                &frame,
                |ui, tab| {
                    let focus_first = ctx.memory(|m| m.focused().is_none());
                    if let Some(ver) = confirm_host_update {
                        stream_menu::confirm_update_host(ui, ver, focus_first);
                        return;
                    }
                    if sub_page == Some(HELP) {
                        menu_style::sheet(ui, crate::glyphs::Style::Xbox, crate::config::GamepadQuitCombo::default(), Default::default(), true, true, true);
                        return;
                    }
                    if sub_page.is_some() {
                        stream_menu::shortcuts_page(ui, saved, focus_first);
                        return;
                    }
                    if tab == DrawerTab::Quick && let Some(notice) = notice {
                        cards::notice_row(ui, notice);
                        ui.add_space(cards::GAP);
                    }
                    chosen = stream_menu::tab_cards(ui, &dock, tab, saved, None, focus_first);
                    let has_cards = tab
                        .modules()
                        .iter()
                        .filter_map(|m| dock.page(*m))
                        .flat_map(|p| p.cards.iter())
                        .any(|cell| !matches!(cell, nightjar_policy::stream_menu::Cell::Tile { id, .. } if *id == stream_menu::SLIDER));
                    if has_cards {
                        ui.add_space(cards::GAP);
                    }
                    if matches!(tab, DrawerTab::Quick | DrawerTab::Picture) && self.available.quality {
                        cards::wide(ui, glyphs::Icon::Gauge, tr("Bitrate"), None, |ui| {
                            crate::stream_overlay_widgets::bitrate_slider_bar(ui, kbps, true);
                        });
                        ui.add_space(cards::GAP);
                    }
                    if tab == DrawerTab::Quick && let Some(ver) = host_update {
                        let title = crate::strings::trf("Update host to {}", &[&ver]);
                        cards::update_banner(
                            ui,
                            egui::Id::unique("control-center-host-update"),
                            &title,
                            tr("Ends stream and restarts the PC’s streaming app"),
                        );
                        ui.add_space(cards::GAP);
                    }
                    if tab == DrawerTab::Picture && picture_switches {
                        menu_style::group(ui, |ui| {
                            menu_style::switch(ui, glyphs::Icon::Gauge, tr("Adaptive bitrate"), adaptive_bitrate);
                            menu_style::switch(ui, glyphs::Icon::Gauge, tr("Keep my bitrate"), keep_bitrate);
                        });
                        ui.add_space(cards::GAP);
                    }
                    if tab == DrawerTab::Picture {
                        cards::status_row(ui, glyphs::Icon::Pulse, tr("Video encoder"), "62%");
                    }
                    let rows: Vec<&'static str> = tab
                        .modules()
                        .iter()
                        .filter_map(|m| dock.page(*m))
                        .flat_map(|p| p.rows.iter().copied())
                        .collect();
                    if rows.is_empty() {
                        return;
                    }
                    menu_style::group(ui, |ui| {
                        for id in rows {
                            match id {
                                "picture" => {
                                    cards::stacked(ui, glyphs::Icon::Overlay, tr("Performance overlay"), |ui, width| {
                                        crate::ui::Combo::from_id_salt("stream-overlay")
                                            .width(width)
                                            .selected_text(tr("Off"))
                                            .show_ui(ui, |_ui| {});
                                    });
                                    cards::stacked(ui, glyphs::Icon::Screen, tr("Video scaling"), |ui, width| {
                                        crate::ui::Combo::from_id_salt("stream-scaling")
                                            .width(width)
                                            .selected_text(tr("Fit"))
                                            .show_ui(ui, |_ui| {});
                                    });
                                }
                                "night_mode" => {
                                    menu_style::switch(ui, glyphs::Icon::Speaker, tr("Night mode"), night_mode);
                                    if audio_surround_row {
                                        menu_style::switch(ui, glyphs::Icon::Speaker, tr("Headphone surround"), headphone_surround);
                                    }
                                }
                                "image_clipboard_send" => {
                                    menu_style::action(ui, glyphs::Icon::Image, tr("Send image to PC"), None);
                                }
                                "image_clipboard_receive" => {
                                    menu_style::action(ui, glyphs::Icon::Image, tr("Copy PC image here"), None);
                                }
                                "controller_audio" => {
                                    menu_style::fold(
                                        ui,
                                        "controller-audio",
                                        glyphs::Icon::Controller,
                                        tr("DualSense USB audio and waveform haptics"),
                                        |_ui| {},
                                    );
                                }
                                "export_statistics" => {
                                    menu_style::action(ui, glyphs::Icon::Download, tr("Export statistics (last hour)"), None);
                                }
                                "help" => {
                                    menu_style::action(ui, glyphs::Icon::Help, tr(HELP), None);
                                }
                                "usb_devices" => {
                                    if let Some(panel) = usb_panel {
                                        let id = ui.make_persistent_id("usb");
                                        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                                            .store(ui.ctx());
                                        menu_style::fold(ui, "usb", glyphs::Icon::Usb, tr("USB devices"), |ui| {
                                            crate::stream_overlay_widgets::usb_show(ui, panel);
                                        });
                                    } else {
                                        menu_style::action(ui, glyphs::Icon::Usb, tr("USB devices"), None);
                                    }
                                }
                                "controller_settings" => {
                                    if controller_settings_note {
                                        menu_style::note(ui, tr("Opening controller settings leaves the stream; the game keeps running on the PC."));
                                        menu_style::action(ui, glyphs::Icon::Controller, tr("Leave and open controller settings"), None);
                                    } else {
                                        menu_style::action(ui, glyphs::Icon::Controller, tr("Controller settings"), None);
                                    }
                                }
                                "session" => {
                                    menu_style::action(ui, glyphs::Icon::More, tr("Session and graphics"), None);
                                }
                                "guests" => {
                                    crate::stream_overlay_widgets::show_guests(
                                        ui,
                                        &nightjar_policy::http::SessionGuests::default(),
                                        false,
                                        crate::stream_overlay_widgets::GuestsInviteView::None,
                                    );
                                }
                                "reconnect" => {
                                    menu_style::action(ui, glyphs::Icon::Reconnect, tr("Reconnect"), None);
                                }
                                "end_host_session" => {
                                    menu_style::action(ui, glyphs::Icon::Power, tr("End session"), None);
                                }
                                other => panic!("unhandled Control Center row in Demo: {other}"),
                            }
                        }
                    });
                },
                |ui| leave = (sub_page != Some(HELP)).then(|| stream_menu::dock_footer(ui, &dock, Some("Esc"))).flatten(),
            );
            self.chosen = chosen;
            self.leave = leave;
        });
        self.textures.append(std::mem::take(&mut output.textures_delta));
        output.shapes
    }

    /// Frames until the layout rests (the footer's height is one frame late).
    fn settle(&mut self, ctx: &Context) -> Vec<egui::epaint::ClippedShape> {
        for _ in 0..3 {
            self.frame(ctx, Vec::new());
        }
        self.frame(ctx, Vec::new())
    }
}

fn context() -> Context {
    theme::own_palette();
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    ctx
}

fn key(key: Key, modifiers: Modifiers) -> Vec<egui::Event> {
    vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
}

fn click(at: egui::Pos2) -> [Vec<egui::Event>; 3] {
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]]
}

fn focused(ctx: &Context) -> Option<Id> {
    ctx.memory(|m| m.focused())
}

/// Every text drawn, with its ink.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, Color32)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Color32)>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
            egui::Shape::Text(text) => {
                let ink = text
                    .override_text_color
                    .or_else(|| text.galley.job.sections.first().map(|section| section.format.color))
                    .unwrap_or(text.fallback_color);
                out.push((text.galley.text().to_owned(), ink));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    shapes.iter().for_each(|clipped| walk(&clipped.shape, &mut out));
    out
}

const HELP: &str = "Shortcuts & help";

fn paint(ctx: &Context, demo: &mut Demo) -> crate::shot::Canvas {
    let mut shapes = Vec::new();
    for _ in 0..5 {
        shapes = demo.frame(ctx, Vec::new());
    }
    let primitives = ctx.tessellate(shapes, demo.ppp);
    let mut canvas = crate::shot::Canvas::new((demo.size.x * demo.ppp) as usize, (demo.size.y * demo.ppp) as usize);
    canvas.update_textures(&demo.textures);
    canvas.paint(&primitives, demo.ppp);
    canvas
}

#[test]
fn the_dock_sits_at_the_right_edge_and_uses_full_width_without_a_vertical_rail() {
    let window = |w: f32, h: f32| geometry(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h)));
    let wide = window(1280.0, 800.0);
    assert_eq!(wide.placement, Placement::Dock);
    assert_eq!((wide.panel.width(), wide.panel.right(), wide.panel.height()), (tokens::SIZE_CONTROL_CENTER_WIDTH, 1280.0, 800.0));
    assert_eq!(wide.content.width(), tokens::SIZE_CONTROL_CENTER_WIDTH - 2.0 * MARGIN, "full drawer width goes to the 4-tab content");
    let small = window(720.0, 480.0);
    assert_eq!((small.placement, small.panel.width()), (Placement::Dock, tokens::SIZE_CONTROL_CENTER_WIDTH_COMPACT));
    let tall = window(480.0, 900.0);
    assert_eq!(tall.placement, Placement::Sheet);
    assert_eq!((tall.panel.width(), tall.panel.bottom()), (480.0, 900.0));
    assert!(tall.panel.top() > 200.0);
    assert_eq!(window(540.0, 400.0).placement, Placement::Dock);
    assert_eq!(window(300.0, 200.0).panel.width(), 300.0);
}

#[test]
fn the_four_pill_top_tab_bar_groups_available_modules_cleanly() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    let shown: Vec<DrawerTab> = DrawerTab::ALL
        .into_iter()
        .filter(|tab| ctx.read_response(tab_id(*tab)).is_some())
        .collect();
    assert_eq!(shown, [DrawerTab::Quick, DrawerTab::Picture, DrawerTab::Audio, DrawerTab::ControlsPc]);

    // A plain stream without audio switches omits the Audio tab cleanly.
    let (ctx, mut plain) = (context(), Demo::new());
    plain.available = Available { overlay: true, quality: true, controller_settings: true, ..Default::default() };
    plain.settle(&ctx);
    let shown: Vec<DrawerTab> = DrawerTab::ALL
        .into_iter()
        .filter(|tab| ctx.read_response(tab_id(*tab)).is_some())
        .collect();
    assert_eq!(shown, [DrawerTab::Quick, DrawerTab::Picture, DrawerTab::ControlsPc]);
}

#[test]
fn party_mix_card_reaches_audio_tab_only_behind_its_gate() {
    let ctx = context();
    let mut demo = Demo::new();
    assert_eq!(demo.dock().tab_of("party_mix"), None, "off by default");

    demo.available.party_audio = true;
    assert_eq!(demo.dock().tab_of("party_mix"), Some(nightjar_policy::control_center::DrawerTab::Audio));
    demo.state.select_tab(&ctx, DrawerTab::Audio);
    let shapes = demo.settle(&ctx);
    let all = texts(&shapes);
    assert!(all.iter().any(|(text, _)| text == "Party audio"), "Audio tab draws Party audio card: {all:?}");
}

#[test]
fn opening_puts_the_focus_on_the_first_card_and_up_reaches_the_top_tab_bar() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(stream_menu::card_id("controller_mouse")), "A right after opening never leaves the stream");
    demo.frame(&ctx, key(Key::ArrowUp, Modifiers::NONE));
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(tab_id(DrawerTab::Quick)), "Up from top row lands on the active tab");
    assert_eq!(demo.state.tab, DrawerTab::Quick);
    // Moving right along the 4-pill top tab bar turns to Picture immediately.
    demo.frame(&ctx, key(Key::ArrowRight, Modifiers::NONE));
    demo.settle(&ctx);
    assert_eq!((focused(&ctx), demo.state.tab), (Some(tab_id(DrawerTab::Picture)), DrawerTab::Picture));
    // Moving down enters the Picture page while keeping Picture selected.
    demo.frame(&ctx, key(Key::ArrowDown, Modifiers::NONE));
    demo.settle(&ctx);
    let on_page = focused(&ctx).expect("Down goes into the page");
    assert!(DrawerTab::ALL.iter().all(|tab| tab_id(*tab) != on_page));
    assert_eq!(demo.state.tab, DrawerTab::Picture, "and the tab stays");
}

#[test]
fn ctrl_tab_and_bumpers_or_triggers_step_through_the_four_tabs_and_stop_at_ends() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    demo.frame(&ctx, key(Key::Tab, Modifiers::CTRL));
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, DrawerTab::Picture);
    assert!(focused(&ctx).is_some(), "the focus is not lost with the page");
    demo.frame(&ctx, key(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT));
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, DrawerTab::Quick);
    assert_eq!(focused(&ctx), Some(stream_menu::card_id("controller_mouse")));
    // Bumpers/triggers ask through the state; before Quick there is nothing.
    demo.state.request_step(false);
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, DrawerTab::Quick);
    for _ in 0..DrawerTab::ALL.len() + 2 {
        demo.state.request_step(true);
        demo.frame(&ctx, Vec::new());
    }
    assert_eq!(demo.state.tab, DrawerTab::ControlsPc, "Controls & PC is where stepping stops");
    // A sub-page holds the active tab while bumpers/triggers rest.
    demo.sub_page = Some("Shortcuts");
    demo.state.request_step(false);
    demo.frame(&ctx, key(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT));
    assert_eq!(demo.state.tab, DrawerTab::ControlsPc);
}

#[test]
fn quick_tab_surfaces_live_bitrate_slider_and_telemetry_header() {
    let ctx = context();
    let mut demo = Demo::new();
    let shapes = demo.settle(&ctx);
    let all = texts(&shapes);
    assert!(all.iter().any(|(text, _)| text == "120 FPS · 4 ms · 1440p HEVC HDR"), "live telemetry header shown: {all:?}");
    assert!(all.iter().any(|(text, _)| text == "Bitrate"), "live Bitrate slider card sits directly on Quick");
    assert!(all.iter().any(|(text, _)| text == "40 Mbps"), "live bitrate readout shown on Quick: {all:?}");
}

#[test]
fn the_focus_returns_to_where_it_was_when_it_opens_again() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    ctx.memory_mut(|m| m.request_focus(stream_menu::card_id("overlay")));
    demo.settle(&ctx);
    demo.state.closed();
    ctx.memory_mut(|m| m.surrender_focus(stream_menu::card_id("overlay")));
    for _ in 0..2 {
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    assert_eq!(focused(&ctx), None);
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(stream_menu::card_id("overlay")));
    demo.state.select(&ctx, Module::Audio);
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(stream_menu::card_id("microphone")));
    demo.state.closed();
    demo.available.microphone = None;
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, DrawerTab::Audio, "the tab is kept");
    assert!(focused(&ctx).is_some(), "something has the focus again");
}

#[test]
fn a_way_out_that_had_the_focus_does_not_get_it_back_when_it_opens_again() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    let bottom = |ctx: &Context| focused(ctx).and_then(|id| ctx.read_response(id)).map_or(0.0, |r| r.rect.top());
    for _ in 0..40 {
        if bottom(&ctx) > 800.0 - 140.0 {
            break;
        }
        demo.frame(&ctx, key(Key::Tab, Modifiers::NONE));
    }
    assert!(bottom(&ctx) > 800.0 - 140.0, "the focus reached the footer");
    demo.state.closed();
    for _ in 0..2 {
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(stream_menu::card_id("controller_mouse")), "A right after opening never leaves the stream");
}

#[test]
fn a_click_on_the_video_returns_to_the_stream_and_one_on_the_dock_does_not() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    let mut clicked = false;
    for events in click(pos2(200.0, 400.0)) {
        demo.frame(&ctx, events);
        clicked |= demo.shown.scrim_clicked;
    }
    assert!(clicked);
    let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, demo.size));
    let mut clicked = false;
    for events in click(pos2(g.panel.left() + 8.0, g.panel.bottom() - 60.0)) {
        demo.frame(&ctx, events);
        clicked |= demo.shown.scrim_clicked;
    }
    assert!(!clicked, "an empty spot of the dock is not the video");
}

#[test]
fn the_footer_stays_under_every_tab_with_one_outlined_soft_danger_control() {
    let ctx = context();
    let mut demo = Demo::new();
    for tab in [DrawerTab::Quick, DrawerTab::Picture, DrawerTab::ControlsPc] {
        demo.state.select_tab(&ctx, tab);
        let texts = texts(&demo.settle(&ctx));
        for label in ["Return to stream", "Disconnect", "Quit game"] {
            assert_eq!(texts.iter().filter(|(text, _)| text == label).count(), 1, "{label} on {tab:?}");
        }
        let red = texts.iter().filter(|(_, ink)| *ink == *theme::ERROR).map(|(text, _)| text.as_str()).collect::<Vec<_>>();
        assert_eq!(red, ["Quit game"], "the one red control on {tab:?}");
    }
    demo.settle(&ctx);
    assert_eq!(demo.leave, None);
}

/// The dock is night-locked Smoked Obsidian whatever the theme; high contrast is solid black with a 2 px rim.
#[test]
fn the_control_center_is_night_in_every_theme_and_black_in_high_contrast() {
    let frame_in = |look: Look| {
        theme::own_look(look);
        let ctx = Context::default();
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);
        let mut demo = Demo::new();
        demo.state.tab = DrawerTab::Audio;
        let inks = texts(&demo.settle(&ctx));
        (inks, paint(&ctx, &mut demo))
    };
    let (night, night_canvas) = frame_in(Look::Night);
    assert!(night.iter().any(|(text, ink)| text == "Open World" && *ink == ob::DRAWER_LABEL));
    let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0)));
    let spots = [g.content.center(), g.content.left_top() + vec2(40.0, 140.0), pos2(200.0, 400.0)];
    for look in [Look::Day, Look::Oled] {
        let (inks, canvas) = frame_in(look);
        assert_eq!(inks, night, "{look:?}: every label keeps its night ink");
        for spot in spots {
            let (a, b) = (canvas.pixel(spot.x as usize, spot.y as usize), night_canvas.pixel(spot.x as usize, spot.y as usize));
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.004), "{look:?} at {spot:?}: {a:?} is not night's {b:?}");
        }
    }
    let (high, canvas) = frame_in(Look::HighContrast);
    assert!(high.iter().any(|(text, ink)| text == "Open World" && *ink == Color32::WHITE));
    let empty = g.content.center_bottom() - vec2(0.0, 160.0);
    let black = canvas.pixel(empty.x as usize, empty.y as usize);
    assert!(black[..3].iter().all(|c| *c < 0.004), "high contrast is solid black: {black:?}");
    let rim = canvas.pixel(g.panel.left() as usize, 400);
    assert!(rim[..3].iter().all(|c| *c > 0.5), "with a bright rim: {rim:?}");
    theme::own_palette();
}

/// High contrast over a white frame: nothing of the video shows through the dock.
#[test]
fn high_contrast_hides_the_video_under_the_dock() {
    theme::own_look(Look::HighContrast);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
    let white = ctx.load_texture("white", egui::ColorImage::filled([4, 4], Color32::WHITE), egui::TextureOptions::LINEAR);
    let mut demo = Demo::new();
    demo.video = Some((white.id(), Color32::WHITE));
    demo.state.tab = DrawerTab::Audio;
    let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, demo.size));
    for surface in [Surface::Solid, Surface::Baked, Surface::Blurred] {
        demo.surface = surface;
        let canvas = paint(&ctx, &mut demo);
        let spot = g.content.center_bottom() - vec2(0.0, 160.0);
        let seen = canvas.pixel(spot.x as usize, spot.y as usize);
        assert!(seen[..3].iter().all(|c| *c < 0.004), "{surface:?} at {spot:?}: {seen:?}");
    }
    theme::own_palette();
}

/// Zero stream-time blur: the Control Center never installs a blur callback or samples `LIVE_BACKDROP`.
#[test]
fn control_center_never_requests_stream_time_blur() {
    let ctx = context();
    crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
    let mut demo = Demo::new();
    demo.surface = Surface::Blurred;
    let shapes = demo.settle(&ctx);
    assert!(shapes.iter().all(|s| !matches!(s.shape, egui::Shape::Callback(_))), "no blur boundary callback");
    assert!(
        shapes.iter().all(|s| !matches!(&s.shape, egui::Shape::Mesh(m) if m.texture_id == crate::live_glass::LIVE_BACKDROP)),
        "never samples LIVE_BACKDROP"
    );
}

/// Over a white frame, the worst there is, both labels keep >= 4.5:1 contrast on Smoked Obsidian.
#[test]
fn the_labels_keep_their_contrast_over_a_white_frame() {
    let ctx = context();
    crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
    let white = ctx.load_texture("white", egui::ColorImage::filled([4, 4], Color32::WHITE), egui::TextureOptions::LINEAR);
    let mut demo = Demo::new();
    demo.video = Some((white.id(), Color32::WHITE));
    let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, demo.size));
    let spots = [
        (DrawerTab::Audio, g.content.center_bottom() - vec2(0.0, 160.0)),
        (DrawerTab::Quick, g.content.left_top() + vec2(100.0, 115.0)),
    ];
    let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let luminance = |rgb: [f32; 3]| 0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2]);
    let ink = |c: Color32| luminance([f32::from(c.r()) / 255.0, f32::from(c.g()) / 255.0, f32::from(c.b()) / 255.0]);
    for (tab, spot) in spots {
        demo.state.tab = tab;
        let seen = paint(&ctx, &mut demo).pixel(spot.x as usize, spot.y as usize);
        let under = luminance([seen[0], seen[1], seen[2]]);
        for (name, label) in [("label", ob::DRAWER_LABEL), ("secondary label", ob::DRAWER_LABEL_SECONDARY)] {
            let ratio = (ink(label) + 0.05) / (under + 0.05);
            assert!(ratio >= 4.5, "the {name} at {tab:?}: {ratio:.2}:1 over {seen:?}");
        }
    }
}

#[test]
fn tab_widths_never_starve_the_final_tab_when_labels_exceed_available_width() {
    let exact = tab_widths(&[60.0, 60.0, 60.0, 120.0], 360.0);
    assert!((exact.iter().sum::<f32>() - 360.0).abs() < 0.01);
    assert_eq!(exact, vec![75.0, 75.0, 75.0, 135.0]);

    for (measured, avail) in [
        (&[40.0, 40.0, 40.0, 200.0][..], 280.0),
        (&[30.0, 30.0, 30.0, 200.0][..], 160.0),
        (&[30.0, 30.0, 30.0, 200.0][..], 120.0),
    ] {
        let got = tab_widths(measured, avail);
        assert_eq!(got.len(), measured.len());
        let sum: f32 = got.iter().sum();
        assert!((sum - avail).abs() < 0.05, "sum {sum} != {avail} for {got:?}");
        let floor = (avail / measured.len() as f32).min(36.0);
        assert!(got.iter().all(|&w| w >= floor - 0.01), "pill below floor {floor}: {got:?}");
        assert!(got[3] >= got[0], "longest final tab kept proportional share: {got:?}");
    }
}

fn sample_usb_panel() -> crate::stream_overlay_widgets::UsbPanelView {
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
                opening: false,
                active: None,
            },
        ],
        helper_installed: true,
        ..Default::default()
    }
}

/// Issue #217 regression: in Spanish, German, and Japanese across both standard (408 px) and
/// compact (352 px) docks, all 4 tabs, long switches (Picture / Audio), open USB devices fold,
/// and controller settings note stay strictly within the panel bounds without clipping or overlap.
#[test]
fn spanish_german_and_japanese_control_center_tabs_and_rows_stay_inside_panel() {
    use crate::strings::Lang;
    for lang in [Lang::Es, Lang::De, Lang::Ja] {
        for size in [vec2(1280.0, 800.0), vec2(720.0, 480.0)] {
            let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, size));
            for tab in [DrawerTab::Picture, DrawerTab::Audio, DrawerTab::ControlsPc] {
                let ctx = context();
                let mut demo = Demo::new();
                demo.size = size;
                demo.lang = Some(lang);
                demo.state.tab = tab;
                demo.picture_switches = true;
                demo.audio_surround_row = true;
                demo.night_mode = false;
                demo.usb_panel = Some(sample_usb_panel());
                demo.controller_settings_note = true;
                let shapes = demo.settle(&ctx);

                // All 4 tab pills stay inside `g.content`, strictly ordered and non-overlapping.
                let mut prev_right = g.content.left();
                for pill_tab in DrawerTab::ALL {
                    let pill = ctx.read_response(tab_id(pill_tab)).expect("tab pill").rect;
                    assert!(pill.left() >= prev_right - 0.5, "{lang:?} {size:?}: tab {pill_tab:?} overlaps previous: {pill:?}");
                    assert!(pill.right() <= g.content.right() + 0.5, "{lang:?} {size:?}: tab {pill_tab:?} overflows bar: {pill:?} in {:?}", g.content);
                    prev_right = pill.right();
                }

                // Every drawn text bounding rect stays inside the drawer panel horizontally.
                fn walk_texts(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
                    match shape {
                        egui::Shape::Vec(list) => list.iter().for_each(|s| walk_texts(s, out)),
                        egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.visual_bounding_rect())),
                        _ => {}
                    }
                }
                let mut drawn = Vec::new();
                shapes.iter().for_each(|c| walk_texts(&c.shape, &mut drawn));
                assert!(!drawn.is_empty(), "{lang:?} {size:?} {tab:?}: expected text shapes");
                for (text, bounds) in &drawn {
                    assert!(
                        bounds.left() >= g.panel.left() - 1.0 && bounds.right() <= g.panel.right() + 1.0,
                        "{lang:?} {size:?} {tab:?}: text {text:?} overflowed panel {:?}: {bounds:?}",
                        g.panel
                    );
                }
            }
        }
    }
}

fn shoot(dir: &std::path::Path, name: &str, size: (f32, f32, f32), look: Look, bright: bool, set: impl FnOnce(&mut Demo)) {
    theme::own_look(look);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
    let art = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src/debug/assets/demo/art/3.jpg");
    let art = image::load_from_memory(&std::fs::read(art).expect("the demo cover")).expect("a JPEG").to_rgba8();
    let mut pixels = egui::ColorImage::from_rgba_unmultiplied([art.width() as usize, art.height() as usize], &art);
    for pixel in &mut pixels.pixels {
        let lift = |c: u8| if bright { 150 + (u16::from(c) * 105 / 255) as u8 } else { (u16::from(c) * 70 / 255) as u8 };
        *pixel = Color32::from_rgb(lift(pixel.r()), lift(pixel.g()), lift(pixel.b()));
    }
    let video = ctx.load_texture("video", pixels, egui::TextureOptions::LINEAR);
    let mut demo = Demo::new();
    (demo.size, demo.ppp) = (vec2(size.0, size.1), size.2);
    demo.video = Some((video.id(), Color32::WHITE));
    demo.surface = Surface::Baked;
    set(&mut demo);
    paint(&ctx, &mut demo).save(&dir.join(format!("{name}.png")));
    theme::own_palette();
}

/// Visual review screenshots of the 4-tab Obsidian Ruby Control Center:
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib control_center_screenshots -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn control_center_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let only = std::env::var("NIGHTJAR_SHOTS_ONLY").ok();
    let wanted = |name: &str| only.as_ref().is_none_or(|only| name.contains(only.as_str()));
    let deck = (1280.0, 800.0, 1.0);
    for tab in DrawerTab::ALL {
        for bright in [true, false] {
            let name = format!("cc-{}-{}", tab.key(), if bright { "bright" } else { "dark" });
            if wanted(&name) {
                shoot(&dir, &name, deck, Look::Night, bright, |demo| {
                    demo.state.tab = tab;
                    demo.available.mouse = Some(true);
                    demo.available.dvr = Some(true);
                    demo.notice = Some("The game started at 1920×1080: the PC could not switch its display to 2560×1440.");
                    demo.input = InputSource::Pad(glyphs::Style::Xbox);
                });
            }
        }
    }
    let cases = [
        ("cc-day-quick", deck, Look::Day, true),
        ("cc-oled-quick", deck, Look::Oled, false),
        ("cc-high-contrast-quick", deck, Look::HighContrast, true),
        ("cc-small-quick", (720.0, 480.0, 1.0), Look::Night, true),
        ("cc-4k-quick", (1920.0, 1080.0, 2.0), Look::Night, false),
        ("cc-sheet-quick", (480.0, 900.0, 1.0), Look::Night, true),
    ];
    for (name, size, look, bright) in cases {
        if wanted(name) {
            shoot(&dir, name, size, look, bright, |demo| {
                demo.available.mouse = Some(true);
                demo.input = InputSource::Pad(glyphs::Style::Xbox);
            });
        }
    }
    if wanted("cc-sub-page") {
        shoot(&dir, "cc-sub-page", deck, Look::Night, true, |demo| demo.sub_page = Some("Shortcuts"));
    }
    if wanted("cc-quick-host-update") {
        shoot(&dir, "cc-quick-host-update", deck, Look::Night, false, |demo| {
            demo.available.mouse = Some(true);
            demo.host_update = Some("7.0.1");
            demo.input = InputSource::Pad(glyphs::Style::Xbox);
        });
    }
    if wanted("cc-quick-host-update-de") {
        shoot(&dir, "cc-quick-host-update-de", deck, Look::Night, false, |demo| {
            demo.lang = Some(crate::strings::Lang::De);
            demo.available.mouse = Some(true);
            demo.host_update = Some("7.0.1");
            demo.input = InputSource::Keyboard;
        });
    }
    if wanted("cc-confirm-host-update") {
        shoot(&dir, "cc-confirm-host-update", deck, Look::Night, false, |demo| {
            demo.sub_page = Some("Update host");
            demo.confirm_host_update = Some("7.0.1");
        });
    }
    let i18n_cases = [
        ("cc-es-controls-usb", deck, crate::strings::Lang::Es, DrawerTab::ControlsPc),
        ("cc-es-audio", deck, crate::strings::Lang::Es, DrawerTab::Audio),
        ("cc-es-picture", deck, crate::strings::Lang::Es, DrawerTab::Picture),
        ("cc-de-compact-picture", (720.0, 480.0, 1.0), crate::strings::Lang::De, DrawerTab::Picture),
    ];
    for (name, size, lang, tab) in i18n_cases {
        if wanted(name) {
            shoot(&dir, name, size, Look::Night, false, |demo| {
                demo.lang = Some(lang);
                demo.state.tab = tab;
                demo.night_mode = false;
                demo.headphone_surround = false;
                demo.adaptive_bitrate = false;
                demo.picture_switches = true;
                demo.audio_surround_row = true;
                demo.usb_panel = Some(sample_usb_panel());
                demo.controller_settings_note = true;
            });
        }
    }
}

/// Regression test for nightjar#256: on TV 960x540 (1080p @ 200% zoom), pressing Right from
/// the first Quick card must move focus to the right-hand card in the same row instead of
/// jumping diagonally up into the Audio tab pill.
#[test]
fn right_arrow_from_first_quick_card_reaches_second_card_not_tab_bar() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.size = vec2(960.0, 540.0);
    demo.settle(&ctx);

    let first_id = ctx.memory(|m| m.focused()).expect("first Quick card focused");
    let first_rect = ctx.read_response(first_id).expect("first card rect").rect;
    assert!(!demo.state.on_tabs, "initial focus starts in Quick page cards, not tabs");

    let right = egui::Event::Key {
        key: Key::ArrowRight,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let _ = demo.frame(&ctx, vec![right]);
    let _ = demo.frame(&ctx, Vec::new());

    let second_id = ctx.memory(|m| m.focused()).expect("second Quick card focused");
    let second_rect = ctx.read_response(second_id).expect("second card rect").rect;
    assert_ne!(second_id, first_id, "Right moved focus off the first card");
    assert!(!demo.state.on_tabs, "Right must not jump onto the tab bar");
    assert_eq!(demo.state.tab, DrawerTab::Quick, "Right must stay on the Quick tab");
    assert!(
        second_rect.left() > first_rect.right() - 1.0
            && (second_rect.center().y - first_rect.center().y).abs() < 4.0,
        "expected sibling card to the right of {first_rect:?}, got {second_rect:?}"
    );
}

/// D-1 regression: every Control Center tab across En, De, Es, Ja renders localized labels with
/// zero raw snake_case row keys (`picture`, `export_statistics`, `controller_audio`) and zero
/// untranslated `"Video encoder load"` or `"Guests"` literals.
#[test]
fn all_control_center_tabs_render_localized_rows_with_no_raw_keys() {
    use crate::strings::Lang;
    for lang in [Lang::En, Lang::De, Lang::Es, Lang::Ja] {
        for tab in DrawerTab::ALL {
            let ctx = context();
            let mut demo = Demo::new();
            demo.lang = Some(lang);
            demo.state.tab = tab;
            demo.picture_switches = true;
            demo.audio_surround_row = true;
            demo.controller_settings_note = true;
            let shapes = demo.settle(&ctx);
            let drawn: Vec<String> = texts(&shapes).into_iter().map(|(t, _)| t).collect();
            for raw in ["picture", "export_statistics", "controller_audio", "Video encoder load", "Guests"] {
                assert!(
                    !drawn.iter().any(|t| t == raw),
                    "{lang:?} {tab:?}: found raw/untranslated label {raw:?} in {drawn:?}"
                );
            }
        }
    }
}

/// D-2 regression: when the Control Center page overflows (e.g. 720x480 Quick or 1280x800 Quick
/// with notice), scroll_fades paints a bottom fade over the scroll viewport and maintains >= 16 px
/// clearance above the footer.
#[test]
fn overflowing_control_center_page_emits_scroll_fade_and_clears_footer() {
    for size in [vec2(720.0, 480.0), vec2(1280.0, 800.0)] {
        let ctx = context();
        let mut demo = Demo::new();
        demo.size = size;
        demo.available.mouse = Some(true);
        demo.available.dvr = Some(true);
        demo.notice = Some("The game started at 1920×1080: the PC could not switch its display to 2560×1440.");
        let shapes = demo.settle(&ctx);

        let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, size));
        let footer_h: f32 = ctx
            .data(|d| d.get_temp(Id::unique("control-center-footer-height")))
            .unwrap_or(108.0);
        let footer_top = g.content.bottom() - footer_h;

        fn walk_fades(shape: &egui::Shape, out: &mut Vec<Rect>) {
            match shape {
                egui::Shape::Vec(list) => list.iter().for_each(|s| walk_fades(s, out)),
                egui::Shape::Mesh(mesh) => {
                    let colors: Vec<Color32> = mesh.vertices.iter().map(|v| v.color).collect();
                    if colors.contains(&Color32::TRANSPARENT)
                        && (colors.contains(&ob::DRAWER_PANEL_FILL) || colors.contains(&ob::GLASS_SOLID_FILL))
                    {
                        out.push(Rect::from_points(
                            &mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>(),
                        ));
                    }
                }
                _ => {}
            }
        }
        let mut fades = Vec::new();
        shapes.iter().for_each(|c| walk_fades(&c.shape, &mut fades));
        assert!(!fades.is_empty(), "{size:?}: expected scroll fade mesh on overflow");
        for fade in &fades {
            assert!(
                fade.bottom() <= footer_top - 16.0 + 0.5,
                "{size:?}: scroll fade {fade:?} must stay >= 16 px above footer_top {footer_top}"
            );
        }
    }
}
