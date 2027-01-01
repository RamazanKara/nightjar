//! The AI troubleshooting card under its switch: who asks, who has access and for how long, and
//! suggested settings to apply, decline or undo. What the assistant wrote stands in quotes.

use rubylight_native_api::mcp_ipc::assist::proposals::{Proposal, State};
use rubylight_native_api::mcp_ipc::assist::{AssistActivity, AssistGrant, AssistRight};

use super::*;
use rubylight_native_api::mcp_ipc::{McpTarget, setup::Setup};

pub(super) fn section(
    ui: &mut Ui,
    commands: &mut Vec<Command>,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    ctx: &mut SectionsCtx<'_, '_>,
) {
    if ctx.layered || rows.tv || rows.ios {
        return;
    }
    rows.section(ui, en("AI assistant"));
    if setting_row(
        ui,
        s,
        rows,
        &["mcp_allow_requests"],
        en("Allow requests"),
        en("You decide each time an assistant asks to check measurements or use this stream."),
        |ui, s| toggle(ui, &mut s.mcp_allow_requests),
    )
    .is_none()
    {
        return;
    }
    let notice = s.assistant_safety.notice;
    if notice != 0 {
        group_row(ui, |ui| {
            if notice & 1 != 0 {
                words(
                    ui,
                    tr(en(
                        "AI settings changed. Turn on Allow requests to use either feature.",
                    ))
                    .to_owned(),
                    false,
                );
            }
            if notice & 2 != 0 {
                words(
                    ui,
                    tr(en("Screen control now needs your approval every time.")).to_owned(),
                    false,
                );
            }
            if quiet_button(ui, en("Got it")).clicked() {
                s.assistant_safety.notice = 0;
                commands.push(Command::SaveSettings);
            }
        });
    }
    if s.mcp_allow_requests {
        draw(ui, ctx.assist, ctx.mcp_bridge_status, commands);
        if matches!(ctx.mcp_bridge_status, McpBridgeStatus::Ready) {
            setup(
                ui,
                ctx.assist.access.as_ref().is_some_and(|a| a.connected),
                &mut ctx.toast,
                commands,
            );
        }
    }
}

fn copy(ui: &mut Ui, label: &'static str, text: &str, toast: &mut Option<String>) {
    if quiet_button(ui, label).clicked() {
        let copied = (crate::platform_hooks::hooks().copy_text)(text);
        ui.ctx().copy_text(text.to_owned());
        *toast = Some(
            tr(if copied {
                en("Copied.")
            } else {
                en("Could not copy. Try again.")
            })
            .to_owned(),
        );
    }
}

/// Keep the right edge fixed when the labels wrap. On narrow windows the controls
/// go below the label in their original reading and keyboard order.
fn setup_row(ui: &mut Ui, line: String, buttons: &[&str], actions: impl FnOnce(&mut Ui)) {
    group_row(ui, |ui| {
        let gap = crate::theme::plugin_metrics::gap(space::M);
        ui.spacing_mut().item_spacing.x = gap;
        let width: f32 = buttons
            .iter()
            .map(|name| Size::CONTROL.width(ui, false, tr(name)) + gap)
            .sum();
        let available = ui.available_width() - width;
        if available < 90.0 {
            words(ui, line, false);
            ui.horizontal_wrapped(actions);
            return;
        }
        let galley =
            ui.painter()
                .layout(line, regular(text::LABEL), *ON_SURFACE_VARIANT, available);
        let height = galley.size().y.max(CONTROL_HEIGHT);
        ui.spacing_mut().interact_size.y = height;
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(available, height),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(available);
                    ui.label(galley);
                },
            );
            actions(ui);
        });
    });
}

fn setup(ui: &mut Ui, connected: bool, toast: &mut Option<String>, commands: &mut Vec<Command>) {
    if !connected {
        words(ui, tr(en("Connect an assistant")).to_owned(), true);
        // Find the installed command once per visit. Never stat a file on every UI frame.
        // On an editor click the command handler verifies the helper again.
        let key = Id::unique("local Nightjar assistant helper");
        let installed = ui.data_mut(|d| {
            d.get_temp_mut_or_insert_with::<Option<Setup>>(key, || {
                Setup::installed(McpTarget::Nightjar)
            })
            .clone()
        });
        if let Some(setup) = installed {
            setup_row(
                ui,
                tr(en("Add to")).to_owned(),
                &["Cursor", "VS Code"],
                |ui| {
                    for (name, editor) in [
                        ("Cursor", AssistantEditor::Cursor),
                        ("VS Code", AssistantEditor::VsCode),
                    ] {
                        if quiet_button(ui, name).clicked() {
                            commands.push(Command::ConnectAssistant(editor));
                        }
                    }
                },
            );
            setup_row(
                ui,
                tr(en("Copy command")).to_owned(),
                &["Claude Code", "Codex", en("Other")],
                |ui| {
                    copy(ui, "Claude Code", &setup.claude_code, toast);
                    copy(ui, "Codex", &setup.codex, toast);
                    copy(ui, en("Other"), &setup.other, toast);
                },
            );
            words(ui,tr(en("Confirm in your assistant. Remove any older Nightjar entries in its MCP settings first.")).to_owned(),false);
        } else {
            words(ui,tr(en("Nightjar could not find its assistant helper. Repair the installation and try again.")).to_owned(),false);
            if quiet_button(ui, "Retry").clicked() {
                ui.data_mut(|d| d.remove::<Option<Setup>>(key));
                commands.push(Command::RetryMcpBridge);
            }
        }
    }
    words(ui, tr(en("Try asking")).to_owned(), true);
    for prompt in [
        en("Why does my stream stutter?"),
        en("Fill in the test form in my stream."),
    ] {
        setup_row(ui, trf("“{}”", &[&tr(prompt)]), &[en("Copy")], |ui| {
            copy(ui, en("Copy"), tr(prompt), toast);
        });
    }
}

/// Older answered suggestions stay out of the card.
const SHOWN: usize = 5;

fn state_name(state: State) -> &'static str {
    match state {
        State::Waiting => en("Suggested"),
        State::Applied => en("Applied"),
        State::Declined => en("Declined"),
        State::Undone => en("Undone"),
        State::Lapsed => en("Expired"),
    }
}

/// What the calls gave the assistant, each kind once and with how often, newest first.
pub(in crate::ui) fn what_it_read(activity: &[AssistActivity]) -> Vec<String> {
    let mut read: Vec<(&'static str, u32)> = Vec::new();
    for call in activity.iter().filter(|call| call.ok) {
        let what = match call.call {
            "doctor" | "live" | "streams" => en("stream measurements"),
            "logs" => en("the log"),
            "settings" => en("the settings"),
            "overview" => en("this device and its display"),
            // Asking, and suggestions, stand above and below.
            _ => continue,
        };
        match read.iter_mut().find(|(known, _)| *known == what) {
            Some((_, times)) => *times += call.times,
            None => read.push((what, call.times)),
        }
    }
    read.into_iter()
        .map(|(what, times)| match times {
            1 => tr(what).to_owned(),
            times => format!("{} ({times}×)", tr(what)),
        })
        .collect()
}

fn words(ui: &mut Ui, text: String, strong: bool) {
    let (font, ink) = if strong {
        (semibold(text::BODY), *ON_SURFACE)
    } else {
        (regular(text::LABEL), *ON_SURFACE_VARIANT)
    };
    if ui.layout().is_horizontal() {
        // Wrapped labels normally participate in baseline layout. Reserve the actual
        // button height for the label as well, even if it is first on the line.
        let galley = ui.painter().layout(text, font, ink, ui.available_width());
        ui.add_sized(
            vec2(galley.size().x, CONTROL_HEIGHT),
            egui::Label::new(galley),
        );
    } else {
        ui.add(egui::Label::new(RichText::new(text).font(font).color(ink)).wrap());
    }
}

pub(super) fn draw(
    ui: &mut Ui,
    view: &AssistView,
    status: &McpBridgeStatus,
    commands: &mut Vec<Command>,
) {
    let row = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
        group_row(ui, |ui| {
            ui.spacing_mut().interact_size.y = ui.min_rect().height();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = crate::theme::plugin_metrics::gap(space::XS);
                    add(ui);
                });
            });
        });
    };
    row(ui, &mut |ui| access(ui, view, status, commands));
    for proposal in view.proposals.iter().take(SHOWN) {
        row(ui, &mut |ui| suggestion(ui, proposal, commands));
    }
}

fn access(ui: &mut Ui, view: &AssistView, status: &McpBridgeStatus, commands: &mut Vec<Command>) {
    let running = view.access.as_ref().filter(|access| access.enabled);
    let Some(access) = running else {
        let message = match status {
            McpBridgeStatus::Failed(_) => en("The assistant could not start"),
            McpBridgeStatus::Stopped => en("The assistant is off"),
            McpBridgeStatus::Ready => en("Waiting for an assistant"),
        };
        words(ui, tr(message).to_owned(), true);
        if let McpBridgeStatus::Failed(why) = status {
            words(ui, why.clone(), false);
        }
        if !matches!(status, McpBridgeStatus::Ready) && quiet_button(ui, "Retry").clicked() {
            commands.push(Command::RetryMcpBridge);
        }
        return;
    };
    if let Some(asked) = &access.pending {
        words(ui, tr(en("Read stream measurements?")).to_owned(), true);
        words(
            ui,
            trf("“{0}” says “{1}”", &[&asked.client, &asked.reason]),
            true,
        );
        words(
            ui,
            tr(en("For one hour it could read stream measurements, settings, and which system and display this device has. It usually sends what it reads to its provider. It cannot see the screen, type, click, or change a setting. The log and suggestions stay off until you turn them on.")).to_owned(),
            false,
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        ui.push_id(&asked.id, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::plugin_metrics::gap(space::M);
                let deny = quiet_button(ui, en("Don’t allow"));
                let first = ui.data_mut(|d| d.get_temp::<bool>(deny.id).is_none());
                if first {
                    ui.data_mut(|d| d.insert_temp(deny.id, true));
                    deny.request_focus();
                }
                if deny.clicked()
                    || ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    })
                {
                    commands.push(Command::Assist(AssistClick::Deny(asked.id.clone())));
                } else if primary_button(ui, en("Allow for one hour")).clicked() {
                    commands.push(Command::Assist(AssistClick::Allow(asked.id.clone())));
                }
            });
        });
    }
    if let Some(grant) = &access.grant {
        words(
            ui,
            trf(
                "“{0}” has access for {1} more min.",
                &[&grant.client, &grant.remaining_seconds.div_ceil(60)],
            ),
            true,
        );
        ui.push_id(&grant.id, |ui| rights(ui, grant, commands));
        let read = what_it_read(&access.activity);
        if !read.is_empty() {
            words(ui, trf("Read so far: {}", &[&read.join(", ")]), false);
        }
        if quiet_button(ui, en("End access")).clicked() {
            commands.push(Command::Assist(AssistClick::End));
        }
    } else if access.pending.is_none() {
        words(
            ui,
            tr(if access.connected {
                en("Connected · No access yet")
            } else {
                en("No assistant has access now.")
            })
            .to_owned(),
            false,
        );
    }
}

/// What the access covers beyond reading measurements and settings, each with its own button.
fn rights(ui: &mut Ui, grant: &AssistGrant, commands: &mut Vec<Command>) {
    if grant.rights.log {
        words(ui, tr(en("It may read the log. Names and addresses Nightjar knows are removed, but a filter can miss one.")).to_owned(), false);
    }
    if grant.rights.suggest {
        words(
            ui,
            tr(en(
                "It may suggest settings. Nothing changes until you choose Apply.",
            ))
            .to_owned(),
            false,
        );
    }
    ui.horizontal_wrapped(|ui| {
        for (right, on, turn_on, turn_off) in [
            (
                AssistRight::Log,
                grant.rights.log,
                en("Let it read the log"),
                en("Stop it reading the log"),
            ),
            (
                AssistRight::Suggest,
                grant.rights.suggest,
                en("Let it suggest settings"),
                en("Stop its suggestions"),
            ),
        ] {
            if quiet_button(ui, if on { turn_off } else { turn_on }).clicked() {
                let click = AssistClick::Right(grant.id.clone(), right, !on);
                commands.push(Command::Assist(click));
            }
        }
    });
}

fn suggestion(ui: &mut Ui, proposal: &Proposal, commands: &mut Vec<Command>) {
    ui.push_id(&proposal.id, |ui| {
        for change in &proposal.changes {
            words(
                ui,
                format!(
                    "{}: {}: {} → {}",
                    tr(state_name(proposal.state)),
                    tr(&change.label),
                    tr(&change.from_words),
                    tr(&change.to_words)
                ),
                true,
            );
        }
        words(
            ui,
            trf("The assistant says: “{}”", &[&proposal.reason]),
            false,
        );
        ui.horizontal_wrapped(|ui| match proposal.state {
            State::Waiting => {
                if primary_button(ui, en("Apply")).clicked() {
                    commands.push(Command::Assist(AssistClick::Apply(proposal.id.clone())));
                }
                if quiet_button(ui, en("Decline")).clicked() {
                    commands.push(Command::Assist(AssistClick::Decline(proposal.id.clone())));
                }
            }
            State::Applied => {
                if quiet_button(ui, en("Undo")).clicked() {
                    commands.push(Command::Assist(AssistClick::Undo(proposal.id.clone())));
                }
            }
            State::Declined | State::Undone | State::Lapsed => {}
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcp_setup_card_shows_real_failure_and_retry_without_green_ready() {
        crate::theme::own_palette();
        let collect_texts =
            |status: &McpBridgeStatus, click_retry: bool| -> (Vec<String>, Vec<Command>) {
                let ctx = egui::Context::default();
                let mut texts = Vec::new();
                let mut commands = Vec::new();

                let mut retry_center = None;
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(600.0, 400.0),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    draw(ui, &AssistView::default(), status, &mut commands);
                });
                out.textures_delta.clear();
                fn collect_texts(
                    shape: &egui::Shape,
                    texts: &mut Vec<String>,
                    retry_center: &mut Option<egui::Pos2>,
                ) {
                    match shape {
                        egui::Shape::Text(t) => {
                            let s = t.galley.text().to_owned();
                            if s == "Retry" {
                                *retry_center = Some(t.pos + t.galley.size() * 0.5);
                            }
                            texts.push(s);
                        }
                        egui::Shape::Vec(v) => {
                            for child in v {
                                collect_texts(child, texts, retry_center);
                            }
                        }
                        _ => {}
                    }
                }
                for clipped in &out.shapes {
                    collect_texts(&clipped.shape, &mut texts, &mut retry_center);
                }
                if click_retry && let Some(pos) = retry_center {
                    for pressed in [true, false] {
                        let raw = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(600.0, 400.0),
                            )),
                            events: vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ],
                            ..Default::default()
                        };
                        let mut click_out = ctx.run_ui(raw, |ui| {
                            draw(ui, &AssistView::default(), status, &mut commands);
                        });
                        click_out.textures_delta.clear();
                    }
                }
                (texts, commands)
            };

        let (ready_texts, _) = collect_texts(&McpBridgeStatus::Ready, false);
        assert!(ready_texts.iter().any(|t| t == "Waiting for an assistant"));
        assert!(!ready_texts.iter().any(|t| t == "Retry"));

        let failed = McpBridgeStatus::Failed("bind failed: address already in use".into());
        let (fail_texts, fail_cmds) = collect_texts(&failed, true);
        assert!(!fail_texts.iter().any(|t| t == "Waiting for an assistant"));
        assert!(
            fail_texts
                .iter()
                .any(|t| t == "The assistant could not start")
        );
        assert!(
            fail_texts
                .iter()
                .any(|t| t.contains("address already in use"))
        );
        assert!(fail_texts.iter().any(|t| t == "Retry"));
        assert!(matches!(fail_cmds.as_slice(), [Command::RetryMcpBridge]));
    }
}
