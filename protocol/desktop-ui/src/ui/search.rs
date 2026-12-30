//! The search over all games. It has one field: the bar's own where that has the room for one, else the page's
//! head has it in the place of its title. A long list of games to choose from has the same field over it.

use super::design_tokens as t;
use super::*;

/// The field's id, wherever it stands.
pub(super) const FIELD: &str = "library-search";

/// Between a field's edge and what is in it, and its icon.
const PAD: f32 = 14.0;
const ICON: f32 = 19.0;
const ICON_GAP: f32 = 10.0;

/// What a key pressed in the field asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    /// Down, or Enter after some words: on to what they found.
    Results,
    /// Enter without words.
    Close,
}

/// The ground of a search field with its icon, `lift` as a control's under the pointer. Returns the room of
/// its words.
pub(super) fn ground(ui: &Ui, rect: Rect, lift: f32) -> Rect {
    let ctx = ui.ctx();
    let r = crate::theme::plugin_metrics::control(t::RADIUS_CONTROL);
    let mut out = Vec::new();
    glass::control(&mut out, ctx, rect, r);
    paint_lift(&mut out, ctx, rect, r, lift);
    let icon = Rect::from_min_size(
        pos2(rect.left() + PAD, rect.center().y - ICON / 2.0),
        Vec2::splat(ICON),
    );
    out.extend(icons::shapes(Icon::Search, icon, *ON_SURFACE_VARIANT));
    ui.painter().extend(out);
    Rect::from_min_max(
        pos2(icon.right() + ICON_GAP, rect.top()),
        pos2(rect.right() - PAD, rect.bottom()),
    )
}

/// The field to type in, at `rect`. One that is not `enabled` keeps its words and takes none.
pub(super) fn field(
    ui: &mut Ui,
    id: Id,
    rect: Rect,
    words: &mut String,
    wants_focus: &mut bool,
    hint: &str,
    enabled: bool,
) -> (Response, Option<Asked>) {
    let ctx = ui.ctx().clone();
    let mut room = ground(ui, rect, 0.0);
    if enabled && !words.is_empty() {
        let target = rect.with_min_x(rect.right() - rect.height());
        let clear = ui
            .interact(target, id.with("clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        clear.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Clear search"))
        });
        let lit = clear.has_focus() || safe_area::shows_hover(&ctx, clear.hovered());
        let ink = if lit {
            *ON_SURFACE
        } else {
            *ON_SURFACE_VARIANT
        };
        let cross = Rect::from_center_size(target.center(), Vec2::splat(18.0));
        icons::paint(ui.painter(), Icon::Close, cross, ink);
        focus_ring(
            ui,
            target.shrink(6.0),
            &clear,
            crate::theme::plugin_metrics::inset_u8(radius::SMALL),
        );
        if clear.clicked() {
            words.clear();
            *wants_focus = true;
        }
        room.max.x = target.left();
    }

    // Down leaves the field for what it found before the field takes the key for its caret.
    let typing = ctx.memory(|m| m.has_focus(id));
    let down = enabled
        && typing
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown));
    if down {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
    let font = regular(text::CONTROL);
    let edit = egui::TextEdit::singleline(words)
        .id(id)
        .interactive(enabled)
        .frame(egui::Frame::NONE)
        .hint_text(widgets::hint(hint, font.clone()))
        .font(font)
        .text_color(*ON_SURFACE)
        .margin(egui::Margin::ZERO)
        .align(egui::Align2::LEFT_CENTER)
        .min_size(room.size())
        .desired_width(room.width());
    let response = ui.put(room, edit);
    ctx.accesskit_node_builder(response.id, |node| node.set_label(hint));
    if enabled && std::mem::take(wants_focus) {
        response.request_focus();
    }
    focus_ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    // Enter takes the focus from a field of one line.
    let entered = enabled && response.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter));
    let asked = match (down, entered) {
        (true, _) => Some(Asked::Results),
        (_, true) if words.is_empty() => Some(Asked::Close),
        (_, true) => Some(Asked::Results),
        _ => None,
    };
    (response, asked)
}

impl Launcher {
    /// Whether the page's head has the search's field: the page is searched, and the bar has none to type in.
    pub(super) fn search_in_head(&self) -> bool {
        self.searching() && !self.search_in_bar
    }

    /// Whether All games is being searched.
    pub(super) fn searching(&self) -> bool {
        self.screen == Screen::AllGames && self.search_open
    }

    /// The field to type a search in, in the bar or in the page's head.
    pub(super) fn search_input(&mut self, ui: &mut Ui, rect: Rect) {
        let in_bar = self.search_in_bar;
        // The bar's says what it said before it was pressed.
        let hint = if in_bar {
            tr("Search")
        } else {
            tr("Search your library…")
        };
        let enabled = ui.is_enabled();
        let (words, wants_focus) = (&mut self.library_query, &mut self.search_focus);
        let id = Id::unique(FIELD);
        let (response, asked) = field(ui, id, rect, words, wants_focus, hint, enabled);
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(tr("Search your library…"));
        });
        if in_bar {
            self.focus_chrome(&response, "top-search");
        } else {
            self.focus_item(&response, "library-search", false);
        }
        match asked {
            Some(Asked::Results) => self.focus_screen = true,
            Some(Asked::Close) => self.close_search(),
            None => {}
        }
    }
}
