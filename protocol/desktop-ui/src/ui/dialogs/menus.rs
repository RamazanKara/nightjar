//! Popover menus, PC switcher sheet, game menu builders, PIN pad, and dialog layout helpers.

use super::*;

/// A game's menu: its title and what it offers, the action selecting it does first. None when the
/// game is gone from the PC. A favourite whose PC's library is not known (away with nothing saved,
/// not read yet, or the game gone) still has its menu, from the stored star: its card is on Home.
pub(in crate::ui) fn game_menu(
    host: &Host,
    game: GameTarget,
    favourites: &[crate::config::Favourite],
    hidden: &[crate::config::Favourite],
    show_library: bool,
) -> Option<(String, Vec<GameAction>)> {
    match game {
        GameTarget::Library { app, favourite } => {
            let listed = host
                .library()
                .and_then(|l| l.games.iter().find(|g| g.app_id == app));
            let (title, starred) = match listed {
                Some(entry) => {
                    let sources: Vec<Source> = std::iter::once(Source::of(host)).collect();
                    let star = console::favourite_for(&sources, host.id, app);
                    (
                        entry.title.clone(),
                        star.map(|star| favourites.iter().any(|f| f.same_game(&star))),
                    )
                }
                None if favourite => (
                    stored_favourite(host, app, favourites)?.title.clone(),
                    Some(true),
                ),
                None => return None,
            };
            let mut actions = vec![GameAction::Open];
            if let Some(starred) = starred {
                actions.push(if starred {
                    GameAction::Unstar
                } else {
                    GameAction::Star
                });
            }
            if let Some(entry) = listed.filter(|_| !host.record.unique_id.is_empty()) {
                let hides = console::is_hidden(&Source::of(host), &entry.install_id, app, hidden);
                actions.push(if hides {
                    GameAction::Unhide
                } else {
                    GameAction::Hide
                });
            }
            if classic_of(host, game, favourites).is_some() {
                actions.push(GameAction::Settings);
            }
            if host.paired() && show_library {
                actions.push(GameAction::Library);
            }
            Some((title, actions))
        }
        GameTarget::Classic { app } => {
            if host.reach != Reach::Online || !host.paired() || !library::has_list_access(host) {
                return None;
            }
            let Apps::Loaded(apps) = &host.apps else {
                return None;
            };
            let entry = apps.iter().find(|a| a.id == app)?;
            let running = is_running_entry(host, entry);
            let mut actions = vec![if running {
                GameAction::Resume
            } else {
                GameAction::Play
            }];
            if !entry.is_control_action() {
                actions.push(GameAction::Settings);
                if !host.record.unique_id.is_empty() {
                    let hides =
                        console::is_hidden(&Source::of(host), &entry.uuid, entry.id as u32, hidden);
                    actions.push(if hides {
                        GameAction::Unhide
                    } else {
                        GameAction::Hide
                    });
                }
            }
            Some((entry.name.clone(), actions))
        }
    }
}

/// The game a menu is about, as "When Nightjar opens" keeps it; None for what is not a game (a
/// control action) or a PC without a unique id to find it by again.
pub(in crate::ui) fn open_game_of(
    host: &Host,
    game: GameTarget,
    favourites: &[crate::config::Favourite],
) -> Option<crate::config::OpenGame> {
    let (install_id, app_id, title) = match game {
        GameTarget::Library { app, .. } => match host
            .library()
            .and_then(|l| l.games.iter().find(|g| g.app_id == app))
        {
            Some(entry) => (entry.install_id.clone(), app, entry.title.clone()),
            None => {
                let star = stored_favourite(host, app, favourites)?;
                (star.install_id.clone(), app, star.title.clone())
            }
        },
        GameTarget::Classic { app } => {
            let Apps::Loaded(apps) = &host.apps else {
                return None;
            };
            let entry = apps
                .iter()
                .find(|a| a.id == app)
                .filter(|a| !a.is_control_action())?;
            (entry.uuid.clone(), entry.id as u32, entry.name.clone())
        }
    };
    let unique_id = host.record.unique_id.clone();
    (!unique_id.is_empty()).then_some(crate::config::OpenGame {
        host: unique_id,
        install_id,
        app_id,
        title,
    })
}

/// The game menu's row for "When Nightjar opens": take it back on the chosen game, else choose it.
pub(in crate::ui) fn open_on_start_action(
    host: &Host,
    game: GameTarget,
    favourites: &[crate::config::Favourite],
    chosen: Option<&crate::config::OpenGame>,
) -> Option<GameAction> {
    let this = open_game_of(host, game, favourites)?;
    Some(if chosen.is_some_and(|c| c.same_game(&this)) {
        GameAction::StopOpenOnStart
    } else {
        GameAction::OpenOnStart
    })
}

/// What hiding a game menu's game stores: every copy of a library title, or the one classic entry.
pub(in crate::ui) fn hide_keys_of(
    launcher: &Launcher,
    host: &Host,
    game: GameTarget,
    sources: &[Source<'_>],
) -> Vec<crate::config::Favourite> {
    match game {
        GameTarget::Library { app, .. } => launcher
            .library
            .game_copies(sources, &launcher.hidden_games, host.id, app)
            .keys
            .clone(),
        GameTarget::Classic { app } => {
            let Apps::Loaded(apps) = &host.apps else {
                return Vec::new();
            };
            apps.iter()
                .find(|a| a.id == app)
                .map(|a| crate::config::Favourite {
                    host: host.record.unique_id.clone(),
                    install_id: a.uuid.clone(),
                    app_id: a.id as u32,
                    title: a.name.clone(),
                })
                .into_iter()
                .collect()
        }
    }
}

/// The classic app entry a game menu's game starts through, once the PC's app list is loaded. A
/// game its library does not list is found by its stored star, if it has one.
pub(in crate::ui) fn classic_of<'a>(
    host: &'a Host,
    game: GameTarget,
    favourites: &[crate::config::Favourite],
) -> Option<&'a nightjar_policy::http::App> {
    let Apps::Loaded(apps) = &host.apps else {
        return None;
    };
    match game {
        GameTarget::Classic { app } => apps.iter().find(|a| a.id == app),
        GameTarget::Library { app, .. } => {
            let install_id = match host
                .library()
                .and_then(|l| l.games.iter().find(|g| g.app_id == app))
            {
                Some(entry) => entry.install_id.as_str(),
                None => stored_favourite(host, app, favourites)?.install_id.as_str(),
            };
            let pairs: Vec<(i32, &str)> = apps.iter().map(|a| (a.id, a.uuid.as_str())).collect();
            console::saved_classic_app(&pairs, install_id, app)
                .and_then(|id| apps.iter().find(|a| a.id == id))
        }
    }
}

/// The star stored for game `app` on `host`, matched as Home's Favourites row matches a star
/// whose library is not known: by the PC's unique id and the saved app id.
pub(super) fn stored_favourite<'a>(
    host: &Host,
    app: u32,
    favourites: &'a [crate::config::Favourite],
) -> Option<&'a crate::config::Favourite> {
    let unique_id = host.record.unique_id.as_str();
    favourites
        .iter()
        .find(|f| !unique_id.is_empty() && f.host == unique_id && f.app_id == app)
}

/// "Waking <PC>…" while the wake packets go out or a wake relay is asked, with a way to stop.
pub(in crate::ui) fn waking(ctx: &egui::Context, waking: &WakingView, commands: &mut Vec<Command>) {
    modal(ctx, "waking", |ui| {
        fit_width(ui, 400.0);
        dialog_title(ui, trf("Waking {}…", &[&waking.host]));
        let line = if waking.status.is_empty() {
            tr("Sending Wake-on-LAN until the PC answers.")
        } else {
            &waking.status
        };
        waiting_row(ui, line);
        dialog_buttons(ui, |ui| {
            let r = quiet_button(ui, "Cancel");
            r.request_focus();
            if r.clicked() {
                commands.push(Command::CancelWake);
            }
        });
    });
}

/// The dialog for one waiting device.
pub(in crate::ui) fn approve_dialog(host: &Host, request: &PairingRequest) -> Dialog {
    Dialog::ApprovePairing {
        host: host.id,
        request: request.id.clone(),
        name: short_device_name(&request.name),
        address: request.address.clone(),
        pc: host.display_name().to_owned(),
        pin: String::new(),
        busy: false,
        invite: request.invite.clone().map(Box::new),
    }
}

/// Relative expiry text for an invite's deadline (`expires` and `now` in unix seconds).
pub(in crate::ui) fn invite_ends_in(expires: u64, now: u64) -> String {
    let secs = expires.saturating_sub(now);
    let mins = secs.div_ceil(60).max(1);
    if mins < 60 {
        trf("Ends in {} min", &[&mins])
    } else {
        let hours = mins.div_ceil(60);
        if hours == 1 {
            tr("Ends in 1 hour").to_owned()
        } else {
            trf("Ends in {} hours", &[&hours])
        }
    }
}

/// A device names itself, at any length; a row stays one row.
pub(in crate::ui) fn short_device_name(name: &str) -> String {
    const MOST: usize = 32;
    if name.chars().count() <= MOST {
        name.to_owned()
    } else {
        name.chars().take(MOST).chain(['…']).collect()
    }
}

/// How many digits a pairing PIN has.
pub(super) const PIN_LENGTH: usize = 4;

/// Too short a window for a PIN's slots and keys at their full height, with a two-row title.
pub(super) fn short_window(ctx: &egui::Context) -> bool {
    ctx.content_rect().height() < 600.0
}

/// The digit pad of a PIN, for a controller or the mouse; the keyboard's digits work beside it.
/// True when this frame's digit filled the PIN.
pub(super) fn pin_pad(
    ui: &mut Ui,
    pin: &mut String,
    focus_first: bool,
    focused: &mut bool,
) -> bool {
    pin_pad_len(ui, pin, PIN_LENGTH, focus_first, focused)
}

/// Digit pad supporting `max_len` digits (4 for ordinary pairing PINs, 6 for invite codes).
pub(super) fn pin_pad_len(
    ui: &mut Ui,
    pin: &mut String,
    max_len: usize,
    focus_first: bool,
    focused: &mut bool,
) -> bool {
    let short = short_window(ui.ctx());
    let gap = if short { 6.0 } else { 12.0 };
    let key_size = vec2(100.0, if short { 44.0 } else { 56.0 });
    let before = pin.len();
    let enabled = ui.is_enabled();
    if enabled {
        let (typed, erase) = ui.input(|i| {
            let typed: String = i
                .events
                .iter()
                .filter_map(|e| {
                    if let egui::Event::Text(t) = e {
                        Some(t.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            (typed, i.key_pressed(Key::Backspace))
        });
        pin.extend(typed.chars().filter(char::is_ascii_digit));
        if erase {
            pin.pop();
        }
    }
    let digit_key = |ui: &mut Ui, digit: char, pin: &mut String, focused: &mut bool| {
        let word = digit.to_string();
        let key = pin_key(ui, None, &word, &word, Tone::Quiet, key_size);
        if focus_first && digit == '1' {
            key.request_focus();
            *focused = true;
        }
        if key.clicked() {
            pin.push(digit);
        }
    };
    // In the middle of the dialog, as its slots are.
    let indent = ((ui.available_width() - key_size.x * 3.0 - gap * 2.0) / 2.0).max(0.0);
    ui.spacing_mut().item_spacing = vec2(gap, gap);
    for digits in [['1', '2', '3'], ['4', '5', '6'], ['7', '8', '9']] {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            for digit in digits {
                digit_key(ui, digit, pin, focused);
            }
        });
    }
    ui.horizontal(|ui| {
        ui.add_space(indent + key_size.x + gap);
        digit_key(ui, '0', pin, focused);
        let said = tr("Delete digit");
        if pin_key(ui, Some(Icon::Backspace), "", said, Tone::Quiet, key_size)
            .on_hover_text(said)
            .clicked()
        {
            pin.pop();
        }
    });
    pin.truncate(max_len);
    before < max_len && pin.len() == max_len
}

/// Where a popover menu opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    /// Under the ⋮ that opened it, right edges lined up (above it when there is no room below).
    Below(Rect),
    /// Under the button that opened it, left edges lined up, for one at the start of its row.
    Under(Rect),
    /// Beside the focused card it belongs to (F2, Shift+F10, Y or X), at its top.
    Beside(Rect),
    /// At the pointer of a right-click.
    Point(Pos2),
    /// Nothing to point at: in the middle of the window, over a dimmed page.
    Center,
}

/// Where a menu of `size` goes for `anchor`, kept inside `screen` with a margin: flipped above or
/// to the other side where it would not fit, then pushed in.
pub fn place(anchor: Anchor, size: Vec2, screen: Rect) -> Pos2 {
    const GAP: f32 = 6.0;
    const EDGE: f32 = 8.0;
    let fits_below = |y: f32| y + size.y <= screen.bottom() - EDGE;
    let fits_right = |x: f32| x + size.x <= screen.right() - EDGE;
    let under = |r: Rect| {
        if fits_below(r.bottom() + GAP) {
            r.bottom() + GAP
        } else {
            r.top() - GAP - size.y
        }
    };
    let (x, y) = match anchor {
        Anchor::Below(r) => (r.right() - size.x, under(r)),
        Anchor::Under(r) => (r.left(), under(r)),
        Anchor::Beside(r) => (
            if fits_right(r.right() + GAP) {
                r.right() + GAP
            } else {
                r.left() - GAP - size.x
            },
            r.top(),
        ),
        Anchor::Point(p) => (
            if fits_right(p.x) { p.x } else { p.x - size.x },
            if fits_below(p.y) { p.y } else { p.y - size.y },
        ),
        Anchor::Center => (
            screen.center().x - size.x / 2.0,
            screen.center().y - size.y / 2.0,
        ),
    };
    let x = x
        .min(screen.right() - EDGE - size.x)
        .max(screen.left() + EDGE);
    let y = y
        .min(screen.bottom() - EDGE - size.y)
        .max(screen.top() + EDGE);
    Pos2::new(x, y)
}

/// The choice after `now` in `all`, back to the first after the last.
pub(super) fn next_of<T: Copy + PartialEq>(all: &[T], now: T) -> T {
    let at = all
        .iter()
        .position(|v| *v == now)
        .map_or(0, |i| (i + 1) % all.len());
    all[at]
}

/// One row of a popover menu.
pub struct MenuRow {
    pub icon: Icon,
    /// The English label (translated when drawn).
    pub label: &'static str,
    /// The key that does the same from the card, shown at the right.
    pub hint: Option<&'static str>,
    /// Destructive rows sit last, under a divider, in the error colour.
    pub destructive: bool,
    /// Why the row cannot be chosen now; shown under its label.
    pub blocked: Option<&'static str>,
    /// Opens a page. An optional translated summary sits below the label.
    pub submenu: Option<String>,
}

impl MenuRow {
    pub(super) fn choice(icon: Icon, label: &'static str, current: &'static str) -> Self {
        Self {
            icon,
            label,
            hint: Some(current),
            destructive: false,
            blocked: None,
            submenu: None,
        }
    }
}

#[derive(Default)]
pub(super) struct PopoverOptions {
    pub focus: Option<usize>,
    pub target: Option<u64>,
    pub pc: bool,
    pub divide: Option<usize>,
}

impl PopoverOptions {
    pub(super) fn first(focus_first: bool, target: Option<u64>) -> Self {
        Self {
            focus: focus_first.then_some(0),
            target,
            ..Default::default()
        }
    }
}

/// What a menu did this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    Open,
    Chosen(usize),
    /// A press outside it: it closes, as any menu does.
    Dismissed,
}

/// A popover menu: a raised panel by its anchor with a heading (what it is for) and rows of icon,
/// label and shortcut. It takes the keyboard and the pointer while open but leaves the page as it
/// is (no dimming), and scrolls with faded edges in a window too short for it.
#[allow(clippy::too_many_arguments)]
pub(super) fn popover(
    ctx: &egui::Context,
    name: &str,
    anchor: Anchor,
    title: &str,
    subtitle: Option<String>,
    rows: &[MenuRow],
    note: Option<&str>,
    options: PopoverOptions,
) -> (MenuOutcome, bool) {
    let screen = ctx.content_rect();
    let mut outcome = MenuOutcome::Open;
    let mut focused = false;
    let dismissed = menu_shell(ctx, name, anchor, |ui, id| {
        // The rows' widths: the longest label and hint, at least a comfortable width.
        let measure = |text: &str, font: egui::FontId| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
                .size()
                .x
        };
        let widest = rows
            .iter()
            .map(|row| {
                let line = measure(tr(row.label), semibold(text::CONTROL));
                let hint = row
                    .hint
                    .map_or(0.0, |h| 24.0 + measure(tr(h), regular(text::LABEL)));
                let arrow = if row.submenu.is_some() { 24.0 } else { 0.0 };
                ROW_WORDS + ROW_PAD + arrow + line + hint
            })
            .fold(if options.pc { 284.0 } else { 240.0 }, f32::max);
        let title_w = measure(title, semibold(text::BODY)) + 2.0 * ROW_PAD;
        let width = widest
            .max(if options.pc { title_w.min(380.0) } else { 0.0 })
            .min(menu_room(ctx, screen, anchor).width() - 32.0);
        ui.set_width(width);
        // egui lays a new area out in at most 600x400 points: let the menu take the available room
        // less its margins instead, so it scrolls only when the window is too short.
        let avail_h = menu_room(ctx, screen, anchor).height();
        let edge_pad = 16.0;
        let frame_pad = 2.0 * MENU_MARGIN;
        ui.set_max_height(avail_h - edge_pad - frame_pad);
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        let top = ui.cursor().top();
        ui.ctx()
            .accesskit_node_builder(ui.layer_id().id, |menu| menu.set_label(title));
        // A PC's menu says whose it is and how that PC stands; a cover or a tool under a menu
        // already says what it is for.
        if options.pc {
            heading(ui, title, subtitle.as_deref(), width);
        }
        let note = note.map(|n| {
            let text = RichText::new(tr(n))
                .font(regular(text::LABEL))
                .color(ON_SURFACE_VARIANT);
            egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Wrap),
                width - 2.0 * ROW_PAD,
                egui::TextStyle::Body,
            )
        });
        let below = note.as_ref().map_or(0.0, |n| 10.0 + n.size().y);
        // The available height less its outer/frame margins, the heading, the list's own margin and
        // the note: wherever the menu is placed, it then fits inside the window.
        let heading = ui.cursor().top() - top;
        let room = (avail_h - edge_pad - frame_pad - heading - below).max(CONTROL_HEIGHT);
        menu_list(ui, id, room, |ui| {
            let mut divided = false;
            for (n, row) in rows.iter().enumerate() {
                if (row.destructive && !divided && n > 0) || options.divide == Some(n) {
                    divider(ui);
                }
                divided |= row.destructive;
                let response = menu_row(ui, row, options.pc);
                if options.focus == Some(n) {
                    response.request_focus();
                    response.scroll_to_me(None);
                    focused = true;
                }
                // A poll can change the game, replace a row, or grant a previously locked action.
                let clicked = match options.target {
                    Some(target) => clicked_for(&response, (target, row.label, row.blocked)),
                    None => response.clicked(),
                };
                let expand = row.submenu.is_some()
                    && response.has_focus()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowRight));
                if (clicked || expand) && row.blocked.is_none() {
                    outcome = MenuOutcome::Chosen(n);
                }
            }
        });
        if let Some(note) = note {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.add_space(ROW_PAD);
                ui.label(note);
            });
            ui.add_space(4.0);
        }
    });
    if dismissed && outcome == MenuOutcome::Open {
        outcome = MenuOutcome::Dismissed;
    }
    (outcome, focused)
}

/// Whose menu it is, and a line of how that stands.
fn heading(ui: &mut Ui, title: &str, line: Option<&str>, width: f32) {
    ui.add_space(space::S);
    ui.horizontal(|ui| {
        ui.add_space(ROW_PAD);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let room = width - 2.0 * ROW_PAD;
            let mut job = egui::text::LayoutJob::simple_singleline(
                title.to_owned(),
                bold(text::BODY),
                *ON_SURFACE,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            ui.label(job);
            if let Some(line) = line {
                // Keep the recovery actions reachable even with an unusually
                // long translation or running game title.
                let mut job = egui::text::LayoutJob::simple(
                    line.to_owned(),
                    regular(text::LABEL),
                    *ON_SURFACE_VARIANT,
                    room,
                );
                job.wrap.max_rows = 3;
                ui.label(job);
            }
        });
    });
    divider(ui);
}

/// Where a menu by its anchor may go: below the top bar, which it never covers, and inside the
/// screen's safe area (a TV's overscan, a notch, a home indicator). A sheet in the middle takes
/// the whole safe area.
pub(super) fn menu_room(ctx: &egui::Context, screen: Rect, anchor: Anchor) -> Rect {
    let safe = safe_area::safe_area(ctx);
    let top = if anchor == Anchor::Center {
        safe.top
    } else {
        frame::bar_band(ctx).max
    };
    Rect::from_min_max(
        Pos2::new(screen.left() + safe.left, screen.top() + top),
        Pos2::new(screen.right() - safe.right, screen.bottom() - safe.bottom),
    )
}

/// What every menu stands on: a clear layer that takes the pointer and, by its anchor, the raised
/// glass that holds `add`. Says whether a press outside closed it.
pub(super) fn menu_shell(
    ctx: &egui::Context,
    name: &str,
    anchor: Anchor,
    add: impl FnOnce(&mut Ui, Id),
) -> bool {
    let id = Id::unique(("menu", name));
    let screen = ctx.content_rect();
    let last = ctx.memory(|m| m.area_rect(id));
    let size = last.map_or(vec2(280.0, 320.0), |r| r.size());
    // A clear layer between the page and the menu takes the pointer, so the page under the menu
    // neither lights up nor takes the click that closes it. With nothing to point at, it dims
    // the page as a dialog does.
    let catch = egui::Area::new(id.with("backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            if anchor == Anchor::Center {
                ui.painter().rect_filled(screen, 0.0, dialog_scrim());
            }
            let catch = ui.allocate_rect(screen, Sense::click());
            catch.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Close menu"))
            });
            catch
        })
        .inner;
    let frame = Frame::new().inner_margin(Margin::same(MENU_MARGIN as i8));
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(place(anchor, size, menu_room(ctx, screen, anchor)))
        .constrain(false)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                glass_behind(
                    ui,
                    glass::Material::Menu,
                    design_tokens::RADIUS_GROUP,
                    MENU_MARGIN,
                    |ui| add(ui, id),
                )
            });
        });
    // The menu holds the keyboard while open; a click outside closes it (on the release, so
    // nothing under it takes that click).
    ctx.memory_mut(|m| m.set_modal_layer(area.response.layer_id));
    catch.clicked() || catch.secondary_clicked()
}

/// A menu's rows, `room` tall at most, scrolling with faded edges and keeping the focus in view.
pub(super) fn menu_list(ui: &mut Ui, id: Id, room: f32, add: impl FnOnce(&mut Ui)) {
    // A thin bar that always shows when the list scrolls.
    ui.spacing_mut().scroll = egui::style::ScrollStyle {
        foreground_color: true,
        ..egui::style::ScrollStyle::thin()
    };
    let list = egui::ScrollArea::vertical()
        .id_salt(id.with("rows"))
        .max_height(room)
        .show(ui, |ui| {
            let follow = id.with("focus");
            let mut last = ui
                .ctx()
                .data(|d| d.get_temp::<Option<Id>>(follow))
                .flatten();
            crate::gui::follow_focus(ui, &mut last);
            ui.ctx().data_mut(|d| d.insert_temp(follow, last));
            add(ui);
        });
    crate::ui::coast::note(ui, &list);
    scroll_fades(ui, &list, menu_fill());
}

/// The PCs behind the top bar's capsule: a row for each with its status dot, its name and what it
/// is doing, and a mark on `current`, the one the capsule shows. The row under them adds another PC:
/// it is chosen as the one after the last. `focus_first` puts the ring on the first row; opened by
/// the pointer there is no ring until a key asks for one.
pub fn pc_sheet(
    ctx: &egui::Context,
    anchor: Anchor,
    hosts: &[&Host],
    current: u64,
    focus_first: bool,
) -> (MenuOutcome, bool) {
    let screen = ctx.content_rect();
    let mut outcome = MenuOutcome::Open;
    let mut focused = false;
    let dismissed = menu_shell(ctx, "pc-sheet", anchor, |ui, id| {
        let lines: Vec<_> = hosts.iter().copied().map(pcs::pc_line_of).collect();
        let words = hosts.iter().zip(&lines);
        let width = sheet_width(ui, words.map(|(h, line)| (h.display_name(), line.words())));
        ui.set_width(width);
        ui.ctx()
            .accesskit_node_builder(ui.layer_id().id, |menu| menu.set_label(tr("PCs")));
        let room = menu_room(ctx, screen, anchor).height() - 16.0 - 2.0 * MENU_MARGIN;
        ui.set_max_height(room);
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        menu_list(ui, id, room.max(CONTROL_HEIGHT), |ui| {
            let rows: Vec<Response> = hosts
                .iter()
                .map(|host| pc_row(ui, host, host.id == current))
                .collect();
            divider(ui);
            let add = MenuRow {
                icon: Icon::Plus,
                label: en("Add PC"),
                hint: None,
                destructive: false,
                blocked: None,
                submenu: None,
            };
            if menu_row(ui, &add, true).clicked() {
                outcome = MenuOutcome::Chosen(hosts.len());
            }
            let asked = ui.input(|i| {
                [Key::ArrowDown, Key::ArrowUp, Key::Tab]
                    .iter()
                    .any(|key| i.key_pressed(*key))
            });
            let by_key = asked && !rows.iter().any(Response::has_focus);
            if let Some(first) = rows.first().filter(|_| focus_first || by_key) {
                first.request_focus();
                focused = true;
                // That key's move ends here, on the first row, not one further.
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            // Discovery can reorder the PCs while a button is held.
            if let Some(n) = rows
                .iter()
                .zip(hosts)
                .position(|(row, host)| pc_card_clicked(row, host, false))
            {
                outcome = MenuOutcome::Chosen(n);
            }
        });
    });
    if dismissed && outcome == MenuOutcome::Open {
        outcome = MenuOutcome::Dismissed;
    }
    (outcome, focused)
}

/// A line of a [`choice_sheet`]: its words, its icon, and whether it is the one chosen.
pub(in crate::ui) type SheetChoice = (String, Option<Icon>, bool);

/// The search over a [`choice_sheet`]'s lines.
pub(in crate::ui) struct ChoiceSearch<'a> {
    /// What is typed.
    pub words: &'a mut String,
    /// A new list has the focus on the field: there is a keyboard in hand.
    pub first: bool,
}

/// A row's choices as the PC sheet lists the PCs. Without a fixed width, fit the names and wrap
/// long ones. A new list has the focus on the chosen line. With `search` a field over
/// the lines narrows them; what is chosen is always the place in `choices`.
pub(in crate::ui) fn choice_sheet(
    ctx: &egui::Context,
    anchor: Anchor,
    width: Option<f32>,
    choices: &[SheetChoice],
    opened: bool,
    mut search: Option<ChoiceSearch<'_>>,
) -> MenuOutcome {
    let screen = ctx.content_rect();
    let mut outcome = MenuOutcome::Open;
    let dismissed = menu_shell(ctx, "choices", anchor, |ui, id| {
        let fit_names = width.is_none();
        let width = width.unwrap_or_else(|| {
            sheet_width(ui, choices.iter().map(|(name, ..)| (name.as_str(), "")))
        });
        ui.set_width(width.min(screen.width() - 32.0));
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        // The shell remembers the last list's height, which may have been a shorter one.
        let mut room = menu_room(ctx, screen, anchor).height() - 16.0 - 2.0 * MENU_MARGIN;
        ui.set_max_height(room);
        let (mut typing, mut to_lines) = (false, false);
        let mut found: Vec<usize> = (0..choices.len()).collect();
        if let Some(search) = search.as_mut() {
            let size = vec2(ui.available_width(), CONTROL_HEIGHT);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let mut focus = opened && search.first;
            let field = id.with("search");
            let (response, asked) = search::field(
                ui,
                field,
                rect,
                search.words,
                &mut focus,
                tr("Search"),
                true,
            );
            (typing, to_lines) = (response.has_focus(), asked.is_some());
            let titles: Vec<&str> = choices.iter().map(|(words, ..)| words.as_str()).collect();
            found = nightjar_policy::split_screen::find_games(&titles, search.words);
            room -= CONTROL_HEIGHT + ROW_GAP;
        }
        let top = ui.cursor().top();
        if found.is_empty() {
            ui.add_space(ROW_PAD);
            ui.horizontal(|ui| {
                ui.add_space(ROW_PAD);
                ui.label(
                    RichText::new(tr("No games match your search."))
                        .font(regular(text::BODY))
                        .color(*ON_SURFACE_VARIANT),
                );
            });
        }
        menu_list(ui, id, room.max(CONTROL_HEIGHT), |ui| {
            let rows: Vec<Response> = found
                .iter()
                .map(|n| &choices[*n])
                .map(|(words, icon, chosen)| {
                    sheet_row(ui, words, *icon, *chosen, typing, fit_names)
                })
                .collect();
            let focus = id.with("choice-focus");
            let active = rows.iter().position(Response::has_focus);
            if let Some(index) = active {
                ui.data_mut(|d| d.insert_temp(focus, index));
            }
            let chosen = found.iter().position(|n| choices[*n].2).unwrap_or(0);
            let at = if to_lines {
                0
            } else if opened {
                chosen
            } else {
                ui.data(|d| d.get_temp::<usize>(focus))
                    .unwrap_or(chosen)
                    .min(rows.len().saturating_sub(1))
            };
            if let Some(row) = rows
                .get(at)
                .filter(|_| to_lines || !typing && active.is_none())
            {
                row.request_focus();
                // That key's move ends here, not one further.
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            if let Some(n) = rows.iter().position(Response::clicked) {
                outcome = MenuOutcome::Chosen(found[n]);
            }
        });
        // The list keeps its height while a search narrows it, so the field stays where it is.
        let all = choices.len() as f32 * (design_tokens::SIZE_TOUCH_MIN + ROW_GAP);
        let left = top + (all - ROW_GAP).min(room) - ui.cursor().top();
        if search.is_some() && left > 0.0 {
            ui.add_space(left);
        }
    });
    if outcome == MenuOutcome::Open
        && (dismissed || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)))
    {
        outcome = MenuOutcome::Dismissed;
    }
    outcome
}

/// `typing`: the focus is in the search over the lines, and a pointer that only passes leaves it there.
fn sheet_row(
    ui: &mut Ui,
    words: &str,
    icon: Option<Icon>,
    chosen: bool,
    typing: bool,
    wrap: bool,
) -> Response {
    let mut job = egui::text::LayoutJob::simple_singleline(
        words.to_owned(),
        semibold(text::CONTROL),
        *ON_SURFACE,
    );
    let room =
        ui.available_width() - PC_ROW_MARK - if icon.is_some() { ROW_WORDS } else { ROW_PAD };
    if wrap {
        job.wrap.max_width = room.max(1.);
    } else {
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(1.0));
    }
    let line = ui.painter().layout_job(job);
    let size = vec2(
        ui.available_width(),
        design_tokens::SIZE_TOUCH_MIN.max(line.size().y + ROW_PAD),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let (lit, pressed) = if typing {
        (response.hovered(), response.is_pointer_button_down_on())
    } else {
        hover_takes_focus(ui, &response)
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, chosen, words.to_owned())
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    row_surface(ui, rect, &response, lit, pressed);
    let icon_at = |x: f32| Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(ROW_ICON));
    let mut left = rect.left() + ROW_PAD;
    if let Some(icon) = icon {
        let at = icon_at(left + ROW_ICON / 2.0);
        icons::paint(ui.painter(), icon, at, *ON_SURFACE_VARIANT);
        left = rect.left() + ROW_WORDS;
    }
    let y = rect.center().y - line.size().y / 2.0;
    ui.painter().galley(pos2(left, y), line, *ON_SURFACE);
    if chosen {
        let mark = icon_at(rect.right() - ROW_PAD - ROW_ICON / 2.0);
        icons::paint(ui.painter(), Icon::Check, mark, *ON_SURFACE);
    }
    response
}

/// A menu row's state: the pointer moving onto it takes the focus there, and only the focused row
/// lights, so one highlight shows whether the pointer or the keys moved last (a resting pointer no
/// longer lights a second row beside the focus). Lit and pressed; neither for a row that is off.
pub(in crate::ui) fn hover_takes_focus(ui: &Ui, response: &Response) -> (bool, bool) {
    if !ui.is_enabled() {
        return (false, false);
    }
    let moved_in = response.hovered() && ui.input(|i| i.pointer.is_moving());
    if moved_in && !response.has_focus() {
        response.request_focus();
    }
    (
        response.has_focus() || moved_in,
        response.is_pointer_button_down_on(),
    )
}

/// The width of a sheet of [`sheet_line`]s: its widest name or line, within reason.
pub(super) fn sheet_width<'a>(ui: &Ui, rows: impl Iterator<Item = (&'a str, &'a str)>) -> f32 {
    let measure = |text: &str, font: egui::FontId| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
            .size()
            .x
    };
    let widest = rows
        .map(|(name, line)| {
            measure(name, semibold(text::CONTROL)).max(measure(line, regular(text::LABEL)))
        })
        .fold(0.0_f32, f32::max);
    (ROW_WORDS + widest + PC_ROW_MARK)
        .clamp(240.0, 420.0)
        .min(ui.ctx().content_rect().width() - 32.0)
}

const PC_ROW_H: f32 = 52.0;
/// What a PC row keeps free at its right for the mark.
const PC_ROW_MARK: f32 = 8.0 + ROW_ICON + ROW_PAD;

fn pc_row(ui: &mut Ui, host: &Host, current: bool) -> Response {
    let line = pcs::pc_line_of(host);
    let row = SheetRow {
        name: host.display_name(),
        line: line.words(),
        chosen: current,
        enabled: !pcs::card_checking(host),
    };
    sheet_line(ui, row, |ui, at| {
        let mut dot = Vec::new();
        chrome::pc_dot(&mut dot, at, host);
        ui.painter().extend(dot);
    })
}

/// A row of two lines: what it is, and more about it under that.
pub(super) struct SheetRow<'a> {
    pub name: &'a str,
    pub line: &'a str,
    /// It has the mark.
    pub chosen: bool,
    /// One that is off keeps the focus and takes no press.
    pub enabled: bool,
}

/// Draws a [`SheetRow`], with `sign` for what stands before its words, around the given point.
pub(super) fn sheet_line(ui: &mut Ui, row: SheetRow<'_>, sign: impl FnOnce(&Ui, Pos2)) -> Response {
    let SheetRow {
        name,
        line,
        chosen,
        enabled,
    } = row;
    let width = ui.available_width();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::focusable_noninteractive()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, PC_ROW_H), sense);
    let (lit, pressed) = hover_takes_focus(ui, &response);
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{name}, {line}"));
        info.selected = Some(chosen);
        info
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    row_surface(ui, rect, &response, lit, pressed);
    let at = pos2(rect.left() + ROW_PAD + ROW_ICON / 2.0, rect.center().y);
    sign(ui, at);
    let room = width - ROW_WORDS - PC_ROW_MARK;
    let words = |text: &str, font: egui::FontId, ink: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        ui.painter().layout_job(job)
    };
    let upper = words(name, semibold(text::CONTROL), *ON_SURFACE);
    let lower = words(line, regular(text::LABEL), *ON_SURFACE_VARIANT);
    let x = rect.left() + ROW_WORDS;
    let top = rect.center().y - (upper.size().y + lower.size().y) / 2.0;
    let below = top + upper.size().y;
    ui.painter().galley(Pos2::new(x, top), upper, *ON_SURFACE);
    ui.painter()
        .galley(Pos2::new(x, below), lower, *ON_SURFACE_VARIANT);
    if chosen {
        let mark = Rect::from_center_size(
            Pos2::new(rect.right() - ROW_PAD - ROW_ICON / 2.0, rect.center().y),
            Vec2::splat(ROW_ICON),
        );
        icons::paint(ui.painter(), Icon::Check, mark, *ON_SURFACE);
    }
    response
}

/// A thin line between a menu's parts.
fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(ROW_PAD),
        rect.center().y,
        Stroke::new(1.0, shade::TINT_SEPARATOR.get()),
    );
}

/// The menu around its rows: their corners follow its own.
pub(super) const MENU_MARGIN: f32 = design_tokens::RADIUS_GROUP - design_tokens::RADIUS_CONTROL;
pub(super) const ROW_GAP: f32 = 2.0;

/// What a menu stands on, which its list fades into where it is cut short.
pub(in crate::ui) fn menu_fill() -> Color32 {
    popover::PopoverPalette::current().fill
}

/// A menu row's own start: its corner follows the menu's, and its icon and words line up in all.
const ROW_PAD: f32 = 12.0;
const ROW_ICON: f32 = 20.0;
const ROW_WORDS: f32 = ROW_PAD + ROW_ICON + 12.0;

/// The fill and the focus of a menu's row. The ring stands inside: rows touch, and the list cuts
/// what leaves it.
fn row_surface(ui: &Ui, rect: Rect, response: &Response, lit: bool, pressed: bool) {
    let mut shapes = Vec::new();
    lift_shapes(
        &mut shapes,
        ui.ctx(),
        rect,
        design_tokens::RADIUS_CONTROL,
        lit,
        pressed,
    );
    ui.painter().extend(shapes);
    if focus_bounds(ui.ctx(), rect, response).is_some() {
        focus_ring_inside(ui.painter(), rect, radius::CONTROL);
    }
}

/// A locked row stays reachable so a remote can scroll to its explanation.
/// It is announced as disabled and has no click action.
fn menu_row(ui: &mut Ui, row: &MenuRow, pc: bool) -> Response {
    let width = ui.available_width();
    let label = tr(row.label);
    let enabled = row.blocked.is_none();
    let detail = row
        .blocked
        .map(tr)
        .or_else(|| row.submenu.as_deref().filter(|s| !s.is_empty()));
    let ink = if !enabled {
        *ON_SURFACE_VARIANT
    } else if row.destructive {
        *ERROR
    } else {
        *ON_SURFACE
    };
    let hint = row
        .hint
        .filter(|_| safe_area::shows_focus(ui.ctx()))
        .map(|key| {
            ui.painter().layout_no_wrap(
                tr(key).to_owned(),
                regular(text::LABEL),
                *ON_SURFACE_VARIANT,
            )
        });
    let end = if row.submenu.is_some() {
        24.0
    } else {
        hint.as_ref().map_or(0.0, |h| h.size().x + 12.0)
    };
    let room = (width - ROW_WORDS - ROW_PAD - end).max(1.0);
    let words = ui
        .painter()
        .layout(label.to_owned(), semibold(text::CONTROL), ink, room);
    let second = detail.map(|line| {
        ui.painter().layout(
            line.to_owned(),
            regular(text::LABEL),
            *ON_SURFACE_VARIANT,
            room,
        )
    });
    let lines = words.size().y + second.as_ref().map_or(0.0, |g| g.size().y + 3.0);
    let minimum = if pc {
        design_tokens::SIZE_TOUCH_MIN
    } else {
        CONTROL_HEIGHT
    };
    let height = (lines + 18.0).max(minimum);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::focusable_noninteractive()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    response.widget_info(|| {
        let said = match row.blocked {
            Some(reason) => format!("{label}, {}", tr(reason)),
            None => label.to_owned(),
        };
        egui::WidgetInfo::labeled(egui::Role::Button, enabled, said)
    });
    if let Some(summary) = row.submenu.as_ref().filter(|s| !s.is_empty()) {
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_description(summary.as_str()));
    }
    let (lit, pressed) = hover_takes_focus(ui, &response);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    row_surface(ui, rect, &response, lit, pressed && enabled);
    let painter = ui.painter();
    let icon_ink = if lit || row.destructive {
        ink
    } else {
        *ON_SURFACE_VARIANT
    };
    let icon = if enabled || row.label == HostOption::CheckAgain.label() {
        row.icon
    } else {
        Icon::Lock
    };
    let icon_center = pos2(rect.left() + ROW_PAD + ROW_ICON / 2.0, rect.center().y);
    icons::paint(
        painter,
        icon,
        Rect::from_center_size(icon_center, Vec2::splat(ROW_ICON)),
        icon_ink,
    );
    let at = pos2(rect.left() + ROW_WORDS, rect.center().y - lines / 2.0);
    if let Some(second) = second {
        painter.galley(
            at + vec2(0.0, words.size().y + 3.0),
            second,
            *ON_SURFACE_VARIANT,
        );
    }
    painter.galley(at, words, ink);
    if row.submenu.is_some() {
        let c = pos2(rect.right() - (ROW_PAD + 8.0), rect.center().y);
        let at = Rect::from_center_size(c, Vec2::splat(18.0));
        icons::paint(painter, Icon::Right, at, *ON_SURFACE_VARIANT);
    } else if let Some(hint) = hint {
        let at = pos2(
            rect.right() - ROW_PAD - hint.size().x,
            rect.center().y - hint.size().y / 2.0,
        );
        painter.galley(at, hint, *ON_SURFACE_VARIANT);
    }
    response
}
