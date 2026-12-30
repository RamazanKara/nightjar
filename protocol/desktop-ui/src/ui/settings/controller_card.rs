//! The card over the Controller section: the controller with a button for each of its parts, then
//! something to try for the part chosen, then that part's settings, all on one surface. The settings
//! are the section's own rows (`controller_section`); choosing a part only brings them up here.

use super::controller_section::studio_labels;
use super::*;
use crate::gamepad_types::{CTYPE_NINTENDO, CTYPE_PS, PadSettings};
use crate::ui::controller_studio::{
    self as studio, Card, Change, Chosen, ControllerTest, Hand, Part, StudioLayout,
};
use nightjar_policy::shortcuts::Shortcut;

type Links = Vec<(&'static str, Response)>;

/// What a part is set to, on its button.
fn value(part: Part, s: &Settings, hand: &Hand<'_>, style: crate::glyphs::Style) -> String {
    let zones = hand.map.dead_zones(PadSettings::from(s).dead_zones);
    match part {
        Part::Triggers => percent(f64::from(zones.trigger)),
        Part::Sticks => percent(f64::from(zones.stick)),
        Part::Paddles => studio::paddle_names(hand.map, games_controller(s, hand)),
        Part::Touchpad if s.gamepad_touchpad_as_mouse => tr("Mouse").to_owned(),
        Part::Touchpad => tr("Game").to_owned(),
        Part::Shortcuts => {
            use nightjar_policy::radial_wheel::HoldButton;
            let (what, button) = if s.gamepad_radial_wheel {
                let button = match s.gamepad_radial_wheel_button {
                    HoldButton::Start => style.start(),
                    HoldButton::Guide => style.guide(),
                };
                (tr("Radial wheel"), button.to_owned())
            } else if s.guide_hold_ms > 0 {
                (tr("Control Center"), style.guide().to_owned())
            } else {
                let combo = menu_combo_name(s.gamepad_menu_combo, style);
                (tr("Control Center"), combo)
            };
            if hand.brief {
                what.to_owned()
            } else {
                format!("{what} · {button}")
            }
        }
        Part::Buttons if s.swap_face_buttons => tr("Nintendo").to_owned(),
        Part::Buttons => emulated_controller_name(&s.emulated_controller).to_owned(),
        Part::Motion if !s.controller_motion => tr("Off").to_owned(),
        Part::Motion => gyro_button_name(s.gyro_button).to_owned(),
        Part::Vibration => tr(crate::config::rumble_feel_label(s.rumble_feel)).to_owned(),
    }
}

/// The controller a game believes it has, whose names its prompts use.
fn games_controller(s: &Settings, hand: &Hand<'_>) -> StudioLayout {
    match s.emulated_controller.as_str() {
        "playstation" | "vhf_ds5" | "vhf_ds4" | "usbip_ds5" | "vigem_ds4" => {
            StudioLayout::PlayStation
        }
        "nintendo" | "vhf_switch" | "usbip_switch2" => StudioLayout::Nintendo,
        "" | "auto" => match hand.arrives_as() {
            CTYPE_PS => StudioLayout::PlayStation,
            CTYPE_NINTENDO => StudioLayout::Nintendo,
            _ => StudioLayout::Xbox,
        },
        _ => StudioLayout::Xbox,
    }
}

/// Changes `keys` from outside their rows as an edit of the rows would: a PC's, game's or profile's
/// page stores the choice as its own.
pub(super) fn store(
    s: &mut Settings,
    rows: &mut Rows<'_>,
    keys: &[&'static str],
    change: impl FnOnce(&mut Settings),
) {
    let before = s.keys_digest(keys);
    change(s);
    if s.keys_digest(keys) != before
        && let Some((_, overrides)) = &mut rows.layer
    {
        overrides.capture(s, keys);
    }
}

/// The controller and what to try for the chosen part. The rows of that part follow on the same
/// surface.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    ui: &mut Ui,
    s: &mut Settings,
    rows: &mut Rows<'_>,
    pads: &crate::pads_view::PadsView,
    pad_rumble_support: &std::collections::BTreeMap<String, bool>,
    layers: &crate::controller_layers::MappingLayers,
    style: crate::glyphs::Style,
    chosen: &mut Chosen,
    test: &mut ControllerTest,
    links: &mut Links,
    commands: &mut Vec<Command>,
) {
    let tv = rows.tv;
    let labels = studio_labels();
    // What a hold opens here: another device can have saved the wheel for one that has none.
    let here = (s.gamepad_radial_wheel && !has_wheel(rows)).then(|| Settings {
        gamepad_radial_wheel: false,
        ..s.clone()
    });
    let settings = here.as_ref().unwrap_or(&*s);
    let card = Card {
        s: settings,
        style,
        pads,
        layers,
        rumble: pad_rumble_support,
        labels: &labels,
        tv,
        device_motion: rows.ios,
        value: &|part, hand| value(part, settings, hand, style),
    };
    let shown = card.show(ui, chosen, test);
    for (part, response) in &shown.parts {
        if *part == chosen.part && std::mem::take(&mut rows.focus_first) {
            response.request_focus();
        }
        links.push((part.key(), response.clone()));
    }
    let parts = links.len();
    let mut change = None;
    group_row(ui, |ui| {
        if !s.controllers {
            // The picture stays to look at; nothing on it reaches a game.
            ui.label(
                RichText::new(trf("Not used without {}", &[&tr("Controllers")]))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        match chosen.part {
            Part::Sticks => change = studio::sticks(ui, &shown, chosen, s, &labels, tv, links),
            Part::Triggers => change = studio::triggers(ui, &shown, s, &labels),
            Part::Buttons => studio::buttons(ui, &shown, s, games_controller(s, &shown.hand())),
            Part::Paddles => studio::paddles(ui, &shown, games_controller(s, &shown.hand())),
            Part::Vibration => {
                if let Some(pad_key) = studio::vibration(ui, &shown, s, &labels, tv, links) {
                    commands.push(Command::TestControllerRumble { pad_key });
                }
            }
            Part::Motion => {
                studio::motion(ui, &shown, s, gyro_button_name(s.gyro_button), tv, links);
            }
            Part::Touchpad => studio::touchpad(ui, &shown, s, links),
            Part::Shortcuts => studio::holds(ui, &shown, here.as_ref().unwrap_or(&*s), tv, links),
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    });
    lead_on(ui, &shown.parts, chosen.part, &links[parts..], rows);
    match change {
        Some(Change::Stick(to)) => store(s, rows, &["deadzone"], |s| s.deadzone = to),
        Some(Change::StickOuter(to)) => store(s, rows, &["stick_outer_deadzone"], |s| {
            s.stick_outer_deadzone = to;
        }),
        Some(Change::Trigger(to)) => {
            store(s, rows, &["trigger_deadzone"], |s| s.trigger_deadzone = to);
        }
        None => {}
    }
}

/// The way down from the picture leads through what there is to try to the part's first row, and up from
/// it back to the part: egui's nearest widget is often a control far down the page.
fn lead_on(
    ui: &Ui,
    parts: &[(Part, Response)],
    chosen: Part,
    preview: &[(&'static str, Response)],
    rows: &mut Rows<'_>,
) {
    let pressed = |key| ui.input(|i| i.modifiers.is_none() && i.key_pressed(key));
    let (key, down) = if pressed(Key::ArrowDown) {
        (Key::ArrowDown, true)
    } else if pressed(Key::ArrowUp) {
        (Key::ArrowUp, false)
    } else {
        return;
    };
    let from_part = parts
        .iter()
        .find(|(_, r)| r.has_focus())
        .map(|(_, r)| r.rect);
    let from = match preview.iter().find(|(_, r)| r.has_focus()) {
        Some((_, response)) => response.rect,
        None => match from_part {
            Some(rect) if down => rect,
            _ => return,
        },
    };
    // The nearest line that way, and on it the nearest control.
    let away = |to: Rect| {
        if down {
            to.top() - from.bottom()
        } else {
            from.top() - to.bottom()
        }
    };
    let next = preview
        .iter()
        .map(|(_, response)| response)
        // What is off for now takes no focus: the way goes past it.
        .filter(|response| crate::ui::navigation::takes_focus(response))
        .filter(|response| away(response.rect) > -1.0)
        .min_by(|a, b| {
            let far =
                |r: &Response| away(r.rect) * 100.0 + (r.rect.center().x - from.center().x).abs();
            far(a).total_cmp(&far(b))
        });
    ui.ctx()
        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    // egui's own move is cancelled.
    ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    match next {
        Some(next) => next.request_focus(),
        None if down => rows.focus_first = true,
        None => {
            if let Some((_, part)) = parts.iter().find(|(part, _)| *part == chosen) {
                part.request_focus();
            }
        }
    }
    ui.ctx().request_repaint();
}

/// Whether this device has the wheel: the webOS app draws none, so its rows are left out too.
fn has_wheel(rows: &Rows<'_>) -> bool {
    !(rows.tv && tv::hides_for(rows.apple_tv, "gamepad_radial_wheel"))
}

/// The wheel itself under the rows that turn it on, on the main settings: every PC and game shares it.
pub(super) fn wheel(
    ui: &mut Ui,
    s: &mut Settings,
    saved: &[Shortcut],
    chosen: &mut Chosen,
    rows: &Rows<'_>,
    links: &mut Links,
) {
    let on = s.controllers && s.gamepad_radial_wheel && has_wheel(rows);
    if chosen.part == Part::Shortcuts && on {
        group_row(ui, |ui| {
            wheel_places::draw(ui, s, saved, chosen, rows.tv, links)
        });
    }
}
