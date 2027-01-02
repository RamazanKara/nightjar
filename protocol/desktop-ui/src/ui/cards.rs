//! What cards and lines of games share: how a menu is asked for, a PC's state, rows drawn only on screen, and
//! a game as a line of a list.

use super::design_tokens as t;
use super::*;

/// The gap between cards.
pub(super) const CARD_GAP: f32 = 16.0;

/// WCAG relative luminance of an opaque colour.
#[cfg(test)]
pub(super) fn tile_luminance(color: Color32) -> f32 {
    let linear = |c: u8| {
        let v = f32::from(c) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

/// Where a menu asked for on a card opens, if one was: under its ⋮ when that was clicked, at the
/// pointer for a right-click, beside the card for F2, Shift+F10 or the controller's Y or X.
pub(super) fn menu_request(ui: &Ui, card: &Response, dots: Option<&Response>) -> Option<Anchor> {
    menu_request_going(ui, card, dots, en("Open"))
}

/// [`menu_request`] for a control that does `go` rather than open something: the hints name that.
pub(super) fn menu_request_going(
    ui: &Ui,
    card: &Response,
    dots: Option<&Response>,
    go: &'static str,
) -> Option<Anchor> {
    if let Some(dots) = dots.filter(|d| d.clicked()) {
        return Some(Anchor::Below(dots.rect));
    }
    if card.secondary_clicked() || dots.is_some_and(Response::secondary_clicked) {
        if card.long_touched() || dots.is_some_and(Response::long_touched) {
            super::feedback_hook::report_touch(
                ui.ctx(),
                nightjar_policy::ui_feedback_contract::Event::Confirm,
            );
        }
        let at = ui
            .input(|i| i.pointer.interact_pos())
            .unwrap_or(card.rect.center());
        return Some(Anchor::Point(at));
    }
    let focused = card.has_focus() || dots.is_some_and(Response::has_focus);
    if focused {
        hint_here(ui.ctx(), go);
    }
    let keys = focused
        && ui.input(|i| {
            crate::shortcuts_ui::pressed(i, crate::shortcuts::Action::Options, false)
                && !(i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command)
        });
    keys.then_some(Anchor::Beside(card.rect))
}

/// What has focus has options, and Go does `go`: the button hints speak of it this pass.
pub(super) fn hint_here(ctx: &egui::Context, go: &'static str) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(Id::unique("hint-focus"), (pass, go)));
}

/// Whether the focused control drawn last has options: whether a held OK on a TV's remote has
/// something to open. Asked between two frames, when egui already counts the next pass.
pub fn focus_has_options(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, &'static str)>(Id::unique("hint-focus")))
        .is_some_and(|said| said.0 + 1 >= pass)
}

/// What [`hint_here`] said this pass.
pub(super) fn hint_said(ctx: &egui::Context) -> Option<&'static str> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, &'static str)>(Id::unique("hint-focus")))
        .filter(|said| said.0 == pass)
        .map(|said| said.1)
}

/// What a PC's card says of it: the words, their colour, and the colour of the dot's ring. The words
/// are the PCs page's own ([`super::pcs::pc_line_of`]), so a PC reads the same on Home, with
/// explicit `Waiting to pair` and `Work active` labels where applicable.
pub(super) fn host_status(host: &Host) -> (String, Role, Role) {
    let words = if host.reach == Reach::Online
        && !host.paired()
        && !host.native.pairing_requests.is_empty()
    {
        tr("Waiting to pair").to_owned()
    } else if host.reach == Reach::Online
        && host.paired()
        && host.running_app().is_none()
        && host
            .native
            .work
            .as_ref()
            .is_some_and(|w| w.phase == crate::ui::work::WorkSessionPhase::Active)
    {
        tr("Second desktop active").to_owned()
    } else {
        super::pcs::pc_line_of(host).words().to_owned()
    };
    match (host.reach, host.paired()) {
        (Reach::Offline, _) => (words, OUTLINE, OUTLINE),
        (Reach::Unknown, _) => (words, ON_SURFACE_VARIANT, ON_SURFACE_VARIANT),
        (Reach::Online, false) => (words, ON_SURFACE_VARIANT, ON_SURFACE_VARIANT),
        (Reach::Online, true) => (words, OK, OK),
    }
}

/// Delete takes the star off the focused favourite.
pub(super) fn unstar_pressed(ui: &Ui) -> bool {
    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
}

/// Draws only the rows of a list that are on screen, their neighbours, and the `pinned` ones (the first, or
/// one off screen that has the focus or gets it back). `height` says how high each row is, so the rows that
/// are passed over keep their place and the scroll bar its length.
pub(super) fn draw_culled_rows(
    ui: &mut Ui,
    total: usize,
    height: impl Fn(usize) -> f32,
    pinned: &[usize],
    mut draw: impl FnMut(&mut Ui, usize),
) {
    let gap = ui.spacing().item_spacing.y;
    let clip = ui.clip_rect();
    let mut top = ui.cursor().top();
    // How much was passed over since the last row drawn, with the gaps between.
    let mut passed = 0.0;
    let pass = |ui: &mut Ui, passed: &mut f32| {
        if *passed > 0.0 {
            ui.allocate_space(vec2(1.0, (*passed - gap).max(0.0)));
            *passed = 0.0;
        }
    };
    for row in 0..total {
        let step = height(row) + gap;
        let near = step + LIFT;
        let shown = top + step + near >= clip.top() && top - near <= clip.bottom();
        if shown || pinned.contains(&row) {
            pass(ui, &mut passed);
            ui.push_id(row, |ui| draw(ui, row));
        } else {
            passed += step;
        }
        top += step;
    }
    pass(ui, &mut passed);
}

/// Inserts `row` into a tiny sorted pinned-row list without heap allocation.
pub(super) fn push_pinned_row(pinned: &mut Vec<usize>, row: Option<usize>) {
    let Some(row) = row else { return };
    if let Err(pos) = pinned.binary_search(&row) {
        pinned.insert(pos, row);
    }
}

/// The height of a line of Home's List layout.
pub(super) const LIST_ROW_H: f32 = 88.0;
pub(super) fn list_height() -> f32 {
    crate::theme::plugin::active().map_or(LIST_ROW_H, |p| p.row_height.max(54.))
}

/// A game as a line of Home's List layout: a small cover, the title, and under it `line` (its store and
/// when it was last played) or how it stands on its PC. Lines that follow each other share one surface.
/// `key` as for [`super::covers::poster`].
pub(super) fn list_row(
    ui: &mut Ui,
    key: &str,
    cover_id: Id,
    name: &str,
    line: &str,
    art: Option<&Art>,
    badge: Badge,
) -> Response {
    const PAD: f32 = 12.0;
    const DOT: f32 = 8.0;
    let cover = {
        let height = list_height() - 2.0 * PAD;
        vec2((height * t::COVER_ASPECT).round(), height)
    };
    let left = PAD + cover.x + crate::theme::plugin_metrics::gap(space::L);
    let rect = surface_row(ui, list_height(), left);
    let id = ui.scope_id().with(("list-slot", key));
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let said = if line.is_empty() {
        badge.said(name)
    } else {
        format!("{}, {line}", badge.said(name))
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, said.clone()));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let ctx = ui.ctx().clone();
    let feel = glass::feel(&ctx, &response, 1.0, 1.0);
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let inner = rect.shrink(4.0);
    let mut out = Vec::new();
    paint_lift(&mut out, &ctx, inner, r, feel.lift);
    ui.painter().extend(out);
    let image = Rect::from_min_size(rect.min + Vec2::splat(PAD), cover);
    paint_cover(ui, image, cover_id, name, art, false);
    if badge == Badge::NotInstalled {
        let mut veil = Vec::new();
        let r = crate::theme::plugin_metrics::cover(t::RADIUS_COVER).min(image.width() / 5.0);
        glass::solid(&mut veil, &ctx, image, r, NIGHT.gamma_multiply(0.55));
        ui.painter().extend(veil);
    }
    let end = rect.right() - PAD;
    let left = rect.left() + left;
    let set = |words: String, font: egui::FontId, ink: Color32, room: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(words, font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(24.0));
        ui.painter().layout_job(job)
    };
    let upper = set(
        name.to_owned(),
        semibold(text::BODY),
        *ON_SURFACE,
        end - left,
    );
    let dot = badge.dot();
    let below = match badge.words() {
        Some(word) if line.is_empty() => word.into_owned(),
        Some(word) => format!("{word} \u{b7} {line}"),
        None => line.to_owned(),
    };
    let indent = if dot.is_some() { DOT + 6.0 } else { 0.0 };
    let quiet = *ON_SURFACE_VARIANT;
    let lower = set(below, regular(text::LABEL), quiet, end - left - indent);
    let lines = if lower.text().is_empty() && crate::theme::plugin::active().is_some() {
        t::TYPE_BODY_LINE
    } else {
        t::TYPE_BODY_LINE + t::TYPE_SUB_LINE
    };
    let top = rect.center().y - lines / 2.0;
    let line = top + t::TYPE_BODY_LINE;
    if let Some(dot) = dot {
        let center = pos2(left + DOT / 2.0, line + t::TYPE_SUB_LINE / 2.0);
        ui.painter().circle_filled(center, DOT / 2.0, dot);
    }
    let y = |at: f32, height: f32, line: f32| at + (line - height) / 2.0;
    let at = pos2(left, y(top, upper.size().y, t::TYPE_BODY_LINE));
    ui.painter().galley(at, upper, *ON_SURFACE);
    let at = pos2(left + indent, y(line, lower.size().y, t::TYPE_SUB_LINE));
    ui.painter().galley(at, lower, quiet);
    if let Some(bounds) = focus_bounds(&ctx, inner, &response) {
        let mut ring = Vec::new();
        glass::focus(&mut ring, &ctx, bounds, r, false);
        glass::defer_focused(ui, ring);
    }
    response
}

#[cfg(test)]
mod host_status_tests {
    use super::*;

    #[test]
    fn a_pcs_status_names_pairing_and_work() {
        let mut host = crate::hosts::Host::new(
            1,
            crate::config::HostRecord {
                name: "Desk".into(),
                unique_id: "desk-1".into(),
                address: "192.0.2.10".into(),
                http_port: 47989,
                ..Default::default()
            },
        );
        host.reach = Reach::Online;
        assert_eq!(host_status(&host).0, tr("Not paired"));

        host.native
            .pairing_requests
            .push(nightjar_policy::http::PairingRequest {
                id: "req-1".into(),
                name: "Deck".into(),
                address: "192.0.2.20".into(),
                age_seconds: 1,
                invite: None,
            });
        assert_eq!(host_status(&host).0, tr("Waiting to pair"));

        host.native.pairing_requests.clear();
        host.record.server_certificate = Some("cert".into());
        let native: nightjar_policy::http::NativeCapabilities = serde_json::from_str(
            r#"{"api_version":1,"host":{"name":"Desk","version":"8","unique_id":"desk-1"},"features":["workstation.control.v1"],"permissions":{"list":true,"view":true,"launch":true,"host_control":true}}"#,
        )
        .unwrap();
        let xml =
            include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
        let mut info = nightjar_policy::http::ServerInfo::parse(xml, 47989).unwrap();
        info.capabilities = nightjar_policy::http::HostCapabilities::from_server_info_xml(xml)
            .unwrap()
            .with_native(&native);
        host.info = Some(info);
        host.native.work_offered = true;
        host.native.capabilities = Some(native);
        let mut work = crate::ui::work::WorkHostState::default();
        work.phase = crate::ui::work::WorkSessionPhase::Active;
        host.native.work = Some(work);
        assert_eq!(host_status(&host).0, tr("Second desktop active"));
    }
}
