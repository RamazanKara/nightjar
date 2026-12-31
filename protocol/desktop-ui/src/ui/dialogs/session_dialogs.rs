//! Session replace, connection test, frame-pace, hotkey, and stream-move dialogs.

use super::*;

/// A poll can change both games while the player reads a replacement question.
/// Keep only a local fingerprint of what was on screen when the prompt opened.
/// The question that ends a session which only shows the PC's desktop: title, body, button and the
/// title when it fails. No game closes, so no progress is lost.
fn end_session_words() -> (String, String, &'static str, &'static str) {
    (
        tr("End the session on the PC?").to_owned(),
        tr(crate::session_page::PROGRAMS_KEEP_RUNNING).to_owned(),
        en("End session"),
        tr("Could not end the session"),
    )
}

fn quit_target<'a>(
    ui: &Ui,
    view: &'a View<'_>,
    host: u64,
    start: Option<i32>,
) -> Result<&'a Host, &'static str> {
    let pc = view
        .hosts
        .get(host)
        .ok_or_else(|| tr("This PC is no longer in your list."))?;
    if pc.reach != Reach::Online {
        return Err(tr("The PC is offline"));
    }
    if !pc.paired() {
        return Err(tr("Pair with this PC first"));
    }
    if !library::has_list_access(pc) {
        return Err(tr("Library access required"));
    }
    let active = pc
        .native
        .session
        .as_ref()
        .and_then(|s| s.app.as_ref())
        .map(|app| (app.app_id, &app.install_id))
        .or_else(|| {
            pc.library()?
                .games
                .iter()
                .find(|g| g.running)
                .map(|g| (g.app_id, &g.install_id))
        });
    let replacement = if let Some(id) = start {
        let Apps::Loaded(apps) = &pc.apps else {
            return Err(tr("Library unavailable"));
        };
        let Some(app) = apps
            .iter()
            .find(|a| a.id == id && a.control == nightjar_policy::http::AppControl::None)
        else {
            return Err(tr("This game is no longer in the PC’s library."));
        };
        Some((app.id, &app.uuid, &app.name))
    } else {
        None
    };
    // The same title, installation and app ID may already be a different run.
    let game = pc.info.as_ref().map(|info| {
        (
            info.capabilities.targeted_quit(),
            info.capabilities.quit_target(),
        )
    });
    let target = egui::util::hash((running_target(pc), active, replacement, game));
    let layer = ui.layer_id();
    let same = ui.memory_mut(|memory| {
        // A controller can request initial focus again while this very prompt stays open.
        let key = layer.id.with("quit-game-target");
        if !memory.areas().visible_last_frame(&layer) {
            memory.data.insert_temp(key, target);
        }
        memory.data.get_temp::<u64>(key) == Some(target)
    });
    if !same {
        return Err(tr(
            "The PC runs another app now. Check the screen and try again.",
        ));
    }
    Ok(pc)
}

fn action_failed(title: &'static str, body: &'static str) -> Dialog {
    Dialog::Message {
        title: title.into(),
        body: body.into(),
    }
}

impl Launcher {
    pub(super) fn draw_session_dialog(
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
        let mut focused = false;
        match dialog {
            Dialog::NewClips { host, ids, .. } => {
                if self.dvr_clips.state_for(*host).is_none() {
                    close = true;
                } else {
                    modal(ctx, "new-clips", |ui| {
                        fit_width(ui, 480.0);
                        dialog_title(ui, tr("New clips"));
                        self.clip_rows(ui, *host, |clip| ids.contains(&clip.id));
                        dialog_buttons(ui, |ui| {
                            let dismiss = quiet_button(ui, "Close");
                            if focus_first {
                                dismiss.request_focus();
                                focused = true;
                            }
                            close = dismiss.clicked();
                        });
                    });
                }
            }
            Dialog::ConfirmReplace {
                app,
                running,
                played_on,
                can_pause,
            } => {
                modal(ctx, "confirm-replace", |ui| {
                    fit_width(ui, 440.0);
                    let (title, body) =
                        replacement_text(app, running, played_on.as_deref(), *can_pause);
                    dialog_title(ui, title);
                    ui.label(RichText::new(body).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        if *can_pause && primary_button(ui, "Pause and play").clicked() {
                            commands.push(Command::PauseAndPlay);
                            close = true;
                        }
                        if danger_button(ui, "Quit game").clicked() {
                            commands.push(Command::ConfirmReplace);
                            close = true;
                        }
                        // The safe choice has focus, never the button that closes the game.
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
            Dialog::ContinueHere {
                host,
                app,
                resume,
                name,
                device,
                join,
            } => {
                let (host, app, resume, join) = (*host, *app, *resume, *join);
                modal(ctx, "continue-here", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, trf("{} is playing on {}", &[&name, &device]));
                    let what = if join {
                        trf(
                            "Continue here moves the game to this device and ends the stream on {0}. Join shows it on both devices, and you may have to be let in on {0} first.",
                            &[&device],
                        )
                    } else {
                        trf(
                            "Continue here moves the game to this device and ends the stream on {}. Stream here too shows it on both devices.",
                            &[&device],
                        )
                    };
                    ui.label(RichText::new(what).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        let here = primary_button(ui, "Continue here");
                        if focus_first {
                            here.request_focus();
                            focused = true;
                        }
                        if here.clicked() {
                            commands.push(Command::ContinueHere { host, app });
                            close = true;
                        }
                        let too = if join {
                            quiet_button(ui, "Join")
                        } else {
                            quiet_button(ui, "Stream here too")
                        };
                        if too.clicked() {
                            commands.push(Command::StreamHereToo { host, app, resume });
                            close = true;
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::NowPlaying { host, app, device } => {
                let (host, app) = (*host, *app);
                modal(ctx, "now-playing", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, now_playing_title(device));
                    dialog_buttons(ui, |ui| {
                        let ok = primary_button(ui, "OK");
                        if focus_first {
                            ok.request_focus();
                            focused = true;
                        }
                        if ok.clicked() {
                            close = true;
                        }
                        if quiet_button(ui, "Continue here").clicked() {
                            commands.push(Command::ContinueHere { host, app });
                            close = true;
                        }
                    });
                });
            }
            Dialog::GameCameBack { host, app } => {
                let (host, app) = (*host, *app);
                modal(ctx, "game-came-back", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("The game came back to this device"));
                    dialog_buttons(ui, |ui| {
                        let resume = primary_button(ui, "Resume");
                        if focus_first {
                            resume.request_focus();
                            focused = true;
                        }
                        // The start asks for the PIN where the lock covers this PC, and asks
                        // again who plays: the game may have moved on since.
                        if resume.clicked() {
                            commands.push(Command::Launch {
                                host,
                                app,
                                resume: true,
                            });
                            close = true;
                        }
                        if quiet_button(ui, "OK").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::MoveFailed { host, app } => {
                let (host, app) = (*host, *app);
                modal(ctx, "move-failed", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("The game did not move to the other device"));
                    dialog_buttons(ui, |ui| {
                        let too = primary_button(ui, "Stream here too");
                        if focus_first {
                            too.request_focus();
                            focused = true;
                        }
                        if too.clicked() {
                            commands.push(Command::StreamTooAfterFailedMove { host, app });
                            close = true;
                        }
                        if quiet_button(ui, "OK").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmAction { host, app, name } => {
                modal(ctx, "host-action", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(ui, format!("{name}?"));
                    ui.label(RichText::new(tr("This changes the session running on the PC. Ending an app can lose unsaved progress.")).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Continue").clicked() {
                            commands.push(Command::ControlAction {
                                host: *host,
                                app: *app,
                            });
                            close = true;
                        }
                        let button = quiet_button(ui, "Cancel");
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
            Dialog::Otp {
                host,
                pin,
                passphrase,
                error,
            } => {
                modal(ctx, "otp", |ui| {
                    fit_width(ui, 420.0);
                    let pc = view.hosts.get(*host);
                    // A change of PC at the same address invalidates this form and
                    // its typed passphrase, even after the next frame has settled.
                    let target = pc.map(|pc| egui::util::hash((pc.id, &pc.record.unique_id)));
                    let layer = ui.layer_id();
                    let same = ui.memory_mut(|memory| {
                        let key = layer.id.with("otp-target");
                        if !memory.areas().visible_last_frame(&layer) {
                            memory.data.insert_temp(key, target);
                        }
                        memory.data.get_temp::<Option<u64>>(key) == Some(target)
                    });
                    let ready =
                        same && pc.is_some_and(|pc| pc.reach == Reach::Online && !pc.paired());
                    dialog_title(ui, tr("Pair with one-time PIN"));
                    if let Some(pc) = pc {
                        let name = pc.display_name();
                        let words = RichText::new(name).color(ON_SURFACE);
                        ui.add(egui::Label::new(words).truncate())
                            .on_hover_text(name);
                    }
                    let advice = match pc {
                        Some(_) if ready => {
                            tr("Enter the PIN and passphrase created on the PC.").to_owned()
                        }
                        Some(_) if !same => tr(crate::hosts::ANOTHER_PC_ANSWERS).to_owned(),
                        Some(pc) if pc.paired() => trf("{} is paired", &[&pc.display_name()]),
                        _ => tr("The PC is not online.").to_owned(),
                    };
                    ui.label(RichText::new(advice).color(ON_SURFACE_VARIANT));
                    ui.add_space(space::S);
                    let edit = dialog_field(
                        ui,
                        egui::TextEdit::singleline(pin)
                            .hint_text(hint(tr("PIN"), regular(text::BODY))),
                    )
                    .accessible_name(tr("PIN"));
                    let pass = dialog_field(
                        ui,
                        egui::TextEdit::singleline(passphrase)
                            .password(true)
                            .hint_text(hint(tr("Passphrase"), regular(text::BODY))),
                    )
                    .accessible_name(tr("Passphrase"));
                    if edit.changed() || pass.changed() {
                        *error = None;
                    }
                    let pad_target_id = Id::unique("otp-pad-target");
                    let mut target = ui.data(|d| d.get_temp::<u8>(pad_target_id)).unwrap_or(0);
                    if focus_first || edit.has_focus() || edit.clicked() {
                        target = 0;
                    } else if pass.has_focus() || pass.clicked() {
                        target = 1;
                    }
                    if let Some(error) = error {
                        ui.label(RichText::new(error.as_str()).color(ERROR));
                    }
                    if keys_on_screen {
                        // Keep the destination visible while focus is on a key.
                        // D-pad arrows need to leave the editor as well as enter it.
                        let field = if target == 0 { &edit } else { &pass };
                        ui.memory_mut(|m| {
                            m.set_focus_lock_filter(field.id, egui::EventFilter::default())
                        });
                        ui.painter().rect_stroke(
                            field.rect,
                            radius::CONTROL,
                            Stroke::new(2.0, *ON_SURFACE),
                            egui::StrokeKind::Inside,
                        );
                        ui.add_space(space::S);
                        let before = (pin.len(), passphrase.len());
                        let first = if target == 0 {
                            pairing_panel::form_pad(ui, pin, Some(4), 1, focus_first)
                        } else {
                            pairing_panel::form_pad(ui, passphrase, None, 1, focus_first)
                        };
                        if before != (pin.len(), passphrase.len()) {
                            *error = None;
                        }
                        if before.0 < 4 && pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit())
                        {
                            target = 1;
                        }
                        if focus_first
                            || (field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            first.request_focus();
                            focused = true;
                        }
                    } else if focus_first {
                        edit.request_focus();
                        focused = true;
                    }
                    ui.data_mut(|d| d.insert_temp(pad_target_id, target));
                    dialog_buttons(ui, |ui| {
                        let pair = pairing_panel::form_button(ui, tr("Pair"), Tone::Primary, ready);
                        if clicked_for(&pair, (target, ready)) && ready {
                            if pin.len() != 4
                                || !pin.bytes().all(|b| b.is_ascii_digit())
                                || passphrase.chars().count() < 4
                            {
                                *error = Some(tr("Enter four PIN digits and a passphrase of at least four characters.").into());
                            } else {
                                commands.push(Command::PairOtp {
                                    host: *host,
                                    pin: std::mem::take(pin),
                                    passphrase: std::mem::take(passphrase),
                                });
                                close = true;
                            }
                        }
                        if pairing_panel::form_button(ui, tr("Cancel"), Tone::Quiet, true).clicked()
                        {
                            close = true;
                        }
                    });
                });
            }
            Dialog::AddHost { text, error } => {
                // A TV app has no clipboard to read.
                let can_paste = crate::device::HAS_CLIPBOARD && !self.tv;
                modal(ctx, "add-host", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(ui, tr("Add a PC"));
                    // Keep the address and all buttons in reach above a controller keyboard.
                    if !keys_on_screen && ui.ctx().content_rect().height() >= 400.0 {
                        ui.label(
                            RichText::new(tr(
                                "Type the PC’s address. Rubylight shows it on the PC.",
                            ))
                            .font(regular(text::BODY))
                            .color(ON_SURFACE_VARIANT),
                        );
                    }
                    ui.add_space(space::M);
                    let edit = ui
                        .add(
                            egui::TextEdit::singleline(text)
                                .hint_text(hint(
                                    tr("For example 192.168.1.20 or GAMING-PC"),
                                    regular(text::BODY),
                                ))
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(12, 10)),
                        )
                        .accessible_name(tr("The PC’s address or name"));
                    if edit.changed() {
                        *error = None;
                    }
                    if let Some(e) = error {
                        ui.label(RichText::new(e.as_str()).color(ERROR));
                    }
                    let separate_paste = can_paste && pairing_panel::separate_paste(ui);
                    let from_moonlight = self.from_moonlight.is_some();
                    if keys_on_screen {
                        ui.memory_mut(|m| {
                            m.set_focus_lock_filter(edit.id, egui::EventFilter::default())
                        });
                        ui.add_space(space::S);
                        let before = text.len();
                        let first = pairing_panel::form_pad(
                            ui,
                            text,
                            None,
                            1 + usize::from(separate_paste)
                                + usize::from(self.ios)
                                + usize::from(from_moonlight),
                            focus_first,
                        );
                        if text.len() != before {
                            *error = None;
                        }
                        if focus_first {
                            first.request_focus();
                            focused = true;
                        }
                    } else if focus_first {
                        edit.request_focus();
                        focused = true;
                    }
                    let submitted = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if self.ios && pairing_panel::wide_row(ui, tr("Scan QR code")).clicked() {
                        *error = None;
                        commands.push(Command::ScanQr);
                    }
                    if separate_paste && pairing_panel::paste_row(ui).clicked() {
                        self.typed_address = text.clone();
                        commands.push(Command::AddFromClipboard);
                        close = true;
                    }
                    if from_moonlight && pairing_panel::wide_row(ui, tr("From Moonlight")).clicked()
                    {
                        flow.next = Some(Dialog::FromMoonlight);
                        close = true;
                    }
                    dialog_buttons(ui, |ui| {
                        let ready = !text.trim().is_empty();
                        if (pairing_panel::form_button(ui, tr("Add"), Tone::Primary, ready)
                            .clicked()
                            || submitted)
                            && ready
                        {
                            // An entry that does not read stays here with its reason, so a typo is
                            // corrected rather than typed again.
                            match crate::hosts::parse_entry(text) {
                                Ok(_) => {
                                    commands.push(Command::AddHost(text.trim().to_owned()));
                                    close = true;
                                }
                                Err(why) => {
                                    *error = Some(tr(why).into());
                                    edit.request_focus();
                                }
                            }
                        }
                        if can_paste
                            && !separate_paste
                            && pairing_panel::form_button(ui, tr("Paste link"), Tone::Quiet, true)
                                .clicked()
                        {
                            self.typed_address = text.clone();
                            commands.push(Command::AddFromClipboard);
                            close = true;
                        }
                        if pairing_panel::form_button(ui, tr("Cancel"), Tone::Quiet, true).clicked()
                        {
                            close = true;
                        }
                    });
                });
            }
            Dialog::Pairing { host, pin } => {
                let pc = view.hosts.get(*host);
                let name = pc.map_or(tr("the PC"), |h| h.display_name());
                let guide = pc
                    .filter(|h| h.reach == Reach::Online)
                    .and_then(|h| h.info.as_ref())
                    .is_some_and(|info| {
                        info.capabilities
                            .has(nightjar_policy::http::Feature::PairingGuide)
                    });
                modal(ctx, "pairing", |ui| {
                    let cancel = pairing_panel::waiting(ui, name, pin, guide, focus_first);
                    if focus_first {
                        cancel.request_focus();
                        focused = true;
                    }
                    if cancel.clicked() {
                        commands.push(Command::CancelPair);
                        close = true;
                    }
                });
            }
            Dialog::TipReason => {
                close = self.tip_reason(ctx, focus_first);
                focused = focus_first;
            }
            Dialog::UsbQuestion(question) => {
                close = self.usb_question(ctx, question, view, focus_first, commands);
                focused = focus_first;
            }
            Dialog::Message { title, body } => {
                // No PC at a typed address: the words may ask for a permission in Settings.
                let permission = crate::device::HAS_APP_SETTINGS
                    && body.contains(tr(crate::ui::help::LOCAL_NETWORK_IOS));
                modal(ctx, "message", |ui| {
                    let words = tr(body.as_str());
                    // Informational notices keep their text. Host reports and errors separate
                    // additional help and raw diagnostics with a blank line.
                    let parts = words.split_once("\n\n").unwrap_or((words, ""));
                    let (action, dismissed) = error_details::dialog(
                        ui,
                        title,
                        parts,
                        permission.then(|| tr(crate::ui::first_run::OPEN_APP_SETTINGS)),
                        focus_first,
                        *ON_SURFACE_VARIANT,
                    );
                    focused |= focus_first;
                    if action.clicked() && permission {
                        commands.push(Command::OpenAppSettings);
                    }
                    close = dismissed || action.clicked();
                });
            }
            Dialog::WakeFailed { host, title, body } => {
                let host = *host;
                // A failed relay can be retried even without a local wake address.
                // Recheck the target and its settings after the network round trip.
                let target = view.hosts.get(host).filter(|pc| {
                    pc.reach != Reach::Online && self.wake_enabled_for(Some(&pc.record))
                });
                modal(ctx, "wake-failed", |ui| {
                    let (action, dismissed) = error_details::dialog(
                        ui,
                        title,
                        error_details::split(body),
                        target.map(|_| tr("Retry")),
                        focus_first,
                        *ON_SURFACE_VARIANT,
                    );
                    focused |= focus_first;
                    close = dismissed;
                    if let Some(pc) = target {
                        if clicked_for(&action, (host, &pc.record.unique_id)) {
                            commands.push(Command::Wake(host));
                            close = true;
                        }
                    } else if action.clicked() {
                        close = true;
                    }
                });
            }
            Dialog::ConfirmClose { host, name } => {
                let (host, name) = (*host, name.clone());
                let desktop = view.hosts.get(host).is_some_and(Host::runs_desktop);
                modal(ctx, "confirm-close", |ui| {
                    let target = quit_target(ui, view, host, None);
                    fit_width(ui, 440.0);
                    let (title, body, quit, failed) = if desktop {
                        end_session_words()
                    } else {
                        (
                            tr("Quit the game on the PC?").to_owned(),
                            trf("{} quits on the PC. Unsaved progress is lost.", &[&name]),
                            en("Quit game"),
                            tr("Could not quit the game"),
                        )
                    };
                    dialog_title(ui, title);
                    ui.label(RichText::new(body).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        let r = danger_button(ui, quit);
                        if r.clicked() {
                            let checked = target.and_then(|pc| {
                                if !Source::of(pc).host_control {
                                    return Err(tr("Turn on Host control for this device in the PC’s web UI to close games."));
                                }
                                // The native action closes whichever game is running. Recheck
                                // the exact title and action, including live session ownership.
                                let allowed = pc.library().is_some_and(|library| library.games.iter().any(|g| {
                                    g.title == name && matches!(self.end_game_prompt(pc, GameTarget::Library {
                                        app: g.app_id, favourite: false,
                                    }), Some(Dialog::ConfirmClose { .. }))
                                }));
                                allowed.then_some(()).ok_or_else(|| tr("The PC runs another app now. Check the screen and try again."))
                            });
                            match checked {
                                Ok(()) => commands.push(Command::CloseGame(host)),
                                Err(why) => {
                                    flow.next =
                                        Some(action_failed(failed, why))
                                }
                            }
                            close = true;
                        }
                        // Cancel has focus: two A presses must not lose the game's unsaved progress.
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
            Dialog::ConfirmQuit {
                host,
                start,
                running,
                resume,
                named,
            } => {
                let (host, start, running, resume, named) =
                    (*host, start.clone(), running.clone(), *resume, *named);
                let desktop = view.hosts.get(host).is_some_and(Host::runs_desktop);
                modal(ctx, "confirm-quit", |ui| {
                    let target = quit_target(ui, view, host, start.as_ref().map(|(id, _)| *id))
                        .and_then(|pc| {
                            if pc.running_app() != named
                                || resume.is_some_and(|id| resume_target(pc) != Some(id))
                            {
                                Err(tr(
                                    "The PC runs another app now. Check the screen and try again.",
                                ))
                            } else {
                                Ok(())
                            }
                        });
                    fit_width(ui, 440.0);
                    let (title, body, quit, failed) = if desktop && start.is_none() {
                        end_session_words()
                    } else {
                        (
                            match &start {
                                Some((_, name)) => trf("Quit {} and start {}?", &[&running, &name]),
                                None => trf("Quit {}?", &[&running]),
                            },
                            tr("Unsaved progress in the running game is lost.").to_owned(),
                            en("Quit game"),
                            tr("Could not quit the game"),
                        )
                    };
                    dialog_title(ui, title);
                    ui.label(RichText::new(body).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        let r = danger_button(ui, quit);
                        // The question starts on the safe choice (Resume, else Cancel), never on the
                        // button that closes the game.
                        if r.clicked() {
                            match target {
                                Ok(()) => commands.push(match start {
                                    Some((app, _)) => Command::QuitAndLaunch { host, app, named },
                                    None => Command::QuitApp { host, named },
                                }),
                                Err(why) => {
                                    flow.next =
                                        Some(action_failed(failed, why))
                                }
                            }
                            close = true;
                        }
                        // Starting another game replaces the running one: carry on with it instead.
                        if let (Some(app), Some(_)) = (resume, &start) {
                            let r = quiet_button(ui, &trf("Resume {}", &[&running]));
                            if focus_first {
                                r.request_focus();
                                focused = true;
                            }
                            if r.clicked() {
                                match target {
                                    Ok(()) => commands.push(Command::Launch {
                                        host,
                                        app,
                                        resume: true,
                                    }),
                                    Err(why) => {
                                        flow.next = Some(action_failed(
                                            tr("The stream could not start"),
                                            why,
                                        ))
                                    }
                                }
                                close = true;
                            }
                        }
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first && !(start.is_some() && resume.is_some()) {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                    });
                });
            }
            #[cfg(target_os = "macos")]
            Dialog::InputMonitoring { help } => {
                modal(ctx, "input-monitoring", |ui| {
                    fit_width(ui, 480.0);
                    dialog_title(ui, tr("Steam Controller access"));
                    if *help == InputMonitoringHelp::Granted {
                        ui.label(tr(
                            "Input Monitoring is on, so Nightjar can read your Steam Controller.",
                        ));
                    } else {
                        ui.label(tr("macOS requires Input Monitoring for Nightjar to read your Steam Controller."));
                    }
                    if *help == InputMonitoringHelp::Settings {
                        ui.add_space(space::M);
                        ui.label(tr("In System Settings › Privacy & Security › Input Monitoring, turn on Nightjar. If it’s already on, remove the entry with − and add this copy with +. Use Show in Finder to locate it."));
                    }
                    dialog_buttons(ui, |ui| {
                        let primary = primary_button(
                            ui,
                            if *help == InputMonitoringHelp::Request {
                                en("Request access")
                            } else {
                                en("Open System Settings")
                            },
                        );
                        if focus_first {
                            primary.request_focus();
                            focused = true;
                        }
                        if primary.clicked() {
                            if *help == InputMonitoringHelp::Request {
                                commands.push(Command::RequestInputMonitoring);
                                *help = InputMonitoringHelp::Settings;
                            } else {
                                commands.push(Command::OpenInputMonitoring);
                            }
                        }
                        if *help == InputMonitoringHelp::Granted {
                            close |= quiet_button(ui, "Close").clicked();
                            return;
                        }
                        if *help == InputMonitoringHelp::Settings
                            && quiet_button(ui, "Show in Finder").clicked()
                        {
                            commands.push(Command::RevealNightjar);
                        }
                        if quiet_button(ui, "Don’t show this again").clicked() {
                            self.settings.input_monitoring_help_hidden = true;
                            commands.push(Command::SaveSettings);
                            close = true;
                        }
                        close |= quiet_button(ui, "Later").clicked();
                    });
                });
            }
            Dialog::ConfirmUsbGiveBack { count } => {
                let count = *count;
                modal(ctx, "confirm-usb-give-back", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("Give USB devices back to Windows?"));
                    ui.label(RichText::new(trf("When Nightjar closed, it was still sharing USB devices through usbipd-win ({}). Windows asks for administrator rights to give them back to their own drivers. Not now leaves them shared; the Control Center’s USB devices section offers this again.", &[&count])).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        let give = primary_button(ui, "Give back");
                        if focus_first {
                            give.request_focus();
                            focused = true;
                        }
                        if give.clicked() {
                            commands.push(Command::GiveUsbDevicesBack);
                            close = true;
                        }
                        if quiet_button(ui, "Not now").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmWebosGameModeRestore => {
                modal(ctx, "confirm-webos-game-mode-restore", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("Restore TV picture and sound?"));
                    ui.label(
                        RichText::new(tr(
                            "An interrupted stream left the TV in Game mode. Restore puts back your own picture and sound settings that are still changed. Keep current leaves the TV as it is now.",
                        ))
                        .color(ON_SURFACE_VARIANT),
                    );
                    dialog_buttons(ui, |ui| {
                        let restore = primary_button(ui, "Restore");
                        let keep = quiet_button(ui, "Keep current");
                        let later = quiet_button(ui, "Not now");
                        if focus_first {
                            later.request_focus();
                            focused = true;
                        }
                        if restore.clicked() {
                            commands.push(Command::RestoreWebosGameMode);
                            close = true;
                        }
                        if keep.clicked() {
                            commands.push(Command::DiscardWebosGameModeRestore);
                            close = true;
                        }
                        if later.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::BalancedPacing => {
                modal(ctx, "balanced-pacing", |ui| {
                    dialog_width(ui, 440.0);
                    dialog_title(ui, tr("Smoother motion"));
                    ui.label(
                        RichText::new(tr(
                            "Balanced is now the default on new installations. Motion is more even, and the picture comes up to half a screen refresh later (about 8 ms at 60 Hz, 4 ms at 120 Hz).",
                        ))
                        .color(ON_SURFACE_VARIANT),
                    );
                    dialog_buttons(ui, |ui| {
                        let balanced = primary_button(ui, "Use Balanced");
                        let keep = quiet_button(ui, "Keep Low latency");
                        // A press meant for the page behind must not add the delay.
                        if focus_first {
                            keep.request_focus();
                            focused = true;
                        }
                        if balanced.clicked() || keep.clicked() {
                            self.answer_balanced_pacing(balanced.clicked(), commands);
                            close = true;
                        }
                    });
                });
            }
            _ => return false,
        }
        flow.close |= close;
        flow.focused |= focused;
        true
    }
}
