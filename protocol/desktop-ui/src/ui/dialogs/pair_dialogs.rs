//! Sleep/power confirmations, pairing PIN/OTP/approval, and profile/shortcut dialogs.

use super::*;

const WAKE_DISABLED: &str = en("Wake-on-LAN is turned off in Settings.");
const POWER_BUTTON: &str = en("Once off, this PC may only start with its power button.");

impl Launcher {
    pub(super) fn draw_pair_dialog(
        &mut self,
        ctx: &egui::Context,
        view: &View<'_>,
        commands: &mut Vec<Command>,
        dialog: &mut Dialog,
        flow: &mut DialogFlow,
    ) -> bool {
        let focus_first = flow.focus_first;
        let keys_on_screen = flow.keys_on_screen;
        let bitrate_kbps = flow.bitrate_kbps;
        let mut close = false;
        let mut next: Option<Dialog> = None;
        let mut focused = false;
        match dialog {
            Dialog::ConfirmSleep {
                host,
                ask,
                name,
                offer,
                both,
            } => {
                let (id, ask, both) = (*host, *ask, *both);
                let wake = view
                    .hosts
                    .get(id)
                    .map(|pc| self.wake_availability(&pc.record));
                modal(ctx, "confirm-sleep", |ui| {
                    fit_width(ui, 440.0);
                    if both {
                        dialog_title(ui, tr("Put both computers to sleep?"));
                        ui.label(
                            RichText::new(trf(
                                "This computer will sleep once {} accepts the request.",
                                &[&name],
                            ))
                            .color(ON_SURFACE_VARIANT),
                        );
                        if wake != Some(WakeAvailability::Ready) {
                            let notice = if wake == Some(WakeAvailability::Disabled) {
                                WAKE_DISABLED
                            } else {
                                POWER_BUTTON
                            };
                            ui.label(RichText::new(tr(notice)).color(ERROR));
                        }
                    } else {
                        dialog_title(ui, trf("Put {} to sleep?", &[&name]));
                        if wake == Some(WakeAvailability::Ready) {
                            ui.label(RichText::new(tr("The PC sleeps only while no app or stream runs on it. Wake it with Wake up.")).color(ON_SURFACE_VARIANT));
                        } else {
                            ui.label(
                                RichText::new(tr(
                                    "The PC can sleep only when no app or stream is running.",
                                ))
                                .color(ON_SURFACE_VARIANT),
                            );
                            let notice = if wake == Some(WakeAvailability::Disabled) {
                                WAKE_DISABLED
                            } else {
                                POWER_BUTTON
                            };
                            ui.label(RichText::new(tr(notice)).color(ERROR));
                        }
                    }
                    // The asking line sits left of the buttons, and the action button is there
                    // from the start, only off: nothing moves under the pointer or the focus, so
                    // a press meant for Cancel never lands on it, and no empty row waits above them.
                    let waiting = offer.is_none();
                    let label = if both {
                        en("Sleep both")
                    } else {
                        en("Sleep PC")
                    };
                    dialog_buttons(ui, |ui| {
                        let sleep = ui
                            .add_enabled_ui(!waiting, |ui| primary_button(ui, label))
                            .inner;
                        if let (true, Some((token, at))) = (sleep.clicked(), offer) {
                            commands.push(Command::Sleep {
                                host: id,
                                ask,
                                token: token.clone(),
                                at: *at,
                                both,
                            });
                            close = true;
                        }
                        // Cancel has the focus: putting the PC to sleep is never one stray press away.
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                        asking_line(ui, waiting);
                    });
                });
            }
            Dialog::ConfirmPcPower {
                host,
                ask,
                name,
                action,
                offer,
            } => {
                let (id, ask, action) = (*host, *ask, *action);
                modal(ctx, "confirm-pc-power", |ui| {
                    fit_width(ui, 440.0);
                    let title = match action {
                        PcPower::Restart => trf("Restart {}?", &[&name]),
                        PcPower::ShutDown => trf("Shut down {}?", &[&name]),
                        PcPower::Hibernate => trf("Hibernate {}?", &[&name]),
                    };
                    dialog_title(ui, title);
                    let subtitle = match action {
                        PcPower::Hibernate => {
                            tr("The PC saves its session to disk and powers off.")
                        }
                        PcPower::Restart | PcPower::ShutDown => {
                            tr("Apps with unsaved work on the PC can block this.")
                        }
                    };
                    ui.label(RichText::new(subtitle).color(ON_SURFACE_VARIANT));
                    // As Sleep PC: the asking line sits left of the buttons and the action button is
                    // there from the start, only off, so nothing moves under the pointer or the
                    // focus. Shut down and Hibernate keep a line's room for the PC saying it cannot wake again.
                    let waiting = offer.is_none();
                    let powers_off = matches!(action, PcPower::ShutDown | PcPower::Hibernate);
                    if powers_off {
                        let wake = view
                            .hosts
                            .get(id)
                            .map(|pc| self.wake_availability(&pc.record));
                        let no_wake = wake == Some(WakeAvailability::NoAddress)
                            || matches!(offer, Some((_, _, false)));
                        ui.add_space(space::M);
                        if wake == Some(WakeAvailability::Disabled) {
                            ui.label(RichText::new(tr(WAKE_DISABLED)).color(ERROR));
                        }
                        // Reserve the host's warning before its answer so Cancel stays put.
                        ui.add_visible(
                            no_wake,
                            egui::Label::new(RichText::new(tr(POWER_BUTTON)).color(ERROR)),
                        );
                    }
                    dialog_buttons(ui, |ui| {
                        let label = match action {
                            PcPower::Restart => en("Restart"),
                            PcPower::ShutDown => en("Shut down"),
                            PcPower::Hibernate => en("Hibernate"),
                        };
                        let go = ui
                            .add_enabled_ui(!waiting, |ui| primary_button(ui, label))
                            .inner;
                        if let (true, Some((token, at, _))) = (go.clicked(), offer) {
                            commands.push(Command::PcPower {
                                host: id,
                                ask,
                                action,
                                token: token.clone(),
                                at: *at,
                            });
                            close = true;
                        }
                        // Cancel has the focus: the PC never goes down from one stray press.
                        let cancel = quiet_button(ui, "Cancel");
                        if focus_first {
                            cancel.request_focus();
                            focused = true;
                        }
                        if cancel.clicked() {
                            close = true;
                        }
                        asking_line(ui, waiting);
                    });
                });
            }
            Dialog::ConfirmUpdate {
                host,
                name,
                version,
            } => {
                let id = *host;
                modal(ctx, "confirm-update", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(
                        ui,
                        trf("Update the streaming app on {} to {}?", &[&name, &version]),
                    );
                    ui.label(RichText::new(tr("The streaming app restarts to install it, and a stream from this device ends.")).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Update").clicked() {
                            commands.push(Command::InstallUpdate { host: id });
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
            Dialog::ConfirmUsbSetup { host, name } => {
                let id = *host;
                modal(ctx, "confirm-usb-setup", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, trf("Set up USB devices on {}?", &[&name]));
                    ui.label(RichText::new(tr("This is needed once. It only runs while nobody streams from the PC, and USB devices plugged into it may stop for a moment.")).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Set up").clicked() {
                            commands.push(Command::SetUpUsb { host: id });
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
            Dialog::PairRequests { only } => {
                let only = *only;
                modal(ctx, "pair-requests", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("Pair another device"));
                    let waiting: Vec<_> = view
                        .hosts
                        .list
                        .iter()
                        .filter(|h| only.is_none_or(|id| h.id == id))
                        .flat_map(|h| h.waiting_to_pair().iter().map(move |r| (h, r)))
                        .collect();
                    if waiting.is_empty() {
                        let prompt = match only.and_then(|id| view.hosts.get(id)) {
                            Some(host) => trf(
                                "On the new device, select {} in Nightjar or Moonlight.",
                                &[&host.display_name()],
                            ),
                            None => {
                                tr("On the new device, select this PC in Nightjar or Moonlight.")
                                    .to_owned()
                            }
                        };
                        ui.label(RichText::new(prompt).color(ON_SURFACE_VARIANT));
                    }
                    ui.add_space(space::S);
                    for (index, (host, request)) in waiting.iter().enumerate() {
                        // The address beside the name, which is the device's to choose.
                        let source = match &request.invite {
                            Some(inv) if inv.from_internet => tr("From the internet"),
                            Some(_) => tr("From your network"),
                            None => &request.address,
                        };
                        let mut words =
                            format!("{} · {}", short_device_name(&request.name), source);
                        if only.is_none() {
                            words = format!("{words} · {}", host.display_name());
                        }
                        let row = button(ui, Some(Icon::Key), &words, Tone::Plain, Size::CONTROL);
                        if focus_first && index == 0 {
                            row.request_focus();
                            focused = true;
                        }
                        if clicked_for(&row, (host.id, &request.id)) {
                            next = Some(approve_dialog(host, request));
                        }
                    }
                    dialog_buttons(ui, |ui| {
                        let done = quiet_button(ui, "Close");
                        if focus_first && waiting.is_empty() {
                            done.request_focus();
                            focused = true;
                        }
                        if done.clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ApprovePairing {
                host,
                request,
                name,
                address,
                pc,
                pin,
                busy,
                invite,
            } => {
                let id = *host;
                modal(ctx, "approve-pairing", |ui| {
                    if let Some(inv) = invite.as_deref() {
                        fit_width(ui, 420.0);
                        // Untrusted peer device name framed apart from Rubylight's own lines.
                        egui::Frame::new()
                            .fill(ui.visuals().faint_bg_color)
                            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                            .corner_radius(egui::CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(tr("DEVICE NAME"))
                                        .size(text::CAPTION)
                                        .color(ON_SURFACE_VARIANT),
                                );
                                name_dialog(two_rows(ui, name.clone(), bold(text::TITLE)));
                            });
                        ui.add_space(space::S);
                        let action_text = match inv.permission.as_str() {
                            "view" => tr("Wants to watch"),
                            "controller-keyboard-mouse" => {
                                tr("Wants to play with keyboard and mouse")
                            }
                            _ => tr("Wants to play with a controller"),
                        };
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::SystemTime::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs());
                        let origin_text = if inv.from_internet {
                            tr("From the internet")
                        } else {
                            tr("From your network")
                        };
                        ui.label(RichText::new(action_text).color(ON_SURFACE));
                        ui.label(
                            RichText::new(invite_ends_in(inv.expires, now))
                                .color(ON_SURFACE_VARIANT),
                        );
                        ui.label(RichText::new(origin_text).color(ON_SURFACE_VARIANT));
                        let mut filled = false;
                        if inv.require_code {
                            if let Some(reason) = inv.reason.as_deref() {
                                ui.add_space(space::S);
                                let translated = match reason {
                                    "Two devices used this link. Ask your friend for the code." => {
                                        tr(
                                            "Two devices used this link. Ask your friend for the code.",
                                        )
                                    }
                                    "This link was refused once. Ask your friend for the code." => {
                                        tr(
                                            "This link was refused once. Ask your friend for the code.",
                                        )
                                    }
                                    "Keyboard and mouse invites need the code from your friend's screen." => {
                                        tr(
                                            "Keyboard and mouse invites need the code from your friend’s screen.",
                                        )
                                    }
                                    other => other,
                                };
                                ui.label(RichText::new(translated).color(ERROR));
                            }
                            ui.add_space(space::S);
                            let digits: Vec<char> = pin.chars().collect();
                            let said = trf("{} of {} digits entered", &[&digits.len(), &6usize]);
                            let short = short_window(ctx);
                            pin_slots(
                                ui,
                                &digits,
                                6,
                                false,
                                if short { 38.0 } else { 56.0 },
                                &said,
                            );
                            if !short {
                                ui.add_space(space::S);
                            }
                            if *busy {
                                ui.add_space(space::M);
                                ui.horizontal(|ui| {
                                    waiting_line(ui, &trf("Waiting for {}…", &[&name]));
                                });
                            } else {
                                filled = pin_pad_len(ui, pin, 6, focus_first, &mut focused);
                            }
                        } else {
                            ui.add_space(space::M);
                            ui.label(
                                RichText::new(trf("Code on both screens: {}", &[&inv.code]))
                                    .strong()
                                    .color(ON_SURFACE),
                            );
                            if *busy {
                                ui.add_space(space::S);
                                ui.horizontal(|ui| {
                                    waiting_line(ui, &trf("Waiting for {}…", &[&name]));
                                });
                            }
                        }
                        let ready = if inv.require_code {
                            nightjar_policy::http::valid_invite_code(pin)
                        } else {
                            true
                        };
                        dialog_buttons(ui, |ui| {
                            let let_in = ui
                                .add_enabled_ui(ready && !*busy, |ui| primary_button(ui, "Let in"))
                                .inner;
                            if filled {
                                let_in.request_focus();
                            }
                            if let_in.clicked() {
                                *busy = true;
                                let submitted = if inv.require_code {
                                    pin.clone()
                                } else {
                                    nightjar_policy::http::INVITE_ONE_CLICK.to_owned()
                                };
                                commands.push(Command::ApprovePairing {
                                    host: id,
                                    request: request.clone(),
                                    name: name.clone(),
                                    pin: submitted,
                                });
                            }
                            let deny = ui
                                .add_enabled_ui(!*busy, |ui| quiet_button(ui, "Don’t let in"))
                                .inner;
                            if !inv.require_code && focus_first {
                                deny.request_focus();
                                focused = true;
                            }
                            if deny.clicked() {
                                *busy = true;
                                commands.push(Command::DenyPairing {
                                    host: id,
                                    request: request.clone(),
                                    name: name.clone(),
                                });
                            }
                            if ui
                                .add_enabled_ui(!*busy, |ui| quiet_button(ui, "Cancel"))
                                .inner
                                .clicked()
                            {
                                close = true;
                            }
                        });
                        return;
                    }
                    fit_width(ui, 380.0);
                    name_dialog(two_rows(
                        ui,
                        trf("{} wants to pair", &[&name]),
                        bold(text::TITLE),
                    ));
                    // The one part of the request the device can't choose, first in every language.
                    two_rows(
                        ui,
                        trf("From {0}, for {1}", &[&address, &pc]),
                        regular(text::BODY),
                    );
                    // Clear of the ring around the next digit's place.
                    ui.add_space(if short_window(ctx) {
                        space::S
                    } else {
                        space::L
                    });
                    let digits: Vec<char> = pin.chars().collect();
                    let said = trf("{} of {} digits entered", &[&digits.len(), &PIN_LENGTH]);
                    let short = short_window(ctx);
                    pin_slots(
                        ui,
                        &digits,
                        PIN_LENGTH,
                        false,
                        if short { 42.0 } else { 76.0 },
                        &said,
                    );
                    if !short {
                        ui.add_space(space::S);
                    }
                    // Once sent the PIN is out of its hands: the pad gives way to the wait.
                    let mut filled = false;
                    if *busy {
                        ui.add_space(space::M);
                        // One line of a name that can have many.
                        ui.horizontal(|ui| {
                            waiting_line(ui, &trf("Waiting for {}…", &[&name]));
                        });
                    } else {
                        filled = pin_pad(ui, pin, focus_first, &mut focused);
                    }
                    let whole = valid_pairing_pin(pin);
                    dialog_buttons(ui, |ui| {
                        let approve = ui
                            .add_enabled_ui(whole && !*busy, |ui| primary_button(ui, "Approve"))
                            .inner;
                        if filled {
                            approve.request_focus();
                        }
                        if approve.clicked() {
                            *busy = true;
                            commands.push(Command::ApprovePairing {
                                host: id,
                                request: request.clone(),
                                name: name.clone(),
                                pin: pin.clone(),
                            });
                        }
                        if ui
                            .add_enabled_ui(!*busy, |ui| quiet_button(ui, "Deny"))
                            .inner
                            .clicked()
                        {
                            *busy = true;
                            commands.push(Command::DenyPairing {
                                host: id,
                                request: request.clone(),
                                name: name.clone(),
                            });
                        }
                        if ui
                            .add_enabled_ui(!*busy, |ui| quiet_button(ui, "Cancel"))
                            .inner
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            }
            Dialog::FromMoonlight => {
                let paired = view
                    .hosts
                    .list
                    .iter()
                    .any(|host| host.record.server_certificate.is_some());
                modal(ctx, "from-moonlight", |ui| {
                    (close, focused) = self.moonlight_dialog(ui, paired, focus_first, commands);
                });
            }
            Dialog::PairingHelp => {
                modal(ctx, "pairing-help", |ui| {
                    let (done, guide) = pairing_panel::help(ui, focus_first);
                    if focus_first {
                        done.request_focus();
                        focused = true;
                    }
                    if done.clicked() {
                        close = true;
                    }
                    if guide.is_some_and(|button| button.clicked()) {
                        commands.push(Command::OpenGuide("pairing.md"));
                    }
                });
            }
            Dialog::PairError {
                host,
                body,
                one_time,
            } => {
                let (id, one_time) = (*host, *one_time);
                let pc = view.hosts.get(id).filter(|pc| !pc.paired());
                let name = pc.map_or(tr("the PC"), |pc| pc.display_name());
                modal(ctx, "pair-error", |ui| {
                    let checking = pc.is_some_and(pcs::card_checking);
                    let action = pc.map(|pc| {
                        if checking {
                            tr("Checking…")
                        } else if pc.reach == Reach::Online {
                            tr("Try again")
                        } else {
                            tr("Check again")
                        }
                    });
                    let (retry, dismissed) = error_details::dialog(
                        ui,
                        &trf("Pairing with {} failed", &[&name]),
                        error_details::split(tr(body.as_str())),
                        action,
                        focus_first,
                        *ERROR,
                    );
                    focused |= focus_first;
                    if let Some(pc) = pc
                        && clicked_for(
                            &retry,
                            (
                                id,
                                &pc.record.unique_id,
                                pc.reach == Reach::Online,
                                checking,
                            ),
                        )
                        && !checking
                    {
                        if pc.reach != Reach::Online {
                            commands.push(Command::Refresh(id));
                            return;
                        } else if one_time {
                            next = Some(Dialog::Otp {
                                host: id,
                                pin: String::new(),
                                passphrase: String::new(),
                                error: None,
                            });
                        } else {
                            commands.push(Command::Pair(id));
                        }
                        close = true;
                    }
                    if dismissed || (pc.is_none() && retry.clicked()) {
                        close = true;
                    }
                });
            }
            Dialog::NetworkTest { stage, calibrate } => {
                let title = if *calibrate {
                    tr("Network test")
                } else {
                    tr("Connection test")
                };
                modal(ctx, "network-test", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(ui, title);
                    waiting_row(ui, tr(stage.as_str()));
                    dialog_buttons(ui, |ui| {
                        let button = quiet_button(ui, "Cancel");
                        if focus_first {
                            button.request_focus();
                            focused = true;
                        }
                        if button.clicked() {
                            commands.push(Command::CancelNetworkTest);
                            close = true;
                        }
                    });
                });
            }
            // What it means for streaming and the next step; Android's numbers (the delay line, then
            // the speed or why it is missing) under Details. OK, and Try again to run it once more.
            Dialog::ConnectionTest { host, result } => {
                let host = *host;
                let (delay, speed) = (result.delay_line(), result.speed_line());
                let verdict = result.verdict(bitrate_kbps);
                modal(ctx, "connection-test", |ui| {
                    fit_width(ui, 440.0);
                    dialog_title(ui, tr("Connection test"));
                    ui.label(
                        RichText::new(tr(verdict.title))
                            .font(semibold(text::BODY))
                            .color(ON_SURFACE),
                    );
                    if let Some(step) = verdict.step {
                        ui.label(RichText::new(tr(step)).color(ON_SURFACE_VARIANT));
                    }
                    let open_id = Id::unique("connection-test-details");
                    let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
                    if link_button(ui, "Details").clicked() {
                        ui.data_mut(|d| d.insert_temp(open_id, !open));
                    }
                    if open {
                        ui.label(
                            RichText::new(delay)
                                .font(regular(text::CAPTION))
                                .color(ON_SURFACE_VARIANT),
                        );
                        if let Some(speed) = speed {
                            ui.label(
                                RichText::new(speed)
                                    .font(regular(text::CAPTION))
                                    .color(ON_SURFACE_VARIANT),
                            );
                        }
                    }
                    dialog_buttons(ui, |ui| {
                        let ok = primary_button(ui, "OK");
                        if focus_first {
                            ok.request_focus();
                            focused = true;
                        }
                        if ok.clicked() {
                            close = true;
                        }
                        if quiet_button(ui, "Try again").clicked() {
                            commands.push(Command::NetworkTest {
                                host,
                                calibrate: false,
                            });
                            close = true;
                        }
                    });
                });
            }
            Dialog::Shortcut {
                id,
                name,
                chord,
                steps,
                combo,
                error,
            } => {
                let keys_before = chord.clone();
                modal(ctx, "shortcut-editor", |ui| {
                    fit_width(ui, 440.0);
                    let room = super::super::safe_area::mobile_context(ctx)
                        .safe
                        .inset_rect(ctx.content_rect());
                    let height = (room.height() - 2.0 * (DIALOG_MARGIN + space::M)).max(120.0);
                    ui.set_max_height(height);
                    let body = egui::ScrollArea::vertical()
                        .max_height((height - Size::CONTROL.height - space::L - space::S).max(64.0))
                        .show(ui, |ui| {
                            let follow = Id::unique("shortcut-editor-focus");
                            let mut last = ui.data(|d| d.get_temp::<Option<Id>>(follow)).flatten();
                            crate::gui::follow_focus(ui, &mut last);
                            ui.data_mut(|d| d.insert_temp(follow, last));
                            dialog_title(
                                ui,
                                if id.is_some() {
                                    tr("Edit shortcut")
                                } else {
                                    tr("New shortcut")
                                },
                            );
                            ui.add_space(space::S);
                            let edit = dialog_field(
                                ui,
                                egui::TextEdit::singleline(name)
                                    .hint_text(hint(tr("Shortcut name"), regular(text::BODY))),
                            );
                            name_for_readers(ui, &edit, tr("Shortcut name"), "");
                            let chord_edit = dialog_field(
                                ui,
                                egui::TextEdit::singleline(chord)
                                    .hint_text(hint("CTRL + ALT + DELETE", regular(text::BODY))),
                            );
                            name_for_readers(ui, &chord_edit, tr("Keyboard shortcuts"), "");
                            ui.label(RichText::new(tr("Use letters, digits, F1–F24, CTRL, SHIFT, ALT, WIN, TAB, ENTER, ESC, arrows or other key names.")).font(regular(text::CAPTION)).color(ON_SURFACE_VARIANT));
                            let pad_target_id = Id::unique("shortcut-pad-target");
                            let mut target = ui.data(|d| d.get_temp::<u8>(pad_target_id)).unwrap_or(0);
                            // Not `gained_focus`, which egui never reports for a move of the D-pad. A dialog
                            // opened anew starts at the name, not where the last one was left.
                            if focus_first || edit.has_focus() || edit.clicked() {
                                target = 0;
                            } else if chord_edit.has_focus() || chord_edit.clicked() {
                                target = 1;
                            }
                            ui.data_mut(|d| d.insert_temp(pad_target_id, target));
                            if keys_on_screen {
                                let field = if target == 0 { &edit } else { &chord_edit };
                                pad_field(ui, field);
                                ui.add_space(space::S);
                                let first = if target == 0 {
                                    text_pad(ui, name, None)
                                } else {
                                    text_pad(ui, chord, None)
                                };
                                // A on a field goes on to the keys that type into it.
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
                            let edited = *chord != keys_before;
                            let previous = chord.clone();
                            let step_changed = steps.show(ui, chord, keys_on_screen || safe_area::is_tv(ctx));
                            if *chord != previous {
                                chord_edit.request_focus();
                                chord_edit.scroll_to_me(None);
                            }
                            if edited || step_changed {
                                // Other keys are another shortcut: its combo goes, and the row shows it.
                                *combo = None;
                            }
                            if let Some(pads) = &self.pad_shortcuts {
                                shortcut_combo::row(
                                    ui,
                                    crate::glyphs::Style::of(view.pads),
                                    combo,
                                    &shortcut_combo::taken(pads, &self.shortcuts, id.as_deref()),
                                );
                            }
                            if let Some(error) = error {
                                ui.label(RichText::new(error.as_str()).color(ERROR));
                            }
                        });
                    crate::ui::coast::note(ui, &body);
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Save").clicked() {
                            let save = steps
                                .steps(chord)
                                .map_err(|e| crate::shortcuts::error_text(&e))
                                .and_then(|steps| {
                                    crate::shortcuts::save_steps(
                                        &mut self.shortcuts,
                                        id.as_deref(),
                                        name,
                                        steps,
                                    )
                                });
                            match save {
                                Ok(()) => {
                                    self.assign_shortcut_combo(id.as_deref(), *combo);
                                    commands.push(Command::SaveShortcuts);
                                    close = true;
                                }
                                Err(message) => *error = Some(message),
                            }
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::StreamHotkey { id, error } => {
                let id = *id;
                // The keys come from SDL before egui while Dialog::StreamHotkey is active.
                let title = crate::shortcuts::Action::from_hotkey(id)
                    .map_or(id, |action| tr(action.label()));
                modal(ctx, "stream-hotkey", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(ui, title);
                    ui.add_space(space::S);
                    ui.label(RichText::new(tr("Press the new keys")).color(ON_SURFACE_VARIANT));
                    if let Some(error) = error {
                        ui.label(RichText::new(error.as_str()).color(ERROR));
                    }
                    // Nothing takes focus: Enter or Space on a focused button would be recorded and click it.
                    dialog_buttons(ui, |ui| {
                        if quiet_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::DeleteShortcut { id, name } => {
                modal(ctx, "delete-shortcut", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(ui, trf("Delete {}?", &[&name]));
                    dialog_buttons(ui, |ui| {
                        if danger_button(ui, "Delete").clicked() {
                            self.shortcuts.data.retain(|entry| entry.id != *id);
                            commands.push(Command::SaveShortcuts);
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
            Dialog::ImportShortcuts(entries) => {
                modal(ctx, "import-shortcuts", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(ui, tr("Import keyboard shortcuts?"));
                    ui.label(
                        RichText::new(trf(
                            "Replace your {} saved shortcuts with {} from this file.",
                            &[&self.shortcuts.data.len(), &entries.data.len()],
                        ))
                        .color(ON_SURFACE_VARIANT),
                    );
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .show(ui, |ui| {
                            for entry in &entries.data {
                                ui.label(format!("{} · {}", entry.name, entry.summary()));
                            }
                            // Nothing in the list takes the focus: Up and Down read on in it.
                            let direction = ui.input(|i| {
                                f32::from(u8::from(i.key_pressed(Key::ArrowUp)))
                                    - f32::from(u8::from(i.key_pressed(Key::ArrowDown)))
                            });
                            if direction != 0.0 {
                                ui.scroll_with_delta(vec2(0.0, direction * 120.0));
                            }
                        });
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Import").clicked() {
                            self.shortcuts = entries.clone();
                            // The whole list is another one now, even where an ID and its keys match.
                            if let Some(pads) = &mut self.pad_shortcuts {
                                *pads = Default::default();
                            }
                            self.keep_wheel_shortcuts(commands);
                            commands.push(Command::SaveShortcuts);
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
            Dialog::ProfileName {
                id,
                name,
                settings,
                error,
            } => {
                modal(ctx, "profile-name", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(
                        ui,
                        if id.is_some() {
                            tr("Rename profile")
                        } else {
                            tr("New profile")
                        },
                    );
                    if self.screen == Screen::Settings {
                        ui.label(
                            RichText::new(tr(
                                "Keeps resolution, frame rate, bitrate, codec, HDR and smoothness as they are now.",
                            ))
                            .color(ON_SURFACE_VARIANT),
                        );
                    }
                    ui.add_space(space::S);
                    let edit = dialog_field(
                        ui,
                        egui::TextEdit::singleline(name)
                            .hint_text(hint(tr("Profile name"), regular(text::BODY))),
                    );
                    if keys_on_screen {
                        pad_field(ui, &edit);
                        ui.add_space(space::S);
                        let first = text_pad(ui, name, None);
                        if focus_first {
                            first.request_focus();
                            focused = true;
                        }
                    } else if focus_first {
                        edit.request_focus();
                        focused = true;
                    }
                    if let Some(error) = error {
                        ui.label(RichText::new(error.as_str()).color(ERROR));
                    }
                    let submitted = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    dialog_buttons(ui, |ui| {
                        if primary_button(ui, "Save").clicked() || submitted {
                            let result = if let Some(id) = *id {
                                self.profiles.check_name(name, Some(id)).map(|()| {
                                    if let Some(profile) =
                                        self.profiles.entries.iter_mut().find(|p| p.id == id)
                                    {
                                        let old = std::mem::replace(
                                            &mut profile.name,
                                            name.trim().to_owned(),
                                        );
                                        if old != profile.name {
                                            commands.push(Command::RenameGameProfile {
                                                id,
                                                old,
                                                name: profile.name.clone(),
                                            });
                                        }
                                    }
                                    id
                                })
                            } else {
                                self.profiles.create(name, settings.clone())
                            };
                            match result {
                                Ok(saved) => {
                                    commands.push(Command::SaveProfiles);
                                    if self.screen == Screen::Settings {
                                        // "Save as a profile": it holds its values already, and closing
                                        // leads to its card.
                                        self.focused_key = Some(settings::own_key(saved));
                                    } else if id.is_none() {
                                        commands.push(Command::ProfileSettings(saved));
                                    }
                                    close = true;
                                }
                                Err(message) => {
                                    *error = Some(tr(message).into());
                                    // Enter took the focus from the name that has to change.
                                    if submitted {
                                        edit.request_focus();
                                    }
                                }
                            }
                        }
                        if quiet_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::DeleteProfile { id, name } => {
                modal(ctx, "delete-profile", |ui| {
                    fit_width(ui, 420.0);
                    dialog_title(ui, trf("Delete {}?", &[&name]));
                    ui.label(RichText::new(tr("If this profile is active, new streams will use main settings instead.")).color(ON_SURFACE_VARIANT));
                    dialog_buttons(ui, |ui| {
                        if danger_button(ui, "Delete").clicked() {
                            self.profiles.delete(*id);
                            commands.push(Command::SaveProfiles);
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
            _ => return false,
        }
        flow.close |= close;
        if next.is_some() {
            flow.next = next;
        }
        flow.focused |= focused;
        true
    }
}
