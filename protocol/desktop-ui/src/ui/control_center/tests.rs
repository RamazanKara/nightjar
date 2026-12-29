//! Tests of the Control Center: placement, the modules' grid, stepping with LB/RB, LT/RT and Ctrl+Tab,
//! focus memory, night in every theme, zero stream-time blur, contrast over a white frame, and
//! screenshots.

use super::*;
use crate::menu_style;
use crate::session_page::HostExit;
use crate::shortcuts::Shortcuts;
use crate::stream_menu::{self, Available, Chosen, Leave};
use crate::theme::{self, Look, obsidian_ruby as ob};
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
        split_screen: false,
        suspend: Some(false),
        dvr: None,
        party_audio: false,
        exits: vec![HostExit::End, HostExit::QuitApp],
        ..Default::default()
    }
}

/// The Control Center as the app hosts it, with stand-ins for the rows the app draws.
struct Demo {
    /// Seconds the next frame comes later than usual.
    later: f64,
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
    desktop_demo: bool,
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
    leave: Option<Leave>,
    shown: Shown,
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
            later: 0.0,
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
            desktop_demo: false,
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
            leave: None,
            shown: Shown::default(),
            sides: None,
            video: None,
            textures: Default::default(),
        }
    }

    fn desktop_stream(&mut self, lang: crate::strings::Lang) {
        self.lang = Some(lang);
        self.input = InputSource::Pad(glyphs::Style::Xbox);
        self.available.dvr = Some(false);
        self.desktop_demo = true;
        self.kbps = 110_000;
    }

    fn first_page(&mut self, ctx: &Context, lang: crate::strings::Lang) {
        self.desktop_stream(lang);
        self.available.pc_keyboard = true;
        self.state.set_primary(ctx, true);
    }

    fn dock(&self) -> Dock {
        let gates = Gates {
            stream_dvr: self.available.dvr.is_some(),
            party_audio: self.available.party_audio,
            quick_suspend: self.available.suspend.is_some(),
            ..Gates::default()
        };
        let mut buttons = nightjar_policy::stream_menu::Buttons::default();
        buttons.insert(
            nightjar_policy::stream_menu::Hotkey::Lb,
            nightjar_policy::stream_menu::NO_TILE.into(),
        );
        buttons.insert(
            nightjar_policy::stream_menu::Hotkey::Rb,
            nightjar_policy::stream_menu::NO_TILE.into(),
        );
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
                title: self.sub_page.unwrap_or(if self.desktop_demo { "Desktop · DEMO" } else { "Open World" }),
                line: if self.sub_page.is_some() {
                    "Open World · Living Room PC"
                } else if self.desktop_demo {
                    "20.0 fps · 1 ms RTT · 0.0% loss · AV1"
                } else {
                    "2560 × 1440 · 120 fps · HEVC HDR · 4 ms RTT"
                },
                telemetry_dot: self.sub_page.is_none().then_some([0x45, 0xE0, 0xA0]),
                surface: self.surface,
                input: self.input,
                sub_page: self.sub_page.is_some(),
                side: self.sides.map(|(current, _)| half(self.size, current)),
                sides: self.sides.map(|(_, switch)| switch),
            };
            let (saved, kbps, night_mode, headphone_surround, adaptive_bitrate, keep_bitrate, picture_modes, audio_surround_row, usb_panel, controller_settings_note, notice, host_update, confirm_host_update, sub_page, guests) = (
                &self.saved,
                &mut self.kbps,
                &mut self.night_mode,
                &mut self.headphone_surround,
                &mut self.adaptive_bitrate,
                &mut self.keep_bitrate,
                self.picture_modes,
                self.audio_surround_row,
                self.usb_panel.as_ref(),
                self.controller_settings_note,
                self.notice,
                self.host_update,
                self.confirm_host_update,
                self.sub_page,
                &self.guests,
            );
            let (mut chosen, mut leave) = (None, None);
            let primary = self.state.primary;
            self.shown = show(
                &ctx,
                &mut self.state,
                &dock,
                &frame,
                |ui, tab| {
                    // As the app's page does: it scrolls to the row that takes the focus.
                    crate::gui::follow_focus_under(ui, "control-center-demo", 0.0);
                    let focus_first = ctx.memory(|m| m.focused().is_none());
                    if primary {
                        chosen = stream_menu::primary_cards(
                            ui, &dock, saved, None, focus_first,
                            nightjar_policy::http::HostPlatform::Windows,
                        );
                        return;
                    }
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
                    let gap = cards::GAP - ui.spacing().item_spacing.y;
                    if tab == Module::Quick {
                        if let Some(notice) = notice {
                            cards::notice_row(ui, notice);
                            ui.add_space(gap);
                        }
                        if let Some(ver) = host_update {
                            let title = crate::strings::trf("Update host to {}", &[&ver]);
                            let id = egui::Id::unique("control-center-host-update");
                            let detail = tr("Ends stream and restarts the PC’s streaming app");
                            cards::update_banner(ui, id, &title, detail);
                            ui.add_space(gap);
                        }
                    }
                    let tile = |id: &'static str, icon: glyphs::Icon, label: &'static str, on: Option<bool>| stream_menu::AppTile {
                        id,
                        icon,
                        label,
                        state: on.map(|on| if on { tr("On") } else { tr("Off") }),
                        on,
                        enabled: true,
                    };
                    let own = match tab {
                        _ if !self.desktop_demo => Vec::new(),
                        Module::Quick => vec![tile("screenshot", glyphs::Icon::Image, tr("Screenshot"), None)],
                        Module::Audio => vec![tile("mute_audio", glyphs::Icon::Speaker, tr("Mute audio"), Some(false))],
                        Module::Pc => vec![tile("privacy_curtain", glyphs::Icon::Screen, tr("Privacy curtain"), Some(true))],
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
                        use crate::stream_overlay_widgets::live_bitrate::{Action, Editor};
                        use nightjar_policy::stream_menu::{BitrateEditor, LiveBitrate};
                        let editor = Editor {
                            modes: BitrateEditor::new(picture_modes, *adaptive_bitrate, picture_modes.then_some(*keep_bitrate)),
                            max_kbps: nightjar_policy::bitrate::MAX_BITRATE_KBPS,
                            limit_kbps: 0,
                            waiting: false,
                            busy: false,
                            start: self.bitrate_row,
                        };
                        if let Some(Action::Mode(mode)) = editor.show(ui, kbps, focus_first) {
                            *adaptive_bitrate = mode == LiveBitrate::Auto;
                            *keep_bitrate = mode == LiveBitrate::Keep;
                        }
                        if self.desktop_demo {
                            menu_style::fold(ui, "rate-change", tr("Frame rate"), |_| {});
                            menu_style::fold(ui, "stream-health", tr("Why did my stream stutter?"), |_| {});
                            menu_style::fold(ui, "stream-size", tr("Stream size"), |_| {});
                        }
                    }
                    chosen = stream_menu::tab_cards_for_platform(
                        ui,
                        &dock,
                        tab,
                        saved,
                        None,
                        focus_first && ctx.memory(|m| m.focused().is_none()),
                        nightjar_policy::http::HostPlatform::Windows,
                        &app,
                    );
                    if tab == Module::Picture {
                        if self.desktop_demo {
                            menu_style::caption(ui, tr("Active monitor"));
                            for (n, name) in ["LG UltraGear OLED · 2560 × 1440", "Dell 4K Studio · 3840 × 2160"].into_iter().enumerate() {
                                let state = (n == 0).then(|| tr("Active"));
                                cards::option(ui, Id::unique(("monitor", n)), name, state, n == 0);
                            }
                        }
                        cards::status_row(ui, tr("Video encoder"), "62%");
                    }
                    if tab == Module::Audio && self.desktop_demo {
                        let mut volume = 75u32;
                        cards::wide(ui, glyphs::Icon::Speaker, tr("Stream volume"), None, |ui| {
                            theme::column_slider(ui, &mut volume, 0..=100, 5.0, theme::percent, |rail| rail, |field| field.suffix("%"));
                        });
                    }
                    if tab == Module::Clips && self.desktop_demo {
                        stream_menu::dvr::notes(ui, &[(
                            rubylight_protocol::stream_dvr::Op::SaveClip,
                            tr("Save clip"),
                            tr("Instant Replay is turned off on the host PC. Turn on “Instant replay & clips” in the host PC’s settings to save clips."),
                            false,
                            true,
                        )]);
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
                                    menu_style::switch(ui, glyphs::Icon::Speaker, tr("Night mode"), night_mode);
                                    if audio_surround_row {
                                        menu_style::switch(ui, glyphs::Icon::Speaker, tr("Headphone surround"), headphone_surround);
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
                                    menu_style::lead(ui, stream_menu::card_id("help"), tr(HELP), None, Some(crate::shortcuts::Action::StreamShortcuts));
                                }
                                "usb_devices" => {
                                    if let Some(panel) = usb_panel {
                                        let id = ui.make_persistent_id("usb");
                                        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                                            .store(ui.ctx());
                                        menu_style::fold(ui, "usb", tr("USB devices"), |ui| {
                                            crate::stream_overlay_widgets::usb_show(ui, panel);
                                        });
                                    } else {
                                        menu_style::fold(ui, "usb", tr("USB devices"), |_| {});
                                    }
                                }
                                "controller_settings" => {
                                    if controller_settings_note {
                                        menu_style::note(ui, tr("Opening controller settings leaves the stream; the game keeps running on the PC."));
                                        menu_style::action(ui, glyphs::Icon::Controller, tr("Leave and open controller settings"), None);
                                    } else {
                                        menu_style::lead(ui, stream_menu::card_id("controller_settings"), tr("Controller settings"), None, None);
                                    }
                                }
                                "session" => {
                                    menu_style::action(ui, glyphs::Icon::More, tr("Session and graphics"), None);
                                }
                                "guests" => {
                                    crate::stream_overlay_widgets::show_guests(
                                        ui,
                                        guests,
                                        !guests.guests.is_empty(),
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
                },
                |ui| leave = (sub_page != Some(HELP)).then(|| stream_menu::dock_footer(ui, &dock, Some(if matches!(self.input, InputSource::Pad(_)) { "B" } else { "Esc" }))).flatten(),
            );
            self.chosen = chosen;
            self.leave = leave;
        });
        self.textures
            .append(std::mem::take(&mut output.textures_delta));
        output.shapes
    }

    /// Frames until the layout rests (the footer's height is one frame late) and what comes in is there.
    fn settle(&mut self, ctx: &Context) -> Vec<egui::epaint::ClippedShape> {
        self.frame(ctx, Vec::new());
        self.later = f64::from(spring::GLIDE_SECONDS);
        for _ in 0..2 {
            self.frame(ctx, Vec::new());
        }
        self.frame(ctx, Vec::new())
    }

    /// Walk the Quick tab as a controller does and let each scroll finish.
    fn down_to_return(&mut self, ctx: &Context) {
        ctx.global_style_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::none());
        self.settle(ctx);
        let page = self.state.page_area.unwrap();
        for _ in 0..16 {
            self.frame(ctx, key(Key::ArrowDown, Modifiers::NONE));
            self.settle(ctx);
            let current = ctx.read_response(focused(ctx).unwrap()).unwrap();
            if current.interact_rect.is_positive() && current.rect.top() > page.bottom() {
                assert!(current.rect.height() >= tokens::LAYOUT_TOUCH_MIN);
                return;
            }
            assert!(
                page.expand(0.5)
                    .contains_rect(current.rect.expand2(vec2(0.0, 6.0))),
                "focused row {:?} or its ring is cut off in {page:?}",
                current.rect
            );
        }
        panic!("Down did not reach Return to stream");
    }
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

#[test]
fn the_panel_floats_at_the_right_edge_and_its_content_has_the_whole_width() {
    let window = |w: f32, h: f32| geometry(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h)));
    let wide = window(1280.0, 800.0);
    assert_eq!(wide.placement, Placement::Dock);
    assert_eq!(
        (wide.panel.width(), wide.panel.right(), wide.panel.height()),
        (tokens::SIZE_CONTROL_CENTER_WIDTH, 1268.0, 776.0),
        "12 points from the window's edges"
    );
    assert_eq!(
        wide.content.width(),
        tokens::SIZE_CONTROL_CENTER_WIDTH - 2.0 * MARGIN,
        "the whole width goes to the modules and their page"
    );
    let small = window(720.0, 480.0);
    assert_eq!(
        (small.placement, small.panel.width()),
        (Placement::Dock, tokens::SIZE_CONTROL_CENTER_WIDTH_COMPACT)
    );
    let tall = window(480.0, 900.0);
    assert_eq!(tall.placement, Placement::Sheet);
    assert_eq!((tall.panel.width(), tall.panel.bottom()), (456.0, 868.0));
    assert!(tall.panel.top() > 200.0);
    assert_eq!(window(540.0, 400.0).placement, Placement::Dock);
    assert_eq!(window(300.0, 200.0).panel.width(), 276.0);
    assert!(!wide.compact && small.compact && !tall.compact);
}

#[test]
fn the_first_page_fits_without_scrolling_and_has_no_module_tabs() {
    for size in [
        vec2(393.0, 852.0),
        vec2(960.0, 540.0),
        vec2(1280.0, 720.0),
        vec2(1280.0, 800.0),
        vec2(1920.0, 1080.0),
    ] {
        let ctx = context();
        let mut demo = Demo::new();
        demo.size = size;
        demo.first_page(&ctx, crate::strings::Lang::De);
        demo.settle(&ctx);
        let page = demo.state.page_area.unwrap();
        for id in ["pc_keyboard", "bitrate", "suspend_game", "more"] {
            let card = ctx.read_response(stream_menu::card_id(id)).unwrap();
            assert!(card.rect.height() >= tokens::LAYOUT_TOUCH_MIN);
            assert!(
                page.expand(0.5).contains_rect(card.rect),
                "{id} in {size:?}: {:?} outside {page:?}",
                card.rect
            );
        }
        assert!(ctx.read_response(tab_id(Module::Quick)).is_none());
        let more = ctx.read_response(stream_menu::card_id("more")).unwrap();
        let docked = placed(&ctx).placement == Placement::Dock;
        if docked {
            assert!(
                page.bottom() - more.rect.bottom() <= FOOTER_GAP,
                "empty space below More at {size:?}: {page:?} vs {:?}",
                more.rect
            );
        }
        demo.down_to_return(&ctx);
        demo.state.set_primary(&ctx, false);
        demo.settle(&ctx);
        assert!(ctx.read_response(tab_id(Module::Quick)).is_some());
        if docked {
            assert_eq!(panel(&ctx).bottom(), size.y - FLOAT);
        }
    }
}

#[test]
fn german_tv_quick_keeps_the_focused_row_and_pinned_actions_in_view() {
    for size in [vec2(960.0, 540.0), vec2(720.0, 480.0)] {
        let ctx = context();
        let mut demo = Demo::new();
        demo.size = size;
        demo.desktop_stream(crate::strings::Lang::De);
        let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, size));
        assert_eq!(g.panel.width(), tokens::SIZE_CONTROL_CENTER_WIDTH_COMPACT);
        demo.down_to_return(&ctx);
        let shapes = demo.settle(&ctx);
        let page = demo.state.page_area.unwrap();
        for tab in demo_modules(&demo) {
            let hit = ctx.read_response(tab_id(tab)).unwrap().rect;
            assert!(
                hit.width().min(hit.height()) >= tokens::LAYOUT_TOUCH_MIN,
                "{tab:?}: {hit:?}"
            );
            assert!(hit.bottom() <= page.top());
        }
        for label in ["Hilfe", "Zurück zum Stream", "Verlassen", "Spiel beenden"] {
            let text = shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => Some(t),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            let bounds = text.visual_bounding_rect();
            assert!(
                !text.galley.elided && g.content.contains_rect(bounds),
                "{label}: {bounds:?}"
            );
            if label == "Hilfe" {
                assert_eq!(text.galley.rows.len(), 1);
                assert!(page.contains_rect(bounds));
            } else {
                assert!(bounds.top() > page.bottom());
            }
        }
    }
}

#[test]
fn the_grid_shows_the_modules_that_have_something() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.available.dvr = Some(false);
    demo.settle(&ctx);
    let place = |tab: Module| ctx.read_response(tab_id(tab)).expect("a module").rect;
    // Every module but split screen's, which only a stream another PC can join has.
    let modules = demo_modules(&demo);
    assert_eq!(modules, Module::ALL[..8]);
    let [first, second] = [&modules[..4], &modules[4..]];
    for row in [first, second] {
        for pair in row.windows(2) {
            let (a, b) = (place(pair[0]), place(pair[1]));
            assert!(
                a.top() == b.top() && a.right() <= b.left() + 0.5,
                "{pair:?}"
            );
        }
    }
    assert!(place(first[0]).bottom() <= place(second[0]).top() + 0.5);

    // A plain stream shows neither Audio nor what else it has nothing for.
    let (ctx, mut plain) = (context(), Demo::new());
    plain.available = Available {
        overlay: true,
        quality: true,
        controller_settings: true,
        ..Default::default()
    };
    plain.settle(&ctx);
    let shown: Vec<Module> = Module::ALL
        .into_iter()
        .filter(|tab| ctx.read_response(tab_id(*tab)).is_some())
        .collect();
    assert_eq!(
        shown,
        [
            Module::Quick,
            Module::Picture,
            Module::Controller,
            Module::Power
        ]
    );
}

#[test]
fn split_screen_has_its_own_module_at_the_end_that_the_triggers_reach() {
    let ctx = context();
    let mut demo = split(Side::First);
    demo.settle(&ctx);
    assert_eq!(demo_modules(&demo).last(), Some(&Module::Split));
    for _ in 0..Module::ALL.len() + 1 {
        demo.state.request_step(true);
        demo.frame(&ctx, Vec::new());
    }
    assert_eq!(demo.state.tab, Module::Split);
    let shapes = demo.settle(&ctx);
    let all = texts(&shapes);
    for row in ["Who plays where", "Leave"] {
        assert!(all.iter().any(|(t, _)| t == row), "{row}: {all:?}");
    }
    demo.state.request_step(false);
    demo.frame(&ctx, Vec::new());
    assert_eq!(demo.state.tab, Module::Power);
    // A stream that is not split, with no PC to add, has no such module.
    assert!(!demo_modules(&Demo::new()).contains(&Module::Split));
}

#[test]
fn the_switch_asks_for_the_other_side_by_click_f6_and_left_stick() {
    let ctx = context();
    let mut demo = split(Side::First);
    demo.settle(&ctx);
    assert_eq!(demo.shown.side, None);
    let pill = ctx.read_response(side_id(Side::Second)).unwrap().rect;
    for events in click(pill.center()) {
        demo.frame(&ctx, events);
    }
    assert_eq!(demo.shown.side, Some(Side::Second), "a click on its pill");
    show_side(&mut demo, Side::Second);
    demo.settle(&ctx);
    assert_eq!(demo.shown.side, None, "asked once");
    demo.frame(&ctx, key(Key::F6, Modifiers::NONE));
    assert_eq!(demo.shown.side, Some(Side::First), "F6");
    demo.state.request_other_side();
    demo.frame(&ctx, Vec::new());
    assert_eq!(demo.shown.side, Some(Side::First), "the left stick's click");
    // A page over the modules is this side's own.
    demo.sub_page = Some("Shortcuts");
    demo.state.request_other_side();
    demo.frame(&ctx, key(Key::F6, Modifiers::NONE));
    assert_eq!(demo.shown.side, None);
}

#[test]
fn the_switch_keeps_the_tab_and_the_selection_as_the_sides_swap_under_it() {
    let ctx = context();
    let mut demo = split(Side::First);
    demo.state.select(&ctx, Module::Picture);
    demo.settle(&ctx);
    demo.frame(&ctx, key(Key::ArrowUp, Modifiers::NONE));
    demo.settle(&ctx);
    for _ in 0..4 {
        if focused(&ctx).is_some_and(|id| Side::BOTH.map(side_id).contains(&id)) {
            break;
        }
        demo.frame(&ctx, key(Key::ArrowUp, Modifiers::NONE));
        demo.settle(&ctx);
    }
    let on = focused(&ctx).expect("a selection");
    assert!(
        Side::BOTH.map(side_id).contains(&on),
        "Up from the modules reaches the switch"
    );
    // As the app does it: this side's pages end, the other side's begin.
    demo.state.closed();
    show_side(&mut demo, Side::Second);
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, Module::Picture);
    assert_eq!(focused(&ctx), Some(on), "the selection stays");
    // Left and right move between the sides.
    let target = Side::BOTH.map(side_id).into_iter().find(|id| *id != on);
    let way = if on == side_id(Side::First) {
        Key::ArrowRight
    } else {
        Key::ArrowLeft
    };
    demo.frame(&ctx, key(way, Modifiers::NONE));
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), target);
}

#[test]
fn party_mix_card_reaches_audio_tab_only_behind_its_gate() {
    let ctx = context();
    let mut demo = Demo::new();
    let on_audio = |demo: &Demo| {
        let dock = demo.dock();
        let page = dock.page(Module::Audio).expect("Audio has a page");
        page.cards.iter().any(|cell| {
            matches!(cell, nightjar_policy::stream_menu::Cell::Tile { id, .. } if *id == "party_mix")
        })
    };
    assert!(!on_audio(&demo), "off by default");

    demo.available.party_audio = true;
    assert!(on_audio(&demo));
    demo.state.select(&ctx, Module::Audio);
    let shapes = demo.settle(&ctx);
    let all = texts(&shapes);
    assert!(
        all.iter().any(|(text, _)| text == "Party audio"),
        "Audio draws Party audio: {all:?}"
    );
}

#[test]
fn opening_puts_the_focus_on_the_first_card_and_up_reaches_the_modules() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    assert_eq!(
        focused(&ctx),
        Some(stream_menu::card_id("controller_mouse")),
        "A right after opening never leaves the stream"
    );
    demo.frame(&ctx, key(Key::ArrowUp, Modifiers::NONE));
    demo.settle(&ctx);
    assert_eq!(
        focused(&ctx),
        Some(tab_id(Module::Quick)),
        "Up from the first row lands on the chosen module"
    );
    assert_eq!(demo.state.tab, Module::Quick);
    // Moving right along the modules turns to Picture at once.
    demo.frame(&ctx, key(Key::ArrowRight, Modifiers::NONE));
    demo.settle(&ctx);
    assert_eq!(
        (focused(&ctx), demo.state.tab),
        (Some(tab_id(Module::Picture)), Module::Picture)
    );
    // Moving down enters the Picture page while keeping Picture selected.
    demo.frame(&ctx, key(Key::ArrowDown, Modifiers::NONE));
    demo.settle(&ctx);
    let on_page = focused(&ctx).expect("Down goes into the page");
    assert!(Module::ALL.iter().all(|tab| tab_id(*tab) != on_page));
    assert_eq!(demo.state.tab, Module::Picture, "and the module stays");
}

/// Right goes past the end of the first row to the second, Down never turns the page, and Up from the
/// second row goes to the module above.
#[test]
fn the_arrows_walk_every_module_and_down_enters_the_page() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.available.dvr = Some(false);
    demo.settle(&ctx);
    let press = |demo: &mut Demo, k: Key| {
        demo.frame(&ctx, key(k, Modifiers::NONE));
        demo.settle(&ctx);
    };
    press(&mut demo, Key::ArrowUp);
    for tab in &demo_modules(&demo)[1..] {
        press(&mut demo, Key::ArrowRight);
        assert_eq!((focused(&ctx), demo.state.tab), (Some(tab_id(*tab)), *tab));
    }
    press(&mut demo, Key::ArrowRight);
    assert_eq!(demo.state.tab, Module::Power, "it stops at the end");
    press(&mut demo, Key::ArrowUp);
    assert_eq!(demo.state.tab, Module::Clips, "the one above Power");
    press(&mut demo, Key::ArrowLeft);
    assert_eq!(demo.state.tab, Module::Audio);
    press(&mut demo, Key::ArrowDown);
    assert_eq!(demo.state.tab, Module::Audio, "Down turned the page");
    let on_page = focused(&ctx).expect("Down goes into the page");
    assert!(Module::ALL.iter().all(|tab| tab_id(*tab) != on_page));
    press(&mut demo, Key::ArrowUp);
    assert_eq!(
        (focused(&ctx), demo.state.tab),
        (Some(tab_id(Module::Audio)), Module::Audio),
        "Up from the page lands on its own module"
    );
}

#[test]
fn ctrl_tab_and_bumpers_or_triggers_step_through_the_modules_and_stop_at_the_ends() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    demo.frame(&ctx, key(Key::Tab, Modifiers::CTRL));
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, Module::Picture);
    assert!(
        focused(&ctx).is_some(),
        "the focus is not lost with the page"
    );
    demo.frame(&ctx, key(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT));
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, Module::Quick);
    assert_eq!(
        focused(&ctx),
        Some(stream_menu::card_id("controller_mouse"))
    );
    // Bumpers/triggers ask through the state; before Quick there is nothing.
    demo.state.request_step(false);
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, Module::Quick);
    for _ in 0..Module::ALL.len() + 2 {
        demo.state.request_step(true);
        demo.frame(&ctx, Vec::new());
    }
    assert_eq!(
        demo.state.tab,
        Module::Power,
        "Power is where stepping stops"
    );
    // A sub-page holds the active tab while bumpers/triggers rest.
    demo.sub_page = Some("Shortcuts");
    demo.state.request_step(false);
    demo.frame(&ctx, key(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT));
    assert_eq!(demo.state.tab, Module::Power);
}

#[test]
fn the_header_says_how_the_stream_runs_and_only_picture_has_the_bitrate() {
    let ctx = context();
    let mut demo = Demo::new();
    let shapes = demo.settle(&ctx);
    let all = texts(&shapes);
    assert!(
        all.iter()
            .any(|(text, _)| text == "2560 × 1440 · 120 fps · HEVC HDR · 4 ms RTT"),
        "live telemetry header shown: {all:?}"
    );
    for tab in Module::ALL {
        demo.state.select(&ctx, tab);
        let all = texts(&demo.settle(&ctx));
        let expected = usize::from(tab == Module::Picture);
        let headings = all.iter().filter(|(text, _)| text == "Bitrate").count();
        // The editable number and its fixed suffix are separate pieces of text.
        let rates = all
            .windows(2)
            .filter(|pair| pair[0].0 == "40" && pair[1].0 == " Mbps")
            .count();
        assert_eq!(headings, expected, "{tab:?}: {all:?}");
        assert_eq!(rates, expected, "{tab:?}: {all:?}");
    }
}

/// The ring around Return to stream stays clear of the ways out under it.
#[test]
fn the_ring_around_return_to_stream_touches_nothing() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.down_to_return(&ctx);
    let back = ctx.read_response(focused(&ctx).unwrap()).unwrap().rect;
    let out: Vec<Rect> = texts_at(&demo.settle(&ctx))
        .into_iter()
        .filter(|(text, _)| ["Leave", "Quit game"].contains(&text.as_str()))
        .map(|(_, rect)| rect)
        .collect();
    assert_eq!(out.len(), 2);
    let reach = glass::focus_reach(&ctx);
    for words in out {
        let top = words.center().y - tokens::LAYOUT_TOUCH_MIN / 2.0;
        assert!(
            top - back.bottom() >= reach + 3.0,
            "{back:?} with a ring of {reach} over a button at {top}"
        );
    }
}

/// Reconnect, End session and the clipboard actions are done at once, so they are tiles; what opens
/// more keeps its row.
#[test]
fn what_is_done_at_once_is_a_tile() {
    let ctx = context();
    let mut demo = Demo::new();
    for (module, ids) in [
        (Module::Power, ["reconnect", "end_host_session"]),
        (Module::Pc, ["clipboard_send", "clipboard_receive"]),
    ] {
        demo.state.select(&ctx, module);
        demo.settle(&ctx);
        for id in ids {
            let tile = ctx.read_response(stream_menu::card_id(id)).expect(id);
            assert_eq!(tile.rect.height(), cards::CARD_H, "{id}");
        }
    }
    for id in ["usb_devices", "controller_settings", "help", "picture"] {
        assert!(stream_menu::row_tile(id).is_none(), "{id}");
    }
}

/// The controller's A is Enter. Choosing one mode returns to the picker,
/// and opening or cancelling it leaves a non-step bitrate alone.
#[test]
fn one_live_bitrate_picker_takes_the_pad_from_auto_to_manual_and_keep() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.state.tab = Module::Picture;
    demo.picture_modes = true;
    demo.adaptive_bitrate = true;
    demo.keep_bitrate = false;
    demo.kbps = 12_345;
    let all = texts(&demo.settle(&ctx));
    assert_eq!(all.iter().filter(|(s, _)| s == "Bitrate").count(), 1);
    assert!(all.iter().any(|(s, _)| s == "Auto"));
    assert!(
        !all.iter()
            .any(|(s, _)| s == "Automatic bitrate" || s == "Keep my bitrate")
    );
    let picker = focused(&ctx).unwrap();
    let press = |demo: &mut Demo, k| {
        demo.frame(&ctx, key(k, Modifiers::NONE));
        demo.settle(&ctx);
    };
    for (down, auto, keep) in [(1, false, false), (2, false, true), (0, true, false)] {
        press(&mut demo, Key::Enter);
        assert!(egui::ComboBox::is_open(&ctx, picker));
        for _ in 0..down {
            press(&mut demo, Key::ArrowDown);
        }
        press(&mut demo, Key::Enter);
        assert_eq!((demo.adaptive_bitrate, demo.keep_bitrate), (auto, keep));
        assert_eq!(focused(&ctx), Some(picker));
    }
    press(&mut demo, Key::Enter);
    press(&mut demo, Key::ArrowDown);
    press(&mut demo, Key::Escape);
    assert_eq!(focused(&ctx), Some(picker));
    assert!(demo.adaptive_bitrate && !demo.keep_bitrate);
    assert_eq!(demo.kbps, 12_345);
    assert!(!crate::stream_overlay_widgets::take_pending_bitrate_slider(
        &ctx
    ));
}

#[test]
fn tapping_auto_on_a_compact_panel_cancels_the_previous_slider_step() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.size = vec2(720.0, 480.0);
    demo.state.tab = Module::Picture;
    demo.picture_modes = true;
    demo.keep_bitrate = false;
    demo.settle(&ctx);
    for k in [Key::ArrowDown, Key::ArrowRight] {
        demo.frame(&ctx, key(k, Modifiers::NONE));
        demo.settle(&ctx);
    }
    assert!(demo.kbps > 40_000, "the D-pad moved the live slider");
    for word in ["Manual", "Auto"] {
        let all = texts_at(&demo.settle(&ctx));
        let (_, at) = all
            .iter()
            .find(|(s, _)| s == word)
            .unwrap_or_else(|| panic!("{word} missing from {all:?}"));
        for events in click(at.center()) {
            demo.frame(&ctx, events);
        }
    }
    demo.settle(&ctx);
    assert!(demo.adaptive_bitrate && !demo.keep_bitrate);
    assert!(!crate::stream_overlay_widgets::take_pending_bitrate_slider(
        &ctx
    ));
}

/// A row right under the bitrate that says what it did once pressed keeps its place and the focus.
#[test]
fn a_row_under_the_bitrate_keeps_the_focus_when_its_words_change() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.state.tab = Module::Picture;
    demo.bitrate_row = Some("Start with this bitrate from now on");
    demo.settle(&ctx);
    ctx.memory_mut(|m| m.request_focus(tab_id(Module::Picture)));
    demo.settle(&ctx);
    // The slider first, then the row.
    let mut walked = Vec::new();
    for _ in 0..2 {
        demo.frame(&ctx, key(Key::ArrowDown, Modifiers::NONE));
        demo.settle(&ctx);
        walked.push(focused(&ctx).expect("a row"));
    }
    let row = ctx.read_response(walked[1]).expect("the row").rect;
    let slider = ctx.read_response(walked[0]).expect("the slider").rect;
    assert!(row.height() >= tokens::LAYOUT_TOUCH_MIN && row.top() >= slider.bottom());
    assert!(row.top() - slider.bottom() < tokens::LAYOUT_TOUCH_MIN / 2.0);
    demo.bitrate_row = Some("The next stream starts with 60 Mbps");
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(walked[1]));
    assert_eq!(ctx.read_response(walked[1]).expect("the row").rect, row);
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
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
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
    assert_eq!(demo.state.tab, Module::Audio, "the tab is kept");
    assert!(focused(&ctx).is_some(), "something has the focus again");
}

#[test]
fn a_way_out_that_had_the_focus_does_not_get_it_back_when_it_opens_again() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    let bottom = |ctx: &Context| {
        focused(ctx)
            .and_then(|id| ctx.read_response(id))
            .map_or(0.0, |r| r.rect.top())
    };
    for _ in 0..40 {
        if bottom(&ctx) > 800.0 - 140.0 {
            break;
        }
        demo.frame(&ctx, key(Key::Tab, Modifiers::NONE));
    }
    assert!(bottom(&ctx) > 800.0 - 140.0, "the focus reached the footer");
    demo.state.closed();
    for _ in 0..2 {
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
    }
    demo.settle(&ctx);
    assert_eq!(
        focused(&ctx),
        Some(stream_menu::card_id("controller_mouse")),
        "A right after opening never leaves the stream"
    );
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
fn the_footer_stays_under_every_module_with_one_control_in_dangers_tone() {
    let ctx = context();
    let mut demo = Demo::new();
    for tab in Module::ALL {
        demo.state.select(&ctx, tab);
        let texts = texts(&demo.settle(&ctx));
        for label in ["Return to stream", "Leave", "Quit game"] {
            assert_eq!(
                texts.iter().filter(|(text, _)| text == label).count(),
                1,
                "{label} on {tab:?}"
            );
        }
        let red = texts
            .iter()
            .filter(|(_, ink)| *ink == *theme::ERROR || *ink == *theme::ON_ERROR_CONTAINER)
            .map(|(text, _)| text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(red, ["Quit game"], "the one red control on {tab:?}");
    }
    demo.settle(&ctx);
    assert_eq!(demo.leave, None);
}

/// The panel is night whatever the theme; high contrast is solid black with a 2 px rim.
#[test]
fn the_control_center_is_night_in_every_theme_and_black_in_high_contrast() {
    let frame_in = |look: Look| {
        theme::own_look(look);
        let ctx = Context::default();
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);
        let mut demo = Demo::new();
        demo.state.tab = Module::Audio;
        let inks = texts(&demo.settle(&ctx));
        (inks, paint(&ctx, &mut demo))
    };
    let (night, night_canvas) = frame_in(Look::Night);
    assert!(
        night
            .iter()
            .any(|(text, ink)| text == "Open World" && *ink == ob::DRAWER_LABEL)
    );
    let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0)));
    let spots = [
        g.content.center(),
        g.content.left_top() + vec2(40.0, 140.0),
        pos2(200.0, 400.0),
    ];
    for look in [Look::Day, Look::Oled] {
        let (inks, canvas) = frame_in(look);
        assert_eq!(inks, night, "{look:?}: every label keeps its night ink");
        for spot in spots {
            let (a, b) = (
                canvas.pixel(spot.x as usize, spot.y as usize),
                night_canvas.pixel(spot.x as usize, spot.y as usize),
            );
            assert!(
                a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.004),
                "{look:?} at {spot:?}: {a:?} is not night's {b:?}"
            );
        }
    }
    let (high, canvas) = frame_in(Look::HighContrast);
    assert!(
        high.iter()
            .any(|(text, ink)| text == "Open World" && *ink == Color32::WHITE)
    );
    let empty = g.content.center_bottom() - vec2(0.0, 160.0);
    let black = canvas.pixel(empty.x as usize, empty.y as usize);
    assert!(
        black[..3].iter().all(|c| *c < 0.004),
        "high contrast is solid black: {black:?}"
    );
    let rim = canvas.pixel(g.panel.left() as usize + 1, 400);
    assert!(
        rim[..3].iter().all(|c| *c > 0.5),
        "with a bright rim: {rim:?}"
    );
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
    let white = ctx.load_texture(
        "white",
        egui::ColorImage::filled([4, 4], Color32::WHITE),
        egui::TextureOptions::LINEAR,
    );
    let mut demo = Demo::new();
    demo.video = Some((white.id(), Color32::WHITE));
    demo.state.tab = Module::Audio;
    let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, demo.size));
    for surface in [Surface::Solid, Surface::Baked, Surface::Blurred] {
        demo.surface = surface;
        let canvas = paint(&ctx, &mut demo);
        let spot = g.content.center_bottom() - vec2(0.0, 160.0);
        let seen = canvas.pixel(spot.x as usize, spot.y as usize);
        assert!(
            seen[..3].iter().all(|c| *c < 0.004),
            "{surface:?} at {spot:?}: {seen:?}"
        );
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
    assert!(
        shapes
            .iter()
            .all(|s| !matches!(s.shape, egui::Shape::Callback(_))),
        "no blur boundary callback"
    );
    assert!(
        shapes.iter().all(|s| !matches!(&s.shape, egui::Shape::Mesh(m) if m.texture_id == crate::live_glass::LIVE_BACKDROP)),
        "never samples LIVE_BACKDROP"
    );
}

/// Over a white frame, the worst there is, both labels keep >= 4.5:1 contrast on the panel.
#[test]
fn the_labels_keep_their_contrast_over_a_white_frame() {
    let ctx = context();
    crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
    let white = ctx.load_texture(
        "white",
        egui::ColorImage::filled([4, 4], Color32::WHITE),
        egui::TextureOptions::LINEAR,
    );
    let mut demo = Demo::new();
    demo.video = Some((white.id(), Color32::WHITE));
    let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, demo.size));
    let spots = [
        (Module::Audio, g.content.center_bottom() - vec2(0.0, 160.0)),
        (Module::Quick, g.content.left_top() + vec2(100.0, 115.0)),
    ];
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance =
        |rgb: [f32; 3]| 0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2]);
    let ink = |c: Color32| {
        luminance([
            f32::from(c.r()) / 255.0,
            f32::from(c.g()) / 255.0,
            f32::from(c.b()) / 255.0,
        ])
    };
    for (tab, spot) in spots {
        demo.state.tab = tab;
        let seen = paint(&ctx, &mut demo).pixel(spot.x as usize, spot.y as usize);
        let under = luminance([seen[0], seen[1], seen[2]]);
        for (name, label) in [
            ("label", ob::DRAWER_LABEL),
            ("secondary label", ob::DRAWER_LABEL_SECONDARY),
        ] {
            let ratio = (ink(label) + 0.05) / (under + 0.05);
            assert!(
                ratio >= 4.5,
                "the {name} at {tab:?}: {ratio:.2}:1 over {seen:?}"
            );
        }
    }
}

#[test]
fn columns_are_even_until_a_name_needs_more_and_never_wider_than_the_panel() {
    assert_eq!(
        cell_widths(&[40.0, 60.0, 50.0, 40.0], 4, 360.0),
        vec![90.0; 4]
    );
    // A name too long for a quarter takes what it needs; the others share the rest.
    let shared = cell_widths(&[40.0, 100.0, 50.0, 40.0, 30.0, 90.0], 4, 360.0);
    assert!((shared.iter().sum::<f32>() - 360.0).abs() < 0.01);
    assert!(
        shared[1] >= 100.0 + 2.0 * CELL_AIR && shared[0] == shared[3],
        "{shared:?}"
    );
    for (names, room) in [
        (&[200.0, 40.0, 40.0, 200.0][..], 280.0),
        (&[90.0, 90.0, 90.0, 200.0][..], 160.0),
    ] {
        let got = cell_widths(names, 4, room);
        assert!((got.iter().sum::<f32>() - room).abs() < 0.05, "{got:?}");
        assert!(got.iter().all(|w| *w > 15.0), "a module starves: {got:?}");
    }
    assert_eq!([1, 4, 5, 6, 7, 8, 9].map(columns), [1, 4, 3, 3, 4, 4, 3]);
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

/// Issue #217 regression: in Spanish, German, and Japanese across both standard (408 px) and
/// compact (352 px) panels, all modules, the bitrate picker and long audio switches, open USB devices fold,
/// and controller settings note stay strictly within the panel bounds without clipping or overlap.
#[test]
fn spanish_german_and_japanese_control_center_tabs_and_rows_stay_inside_panel() {
    use crate::strings::Lang;
    for lang in [Lang::Es, Lang::De, Lang::Ja] {
        for size in [vec2(1280.0, 800.0), vec2(720.0, 480.0)] {
            let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, size));
            for tab in Module::ALL {
                let ctx = context();
                let mut demo = split(Side::Second);
                demo.size = size;
                demo.lang = Some(lang);
                demo.state.tab = tab;
                demo.picture_modes = true;
                demo.audio_surround_row = true;
                demo.night_mode = false;
                demo.usb_panel = Some(sample_usb_panel());
                demo.controller_settings_note = true;
                demo.available.dvr = Some(false);
                demo.guests = sample_guests();
                let shapes = demo.settle(&ctx);

                // Every module stays inside `g.content`, each row in order and none over another.
                let modules = demo_modules(&demo);
                let per_row = columns(modules.len());
                let mut prev_right = g.content.left();
                for (n, pill_tab) in modules.into_iter().enumerate() {
                    let pill = ctx.read_response(tab_id(pill_tab)).expect("a module").rect;
                    if n % per_row == 0 {
                        prev_right = g.content.left();
                    }
                    assert!(
                        pill.left() >= prev_right - 0.5,
                        "{lang:?} {size:?}: {pill_tab:?} overlaps the one before: {pill:?}"
                    );
                    assert!(
                        pill.right() <= g.content.right() + 0.5,
                        "{lang:?} {size:?}: {pill_tab:?} leaves the panel: {pill:?} in {:?}",
                        g.content
                    );
                    prev_right = pill.right();
                }

                // Every drawn text bounding rect stays inside the drawer panel horizontally.
                let drawn = texts_at(&shapes);
                assert!(
                    !drawn.is_empty(),
                    "{lang:?} {size:?} {tab:?}: expected text shapes"
                );
                // An empty text has no bounds.
                for (text, bounds) in drawn.iter().filter(|(text, _)| !text.is_empty()) {
                    assert!(
                        bounds.left() >= g.panel.left() - 1.0
                            && bounds.right() <= g.panel.right() + 1.0,
                        "{lang:?} {size:?} {tab:?}: text {text:?} overflowed panel {:?}: {bounds:?}",
                        g.panel
                    );
                }
            }
        }
    }
}

fn shoot(
    dir: &std::path::Path,
    name: &str,
    size: (f32, f32, f32),
    look: Look,
    bright: bool,
    set: impl FnOnce(&mut Demo, &Context),
) {
    theme::own_look(look);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
    let art = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../app/src/debug/assets/demo/art/3.jpg");
    let art = image::load_from_memory(&std::fs::read(art).expect("the demo cover"))
        .expect("a JPEG")
        .to_rgba8();
    let mut pixels = egui::ColorImage::from_rgba_unmultiplied(
        [art.width() as usize, art.height() as usize],
        &art,
    );
    for pixel in &mut pixels.pixels {
        let lift = |c: u8| {
            if bright {
                150 + (u16::from(c) * 105 / 255) as u8
            } else {
                (u16::from(c) * 70 / 255) as u8
            }
        };
        *pixel = Color32::from_rgb(lift(pixel.r()), lift(pixel.g()), lift(pixel.b()));
    }
    let video = ctx.load_texture("video", pixels, egui::TextureOptions::LINEAR);
    let mut demo = Demo::new();
    (demo.size, demo.ppp) = (vec2(size.0, size.1), size.2);
    demo.video = Some((video.id(), Color32::WHITE));
    demo.surface = Surface::Baked;
    set(&mut demo, &ctx);
    paint(&ctx, &mut demo).save(&dir.join(format!("{name}.png")));
    theme::own_palette();
}

/// Loads `NIGHTJAR_SHOTS_JA_FONT`: headless rendering has no OS font loader.
fn japanese_font(ctx: &Context) {
    let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
        return;
    };
    let face = egui::FontData::from_owned(std::fs::read(path).unwrap());
    theme::fonts_for(ctx, crate::strings::Lang::En);
    ctx.data_mut(|d| d.insert_temp(theme::fonts_key(), crate::strings::Lang::Ja));
    ctx.set_fonts(theme::definitions(theme::SystemFonts {
        regular: Some(face.clone()),
        semibold: Some(face),
        ..Default::default()
    }));
}

/// Every module in the sizes, looks and languages that press it the most:
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib every_module_screenshots -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn every_module_screenshots() {
    use crate::strings::Lang::{De, En, Ja};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let japanese = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT").is_some();
    for (name, size, look, lang, bright) in [
        ("de-720", (1280.0, 720.0, 1.0), Look::Night, De, false),
        ("de-tv", (960.0, 540.0, 2.0), Look::Night, De, true),
        (
            "contrast",
            (1280.0, 800.0, 1.0),
            Look::HighContrast,
            En,
            true,
        ),
        ("ja-small", (720.0, 480.0, 1.0), Look::Day, Ja, false),
    ] {
        if lang == Ja && !japanese {
            continue;
        }
        for tab in Module::ALL {
            let name = format!("module-{name}-{}", tab.key());
            shoot(&dir, &name, size, look, bright, |demo, ctx| {
                demo.desktop_stream(lang);
                if lang == Ja {
                    japanese_font(ctx);
                }
                demo.state.tab = tab;
                demo.picture_modes = true;
                demo.bitrate_row = Some("The next stream starts with 60 Mbps");
                demo.audio_surround_row = true;
                demo.available.party_audio = true;
                demo.guests = sample_guests();
            });
        }
    }
}

/// The Control Center on whole screens as Automatic shows it on a computer, for a look at its size.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn size_control_center_screenshots() {
    use crate::strings::Lang::{De, En};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    use crate::ui::viewport_scale::{Screen, overlay_size_on, zoom_percent};
    for (screen, pixels, height, points, scale) in [
        ("4k-200", vec2(3840.0, 2160.0), 1080.0, 2.0, 0),
        ("4k-200-ui85", vec2(3840.0, 2160.0), 1080.0, 2.0, 85),
        ("1440p", vec2(2560.0, 1440.0), 1440.0, 1.0, 0),
        ("1080p", vec2(1920.0, 1080.0), 1080.0, 1.0, 0),
    ] {
        let interface = zoom_percent(scale, Some(height), points) as f32;
        let on = overlay_size_on(interface, &Screen::new(Some(height), points));
        let center = nightjar_policy::overlay::Center::on(&on, 0, false);
        let ppp = points * center.zoom / 100.0;
        let size = (pixels.x / ppp, pixels.y / ppp, ppp);
        for (tag, lang) in [("en", En), ("de", De)] {
            for tab in [Module::Quick, Module::Picture] {
                let name = format!("center-{screen}-{}-{tag}", tab.key());
                shoot(&dir, &name, size, Look::Night, false, |demo, ctx| {
                    set_close(ctx, center.close);
                    demo.desktop_stream(lang);
                    demo.state.tab = tab;
                });
            }
        }
    }
}

/// Visual review screenshots of the Control Center:
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib control_center_screenshots -- --ignored`.
/// Set `NIGHTJAR_SHOTS_JA_FONT` to a Japanese font file to include the handheld capture.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn control_center_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let only = std::env::var("NIGHTJAR_SHOTS_ONLY").ok();
    let wanted = |name: &str| {
        only.as_ref()
            .is_none_or(|only| name.contains(only.as_str()))
    };
    let deck = (1280.0, 800.0, 1.0);
    use crate::strings::Lang::{De, Ja};
    let japanese = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT");
    let tv = (960.0, 540.0, 2.0);
    let compact = (720.0, 480.0, 1.0);
    for (name, size, lang, look) in [
        ("cc-primary-handheld", deck, Ja, Look::Night),
        ("cc-primary-720", (1280.0, 720.0, 1.0), De, Look::Day),
        ("cc-primary-4k", (1920.0, 1080.0, 2.0), De, Look::Night),
        ("cc-primary-tv", tv, De, Look::HighContrast),
    ] {
        if wanted(name) && (lang != Ja || japanese.is_some()) {
            shoot(&dir, name, size, look, true, |demo, ctx| {
                demo.first_page(ctx, lang);
                set_close(ctx, name == "cc-primary-4k");
                if lang == Ja {
                    japanese_font(ctx);
                }
            });
        }
    }
    for (suffix, size, lang, look, scroll) in [
        ("tv", tv, De, Look::Night, false),
        ("tv-footer", tv, De, Look::Night, true),
        ("tv-4k", (960.0, 540.0, 4.0), De, Look::Night, true),
        ("compact", compact, De, Look::HighContrast, true),
        ("720", (1280.0, 720.0, 1.0), De, Look::Day, true),
        ("handheld", deck, Ja, Look::Night, false),
        ("4k", (1920.0, 1080.0, 2.0), De, Look::Night, false),
    ] {
        let name = format!("cc-stream-{suffix}");
        if wanted(&name) && (lang != Ja || japanese.is_some()) {
            shoot(&dir, &name, size, look, true, |demo, ctx| {
                demo.desktop_stream(lang);
                if lang == Ja {
                    japanese_font(ctx);
                }
                if scroll {
                    demo.down_to_return(ctx);
                }
            });
        }
    }
    for tab in Module::ALL {
        for bright in [true, false] {
            let name = format!(
                "cc-{}-{}",
                tab.key(),
                if bright { "bright" } else { "dark" }
            );
            if wanted(&name) {
                shoot(&dir, &name, deck, Look::Night, bright, |demo, _| {
                    demo.state.tab = tab;
                    demo.available.mouse = Some(true);
                    demo.available.dvr = Some(true);
                    demo.notice = Some(
                        "The game started at 1920 × 1080: the PC could not switch its display to 2560 × 1440.",
                    );
                    demo.input = InputSource::Pad(glyphs::Style::Xbox);
                    demo.desktop_demo = true;
                    demo.picture_modes = true;
                    demo.audio_surround_row = true;
                    demo.available.party_audio = true;
                    demo.guests = sample_guests();
                });
            }
        }
    }
    for (name, current, tab, lang) in [
        ("cc-sides-left-quick", Side::First, Module::Quick, None),
        ("cc-sides-right-split", Side::Second, Module::Split, None),
        (
            "cc-sides-right-split-de",
            Side::Second,
            Module::Split,
            Some(De),
        ),
    ] {
        if wanted(name) {
            shoot(&dir, name, deck, Look::Night, true, |demo, _| {
                demo.available.split_screen = true;
                demo.state.tab = tab;
                demo.lang = lang;
                demo.input = InputSource::Pad(glyphs::Style::Xbox);
                show_side(demo, current);
            });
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
            shoot(&dir, name, size, look, bright, |demo, _| {
                demo.available.mouse = Some(true);
                demo.input = InputSource::Pad(glyphs::Style::Xbox);
            });
        }
    }
    if wanted("cc-sub-page") {
        shoot(&dir, "cc-sub-page", deck, Look::Night, true, |demo, _| {
            demo.sub_page = Some("Shortcuts")
        });
    }
    if wanted("cc-quick-host-update") {
        shoot(
            &dir,
            "cc-quick-host-update",
            deck,
            Look::Night,
            false,
            |demo, _| {
                demo.available.mouse = Some(true);
                demo.host_update = Some("7.0.1");
                demo.input = InputSource::Pad(glyphs::Style::Xbox);
            },
        );
    }
    if wanted("cc-quick-host-update-de") {
        shoot(
            &dir,
            "cc-quick-host-update-de",
            deck,
            Look::Night,
            false,
            |demo, _| {
                demo.lang = Some(crate::strings::Lang::De);
                demo.available.mouse = Some(true);
                demo.host_update = Some("7.0.1");
                demo.input = InputSource::Keyboard;
            },
        );
    }
    if wanted("cc-confirm-host-update") {
        shoot(
            &dir,
            "cc-confirm-host-update",
            deck,
            Look::Night,
            false,
            |demo, _| {
                demo.sub_page = Some("Update host");
                demo.confirm_host_update = Some("7.0.1");
            },
        );
    }
    let i18n_cases = [
        (
            "cc-es-controls-usb",
            deck,
            crate::strings::Lang::Es,
            Module::Controller,
        ),
        ("cc-es-audio", deck, crate::strings::Lang::Es, Module::Audio),
        (
            "cc-es-picture",
            deck,
            crate::strings::Lang::Es,
            Module::Picture,
        ),
        (
            "cc-de-compact-picture",
            (720.0, 480.0, 1.0),
            crate::strings::Lang::De,
            Module::Picture,
        ),
    ];
    for (name, size, lang, tab) in i18n_cases {
        if wanted(name) {
            shoot(&dir, name, size, Look::Night, false, |demo, _| {
                demo.lang = Some(lang);
                demo.state.tab = tab;
                demo.night_mode = false;
                demo.headphone_surround = false;
                demo.adaptive_bitrate = false;
                demo.picture_modes = true;
                demo.audio_surround_row = true;
                demo.usb_panel = Some(sample_usb_panel());
                demo.controller_settings_note = true;
            });
        }
    }
}

/// Regression test for nightjar#256: on TV 960x540 (1080p @ 200% zoom), pressing Right from
/// the first Quick card must move focus to the right-hand card in the same row instead of
/// jumping diagonally up into a module.
#[test]
fn right_arrow_from_first_quick_card_reaches_second_card_not_the_modules() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.size = vec2(960.0, 540.0);
    demo.settle(&ctx);

    let first_id = ctx
        .memory(|m| m.focused())
        .expect("first Quick card focused");
    let first_rect = ctx.read_response(first_id).expect("first card rect").rect;
    assert!(
        !demo.state.on_tabs,
        "initial focus starts in Quick page cards, not tabs"
    );

    let right = egui::Event::Key {
        key: Key::ArrowRight,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let _ = demo.frame(&ctx, vec![right]);
    let _ = demo.frame(&ctx, Vec::new());

    let second_id = ctx
        .memory(|m| m.focused())
        .expect("second Quick card focused");
    let second_rect = ctx.read_response(second_id).expect("second card rect").rect;
    assert_ne!(second_id, first_id, "Right moved focus off the first card");
    assert!(!demo.state.on_tabs, "Right must not jump onto the tab bar");
    assert_eq!(
        demo.state.tab,
        Module::Quick,
        "Right must stay on the Quick tab"
    );
    assert!(
        second_rect.left() > first_rect.right() - 1.0
            && (second_rect.center().y - first_rect.center().y).abs() < 4.0,
        "expected sibling card to the right of {first_rect:?}, got {second_rect:?}"
    );
}

/// On a computer without a finger the dock takes a height of its page's instead of ending at the window's
/// bottom, its tiles and rows are lower, and it is as wide as ever.
#[test]
fn a_close_dock_has_its_pages_height_and_lower_rows() {
    // A 4K screen at 200 % with an interface at 85 %, where the dock was 1246 points high.
    let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(2258.0, 1270.0));
    let safe = crate::ui::safe_area::SafeAreaInsets::ZERO;
    let dock = |screen, close| geometry_for(screen, FormFactor::Desktop, safe, close);
    let (roomy, close) = (dock(screen, None), dock(screen, Some(500.0)));
    assert_eq!(roomy.panel.height(), 1246.0);
    assert_eq!(close.panel.height(), 500.0);
    assert_eq!(close.panel.right_top(), roomy.panel.right_top());
    assert_eq!(close.panel.width(), roomy.panel.width());
    let low = Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 500.0));
    assert_eq!(
        dock(low, Some(900.0)).panel.bottom(),
        488.0,
        "never past a low one"
    );

    let (ctx, mut demo) = (context(), Demo::new());
    demo.size = screen.size();
    let mut heights = |id: &str, tab: Module, close: bool| {
        demo.state.tab = tab;
        set_close(&ctx, close);
        demo.settle(&ctx);
        let drawn = ctx.read_response(stream_menu::card_id(id));
        drawn.map(|r| r.rect.height())
    };
    let touch = tokens::LAYOUT_TOUCH_MIN;
    for (id, tab, roomy, close) in [
        (
            "clipboard_send",
            Module::Pc,
            cards::CARD_H,
            cards::CLOSE_CARD_H,
        ),
        ("help", Module::Quick, touch, 40.0),
    ] {
        assert_eq!(heights(id, tab, false), Some(roomy), "{id}, a finger's");
        assert_eq!(heights(id, tab, true), Some(close), "{id}");
    }
}

/// Whatever page is open, the close dock is as high as it needs: nothing is left empty, and nothing
/// scrolls before the window is full. The Picture page was cut off in German, with the overlay's own
/// rows out of sight and half of the screen free under it.
#[test]
fn a_close_dock_grows_and_shrinks_with_its_page() {
    use crate::strings::Lang;
    let mut seen = Vec::new();
    for lang in [Lang::En, Lang::De, Lang::Ja] {
        let (ctx, mut demo) = (context(), Demo::new());
        set_close(&ctx, true);
        demo.size = vec2(1920.0, 1080.0) / 0.8;
        demo.desktop_stream(lang);
        demo.available.mouse = Some(true);
        demo.picture_modes = true;
        demo.audio_surround_row = true;
        demo.guests = sample_guests();
        for tab in Module::ALL.into_iter().chain([Module::Quick]) {
            demo.state.select(&ctx, tab);
            demo.settle(&ctx);
            // A module this stream doesn't have shows the first one.
            let tab = demo.state.tab;
            let g = placed(&ctx);
            let page = demo.state.page_area.expect("a page");
            let id = demo.state.page_id(false, true);
            let measured = || ctx.data(|d| d.get_temp::<f32>(id));
            let needed = measured().expect("measured");
            assert_eq!(g.panel.height(), needed, "{lang:?} {tab:?}");
            let before = demo.state.page_area;
            demo.settle(&ctx);
            assert_eq!(demo.state.page_area, before, "{lang:?} {tab:?} moves on");
            assert_eq!(measured(), Some(needed));
            assert!(page.height() >= LEAST_PAGE, "{lang:?} {tab:?}: {page:?}");
            if lang == Lang::De {
                seen.push((tab, needed));
            }
        }
    }
    let of = |tab| seen.iter().find(|(seen, _)| *seen == tab).unwrap().1;
    let mut pages: Vec<_> = seen.iter().map(|(tab, _)| tab.key()).collect();
    pages.dedup();
    assert!(pages.len() > 6, "{pages:?}");
    assert!(of(Module::Picture) > CLOSE_HEIGHT, "{seen:?}");
    assert!(of(Module::Quick) < CLOSE_HEIGHT, "{seen:?}");
    // On a low window it ends there, and the page scrolls.
    let (ctx, mut demo) = (context(), Demo::new());
    set_close(&ctx, true);
    demo.size = vec2(1280.0, 560.0);
    demo.desktop_stream(Lang::De);
    demo.state.tab = Module::Picture;
    demo.settle(&ctx);
    assert_eq!(placed(&ctx).panel.bottom(), 560.0 - FLOAT);
}

/// The closer rows cut no words in any language that the roomy ones show, and leave none outside.
#[test]
fn a_close_dock_cuts_no_words_the_roomy_one_shows() {
    use crate::strings::Lang;
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, bool, Rect)>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
            egui::Shape::Text(t) => {
                let at = t.visual_bounding_rect();
                out.push((t.galley.text().to_owned(), t.galley.elided, at));
            }
            _ => {}
        }
    }
    for lang in Lang::all() {
        for tab in Module::ALL {
            let cut = [false, true].map(|close| {
                let (ctx, mut demo) = (context(), Demo::new());
                set_close(&ctx, close);
                demo.size = vec2(1920.0, 1080.0) / 0.8;
                demo.desktop_stream(lang);
                demo.state.tab = tab;
                demo.available.mouse = Some(true);
                demo.available.party_audio = true;
                demo.available.suspend = Some(true);
                demo.picture_modes = true;
                demo.audio_surround_row = true;
                demo.guests = sample_guests();
                demo.host_update = Some("8.2.0");
                let mut drawn = Vec::new();
                for clipped in demo.settle(&ctx) {
                    walk(&clipped.shape, &mut drawn);
                }
                let panel = placed(&ctx).panel;
                for (text, _, at) in drawn.iter().filter(|(text, ..)| !text.is_empty()) {
                    assert!(
                        at.left() >= panel.left() - 1.0 && at.right() <= panel.right() + 1.0,
                        "{lang:?} {tab:?}: {text:?} leaves the panel"
                    );
                }
                let cut = drawn.into_iter().filter(|(_, elided, _)| *elided);
                cut.map(|(text, ..)| text).collect::<Vec<_>>()
            });
            let new: Vec<_> = cut[1].iter().filter(|t| !cut[0].contains(t)).collect();
            assert!(new.is_empty(), "{lang:?} {tab:?}: {new:?}");
        }
    }
}

/// D-1 regression: every Control Center tab across En, De, Es, Ja renders localized labels with
/// zero raw snake_case row keys (`picture`, `export_statistics`, `controller_audio`) and zero
/// untranslated `"Video encoder load"` or `"Guests"` literals.
#[test]
fn all_control_center_tabs_render_localized_rows_with_no_raw_keys() {
    use crate::strings::Lang;
    for lang in [Lang::En, Lang::De, Lang::Es, Lang::Ja] {
        for tab in Module::ALL {
            let ctx = context();
            let mut demo = Demo::new();
            demo.lang = Some(lang);
            demo.state.tab = tab;
            demo.picture_modes = true;
            demo.audio_surround_row = true;
            demo.controller_settings_note = true;
            let shapes = demo.settle(&ctx);
            let drawn: Vec<String> = texts(&shapes).into_iter().map(|(t, _)| t).collect();
            // "Guests" is a module's name, in its language.
            let guests = (lang != Lang::En).then_some("Guests");
            for raw in [
                "picture",
                "export_statistics",
                "controller_audio",
                "Video encoder load",
            ]
            .into_iter()
            .chain(guests)
            {
                assert!(
                    !drawn.iter().any(|t| t == raw),
                    "{lang:?} {tab:?}: found raw/untranslated label {raw:?} in {drawn:?}"
                );
            }
        }
    }
}

/// D-2 regression: only pages that overflow need a scroll fade, with >= 16 px clearance above
/// the footer. Quick with a notice fits on desktop, while a full Picture page scrolls in a low window.
/// In a window too low for both, the footer scrolls with the page and the fade is at the panel's end.
#[test]
fn overflowing_control_center_page_emits_scroll_fade_and_clears_footer() {
    for (size, tab, overflows) in [
        (vec2(512.0, 288.0), Module::Quick, true),
        (vec2(720.0, 480.0), Module::Quick, true),
        (vec2(1280.0, 800.0), Module::Quick, false),
        (vec2(1280.0, 560.0), Module::Picture, true),
    ] {
        let ctx = context();
        let mut demo = Demo::new();
        demo.size = size;
        demo.state.tab = tab;
        demo.available.mouse = Some(true);
        demo.available.dvr = Some(true);
        demo.picture_modes = true;
        demo.notice = Some(
            "The game started at 1920 × 1080: the PC could not switch its display to 2560 × 1440.",
        );
        let shapes = demo.settle(&ctx);

        let g = geometry(Rect::from_min_size(egui::Pos2::ZERO, size));
        let footer_h: f32 = ctx
            .data(|d| d.get_temp(Id::unique("control-center-footer-height")))
            .unwrap_or(104.0);
        let footer_top = g.content.bottom() - footer_h;

        fn walk_fades(shape: &egui::Shape, out: &mut Vec<Rect>) {
            match shape {
                egui::Shape::Vec(list) => list.iter().for_each(|s| walk_fades(s, out)),
                egui::Shape::Mesh(mesh) => {
                    let colors: Vec<Color32> = mesh.vertices.iter().map(|v| v.color).collect();
                    if mesh.vertices.len() == 4
                        && colors.contains(&Color32::TRANSPARENT)
                        && (colors.contains(&ob::DRAWER_PANEL_FILL)
                            || colors.contains(&ob::GLASS_SOLID_FILL))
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
        assert_eq!(
            !fades.is_empty(),
            overflows,
            "{size:?} {tab:?}: only overflowing pages need a fade"
        );
        let page = demo.state.page_area.expect("the page shows");
        assert!(page.height() >= LEAST_PAGE, "{size:?}: {page:?}");
        for fade in &fades {
            if page.bottom() > footer_top {
                assert!(fade.bottom() <= page.bottom() + 0.5 && size.y < 300.0);
                continue;
            }
            assert!(
                fade.bottom() <= footer_top - 16.0 + 0.5,
                "{size:?}: scroll fade {fade:?} must stay >= 16 px above footer_top {footer_top}"
            );
        }
    }
}

/// iPhone Duo half open: the Control Center never lies across the fold. Flat, it keeps its usual place.
#[test]
fn on_a_half_open_duo_the_control_center_keeps_to_one_side_of_the_fold() {
    use crate::ui::safe_area::{Duo, SafeAreaInsets};
    let safe = SafeAreaInsets {
        bottom: 34.0,
        ..SafeAreaInsets::ZERO
    };
    let standing = Rect::from_min_size(pos2(0.0, 0.0), vec2(669.0, 951.0));
    let across = Rect::from_min_size(pos2(0.0, 455.5), vec2(669.0, 40.0));
    let g = duo_geometry(
        standing,
        safe,
        Duo {
            fold: Some(across),
            ..Duo::default()
        },
    )
    .expect("half open");
    assert_eq!(
        (g.placement, g.panel.top()),
        (Placement::Sheet, across.bottom() + FLOAT)
    );
    assert!(g.panel.contains_rect(g.content) && g.content.bottom() <= 951.0 - 34.0);
    let sideways = Rect::from_min_size(pos2(0.0, 0.0), vec2(951.0, 669.0));
    let upright = Rect::from_min_size(pos2(455.5, 0.0), vec2(40.0, 669.0));
    let g = duo_geometry(
        sideways,
        safe,
        Duo {
            fold: Some(upright),
            ..Duo::default()
        },
    )
    .expect("half open");
    assert_eq!(
        (g.placement, g.panel.left()),
        (Placement::Dock, upright.right() + FLOAT)
    );
    assert!(duo_geometry(sideways, safe, Duo::default()).is_none());
}

/// Down goes through every row of a page that scrolls, those out of sight included, before it
/// reaches the footer, and from Return to stream on to the first way out, never back into the
/// page. egui's own pick weighed a row out of sight where it is laid out, past the visible part:
/// from the last row in sight Down went to Return to stream, and Down from there back to that row.
#[test]
fn down_walks_a_scrolling_page_to_its_end_before_the_footer_and_never_back() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.size = vec2(1280.0, 560.0);
    demo.picture_modes = true;
    demo.audio_surround_row = true;
    demo.settle(&ctx);
    // Onto Picture, then into its page.
    for k in [Key::ArrowUp, Key::ArrowRight, Key::ArrowDown] {
        demo.frame(&ctx, key(k, Modifiers::NONE));
        demo.settle(&ctx);
    }
    assert_eq!(demo.state.tab, Module::Picture);
    let page = demo.state.page_area.expect("the page showed");
    let rows = |ctx: &Context| -> Vec<egui::WidgetRect> {
        ctx.viewport(|v| {
            v.prev_pass
                .widgets
                .layers()
                .flat_map(|(_, ws)| ws.iter().copied())
                .filter(|w| {
                    w.sense.is_focusable()
                        && w.enabled
                        && (!w.interact_rect.is_positive()
                            || page.contains(w.interact_rect.center()))
                })
                .collect()
        })
    };
    assert!(
        rows(&ctx).iter().any(|w| !w.interact_rect.is_positive()),
        "the page has rows out of sight"
    );
    let last_row = rows(&ctx)
        .iter()
        .max_by(|a, b| a.rect.bottom().total_cmp(&b.rect.bottom()))
        .map(|w| w.id)
        .unwrap();
    // In sight under the page: a row out of sight below it is laid out there too.
    let in_footer = |ctx: &Context, id: Id| {
        ctx.read_response(id)
            .is_some_and(|r| r.interact_rect.is_positive() && r.rect.top() > page.bottom())
    };
    let mut walked = Vec::new();
    for _ in 0..60 {
        let from = focused(&ctx).expect("something has the focus");
        demo.frame(&ctx, key(Key::ArrowDown, Modifiers::NONE));
        demo.settle(&ctx);
        let to = focused(&ctx).expect("something has the focus");
        if in_footer(&ctx, to) && !in_footer(&ctx, from) {
            assert_eq!(from, last_row, "the footer only after the page's last row");
        }
        if in_footer(&ctx, from) {
            assert!(
                in_footer(&ctx, to),
                "never from the footer back into the page"
            );
        }
        if to == from {
            break;
        }
        walked.push(to);
    }
    let return_at = walked
        .iter()
        .position(|id| in_footer(&ctx, *id))
        .expect("Down reached the footer");
    let after = walked
        .get(return_at + 1)
        .and_then(|id| ctx.read_response(*id))
        .expect("and went on to a way out");
    let first = ctx.read_response(walked[return_at]).unwrap();
    assert!(
        after.rect.center().x < first.rect.center().x,
        "the left way out (Leave) first, under Return to stream"
    );
}

/// With split screen's module as the ninth the grid has three even rows, and the arrows reach it.
#[test]
fn nine_modules_stand_in_three_even_rows() {
    let ctx = context();
    let mut demo = split(Side::First);
    demo.available.dvr = Some(false);
    demo.settle(&ctx);
    assert_eq!(demo_modules(&demo), Module::ALL);
    let place = |tab: Module| ctx.read_response(tab_id(tab)).expect("a module").rect;
    for row in Module::ALL.chunks(3) {
        let tops: Vec<f32> = row.iter().map(|tab| place(*tab).top()).collect();
        assert!(tops.iter().all(|top| *top == tops[0]), "{row:?}: {tops:?}");
    }
    let switch = ctx.read_response(side_id(Side::First)).unwrap().rect;
    assert!(switch.bottom() <= place(Module::Quick).top() + 0.5);
    demo.frame(&ctx, key(Key::ArrowUp, Modifiers::NONE));
    demo.settle(&ctx);
    for tab in &Module::ALL[1..] {
        demo.frame(&ctx, key(Key::ArrowRight, Modifiers::NONE));
        demo.settle(&ctx);
        assert_eq!((focused(&ctx), demo.state.tab), (Some(tab_id(*tab)), *tab));
    }
}

/// Split screen: the scrim covers the window less the side the Control Center acts on.
#[test]
fn the_scrim_leaves_the_sides_half_clear() {
    let screen = Rect::from_min_max(pos2(0.0, 0.0), pos2(2560.0, 1440.0));
    let left = Rect::from_min_max(pos2(0.0, 0.0), pos2(1276.0, 1440.0));
    let around = super::scrim_around(screen, left);
    assert_eq!(
        around,
        vec![Rect::from_min_max(pos2(1276.0, 0.0), pos2(2560.0, 1440.0))]
    );
    let bottom = Rect::from_min_max(pos2(0.0, 723.0), pos2(2560.0, 1440.0));
    assert_eq!(
        super::scrim_around(screen, bottom),
        vec![Rect::from_min_max(pos2(0.0, 0.0), pos2(2560.0, 723.0))]
    );
    let area: f32 = super::scrim_around(screen, left)
        .iter()
        .map(|r| r.area())
        .sum();
    assert_eq!(area + left.area(), screen.area());
}

/// Where the panel's fill was painted, and how strong.
fn panel_painted(shapes: &[egui::epaint::ClippedShape]) -> (Rect, u8) {
    fn find(shape: &egui::Shape) -> Option<(Rect, u8)> {
        match shape {
            egui::Shape::Mesh(mesh) => {
                let at = mesh.calc_bounds();
                let fill = mesh.vertices.iter().map(|v| v.color.a()).max()?;
                (at.width() > 300.0 && at.height() > 200.0).then_some((at, fill))
            }
            egui::Shape::Vec(all) => all.iter().find_map(find),
            _ => None,
        }
    }
    shapes
        .iter()
        .find_map(|s| find(&s.shape))
        .expect("the panel")
}

#[test]
fn it_opens_from_beside_its_place_and_is_all_there_in_a_fifth_of_a_second() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.size = egui::vec2(1280.0, 800.0);
    // The first time of all, egui measures for a frame before it paints.
    demo.settle(&ctx);
    demo.state.closed();
    let (first, weak) = panel_painted(&demo.frame(&ctx, Vec::new()));
    let at = panel(&ctx);
    assert!(
        (first.left() - at.left() - SLIDE).abs() < 1.0,
        "{first} {at}"
    );
    // Two hundredths more than the glide, at 60 frames a second.
    let mut shapes = Vec::new();
    for _ in 0..13 {
        shapes = demo.frame(&ctx, Vec::new());
    }
    let (there, strong) = panel_painted(&shapes);
    assert!((there.left() - at.left()).abs() < 1.0, "{there} {at}");
    assert!(weak < strong, "{weak} {strong}");
}

/// A dock as high as its page: the module changes, and the panel's foot goes there in steps while the page
/// answers in its final place.
#[test]
fn a_close_panels_foot_glides_to_the_next_pages_height() {
    let ctx = context();
    set_close(&ctx, true);
    let mut demo = Demo::new();
    demo.size = vec2(1920.0, 1080.0) / 0.8;
    demo.desktop_stream(crate::strings::Lang::De);
    demo.picture_modes = true;
    for module in [Module::Picture, Module::Quick] {
        demo.state.select(&ctx, module);
        demo.settle(&ctx);
        demo.settle(&ctx);
    }
    let quick = panel(&ctx).bottom();
    demo.state.select(&ctx, Module::Picture);
    let (now, _) = panel_painted(&demo.frame(&ctx, Vec::new()));
    let picture = panel(&ctx).bottom();
    assert!(
        (quick - picture).abs() > 20.0,
        "pages of two heights: {quick} {picture}"
    );
    assert!(
        (now.bottom() - quick).abs() < 1.0,
        "{} from {quick}",
        now.bottom()
    );
    let (then, _) = panel_painted(&demo.frame(&ctx, Vec::new()));
    let between = quick.min(picture)..quick.max(picture);
    assert!(
        between.contains(&then.bottom()),
        "{} in {between:?}",
        then.bottom()
    );
    for _ in 0..13 {
        demo.frame(&ctx, Vec::new());
    }
    let (last, _) = panel_painted(&demo.frame(&ctx, Vec::new()));
    assert!(
        (last.bottom() - picture).abs() < 1.0,
        "{} at {picture}",
        last.bottom()
    );
}

#[test]
fn high_contrast_scrolled_labels_stay_legible_at_the_footer() {
    theme::own_look(Look::HighContrast);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    let mut demo = Demo::new();
    demo.size = vec2(720.0, 480.0);
    demo.desktop_stream(crate::strings::Lang::De);
    demo.down_to_return(&ctx);
    let labels = texts_at(&demo.settle(&ctx));
    let canvas = paint(&ctx, &mut demo);
    // Measure rendered white glyphs over the solid black panel, including any
    // overlays painted after the text. Skip antialiased edges of each glyph.
    for label in ["Bildschirmfoto", "Kürzel", "Hilfe"] {
        let rect = labels.iter().find(|(word, _)| word == label).unwrap().1;
        let mut brightest = 0.0_f32;
        for y in rect.top().ceil() as usize..rect.bottom() as usize {
            for x in rect.left().ceil() as usize..rect.right() as usize {
                let [r, g, b, _] = canvas.pixel(x, y);
                brightest = brightest.max(r.min(g).min(b));
            }
        }
        let luminance = ((brightest + 0.055) / 1.055).powf(2.4);
        let ratio = (luminance + 0.05) / 0.05;
        assert!(ratio >= 7.0, "{label} at {rect:?}: {ratio:.2}:1");
    }
    theme::own_palette();
}
