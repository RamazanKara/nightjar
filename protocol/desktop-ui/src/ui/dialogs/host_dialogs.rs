//! Host menus, game menus, host/game confirmation, and settings dialogs.

use super::*;

#[cfg(any(target_os = "ios", test))]
fn touch_menu(
    target: u64,
    title: &str,
    rows: &[MenuRow],
    show: crate::platform_hooks::GameSheet,
) -> Option<MenuOutcome> {
    // A row that becomes unavailable while UIKit dismisses its sheet must never run
    // the action now at the same index. Leave more complex rows to the common menu.
    if rows
        .iter()
        .any(|row| row.blocked.is_some() || row.submenu.is_some())
    {
        return None;
    }
    let labels: Vec<_> = rows
        .iter()
        .map(|row| (tr(row.label), row.destructive))
        .collect();
    let identity = egui::util::hash((target, title, &labels));
    match show(identity, title, &labels, tr("Cancel"))? {
        MenuOutcome::Chosen(i) if i >= rows.len() => Some(MenuOutcome::Dismissed),
        outcome => Some(outcome),
    }
}

impl Launcher {
    #[cfg(any(target_os = "ios", test))]
    pub fn uses_touch_menus(&self) -> bool {
        self.ios && self.input_source == crate::input_source::InputSource::None
    }

    pub(super) fn draw_host_dialog(
        &mut self,
        ctx: &egui::Context,
        view: &View<'_>,
        commands: &mut Vec<Command>,
        dialog: &mut Dialog,
        flow: &mut DialogFlow,
    ) -> bool {
        let focus_first = flow.focus_first;
        let keys_on_screen = flow.keys_on_screen;
        let mut close = false;
        let mut next: Option<Dialog> = None;
        let mut leave: Option<Screen> = None;
        let mut focused = false;
        match dialog {
            Dialog::HostOptions { host: id } => {
                let id = *id;
                if let Some(host) = view.hosts.get(id) {
                    let mut page = self.host_menu_page;
                    let mut options = self.menu_options(page, host);
                    // A host can drop all power offers while its page is open.
                    // Return to a safe row and discard any activation in that same frame.
                    let lost_power = page == HostMenuPage::Power && options == [HostOption::Back];
                    if lost_power {
                        let safe = if host.reach == Reach::Online {
                            HostOption::Manage
                        } else {
                            HostOption::CheckAgain
                        };
                        page = HostMenuPage::Main(Some(safe));
                        options = self.menu_options(page, host);
                    }
                    let main = matches!(page, HostMenuPage::Main(_));
                    let wake = (main && host.reach != Reach::Online)
                        .then(|| self.wake_availability(&host.record));
                    if wake == Some(WakeAvailability::Disabled) {
                        options.retain(|o| *o != HostOption::Wake);
                    }
                    // The card's keyboard shortcut is useful only when it agrees with the
                    // initial focus. A PC can offer Resume even with quick resume off.
                    let enter = (self.input_source == crate::input_source::InputSource::Keyboard)
                        .then(|| enter_option(host, self.settings.quick_resume))
                        .filter(|o| options.first() == Some(o));
                    let rows: Vec<MenuRow> = options.iter().map(|o| o.row(host, enter)).collect();
                    let (name, title, status) = match page {
                        HostMenuPage::Main(_) => {
                            let status = pcs::offline_guidance(host)
                                .map(str::to_owned)
                                .unwrap_or_else(|| {
                                    self.pc_status(id, &pcs::pc_line_of(host)).to_owned()
                                });
                            ("host-options", host.display_name(), status)
                        }
                        HostMenuPage::Manage => (
                            "host-manage",
                            tr("Manage PC"),
                            host.display_name().to_owned(),
                        ),
                        HostMenuPage::Power => {
                            ("host-power", tr("Power"), host.display_name().to_owned())
                        }
                    };
                    let note = (wake == Some(WakeAvailability::NoAddress)
                        && host.reach == Reach::Offline
                        && !host.paired())
                    .then_some(en("Pair once while the PC is on to enable Wake up."));
                    let focus = (focus_first || lost_power).then(|| match page {
                        HostMenuPage::Main(Some(opener)) => {
                            options.iter().position(|o| *o == opener).unwrap_or(0)
                        }
                        _ => 0,
                    });
                    let divide = match page {
                        HostMenuPage::Main(_) => options
                            .iter()
                            .position(|o| *o == HostOption::Settings)
                            .map(|i| i + 1),
                        HostMenuPage::Power => rows
                            .iter()
                            .position(|row| row.blocked.is_some())
                            .filter(|i| *i > 1),
                        HostMenuPage::Manage => None,
                    };
                    // A change of game affects Resume and Quit, but cannot change
                    // what Back does in the same frame on a PC's subpage.
                    let target = if main {
                        egui::util::hash(running_target(host))
                    } else {
                        egui::util::hash((id, &host.record.unique_id))
                    };
                    let layout = PopoverOptions {
                        focus,
                        target: Some(target),
                        pc: true,
                        divide,
                    };
                    let (outcome, took) = popover(
                        ctx,
                        name,
                        self.menu_anchor,
                        title,
                        Some(status),
                        &rows,
                        note,
                        layout,
                    );
                    if took && main {
                        self.host_menu_page = HostMenuPage::Main(None);
                    }
                    focused = took;
                    let back = !main
                        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft));
                    let outcome = if lost_power {
                        MenuOutcome::Open
                    } else if back {
                        MenuOutcome::Chosen(0)
                    } else {
                        outcome
                    };
                    match outcome {
                        MenuOutcome::Chosen(n) => {
                            next = self.choose_host_option(host, options[n], commands);
                            close = next.is_none();
                        }
                        MenuOutcome::Dismissed => close = true,
                        MenuOutcome::Open => {}
                    }
                } else {
                    close = true;
                }
                // Outside dismissal and choosing an action leave the whole menu.
                // Escape/B alone goes up a page, via close_dialog.
                if close
                    || next
                        .as_ref()
                        .is_some_and(|d| !matches!(d, Dialog::HostOptions { .. }))
                {
                    self.host_menu_page = HostMenuPage::Main(None);
                }
            }
            Dialog::PcSheet { current } => {
                let hosts: Vec<_> = view
                    .hosts
                    .list
                    .iter()
                    .filter(|h| self.in_library(h))
                    .collect();
                let (outcome, took) =
                    pc_sheet(ctx, self.menu_anchor, &hosts, *current, focus_first);
                focused = took;
                match outcome {
                    MenuOutcome::Chosen(n) if n == hosts.len() => {
                        next = Some(Dialog::AddHost {
                            text: String::new(),
                            error: None,
                        });
                    }
                    MenuOutcome::Chosen(n) => {
                        let host = hosts[n];
                        // The switcher chooses a PC. Waking it or resuming a game is a separate
                        // action, including when switching between Games and Work.
                        host_clicked(host, false, commands);
                        close = true;
                    }
                    MenuOutcome::Dismissed => close = true,
                    MenuOutcome::Open => {}
                }
            }
            Dialog::GameMenu { host, game } => {
                let (id, game) = (*host, *game);
                let show_library = self.screen != Screen::AllGames;
                match view.hosts.get(id).and_then(|host| {
                    game_menu(
                        host,
                        game,
                        &self.favourites,
                        &self.hidden_games,
                        show_library,
                    )
                    .map(|menu| (host, menu))
                }) {
                    Some((host, (title, mut actions))) => {
                        self.read_monitors(ctx, host, "menu", commands);
                        if self.has_play_on_row(ctx, host, game) {
                            actions.insert(1, GameAction::PlayOn);
                        }
                        actions.extend(open_on_start_action(
                            host,
                            game,
                            &self.favourites,
                            self.open_game.as_ref().filter(|_| {
                                self.settings.open_on_start == crate::config::OpenOnStart::Chosen
                            }),
                        ));
                        let sources = self.library_sources(view.hosts);
                        // From a PC's own list it is for that PC's app alone.
                        let only_here = matches!(self.screen, Screen::Apps(_));
                        let games = self
                            .offers_pictures()
                            .then(|| hide_keys_of(self, host, game, &sources));
                        let picture = games
                            .as_deref()
                            .and_then(|keys| picture_of(host, game, keys, only_here));
                        if picture.is_some() {
                            actions.push(GameAction::Picture);
                        }
                        if self.play_links
                            && host.paired()
                            && open_game_of(host, game, &self.favourites).is_some()
                        {
                            actions.push(GameAction::CopyLink);
                        }
                        if self.end_game_prompt(host, game).is_some() {
                            actions.push(GameAction::End);
                        }
                        // The keys that do the same from the card, where a keyboard is in hand.
                        let keys = self.input_source.names_keys();
                        let rows: Vec<MenuRow> = actions
                            .iter()
                            .enumerate()
                            .map(|(n, a)| {
                                let row = a.row(
                                    keys && n == 0 && *a != GameAction::Library,
                                    keys && *a == GameAction::Unstar
                                        && matches!(
                                            game,
                                            GameTarget::Library {
                                                favourite: true,
                                                ..
                                            }
                                        ),
                                );
                                match a {
                                    GameAction::End => MenuRow {
                                        label: host.quit_label(),
                                        ..row
                                    },
                                    _ => row,
                                }
                            })
                            .collect();
                        let target = match game {
                            GameTarget::Classic { .. } => classic_of(host, game, &self.favourites)
                                .map(|app| {
                                    egui::util::hash((
                                        running_target(host),
                                        app.id,
                                        &app.uuid,
                                        &app.name,
                                        app.control,
                                    ))
                                }),
                            // The monitors land while the menu is open and add a row.
                            GameTarget::Library { app, .. } => Some(egui::util::hash((id, app))),
                        };
                        #[cfg(any(target_os = "ios", test))]
                        let native = if self.uses_touch_menus() {
                            touch_menu(
                                egui::util::hash((game, running_target(host), target)),
                                &title,
                                &rows,
                                crate::platform_hooks::hooks().game_sheet,
                            )
                        } else {
                            None
                        };
                        #[cfg(not(any(target_os = "ios", test)))]
                        let native = None;
                        let (outcome, took) = if let Some(result) = native {
                            if result == MenuOutcome::Open {
                                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                            }
                            (result, true)
                        } else {
                            popover(
                                ctx,
                                "game-menu",
                                self.menu_anchor,
                                &title,
                                None,
                                &rows,
                                None,
                                PopoverOptions::first(focus_first, target),
                            )
                        };
                        focused = took;
                        match outcome {
                            MenuOutcome::Chosen(n) => {
                                next = self.choose_game_action(host, game, actions[n], commands);
                                if actions[n] == GameAction::Picture {
                                    next = picture.and_then(|of| self.picture_dialog(of));
                                }
                                close = next.is_none();
                                if matches!(actions[n], GameAction::Hide | GameAction::Unhide) {
                                    let games = games.unwrap_or_else(|| {
                                        hide_keys_of(self, host, game, &sources)
                                    });
                                    commands.push(Command::SetHidden {
                                        games,
                                        hidden: actions[n] == GameAction::Hide,
                                    });
                                    // Its card goes from where it is and the focus to its neighbour,
                                    // as for Unstar below. Continue playing keeps a hidden game's card,
                                    // and so does the PC's page while it shows hidden games.
                                    let shown_page = self.show_hidden_apps;
                                    if !self.focused_key.as_deref().is_some_and(|key| {
                                        key.starts_with("continue:")
                                            || (shown_page && key.starts_with("app:"))
                                    }) {
                                        self.focused_key = self
                                            .focused_key
                                            .as_deref()
                                            .and_then(|key| card_neighbour(&self.cards, key));
                                    }
                                }
                                // The Favourites card goes with its star: the focus goes back to
                                // its neighbour instead, as Delete on the card does. Your games
                                // moves the focus itself.
                                if let (
                                    GameAction::Unstar,
                                    GameTarget::Library {
                                        app,
                                        favourite: true,
                                    },
                                ) = (actions[n], game)
                                    && self
                                        .focused_key
                                        .as_deref()
                                        .is_some_and(|key| key.starts_with("favourite:"))
                                {
                                    let starred =
                                        console::favourite_games(&sources, &self.favourites);
                                    if let Some(index) =
                                        starred.iter().position(|s| s.host == id && s.app_id == app)
                                    {
                                        self.focused_key = favourite_neighbour(&starred, index);
                                    }
                                }
                            }
                            MenuOutcome::Dismissed => close = true,
                            MenuOutcome::Open => {}
                        }
                    }
                    None => close = true,
                }
            }
            Dialog::GameProfile { host, app } => {
                let target = view.hosts.get(*host).and_then(|pc| {
                    if let crate::hosts::Apps::Loaded(apps) = &pc.apps {
                        let listed = apps.iter().find(|candidate| {
                            if app.uuid.is_empty() {
                                candidate.id == app.id && candidate.name == app.name
                            } else {
                                candidate.uuid == app.uuid
                            }
                        })?;
                        if app.id != listed.id || app.name != listed.name || app.uuid != listed.uuid
                        {
                            app.clone_from(listed);
                        }
                    }
                    Some(pc)
                });
                if let Some(pc) = target.filter(|_| self.profiles.entries.len() > 1) {
                    let current = pc.record.app_profile(&app.uuid, app.id, &app.name);
                    let current = self.profiles.game_choice(current).map(|p| p.id);
                    let mut rows = vec![(tr("Automatic").to_owned(), None, current.is_none())];
                    rows.extend(
                        self.profiles
                            .entries
                            .iter()
                            .map(|p| (p.name.clone(), None, Some(p.id) == current)),
                    );
                    rows.push((tr("Manage profiles").to_owned(), None, false));
                    let outcome =
                        choice_sheet(ctx, self.menu_anchor, None, &rows, focus_first, None);
                    focused = true;
                    close = outcome != MenuOutcome::Open;
                    if let MenuOutcome::Chosen(n) = outcome {
                        if n + 1 == rows.len() {
                            self.open(Screen::Profiles);
                        } else {
                            let profile = n.checked_sub(1).map(|i| self.profiles.entries[i].id);
                            // Automatic also clears an older numeric choice hidden by a new UUID.
                            if profile.is_none() || profile != current {
                                commands.push(Command::SetGameProfile {
                                    host: *host,
                                    app: app.clone(),
                                    profile,
                                });
                            }
                        }
                    }
                } else {
                    close = true;
                }
            }
            Dialog::MonitorMenu { host, game, play } => {
                let (id, game, play) = (*host, *game, *play);
                // None once the PC is gone, or down to one monitor.
                let shown = view
                    .hosts
                    .get(id)
                    .map(|host| (host, self.monitors_for(host, game)))
                    .filter(|(_, monitors)| !monitors.is_empty());
                if let Some((host, monitors)) = shown {
                    self.read_monitors(ctx, host, "monitors", commands);
                    let picked = host.record.launch_monitor.as_deref();
                    let (outcome, took) =
                        monitor_sheet(ctx, self.menu_anchor, monitors, picked, focus_first);
                    focused = took;
                    match outcome {
                        MenuOutcome::Chosen(n) => {
                            commands.push(Command::PickMonitor {
                                host: id,
                                monitor: n.checked_sub(1).map(|n| monitors[n].id.clone()),
                            });
                            if play {
                                next = self.play_from_menu(host, game, commands);
                            }
                            close = next.is_none();
                        }
                        MenuOutcome::Dismissed => close = true,
                        MenuOutcome::Open => {}
                    }
                } else {
                    close = true;
                }
            }
            Dialog::HomeView => {
                // A row steps through its choices and Home changes behind the menu at once, so
                // the menu stays open to try the next.
                let mut s = self.home_view();
                let layout = s.layout;
                let sources = self.library_sources(view.hosts);
                let library = self.library.get(&sources, &self.hidden_games);
                let entries = library.shown();
                let groups = console::offered_groups(entries);
                let group = console::shown_group(s.group, entries);
                let sorts = console::offered_sorts(entries);
                let sort = self.home_sort().available(entries).by;
                let mut rows = vec![
                    MenuRow::choice(Icon::Grid, en("Layout"), layout.label()),
                    MenuRow::choice(Icon::Folder, en("Group by"), group.label()),
                    MenuRow::choice(Icon::Sliders, en("Sort by"), sort.label()),
                    MenuRow::choice(Icon::Down, en("Order"), s.order.label()),
                ];
                // A list's lines have one size, so Card size shows only for the covers' layouts.
                if layout != HomeLayout::List {
                    rows.push(MenuRow::choice(
                        Icon::Monitor,
                        en("Card size"),
                        s.size.label(),
                    ));
                }
                rows.push(MenuRow {
                    icon: Icon::Moon,
                    label: plugins::TITLE,
                    hint: None,
                    destructive: false,
                    blocked: None,
                    submenu: Some(String::new()),
                });
                let (outcome, took) = popover(
                    ctx,
                    "home-view",
                    self.menu_anchor,
                    tr("View"),
                    None,
                    &rows,
                    None,
                    PopoverOptions::first(focus_first, None),
                );
                focused = took;
                match outcome {
                    MenuOutcome::Chosen(n) if n + 1 == rows.len() => {
                        close = true;
                        self.open(Screen::Plugins);
                    }
                    MenuOutcome::Chosen(n) => {
                        match n {
                            0 => {
                                s.layout = next_of(&HomeLayout::ALL, layout);
                            }
                            1 => s.group = next_of(&groups, group),
                            2 => s.sort = next_of(&sorts, sort),
                            3 => s.order = next_of(&HomeOrder::ALL, s.order),
                            _ => s.size = next_of(&CardSize::ALL, s.size),
                        }
                        self.change_view(s, commands);
                    }
                    MenuOutcome::Dismissed => close = true,
                    MenuOutcome::Open => {}
                }
            }
            Dialog::ListView { host } => {
                // The sort is the one chosen for Home: this PC's list and All games follow it, so
                // a row stepped here changes Home and All games too, and the list behind the menu
                // at once.
                let host_id = *host;
                let mut s = self.home_view();
                let sources = self.library_sources(view.hosts);
                let library = self.library.get(&sources, &self.hidden_games);
                let sorts = match host_id {
                    Some(id) => console::pc_offered_sorts(
                        id,
                        library.shown().iter().chain(library.hidden()),
                    ),
                    None => console::offered_sorts(library.shown()),
                };
                let effective = match host_id {
                    Some(_) => {
                        let by = if sorts.contains(&s.sort) {
                            s.sort
                        } else {
                            crate::config::HomeSort::Title
                        };
                        nightjar_policy::console::Sort { by, order: s.order }
                    }
                    None => {
                        let base = self.home_sort().available(library.shown());
                        console::effective_sort_for_filter(
                            &self.library_filter,
                            nightjar_policy::console::Sort {
                                by: base.by,
                                order: base.order,
                            },
                            None,
                        )
                    }
                };
                let rows = [
                    MenuRow::choice(Icon::Sliders, en("Sort by"), effective.by.label()),
                    MenuRow::choice(Icon::Down, en("Order"), effective.order.label()),
                ];
                let (outcome, took) = popover(
                    ctx,
                    "list-view",
                    self.menu_anchor,
                    tr("View"),
                    None,
                    &rows,
                    None,
                    PopoverOptions::first(focus_first, None),
                );
                focused = took;
                match outcome {
                    MenuOutcome::Chosen(n) => {
                        match n {
                            0 => s.sort = next_of(&sorts, effective.by),
                            _ => {
                                s.sort = effective.by;
                                s.order = next_of(&HomeOrder::ALL, effective.order);
                            }
                        }
                        self.change_view(s, commands);
                    }
                    MenuOutcome::Dismissed => close = true,
                    MenuOutcome::Open => {}
                }
            }
            Dialog::Rename { host, text } => {
                let id = *host;
                let own = view
                    .hosts
                    .get(id)
                    .map_or(String::new(), |h| h.record.name.clone());
                modal(ctx, "rename", |ui| {
                    fit_width(ui, 420.0);
                    let title = dialog_title(ui, tr("Rename PC"));
                    ui.add_space(8.0);
                    // Left empty, the PC goes by the name the placeholder shows.
                    let edit = ui
                        .add(
                            egui::TextEdit::singleline(text)
                                .hint_text(hint(&own, regular(text::BODY)))
                                .char_limit(crate::config::ALIAS_MAX_CHARS)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(12, 10)),
                        )
                        .labelled_by(title.id);
                    if keys_on_screen {
                        pad_field(ui, &edit);
                        ui.add_space(space::S);
                        let first = text_pad(ui, text, Some(crate::config::ALIAS_MAX_CHARS));
                        if focus_first {
                            first.request_focus();
                            focused = true;
                        }
                    } else if focus_first {
                        edit.request_focus();
                        focused = true;
                    }
                    let submitted = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Save").clicked() || submitted {
                            commands.push(Command::Rename {
                                host: id,
                                alias: text.clone(),
                            });
                            close = true;
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::WakeAddresses {
                host,
                text,
                invalid,
            } => {
                let id = *host;
                modal(ctx, "wake-addresses", |ui| {
                    fit_width(ui, 440.0);
                    let title = dialog_title(ui, tr("Other wake addresses"));
                    ui.label(RichText::new(tr("Wake-on-LAN packets also go to these MAC addresses, for a network adapter that can wake the PC when the one used for streaming cannot. One per line, for example 00:11:22:33:44:55.")).color(ON_SURFACE_VARIANT));
                    ui.add_space(8.0);
                    let edit = ui
                        .add(
                            egui::TextEdit::multiline(text)
                                .hint_text(hint("00:11:22:33:44:55", regular(text::BODY)))
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(12, 10)),
                        )
                        .labelled_by(title.id);
                    if keys_on_screen {
                        pad_field(ui, &edit);
                        ui.add_space(space::S);
                        let first = text_pad(ui, text, None);
                        if focus_first {
                            first.request_focus();
                            focused = true;
                        }
                    } else if focus_first {
                        edit.request_focus();
                        focused = true;
                    }
                    if *invalid {
                        ui.label(
                            RichText::new(tr(
                                "Enter up to 8 MAC addresses, such as 00:11:22:33:44:55",
                            ))
                            .color(ERROR),
                        );
                    }
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Save").clicked() {
                            match crate::wol::parse_macs(text) {
                                Some(macs) => {
                                    commands.push(Command::WakeAddresses { host: id, macs });
                                    close = true;
                                }
                                None => *invalid = true,
                            }
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmRemove { host, name } => {
                let id = *host;
                let paired = view.hosts.get(id).is_some_and(|h| h.paired());
                modal(ctx, "confirm-remove", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, trf("Remove {}?", &[&name]));
                    let body = if paired {
                        tr(
                            "This deletes the PC, its settings and its saved library from this device. The PC still lists this device as paired until you unpair it.",
                        )
                    } else {
                        tr(
                            "This deletes the PC, its settings and its saved library from this device.",
                        )
                    };
                    ui.label(RichText::new(body).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        if danger_button(ui, "Remove PC").clicked() {
                            commands.push(Command::Remove(id));
                            close = true;
                        }
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmLink { link, shown } => {
                let now = ctx.input(|i| i.time);
                let waited = now - *shown.get_or_insert(now);
                let may_pair = waited >= PAIR_LINK_DELAY;
                if !may_pair {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                        PAIR_LINK_DELAY - waited,
                    ));
                }
                let name = link.shown_name();
                let shown: &str = if name.is_empty() { tr("the PC") } else { &name };
                let title = trf("Pair with {}", &[&shown]);
                modal(ctx, "confirm-link", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, title);
                    ui.add(
                        egui::Label::new(
                            RichText::new(trf("Address: {}", &[&link.shown_address()]))
                                .color(ON_SURFACE_VARIANT),
                        )
                        .wrap(),
                    );
                    dialog_buttons(ui, |ui| {
                        if pairing_panel::form_button(ui, tr("Pair"), Tone::Primary, may_pair)
                            .clicked()
                        {
                            commands.push(Command::PairLink(link.clone()));
                            close = true;
                        }
                        // Cancel has focus: a key or button already held down must not pair.
                        let cancel =
                            pairing_panel::form_button(ui, tr("Cancel"), Tone::Quiet, true);
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmInvite { link, shown } => {
                let now = ctx.input(|i| i.time);
                let waited = now - *shown.get_or_insert(now);
                let may_join = waited >= PAIR_LINK_DELAY;
                if !may_join {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                        PAIR_LINK_DELAY - waited,
                    ));
                }
                let name = link.shown_name();
                let shown: &str = if name.is_empty() { tr("the PC") } else { &name };
                let unix = std::time::SystemTime::now()
                    .duration_since(std::time::SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let expired = link.expired(unix);
                modal(ctx, "confirm-invite", |ui| {
                    fit_width(ui, 460.0);
                    dialog_title(ui, trf("Join {}?", &[&shown]));
                    if expired {
                        ui.label(
                            RichText::new(tr("This invite has expired. Ask for a new one."))
                                .color(ON_SURFACE_VARIANT),
                        );
                    } else {
                        ui.label(
                            RichText::new(invite_ends_in(link.expires(), unix))
                                .color(ON_SURFACE_VARIANT),
                        );
                        ui.label(
                            RichText::new(trf(
                                "What you may do: {}",
                                &[&crate::stream_overlay_widgets::permission_label(
                                    link.permission(),
                                )],
                            ))
                            .color(ON_SURFACE_VARIANT),
                        );
                        ui.add_space(space::S);
                        ui.label(
                            RichText::new(tr("This PC will see your internet address."))
                                .color(ON_SURFACE_VARIANT),
                        );
                    }
                    dialog_buttons(ui, |ui| {
                        if !expired
                            && ui
                                .add_enabled_ui(may_join, |ui| primary_button(ui, "Join"))
                                .inner
                                .clicked()
                        {
                            commands.push(Command::RedeemInvite(link.clone()));
                            close = true;
                        }
                        // Cancel has focus: a key or button already held down must not join.
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::Inviting { name, code } => {
                modal(ctx, "inviting", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, trf("Waiting for {}…", &[name]));
                    if let Some(code) = code {
                        ui.label(
                            RichText::new(trf("Code {}", &[code]))
                                .size(text::TITLE)
                                .strong()
                                .color(ON_SURFACE),
                        );
                        ui.add_space(space::S);
                        waiting_row(ui, tr("The PC owner can let you in now."));
                    } else {
                        waiting_row(ui, tr("This can take up to a minute."));
                    }
                    dialog_buttons(ui, |ui| {
                        // Hiding it leaves the attempt running: its answer comes as a message.
                        let button = quiet_button(ui, "Close");
                        if focus_first {
                            button.request_focus();
                            focused = true;
                        }
                        if button.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmUnpair { host, name } => {
                let id = *host;
                let words = if view.hosts.get(id).is_some_and(pcs::replaced) {
                    tr(
                        "This PC can’t be asked any more, so only this device forgets the pairing. The PC and its settings stay in the list; pair again to stream.",
                    )
                } else {
                    tr(
                        "The PC drops this device and its saved library is forgotten. It stays in the list; pair again to stream.",
                    )
                };
                modal(ctx, "confirm-unpair", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, trf("Unpair {}?", &[&name]));
                    ui.label(RichText::new(words).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        if danger_button(ui, "Unpair").clicked() {
                            commands.push(Command::Unpair(id));
                            close = true;
                        }
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmLeave { to } => {
                let to = *to;
                modal(ctx, "confirm-leave", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("Cancel the transfers?"));
                    ui.label(
                        RichText::new(tr(
                            "Leaving this page cancels the transfers that have not finished.",
                        ))
                        .color(ON_SURFACE_VARIANT),
                    );
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Leave").clicked() {
                            leave = Some(to);
                            close = true;
                        }
                        let stay = quiet_button(ui, "Stay");
                        if focus_first {
                            stay.request_focus();
                            focused = true;
                        }
                        if stay.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::OpenPlay { game, pc, left } => {
                modal(ctx, "open-play", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, game.as_str());
                    let line = if *left == 0 {
                        trf("Starting on {}", &[&pc])
                    } else {
                        trf("Starting on {} in {}", &[&pc, &left])
                    };
                    ui.label(RichText::new(line).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        // The start is the default: a press of A or Enter here stops it.
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmExit => {
                modal(ctx, "confirm-exit", |ui| {
                    fit_width(ui, if self.power.is_empty() { 440.0 } else { 640.0 });
                    dialog_title(ui, tr("Close Nightjar?"));
                    dialog_buttons(ui, |ui| {
                        // Close Nightjar is the default, one press of A: with a controller it is the
                        // last button the D-pad reaches, and a press of B or Escape still keeps
                        // Nightjar open (`dialog_buttons`).
                        let close_button = primary_button(ui, "Close Nightjar");
                        if focus_first {
                            close_button.request_focus();
                            focused = true;
                        }
                        if close_button.clicked() {
                            commands.push(Command::Quit);
                            close = true;
                        }
                        // This PC's power, for one run by controller alone, as far as the system
                        // allows: each asked once more. Right to left, so Shut down ends up first
                        // after Cancel.
                        for offer in self.power.iter().rev() {
                            if quiet_button(ui, offer.action.label()).clicked() {
                                next = Some(Dialog::ConfirmPower(*offer));
                            }
                        }
                        // B or Escape cancels: the question never closes the app by accident.
                        let cancel = quiet_button(ui, "Cancel");
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            // Android's PresetPreference: the preset's name, what it replaces, OK or Cancel.
            Dialog::ConfirmStreamReset if self.screen != Screen::Settings => close = true,
            Dialog::ConfirmStreamReset => {
                let profile = self.active_profile().map(|p| {
                    if self.profile_decided() {
                        trf(
                            "Streams on this network use the profile {}. Its values show at the settings it changes.",
                            &[&p.name],
                        )
                    } else {
                        trf(
                            "This also turns off the profile {}. Undo brings both back.",
                            &[&p.name],
                        )
                    }
                });
                modal(ctx, "confirm-stream-reset", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("Reset stream settings?"));
                    ui.label(RichText::new(tr("This replaces custom resolution, frame rate, bitrate, codec, HDR, smoothness and picture quality settings. Console mode stays the same.")).color(ON_SURFACE_VARIANT));
                    if let Some(profile) = &profile {
                        ui.label(RichText::new(profile).color(*ON_SURFACE));
                    }
                    dialog_buttons(ui, |ui| {
                        let reset = primary_button(ui, "Reset");
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        } else if reset.clicked() {
                            self.reset_stream_settings(ctx, commands);
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmPreset(preset) => {
                let preset = *preset;
                modal(ctx, "confirm-preset", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr(preset_label(preset)));
                    ui.label(RichText::new(tr("This replaces resolution, frame rate, bitrate, frame pacing, upscaling, VRR and performance settings with this preset’s values. Codec and HDR choices stay as they are.")).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        let ok = primary_button(ui, "OK");
                        if focus_first {
                            ok.request_focus();
                            focused = true;
                        }
                        if ok.clicked() {
                            apply_preset(
                                &mut self.settings,
                                preset,
                                self.display.reported_refresh_hz(),
                            );
                            (self.custom_size, self.custom_fps) = (None, None);
                            commands.push(Command::SaveSettings);
                            close = true;
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmPower(offer) => {
                let offer = *offer;
                let action = offer.action;
                modal(ctx, "confirm-power", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr(action.question()));
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, action.label()).clicked() {
                            commands.push(Command::Power(offer));
                            close = true;
                        }
                        // Focus starts on Cancel, as on the question before.
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::HubConflict { host, conflict } => {
                let (c, f) =
                    crate::ui::hub_conflict::draw(ctx, *host, conflict, focus_first, commands);
                close |= c;
                focused |= f;
            }
            _ => return false,
        }
        flow.close |= close;
        if next.is_some() {
            flow.next = next;
        }
        if leave.is_some() {
            flow.leave = leave;
        }
        flow.focused |= focused;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_sheet_keeps_quit_destructive_and_rejects_stale_choices() {
        let mut rows = vec![
            GameAction::Play.row(false, false),
            GameAction::End.row(false, false),
        ];
        let choice = touch_menu(1, "Game", &rows, |_, title, labels, cancel| {
            assert_eq!(title, "Game");
            assert_eq!(labels, &[(tr("Play"), false), (tr("Quit game"), true)]);
            assert_eq!(cancel, tr("Cancel"));
            Some(MenuOutcome::Chosen(1))
        });
        assert_eq!(choice, Some(MenuOutcome::Chosen(1)));
        rows.pop();
        let stale = touch_menu(1, "Game", &rows, |_, _, _, _| Some(MenuOutcome::Chosen(1)));
        assert_eq!(stale, Some(MenuOutcome::Dismissed));
        rows[0].blocked = Some("offline");
        assert_eq!(
            touch_menu(1, "Game", &rows, |_, _, _, _| unreachable!()),
            None
        );
    }
}
