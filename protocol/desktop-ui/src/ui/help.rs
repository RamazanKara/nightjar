//! The Help page, the desktop counterpart of Android's Help topics: getting started, the
//! keyboard and controller shortcuts, sharing, the common problems with their fixes, and the
//! guides and the log folder. The shortcut lists are drawn from `shortcuts.rs`, the same list the
//! key handling looks its keys up in, so they cannot drift from what the keys do.

use super::*;
use crate::glyphs::{self, Icon, Piece, Style};
use crate::shortcuts::{self, Action, Button, Chord, Press, Scope};

/// Below this width the cards of a section stack instead of sitting side by side.
const TWO_UP: f32 = 760.0;
/// The jump chips: a full target with little at its sides, so all six stand in one line.
const CHIP: Size = Size {
    pad: 14.0,
    ..Size::CONTROL
};
/// Room for each card's content inside its frame (left and right).
const CARD_MARGIN: f32 = 18.0;

/// The jump chips at the top and the section each one scrolls to.
const SECTIONS: [(&str, &str); 6] = [
    (en("Getting started"), en("Getting started")),
    (en("Keyboard"), en("Keyboard shortcuts")),
    (en("Controllers"), en("Controllers")),
    (en("Sharing"), en("Sharing")),
    (en("Troubleshooting"), en("Troubleshooting")),
    (en("More help"), en("More help")),
];

/// Whether this device has the section titled `section`: keyboard shortcuts where a keyboard is
/// what `source` says is in hand (`InputSource::names_keys`), no sharing without files or a
/// pasteboard (`crate::device`, and an LG TV is a `tv` with neither).
fn shown(section: &str, source: crate::input_source::InputSource, tv: bool) -> bool {
    match section {
        s if s == SECTIONS[1].1 => source.names_keys(),
        s if s == SECTIONS[3].1 => {
            !tv && (crate::device::HAS_FILES || crate::device::HAS_CLIPBOARD)
        }
        _ => true,
    }
}

/// Why an iPhone or iPad finds no PC: without this permission iOS keeps the search empty.
pub(super) const LOCAL_NETWORK_IOS: &str = en(
    "Can’t find a PC. Allow Nightjar in Settings › Privacy & Security › Local Network, and check that this device and the PC are on the same network.",
);

const NOT_FOUND: &str = en("PCs are not found");

/// The common problems on Windows and Linux and their one-line fixes (`docs/TROUBLESHOOTING.md`).
/// Only Windows asks about private networks.
const PROBLEMS: [(&str, &str); 8] = [
    (
        NOT_FOUND,
        if cfg!(windows) {
            en(
                "Allow Nightjar on private networks when Windows asks, or add the PC by its address with Add PC.",
            )
        } else if cfg!(target_os = "macos") {
            en(
                "On macOS, allow Nightjar in System Settings › Privacy & Security › Local Network, connect both to the same network, or add the PC by its address with Add PC.",
            )
        } else if cfg!(target_os = "ios") {
            LOCAL_NETWORK_IOS
        } else {
            en("Connect both to the same network, or add the PC by its address with Add PC.")
        },
    ),
    (
        en("Pairing fails"),
        en("Cancel, clear the pending request in the PC’s web UI, and pair again with a new PIN."),
    ),
    (
        en("Black picture or no video"),
        en(
            "Allow the streaming app in the PC’s firewall, then try again. If that doesn’t help, try H.264 at 720p with HDR and upscaling off, then raise one setting at a time.",
        ),
    ),
    (
        en("Stutter or lag"),
        en(
            "Lower the bitrate or connect the PC by cable. Why did my stream stutter? in the Control Center names the cause.",
        ),
    ),
    (
        en("Blurry picture"),
        en(
            "Raise the bitrate. If that makes the stream stutter, the network can’t carry more: connect the PC by cable, or use 5 or 6 GHz Wi-Fi.",
        ),
    ),
    (
        en("Slow controls on a TV"),
        en("Turn on the TV’s game mode. Without it, the TV shows every picture later."),
    ),
    (
        en("No sound"),
        en(
            "During the stream, open the Control Center: its first page says what is wrong if the PC or this device knows. If it says nothing, choose Stereo, check the PC’s audio output, then reconnect.",
        ),
    ),
    (
        en("Controller, keyboard or mouse does nothing"),
        en(
            "During the stream, open the Control Center: its first page says if the PC ignores this device or has no working controller driver. Also check that Controllers isn’t Off in Settings.",
        ),
    ),
];

/// Where Nightjar's releases and their notes are.
const RELEASES: &str = "https://github.com/RamazanKara/nightjar/releases";

impl Launcher {
    /// F1, or ? where no text field has focus, opens Help from anywhere in the launcher.
    pub(super) fn help_keys(&mut self, ctx: &egui::Context, commands: &mut Vec<Command>) {
        if self.screen == Screen::Help
            || !matches!(self.dialog, Dialog::None)
            || egui::Popup::is_any_open(ctx)
        {
            return;
        }
        let typing = ctx.text_edit_focused();
        if ctx.input(|i| crate::shortcuts_ui::pressed(i, Action::Help, typing)) {
            self.open_help(commands);
        }
    }

    /// Help from anywhere: from a top-level page (or a settings page, saved first) it replaces it
    /// as the other destinations do; over a PC's or game's page Back returns there.
    pub fn open_help(&mut self, commands: &mut Vec<Command>) {
        if self.screen == Screen::Help {
            return;
        }
        commands.extend(self.screen.save_command());
        if matches!(
            self.screen,
            Screen::Home
                | Screen::Hosts
                | Screen::Settings
                | Screen::HostSettings(_)
                | Screen::AppSettings(_)
                | Screen::ProfileSettings(_)
        ) {
            self.switch(Screen::Help);
        } else {
            self.open(Screen::Help);
        }
    }

    pub(super) fn help_page(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let source = self.input_source;
        let ctx = ui.ctx().clone();
        let jump_id = Id::unique("help-jump");
        let mut jump: Option<&'static str> = ctx.data(|d| d.get_temp(jump_id));
        let width = ui.available_width();
        // The chips keep their room at the page's top and are drawn last, over the page: once it
        // scrolls past them they stay under the chrome, and a jump lands its heading below them.
        let chips_id = Id::unique("help-chips-height");
        let chips_h = ctx
            .data(|d| d.get_temp::<f32>(chips_id))
            .unwrap_or(CHIP.height);
        let (slot, _) = ui.allocate_exact_size(vec2(width, chips_h), Sense::hover());
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        // Where the chips take more than one line (a phone, iPhone Duo) they scroll away with the page:
        // too much to keep over it.
        let held = safe_area::duo(&ctx).is_none() && chips_h < 1.5 * CHIP.height;
        let below = frame::page_top(&ctx)
            + if held {
                chips_h + crate::theme::plugin_metrics::gap(space::S)
            } else {
                0.0
            };
        let mut heads: Vec<(&'static str, f32)> = Vec::new();
        let mut head = |ui: &mut Ui, title: &'static str, jump: &mut Option<&'static str>| {
            heads.push((
                title,
                ui.cursor().top() + crate::theme::plugin_metrics::gap(space::L),
            ));
            section_below(ui, title, jump, below);
        };

        head(ui, en("Getting started"), &mut jump);
        self.help_start(ui, width, view, commands);

        if shown(en("Keyboard shortcuts"), self.input_source, self.tv) {
            head(ui, en("Keyboard shortcuts"), &mut jump);
            self.help_keyboard(ui, width);
        }

        head(ui, en("Controllers"), &mut jump);
        self.help_controller(ui, width, view);

        if shown(en("Sharing"), self.input_source, self.tv) {
            head(ui, en("Sharing"), &mut jump);
            self.help_sharing(ui, width);
        }

        head(ui, en("Troubleshooting"), &mut jump);
        self.help_problems(ui, width, commands);

        head(ui, en("More help"), &mut jump);
        self.help_links(ui, commands);
        ui.add_space(crate::theme::plugin_metrics::gap(space::XL));

        // The section in view: the last whose heading has reached the chips' foot.
        let view_top = ui.clip_rect().top();
        let current = heads
            .iter()
            .rev()
            .find(|(_, y)| *y <= view_top + below + crate::theme::plugin_metrics::gap(space::L))
            .map_or(SECTIONS[0].1, |(title, _)| *title);
        let top = if held {
            slot.top().max(view_top + frame::page_top(&ctx))
        } else {
            slot.top()
        };
        let bar = Rect::from_min_size(Pos2::new(slot.left(), top), vec2(width, chips_h));
        if top > slot.top() {
            // Held: the page goes by under the canvas's own colour, not through the chips.
            let backing = bar.expand2(vec2(
                crate::theme::plugin_metrics::gap(space::S),
                crate::theme::plugin_metrics::gap(space::XS),
            ));
            ui.painter()
                .rect_filled(backing, 0.0, frame::canvas(ui.ctx()));
        }
        // Wrapped lines start at the bar's top. Centred in a bar as tall as the lines of the frame before,
        // they add to its height every frame and push the page out of reach.
        let mut chips = ui.new_child(
            UiBuilder::new()
                .id_salt("help-chips")
                .max_rect(bar)
                .layout(Layout::left_to_right(Align::Min).with_main_wrap(true)),
        );
        chips.spacing_mut().item_spacing = vec2(
            crate::theme::plugin_metrics::gap(space::S),
            crate::theme::plugin_metrics::gap(space::S),
        );
        let tv = self.tv;
        for (n, (name, section)) in SECTIONS
            .iter()
            .filter(|(_, section)| shown(section, source, tv))
            .enumerate()
        {
            let tone = if *section == current {
                Tone::Selected
            } else {
                Tone::Plain
            };
            let chip = button(&mut chips, None, tr(name), tone, CHIP);
            self.focus_item(&chip, &format!("help-jump-{n}"), n == 0);
            if chip.clicked() {
                jump = Some(section);
            }
        }
        let drawn = chips.min_rect().height();
        if (drawn - chips_h).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(chips_id, drawn));
            ctx.request_repaint();
        }
        ctx.data_mut(|d| match jump {
            Some(section) => {
                d.insert_temp(jump_id, section);
            }
            None => {
                d.remove::<&'static str>(jump_id);
            }
        });
    }

    fn help_start(
        &mut self,
        ui: &mut Ui,
        width: f32,
        view: &View<'_>,
        commands: &mut Vec<Command>,
    ) {
        let source = self.input_source;
        let style = Style::of(view.pads);
        let quit = self.settings.gamepad_quit_combo;
        let steps = PAIRING_STEPS;
        let halves = safe_area::duo_column_gap(ui.ctx(), ui.ctx().content_rect()).is_some();
        let columns = if width >= 960.0 {
            3
        } else if halves {
            2
        } else {
            1
        };
        grid(ui, "help-steps", columns, steps.len(), |ui, n| {
            let (title, body) = steps[n];
            ui.horizontal(|ui| {
                step_badge(ui, n + 1);
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.label(
                    RichText::new(tr(title))
                        .font(semibold(text::CARD_TITLE))
                        .color(ON_SURFACE),
                );
            });
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            ui.label(
                RichText::new(tr(body))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            match n {
                0 => {
                    ui.horizontal(|ui| {
                        let add = link_button(ui, "Add a PC");
                        self.focus_item(&add, "help-add-pc", false);
                        if add.clicked() {
                            if self.screen != Screen::Hosts {
                                self.switch(Screen::Hosts);
                            }
                            self.add_host_dialog();
                        }
                        if let Some(chord) = shortcuts::chord_for(Scope::Launcher, Action::AddPc)
                            .filter(|_| source.names_keys())
                        {
                            glyphs::show(ui, &glyphs::chord(chord, false));
                        }
                    });
                }
                1 if crate::device::HAS_BROWSER => {
                    let guide = link_button(ui, "Pairing guide");
                    self.focus_item(&guide, "help-pairing", false);
                    if guide.clicked() {
                        commands.push(Command::OpenGuide("pairing.md"));
                    }
                }
                // The pairing guide is a web page: nothing under step 2 where there is no browser.
                1 => {}
                _ => {
                    ui.label(
                        RichText::new(tr(Action::StreamControls.label()))
                            .font(semibold(text::CAPTION))
                            .color(ON_SURFACE_VARIANT),
                    );
                    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
                    let mut pieces = shortcuts::chord_for(Scope::Stream, Action::StreamControls)
                        .filter(|_| source.names_keys())
                        .map(|c| glyphs::chord(c, false))
                        .unwrap_or_default();
                    // An LG TV's remote: a held Back, or a short one while Back stays off the PC.
                    if source == crate::input_source::InputSource::Remote
                        && !cfg!(target_os = "tvos")
                    {
                        if self.settings.capture_system_keys {
                            pieces.push(Piece::Word(tr("Hold").to_owned()));
                        }
                        pieces.extend(source.back(false));
                    }
                    if let Some(pad) = shortcuts::pad_in(Scope::Stream)
                        .find(|b| b.action == Action::StreamControls)
                    {
                        let press = style.stream_press_with(
                            pad,
                            quit,
                            self.settings.back_opens_menu,
                            self.settings.gamepad_menu_combo,
                        );
                        // No controller way ("Off") goes unsaid beside the keyboard's.
                        let off =
                            matches!(press.as_slice(), [Piece::Word(word)] if word == tr("Off"));
                        if !(off && !pieces.is_empty()) {
                            if !pieces.is_empty() {
                                pieces.push(Piece::Or);
                            }
                            pieces.extend(press);
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if safe_area::duo(ui.ctx()).is_some() {
                            glyphs::show_wrapped(ui, &pieces);
                        } else {
                            glyphs::show(ui, &pieces);
                        }
                    });
                }
            }
        });
    }

    fn help_keyboard(&mut self, ui: &mut Ui, width: f32) {
        let launcher = shortcuts::keys_in(Scope::Launcher);
        let stream = shortcuts::keys_in(Scope::Stream);
        let columns = if width >= TWO_UP { 2 } else { 1 };
        grid(ui, "help-keys", columns, 2, |ui, n| {
            if n == 0 {
                card_title(ui, Icon::Keyboard, tr("In the launcher"));
                for (i, binding) in launcher.iter().enumerate() {
                    let pieces = glyphs::chords(&binding.chords, false);
                    self.keys_line(
                        ui,
                        &format!("help-key-{i}"),
                        tr(binding.action.label()),
                        &pieces,
                        i + 1 == launcher.len(),
                    );
                }
            } else {
                card_title(ui, Icon::Play, tr("In a stream"));
                // The chords that share Ctrl+Alt+Shift: said once above them, the rows show the last
                // key. Only while some do: the user may have changed every one.
                let (chords, alone): (Vec<&shortcuts::KeyBinding>, Vec<_>) = stream
                    .iter()
                    .partition(|b| b.chords.iter().all(|c| c.is_nightjar()));
                if !chords.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(tr("Hold"))
                                .font(regular(text::LABEL))
                                .color(ON_SURFACE_VARIANT),
                        );
                        let held = Chord::nightjar(shortcuts::Key::Tab);
                        let mut pieces = glyphs::chord(held, false);
                        pieces.truncate(pieces.len() - 2);
                        glyphs::show(ui, &pieces);
                        ui.label(
                            RichText::new(tr("and press:"))
                                .font(regular(text::LABEL))
                                .color(ON_SURFACE_VARIANT),
                        );
                    });
                    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
                }
                for (i, binding) in chords.iter().enumerate() {
                    let pieces = glyphs::chords(&binding.chords, true);
                    let spoken = glyphs::spoken(&glyphs::chords(&binding.chords, false));
                    self.keys_line_spoken(
                        ui,
                        &format!("help-stream-key-{i}"),
                        tr(binding.action.label()),
                        &pieces,
                        &spoken,
                        i + 1 == chords.len() && alone.is_empty(),
                    );
                }
                if !alone.is_empty() {
                    // Set apart from the held chords above, when there are any.
                    if !chords.is_empty() {
                        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                        ui.label(
                            RichText::new(if cfg!(target_os = "macos") {
                                tr("Without Control+Option+Shift")
                            } else {
                                tr("Without Ctrl+Alt+Shift")
                            })
                            .font(semibold(text::CAPTION))
                            .color(ON_SURFACE_VARIANT),
                        );
                    }
                    for (i, binding) in alone.iter().enumerate() {
                        let pieces = glyphs::chords(&binding.chords, false);
                        self.keys_line(
                            ui,
                            &format!("help-stream-alone-{i}"),
                            tr(binding.action.label()),
                            &pieces,
                            i + 1 == alone.len(),
                        );
                    }
                }
            }
        });
    }

    fn help_controller(&mut self, ui: &mut Ui, width: f32, view: &View<'_>) {
        let ctx = ui.ctx().clone();
        // Only a choice made here is kept; without one the labels follow the controllers connected
        // now, so a pad plugged in while the page is open changes them.
        let style_id = Id::unique("help-pad-style");
        let mut style = ctx
            .data(|d| d.get_temp::<Style>(style_id))
            .unwrap_or_else(|| Style::of(view.pads));
        let choices = [
            (Style::Xbox, tr("Xbox")),
            (Style::PlayStation, tr("PlayStation")),
            (Style::Nintendo, tr("Nintendo")),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(
                crate::theme::plugin_metrics::gap(space::M),
                crate::theme::plugin_metrics::gap(space::XS),
            );
            ui.label(
                RichText::new(tr("Buttons as on"))
                    .font(regular(text::BODY))
                    .color(ON_SURFACE_VARIANT),
            );
            let current = choices.iter().position(|(choice, _)| *choice == style);
            let names = choices.map(|(_, name)| name);
            let (picked, responses) =
                segments(ui, Id::unique("help-pad-styles"), &names, current, None);
            for (n, response) in responses.iter().enumerate() {
                self.focus_item(response, &format!("help-style-{n}"), false);
            }
            if let Some(n) = picked {
                style = choices[n].0;
                ctx.data_mut(|d| d.insert_temp(style_id, style));
            }
        });
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        let s = &self.settings;
        let (swap, quit, back_opens, mouse) = (
            s.swap_face_buttons,
            s.gamepad_quit_combo,
            s.back_opens_menu,
            s.controller_mouse,
        );
        // With the Nintendo layout on, the south button goes back and the east one selects.
        let swapped = |b: Button| match (swap, b) {
            (true, Button::South) => Button::East,
            (true, Button::East) => Button::South,
            _ => b,
        };
        let launcher: Vec<(Action, Vec<Piece>)> = shortcuts::pad_in(Scope::Launcher)
            .map(|b| {
                let press = match b.press {
                    Press::Any(buttons)
                        if swap
                            && buttons
                                .iter()
                                .any(|b| matches!(b, Button::South | Button::East)) =>
                    {
                        let mut pieces = Vec::new();
                        for (n, button) in buttons.iter().enumerate() {
                            if n > 0 {
                                pieces.push(Piece::Or);
                            }
                            pieces.push(style.piece(swapped(*button)));
                        }
                        return (b.action, pieces);
                    }
                    press => press,
                };
                (b.action, style.press(press, quit))
            })
            .collect();
        let stream: Vec<(Action, Vec<Piece>)> = shortcuts::pad_in(Scope::Stream)
            .filter(|b| b.action != Action::ControllerMouse || mouse)
            .map(|b| {
                (
                    b.action,
                    style.stream_press_with(b, quit, back_opens, s.gamepad_menu_combo),
                )
            })
            .collect();
        let columns = if width >= TWO_UP { 2 } else { 1 };
        grid(ui, "help-pad", columns, 2, |ui, n| {
            let (title, icon, rows, key) = if n == 0 {
                (
                    tr("In the launcher"),
                    Icon::Controller,
                    &launcher,
                    "help-pad",
                )
            } else {
                (tr("In a stream"), Icon::Play, &stream, "help-stream-pad")
            };
            card_title(ui, icon, title);
            for (i, (action, pieces)) in rows.iter().enumerate() {
                self.keys_line(
                    ui,
                    &format!("{key}-{i}"),
                    tr(action.label()),
                    pieces,
                    i + 1 == rows.len(),
                );
            }
        });
    }

    fn help_sharing(&mut self, ui: &mut Ui, width: f32) {
        let tiles: [(Icon, &str, &str); 4] = [
            (
                Icon::ClipboardUp,
                en("Clipboard"),
                en(
                    "Send text to the PC or copy the PC’s text here from the Control Center, or with the keys below. Clipboard sync in Settings does it as you copy.",
                ),
            ),
            (
                Icon::File,
                en("Files"),
                en(
                    "Send files to a PC’s transfer folder and download from it: Files in the PC’s options.",
                ),
            ),
            (
                Icon::Folder,
                en("Shared folders"),
                en(
                    "Browse the folders a PC shares with this device and download from them, on the PC’s details page.",
                ),
            ),
            (
                Icon::Usb,
                en("USB devices"),
                en(
                    "Attach a USB device plugged in here to the PC from the Control Center, when the PC supports it.",
                ),
            ),
        ];
        let columns = if width >= 1000.0 {
            4
        } else if width >= 560.0 {
            2
        } else {
            1
        };
        grid(ui, "help-sharing", columns, tiles.len(), |ui, n| {
            let (icon, title, body) = tiles[n];
            let (at, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            glyphs::icon(ui.painter(), at, icon, *ON_SURFACE_VARIANT);
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            ui.label(
                RichText::new(tr(title))
                    .font(semibold(text::BODY))
                    .color(ON_SURFACE),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
            ui.label(
                RichText::new(tr(body))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
            let keys: &[Action] = match n {
                0 => &[Action::SendClipboard, Action::FetchClipboard],
                1 => &[Action::Options],
                _ => &[],
            };
            for action in keys {
                let scope = if *action == Action::Options {
                    Scope::Launcher
                } else {
                    Scope::Stream
                };
                if let Some(chord) = shortcuts::chord_for(scope, *action) {
                    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                    ui.label(
                        RichText::new(tr(action.label()))
                            .font(semibold(text::CAPTION))
                            .color(ON_SURFACE_VARIANT),
                    );
                    ui.add_space(2.0);
                    glyphs::show(ui, &glyphs::chord(chord, false));
                }
            }
        });
    }

    fn help_problems(&mut self, ui: &mut Ui, width: f32, commands: &mut Vec<Command>) {
        let wide = width >= TWO_UP;
        card(ui, ui.available_width(), 0.0, |ui| {
            for (n, (symptom, fix)) in PROBLEMS.iter().enumerate() {
                let rect = ui
                    .scope(|ui| {
                        if wide {
                            ui.horizontal_top(|ui| {
                                // iPhone Duo held sideways: what is wrong left of the fold, what
                                // helps right of it.
                                let row = ui.available_rect_before_wrap();
                                let symptom_w =
                                    match safe_area::duo_columns(ui.ctx(), row.left(), row.right())
                                    {
                                        Some([_, right]) => {
                                            right.min - row.left() - ui.spacing().item_spacing.x
                                        }
                                        None => (ui.available_width() * 0.32).max(200.0),
                                    };
                                ui.allocate_ui(vec2(symptom_w, 0.0), |ui| {
                                    ui.set_width(symptom_w);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(tr(symptom))
                                                .font(semibold(text::BODY))
                                                .color(ON_SURFACE),
                                        )
                                        .wrap(),
                                    );
                                });
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(tr(fix))
                                            .font(regular(text::LABEL))
                                            .color(ON_SURFACE_VARIANT),
                                    )
                                    .wrap(),
                                );
                            });
                        } else {
                            ui.label(
                                RichText::new(tr(symptom))
                                    .font(semibold(text::BODY))
                                    .color(ON_SURFACE),
                            );
                            ui.label(
                                RichText::new(tr(fix))
                                    .font(regular(text::LABEL))
                                    .color(ON_SURFACE_VARIANT),
                            );
                        }
                    })
                    .response
                    .rect;
                let rect = rect.expand2(vec2(
                    crate::theme::plugin_metrics::gap(space::S),
                    crate::theme::plugin_metrics::gap(space::S) / 2.0,
                ));
                let response = ui.interact(
                    rect,
                    Id::unique(("help-problem", n)),
                    Sense::focusable_noninteractive(),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Label,
                        true,
                        format!("{}: {}", tr(symptom), tr(fix)),
                    )
                });
                focus_ring(
                    ui,
                    rect,
                    &response,
                    crate::theme::plugin_metrics::inset_u8(radius::SMALL),
                );
                self.focus_item(&response, &format!("help-problem-{n}"), false);
                if crate::device::HAS_APP_SETTINGS && *symptom == NOT_FOUND {
                    let open = link_button(ui, first_run::OPEN_APP_SETTINGS);
                    self.focus_item(&open, "help-app-settings", false);
                    if open.clicked() {
                        commands.push(Command::OpenAppSettings);
                    }
                }
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                separator(ui);
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            }
            if self.has_files() {
                let words = |ui: &mut Ui| {
                    ui.label(
                        RichText::new(tr("Anything else"))
                            .font(semibold(text::BODY))
                            .color(ON_SURFACE),
                    );
                    ui.label(
                        RichText::new(tr(
                            "Attach nightjar.log from the log folder to a bug report.",
                        ))
                        .font(regular(text::LABEL))
                        .color(ON_SURFACE_VARIANT),
                    );
                };
                let mut button = |ui: &mut Ui| {
                    let logs = quiet_button(ui, "Open log folder");
                    self.focus_item(&logs, "help-logs", false);
                    if logs.clicked() {
                        commands.push(Command::OpenLogs);
                    }
                };
                if safe_area::duo_narrow(ui.ctx()) {
                    words(ui);
                    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
                    button(ui);
                    return;
                }
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 200.0).max(160.0));
                        words(ui);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), button);
                });
            }
        });
    }

    fn help_links(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        // The guides and release notes are web pages: none on an Apple TV, which has no browser.
        if crate::device::HAS_BROWSER {
            self.web_links(ui, commands);
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        }
        ui.label(
            RichText::new(trf("Nightjar {}", &[&crate::VERSION]))
                .font(regular(text::CAPTION))
                .color(ON_SURFACE_VARIANT),
        );
    }

    fn web_links(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(
                crate::theme::plugin_metrics::gap(space::S),
                crate::theme::plugin_metrics::gap(space::S),
            );
            let links: [(&str, &'static str); 3] = [
                (en("Online guide"), "index.md"),
                (
                    en("Controls guide"),
                    "controls.md#nightjar-for-windows-and-linux",
                ),
                (
                    en("Troubleshooting guide"),
                    "TROUBLESHOOTING.md#nightjar-for-windows-and-linux",
                ),
            ];
            for (n, (name, page)) in links.into_iter().enumerate() {
                let button = quiet_button(ui, name);
                self.focus_item(&button, &format!("help-guide-{n}"), false);
                if button.clicked() {
                    commands.push(Command::OpenGuide(page));
                }
            }
            let notes = quiet_button(ui, "Release notes");
            self.focus_item(&notes, "help-releases", false);
            if notes.clicked() {
                commands.push(Command::OpenWebUi(RELEASES.into()));
            }
        });
    }

    /// One shortcut: what it does on the left, its keys or buttons on the right. The row takes
    /// focus (Tab, the arrow keys, the D-pad), so a controller can scroll the list and a screen
    /// reader reads each shortcut whole.
    fn keys_line(&mut self, ui: &mut Ui, key: &str, label: &str, pieces: &[Piece], last: bool) {
        self.keys_line_spoken(ui, key, label, pieces, &glyphs::spoken(pieces), last);
    }

    fn keys_line_spoken(
        &mut self,
        ui: &mut Ui,
        key: &str,
        label: &str,
        pieces: &[Piece],
        spoken: &str,
        last: bool,
    ) {
        let width = ui.available_width();
        let keys_w = glyphs::width(ui, pieces);
        let words = ui.painter().layout(
            label.to_owned(),
            regular(text::BODY),
            *ON_SURFACE,
            (width
                - keys_w
                - crate::theme::plugin_metrics::gap(space::L)
                - 2.0 * crate::theme::plugin_metrics::gap(space::S))
            .max(80.0),
        );
        let height =
            (words.size().y + 2.0 * crate::theme::plugin_metrics::gap(space::S) + 2.0).max(40.0);
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, height), Sense::focusable_noninteractive());
        ui.painter().galley(
            pos2(
                rect.left() + crate::theme::plugin_metrics::gap(space::S),
                rect.center().y - words.size().y / 2.0,
            ),
            words,
            *ON_SURFACE,
        );
        glyphs::paint(
            ui,
            pos2(
                rect.right() - crate::theme::plugin_metrics::gap(space::S) - keys_w,
                rect.center().y,
            ),
            pieces,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label}: {spoken}"))
        });
        focus_ring(
            ui,
            rect,
            &response,
            crate::theme::plugin_metrics::inset_u8(radius::SMALL),
        );
        self.focus_item(&response, key, false);
        if !last {
            separator(ui);
        }
    }
}

/// A hairline between rows, inset like the rows' text.
fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(
        rect.shrink2(vec2(crate::theme::plugin_metrics::gap(space::S), 0.0)),
        0.0,
        shade::TINT_SEPARATOR.get(),
    );
}

/// A card's heading: a small icon and its title.
fn card_title(ui: &mut Ui, icon: Icon, title: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        glyphs::icon(ui.painter(), rect, icon, *ON_SURFACE_VARIANT);
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        ui.label(
            RichText::new(title)
                .font(semibold(text::BODY))
                .color(ON_SURFACE),
        );
    });
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
}

/// The number of a getting-started step on a filled disc.
fn step_badge(ui: &mut Ui, n: usize) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(NUMBER), Sense::hover());
    number(ui, rect, n);
}

/// A step's number in its circle, here and on the first run.
pub(super) const NUMBER: f32 = 28.0;

pub(super) fn number(ui: &Ui, rect: Rect, n: usize) {
    let mut shapes = Vec::new();
    glass::control(&mut shapes, ui.ctx(), rect, rect.height() / 2.0);
    ui.painter().extend(shapes);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        n.to_string(),
        semibold(text::LABEL),
        *ON_SURFACE,
    );
}

/// A card: the settings rows' tint on the stage, `width` wide, at least `min_height` tall. Returns
/// the height its content took.
fn card(ui: &mut Ui, width: f32, min_height: f32, add: impl FnOnce(&mut Ui)) -> f32 {
    let mut natural = 0.0;
    let place = ui.painter().add(egui::Shape::Noop);
    let shown = Frame::new()
        .inner_margin(Margin::symmetric(CARD_MARGIN as i8, 16))
        .show(ui, |ui| {
            ui.set_width(width - 2.0 * CARD_MARGIN);
            natural = ui.vertical(add).response.rect.height();
            ui.set_min_height(min_height);
        });
    let mut shapes = Vec::new();
    glass::group(
        &mut shapes,
        ui.ctx(),
        shown.response.rect,
        f32::from(crate::theme::plugin_metrics::surface_u8(radius::PANEL)),
        group_fill(),
    );
    ui.painter().set(place, egui::Shape::Vec(shapes));
    natural
}

/// Cards in `columns` columns of equal width; the cards of a row take the tallest one's height
/// (measured the frame before), so their edges line up.
fn grid(ui: &mut Ui, id: &str, columns: usize, count: usize, mut cell: impl FnMut(&mut Ui, usize)) {
    let gap = crate::theme::plugin_metrics::gap(space::L);
    let width = ui.available_width();
    let cell_w = ((width - gap * (columns - 1) as f32) / columns as f32).floor();
    // iPhone Duo held sideways: a column at each side of the fold, which is the gap between them.
    let page = ui.available_rect_before_wrap();
    let halves = (columns == 2)
        .then(|| safe_area::duo_columns(ui.ctx(), page.left(), page.right()))
        .flatten();
    let between = halves.map_or(gap, |[left, right]| right.min - left.max);
    let key = Id::unique(("help-grid", id, columns));
    let heights: Vec<f32> = ui.ctx().data(|d| d.get_temp(key)).unwrap_or_default();
    let mut measured = Vec::new();
    for row in 0..count.div_ceil(columns) {
        let min_height = heights.get(row).copied().unwrap_or(0.0);
        let mut tallest: f32 = 0.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for column in 0..columns {
                let n = row * columns + column;
                if n >= count {
                    break;
                }
                if column > 0 {
                    ui.add_space(between - gap);
                }
                tallest = tallest.max(card(
                    ui,
                    halves.map_or(cell_w, |halves| halves[column].span()),
                    min_height,
                    |ui| cell(ui, n),
                ));
            }
        });
        ui.add_space(gap);
        measured.push(tallest);
    }
    if measured
        .iter()
        .zip(&heights)
        .any(|(a, b)| (a - b).abs() > 0.5)
        || measured.len() != heights.len()
    {
        ui.ctx().data_mut(|d| d.insert_temp(key, measured));
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests;
