//! The chrome over every page: the brand, the destinations in a capsule with a springing pill, the
//! search field and the PC capsule. Also the shared hero controls: solid Play, tinted capsules and
//! the chips above a title. One hover and focus language throughout.

use super::design_tokens as t;
use super::*;
use super::{glass, spring};
use egui::Shape;

/// The capsules' top edge and height.
pub(super) const BAR_TOP: f32 = 20.0;
pub(super) const BAR_H: f32 = t::SIZE_TOP_CAPSULE_HEIGHT;
/// Where a page's content starts: Home's hero, or a page's own first line.
pub(super) const PAGE_TOP: f32 = 88.0;
/// The brand's width with its wordmark, near enough.
const BRAND_WORDED_W: f32 = 118.0;
/// The round Back, at rest at the head of a page and held in the brand's place once scrolled there.
pub(crate) const BACK_SIZE: f32 = 44.0;
const BACK_HELD_AT: f32 = BAR_TOP + (BAR_H - BACK_SIZE) / 2.0;
/// How far a page has scrolled when the brand starts to give way to Back, and when it is gone.
const BRAND_FADES_FROM: f32 = 16.0;
const BRAND_GONE_AT: f32 = 36.0;
/// A page's title beside Back.
pub(crate) const PAGE_TITLE: f32 = 30.0;
const CAPSULE_GAP: f32 = 14.0;
const SEARCH_W: f32 = 220.0;
/// Below this window width the search field folds to its icon, below the second the wordmark goes.
const SEARCH_FOLDS_BELOW: f32 = 1120.0;
const WORDMARK_GOES_BELOW: f32 = 900.0;
const PC_NAME_MAX: f32 = 170.0;
const TAB_FONT: f32 = 15.0;

const NAV_PAD: f32 = 4.0;
const NAV_ICON: f32 = 22.0;
const NAV_ICON_GAP: f32 = 8.0;
const TAB_PAD: f32 = 18.0;
const TAB_PAD_LEAST: f32 = 10.0;

/// How the tabs fit the room a window leaves them, given each one's word: their padding, and whether
/// the words stay. The padding gives way first, then the words go, as the search field folds to its
/// icon; the capsule never runs under what is to its right.
pub(super) fn nav_fit(words: &[f32], room: f32) -> (f32, bool) {
    let tabs = words.len().max(1) as f32;
    let at_full = NAV_PAD * 2.0
        + words
            .iter()
            .map(|word| TAB_PAD * 2.0 + NAV_ICON + NAV_ICON_GAP + word)
            .sum::<f32>();
    let pad = TAB_PAD - (at_full - room).max(0.0) / (2.0 * tabs);
    if pad >= TAB_PAD_LEAST {
        (pad, true)
    } else {
        (TAB_PAD_LEAST, false)
    }
}

/// The page's left and right margin at a window width: as in the prototype at 1280, capped on very
/// wide windows.
pub(super) fn page_margin(width: f32) -> f32 {
    ((width - CONTENT_MAX) / 2.0).max((width * 0.0375).clamp(24.0, 48.0))
}

/// Where the brand sits in a window with `safe` insets: aligned to the top bar's `left_edge`.
fn brand_rect_with_safe(screen: Rect, safe: safe_area::SafeAreaInsets) -> Rect {
    let margin = page_margin(screen.width());
    let left = screen.left() + margin.max(safe.left + 12.0);
    let width = if screen.width() >= WORDMARK_GOES_BELOW {
        BRAND_WORDED_W
    } else {
        30.0
    };
    Rect::from_min_size(
        pos2(left, screen.top() + BAR_TOP + safe.top + BAR_H / 2.0 - 15.0),
        vec2(width, 30.0),
    )
}

/// Where the brand sits in a window: the mark, and the wordmark when there is room for it. It has no
/// glass of its own, so the veil over the page keeps its words readable.
pub(super) fn brand_rect(screen: Rect) -> Rect {
    brand_rect_with_safe(screen, safe_area::SafeAreaInsets::ZERO)
}

/// Where Back shows with its page's slot starting at `slot_top`, respecting `safe.top`.
fn back_top_with_safe(screen: Rect, safe: safe_area::SafeAreaInsets, slot_top: f32) -> f32 {
    slot_top.max(screen.top() + safe.top + BACK_HELD_AT)
}

/// Where Back shows with its page's slot starting at `slot_top`: with the page, then held in the bar.
#[cfg(test)]
pub(super) fn back_top(screen: Rect, slot_top: f32) -> f32 {
    back_top_with_safe(screen, safe_area::SafeAreaInsets::ZERO, slot_top)
}

/// The brand's strength with Back's slot at `slot_top`, respecting `safe.top`.
fn brand_alpha_with_safe(
    screen: Rect,
    safe: safe_area::SafeAreaInsets,
    slot_top: Option<f32>,
) -> f32 {
    slot_top.map_or(1.0, |top| {
        let scrolled = screen.top() + safe.top + PAGE_TOP - top;
        1.0 - ((scrolled - BRAND_FADES_FROM) / (BRAND_GONE_AT - BRAND_FADES_FROM)).clamp(0.0, 1.0)
    })
}

/// The brand's strength with Back's slot at `slot_top`, None on a page without Back. The mark never
/// shows through Back.
#[cfg(test)]
pub(super) fn brand_alpha(screen: Rect, slot_top: Option<f32>) -> f32 {
    brand_alpha_with_safe(screen, safe_area::SafeAreaInsets::ZERO, slot_top)
}

/// All the places Back can show, for the live chain: from its rest down the page to the bar,
/// respecting `safe.top` and `safe.left`.
fn back_column_with_safe(screen: Rect, safe: safe_area::SafeAreaInsets) -> Rect {
    let margin = page_margin(screen.width());
    let left = screen.left() + margin.max(safe.left + 12.0);
    Rect::from_min_size(
        pos2(left, screen.top() + safe.top + BACK_HELD_AT),
        vec2(BACK_SIZE, PAGE_TOP - BACK_HELD_AT + BACK_SIZE),
    )
}

fn extend(ui: &Ui, shapes: Vec<Shape>) {
    ui.painter().extend(shapes);
}

fn measure(ui: &Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

fn paint_text(
    ui: &Ui,
    left: f32,
    center_y: f32,
    text: &str,
    font: egui::FontId,
    color: Color32,
) -> f32 {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let width = galley.size().x;
    ui.painter()
        .galley(pos2(left, center_y - galley.size().y / 2.0), galley, color);
    width
}

/// The width of the Add PC capsule.
fn add_pc_width(ui: &Ui) -> f32 {
    16.0 + 19.0 + 8.0 + measure(ui, tr("Add PC"), semibold(TAB_FONT)) + 20.0
}

/// Secondary ink: white in high contrast, as every text there.
fn secondary() -> Color32 {
    *ON_SURFACE_VARIANT
}

fn on_selected() -> Color32 {
    *ON_SURFACE
}

/// A tab, capsule or button under the pointer or held: the one lift every control takes.
fn hover_lift(ui: &Ui, rect: Rect, r: f32, feel: glass::Feel) {
    let mut out = Vec::new();
    lift_shapes(&mut out, ui.ctx(), rect, r, feel.hovered, feel.pressed);
    extend(ui, out);
}

/// The layer of the chrome over every page.
fn top_bar_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Middle, Id::unique("top-bar"))
}

impl Launcher {
    /// The chrome, in an area above the page so content scrolls beneath it and pointer and focus
    /// reach it first. Its first shape is the boundary the live chain blurs up to.
    pub(super) fn top_bar(
        &mut self,
        ctx: &egui::Context,
        view: &View<'_>,
        blocked: bool,
        commands: &mut Vec<Command>,
    ) -> egui::layers::ShapeIdx {
        let screen = ctx.content_rect();
        let safe = safe_area::safe_area(ctx);
        let use_bottom_tabs = safe_area::uses_bottom_tab_bar(ctx, screen);
        let margin = page_margin(screen.width());
        let left_edge = screen.left() + margin.max(safe.left + 12.0);
        let right_edge = screen.right() - margin.max(safe.right + 12.0);
        let bar = Rect::from_min_max(
            pos2(left_edge, screen.top() + BAR_TOP + safe.top),
            pos2(right_edge.max(left_edge + 120.0), screen.top() + BAR_TOP + safe.top + BAR_H),
        );
        egui::Area::new(Id::unique("top-bar"))
            .order(egui::Order::Middle)
            .fixed_pos(bar.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_min_size(bar.size());
                let mut regions = vec![bar];
                if self.has_back() {
                    regions.push(back_column_with_safe(screen, safe));
                }
                // A panel sits anywhere on the page, so all of it is blurred under one.
                if self.panel_is_up(view) {
                    regions = vec![screen];
                }
                glass::boundary(ui.painter(), regions);
                // Under the bar, over the page: where a dialog lays the blurred page.
                glass::keep_page_slot(ui.painter());
                let sense = if blocked {
                    Sense::hover()
                } else {
                    Sense::click()
                };
                let mut x = bar.left();
                // The brand's place: what it shows waits for the page, which tells how far it scrolled.
                let brand = ui.painter().add(Shape::Noop);
                x += 30.0 + 10.0;
                if screen.width() >= WORDMARK_GOES_BELOW {
                    x += measure(ui, "Nightjar", bold(19.0)) + 6.0;
                }
                x += CAPSULE_GAP;
                if !blocked
                    && !ctx.text_edit_focused()
                    && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::K))
                {
                    self.open_search();
                }
                // On PCs the right end is where a PC is added: there is no PC to speak of or game to find.
                if self.screen == Screen::Hosts && first_run::first_run_of(view.hosts).is_some() {
                    // The first run: Add PC is the page's own.
                    if !use_bottom_tabs {
                        self.nav_capsule(ui, x, bar.right(), bar, sense, commands);
                    }
                    return brand;
                }
                if self.screen == Screen::Hosts {
                    let add_w = add_pc_width(ui);
                    if !use_bottom_tabs {
                        self.nav_capsule(ui, x, bar.right() - add_w - CAPSULE_GAP, bar, sense, commands);
                    }
                    let add = Rect::from_min_max(
                        pos2(bar.right() - add_w, bar.top()),
                        bar.right_bottom(),
                    );
                    self.add_pc_capsule(ui, add, sense);
                    return brand;
                }
                // The right end: the PC capsule, then the search pill left of it (hidden while
                // the full-screen Search stage is open so there is never a duplicate search box).
                let hide_top_search = self.search_open && self.screen == Screen::AllGames;
                let pc_w = self.pc_capsule_width(ui, view);
                let nav_ends_by = if hide_top_search {
                    bar.right() - pc_w - CAPSULE_GAP
                } else {
                    bar.right() - pc_w - BAR_H - 2.0 * CAPSULE_GAP
                };
                if !use_bottom_tabs {
                    x = self.nav_capsule(ui, x, nav_ends_by, bar, sense, commands);
                }
                let pc =
                    Rect::from_min_max(pos2(bar.right() - pc_w, bar.top()), bar.right_bottom());
                if !hide_top_search {
                    let folds = screen.width() < SEARCH_FOLDS_BELOW;
                    let room = (pc.left() - CAPSULE_GAP - x - CAPSULE_GAP).max(BAR_H);
                    let search_w = if folds { BAR_H } else { SEARCH_W.min(room) };
                    let search = Rect::from_min_size(
                        pos2(pc.left() - CAPSULE_GAP - search_w, bar.top()),
                        vec2(search_w, BAR_H),
                    );
                    self.search_capsule(ui, search, folds, sense);
                }
                self.pc_capsule(ui, pc, view, sense);
                brand
            })
            .inner
    }

    /// The brand in the place [`Self::top_bar`] kept for it, giving way to Back as a page scrolls.
    pub(super) fn paint_brand(
        &self,
        ctx: &egui::Context,
        place: egui::layers::ShapeIdx,
        logo: egui::TextureId,
    ) {
        let screen = ctx.content_rect();
        let safe = safe_area::safe_area(ctx);
        let alpha = brand_alpha_with_safe(screen, safe, self.back_slot);
        if alpha <= 0.0 {
            return;
        }
        let area = brand_rect_with_safe(screen, safe);
        let mark = Rect::from_min_size(area.min, Vec2::splat(30.0));
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        let tint = Color32::WHITE.gamma_multiply(alpha);
        let mut shapes = vec![Shape::image(logo, mark, uv, tint)];
        if screen.width() >= WORDMARK_GOES_BELOW {
            let ink = PAPER.gamma_multiply(alpha);
            let word =
                ctx.fonts_mut(|f| f.layout_no_wrap("Nightjar".to_owned(), bold(19.0), ink));
            let at = pos2(mark.right() + 10.0, mark.center().y - word.size().y / 2.0);
            shapes.push(Shape::galley(at, word, ink));
        }
        ctx.layer_painter(top_bar_layer())
            .set(place, Shape::Vec(shapes));
    }

    /// Back, in the chrome's layer so it passes over the page and takes the pointer first, drawn from
    /// the page's own header so its slot's place is this frame's and Tab meets it first. `slot` is the
    /// room the header keeps for it.
    pub(super) fn sticky_back(&mut self, page: &Ui, slot: Rect, said: &str) -> Response {
        let ctx = page.ctx().clone();
        let safe = safe_area::safe_area(&ctx);
        self.back_slot = Some(slot.top());
        let pad_pill = matches!(self.screen, Screen::Game { .. })
            && matches!(self.input_source, crate::input_source::InputSource::Pad(_));
        let pill_w = if pad_pill { BACK_SIZE + 30.0 } else { BACK_SIZE };
        let rect = Rect::from_min_size(
            pos2(slot.left(), back_top_with_safe(ctx.content_rect(), safe, slot.top())),
            vec2(pill_w, BACK_SIZE),
        );
        let mut ui = Ui::new(
            ctx.clone(),
            Id::unique("sticky-back"),
            UiBuilder::new().layer_id(top_bar_layer()).max_rect(rect),
        );
        // A new Ui clips to its rect, which would square off the shadow and the focus halo.
        ui.set_clip_rect(ctx.content_rect());
        let enabled = page.is_enabled();
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(rect, Id::unique("back"), sense);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, said));
        let r = BACK_SIZE / 2.0;
        let feel = glass::feel(&ctx, &response, 1.0, 1.0);
        let mut out = Vec::new();
        glass::surface(&mut out, &ctx, rect, r, glass::Material::Chrome);
        extend(&ui, out);
        hover_lift(&ui, rect, r, feel);
        if pad_pill {
            let icon_c = pos2(rect.left() + 20.0, rect.center().y);
            icons::paint(
                ui.painter(),
                Icon::Back,
                Rect::from_center_size(icon_c, Vec2::splat(19.0)),
                *ON_SURFACE,
            );
            let badge_r = Rect::from_center_size(pos2(rect.right() - 21.0, rect.center().y), vec2(26.0, 24.0));
            ui.scope_builder(UiBuilder::new().max_rect(badge_r), |ui| {
                ui.centered_and_justified(|ui| {
                    crate::glyphs::show(ui, &self.input_source.back(self.settings.swap_face_buttons));
                });
            });
        } else {
            icons::paint(
                ui.painter(),
                Icon::Back,
                Rect::from_center_size(rect.center(), Vec2::splat(21.0)),
                *ON_SURFACE,
            );
        }
        focus_ring(&ui, rect, &response, r as u8);
        response.on_hover_text(said)
    }

    fn nav_capsule(
        &mut self,
        ui: &mut Ui,
        left: f32,
        ends_by: f32,
        bar: Rect,
        sense: Sense,
        commands: &mut Vec<Command>,
    ) -> f32 {
        const PAD: f32 = NAV_PAD;
        const ICON: f32 = NAV_ICON;
        const ICON_GAP: f32 = NAV_ICON_GAP;
        let marked = self.screen.destination();
        let offered = self.offered_destinations();
        let shown: Vec<(&str, Screen)> = DESTINATIONS
            .iter()
            .filter(|(_, s)| offered.contains(s))
            .map(|(n, s)| (*n, *s))
            .collect();
        let font = semibold(TAB_FONT);
        let words: Vec<f32> = shown
            .iter()
            .map(|(name, _)| measure(ui, tr(name), font.clone()))
            .collect();
        let (tab_pad, worded) = nav_fit(&words, ends_by - left);
        let widths: Vec<f32> = words
            .iter()
            .map(|word| {
                tab_pad * 2.0 + ICON + if worded { ICON_GAP + word } else { 0.0 }
            })
            .collect();
        let capsule = Rect::from_min_size(
            pos2(left, bar.top()),
            vec2(widths.iter().sum::<f32>() + PAD * 2.0, BAR_H),
        );
        let ctx = ui.ctx().clone();
        let mut out = Vec::new();
        glass::surface(
            &mut out,
            &ctx,
            capsule,
            BAR_H / 2.0,
            glass::Material::Chrome,
        );
        extend(ui, out);
        let r = (BAR_H - 2.0 * PAD) / 2.0;
        let mut x = capsule.left() + PAD;
        let mut tabs = Vec::with_capacity(shown.len());
        for ((name, screen), width) in shown.iter().zip(&widths) {
            tabs.push((
                *name,
                *screen,
                Rect::from_min_size(
                    pos2(x, capsule.top() + PAD),
                    vec2(*width, BAR_H - 2.0 * PAD),
                ),
            ));
            x += width;
        }
        // The pill springs from tab to tab, under their labels.
        if let Some((_, _, tab)) = tabs.iter().find(|(_, s, _)| *s == marked) {
            let id = Id::unique("nav-pill");
            let at = spring::animate(&ctx, id.with("x"), tab.left(), spring::TAB_PILL);
            let width = spring::animate(&ctx, id.with("w"), tab.width(), spring::TAB_PILL);
            let pill = Rect::from_min_size(
                pos2(at, tab.top()),
                vec2(width.max(tab.height()), tab.height()),
            );
            let mut out = Vec::new();
            if high_contrast() {
                glass::solid(&mut out, &ctx, pill, r, crate::theme::obsidian_ruby::HC_RUBY_SOFT);
                glass::rim(&mut out, &ctx, pill, r, 1.5, &|_| crate::theme::obsidian_ruby::HC_RIM);
            } else {
                glass::solid(&mut out, &ctx, pill, r, shade::TINT_SELECTED_FILL.get());
                let sheen = glass::gradient(
                    pill,
                    180.0,
                    &[
                        (0.0, Color32::from_rgba_premultiplied(20, 20, 20, 20)),
                        (0.55, Color32::TRANSPARENT),
                        (1.0, Color32::TRANSPARENT),
                    ],
                );
                glass::shaded(&mut out, &ctx, pill, r, &[0.55], &sheen);
                let rim_grad = glass::gradient(
                    pill,
                    180.0,
                    &[
                        (0.0, Color32::from_rgba_unmultiplied(255, 117, 150, 96)),
                        (1.0, shade::TINT_SELECTED_RIM_TOP.get()),
                    ],
                );
                glass::rim(&mut out, &ctx, pill, r, 1.0, &rim_grad);
            }
            extend(ui, out);
        }
        for (name, screen, tab) in tabs {
            let is_marked = marked == screen;
            let response = ui.interact(tab, Id::unique(("nav", name)), sense);
            // The marked one reads as selected, as the chosen filter chip does.
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, is_marked, tr(name))
            });
            let feel = glass::feel(&ctx, &response, 1.0, 1.0);
            if !is_marked {
                hover_lift(ui, tab, r, feel);
            }
            let ink = if is_marked {
                on_selected()
            } else if feel.hovered || feel.focused {
                *ON_SURFACE
            } else {
                secondary()
            };
            let icon_ink = if is_marked && !high_contrast() {
                *ACCENT_TEXT
            } else {
                ink
            };
            let icon = Rect::from_min_size(
                pos2(tab.left() + tab_pad, tab.center().y - ICON / 2.0),
                Vec2::splat(ICON),
            );
            icons::paint(ui.painter(), destination_icon(screen), icon, icon_ink);
            if worded {
                paint_text(
                    ui,
                    icon.right() + ICON_GAP,
                    tab.center().y,
                    tr(name),
                    font.clone(),
                    ink,
                );
            } else {
                response.clone().on_hover_text(tr(name));
            }
            focus_ring(ui, tab, &response, r as u8);
            self.focus_chrome(&response, &format!("top-{}", name));
            if response.clicked() && self.screen != screen {
                self.go_destination(screen, commands);
            }
        }
        capsule.right()
    }

    /// Chrome's own [`Self::focus_item`]: remembered and restored like any item, but it floats, so
    /// nothing scrolls to it.
    fn focus_chrome(&mut self, response: &Response, key: &str) {
        // Focus moved by the arrow keys never reads as gained: a new key is what tells.
        if response.has_focus() && self.focused_key.as_deref() != Some(key) {
            self.focused_key = Some(key.to_owned());
            self.page_to_top = true;
        }
        if self.restore_key.as_deref() == Some(key) {
            self.restore_key = None;
            self.focus_screen = false;
            response.request_focus();
        }
    }

    /// Opens the search: All games is where it looks, so that page opens with the field focused.
    pub(super) fn open_search(&mut self) {
        self.search_open = true;
        self.search_focus = true;
        if self.screen != Screen::AllGames {
            self.library_filter = console::LibraryFilter::All;
            self.search_pushed = true;
            self.open(Screen::AllGames);
        }
        self.focus_screen = false;
    }

    /// Escape in the search: the words go, and a page opened for the search goes with them, the focus
    /// back where it was. True when it took the key.
    pub(super) fn escape_library_search(&mut self) -> bool {
        if self.screen != Screen::AllGames || !self.search_open {
            return false;
        }
        let pushed = std::mem::take(&mut self.search_pushed);
        self.search_open = false;
        self.library_query.clear();
        if pushed {
            self.leave();
        } else {
            self.focus_screen = true;
        }
        true
    }

    /// Compact portrait-phone bottom navigation bar (`width < 600pt` on touch devices) inset
    /// above the home indicator safe area.
    pub(super) fn bottom_tab_bar(
        &mut self,
        ctx: &egui::Context,
        blocked: bool,
        commands: &mut Vec<Command>,
    ) {
        let screen = ctx.content_rect();
        let safe = safe_area::safe_area(ctx);
        let bottom_inset = safe.bottom.max(safe_area::keyboard_inset_bottom(ctx));
        let bar_h = t::SIZE_TAB_BAR_HEIGHT.max(54.0);
        let margin = 12.0;
        let bar = Rect::from_min_max(
            pos2(screen.left() + safe.left + margin, screen.bottom() - bottom_inset - bar_h - 8.0),
            pos2(screen.right() - safe.right - margin, screen.bottom() - bottom_inset - 8.0),
        );
        let marked = self.screen.destination();
        let offered = self.offered_destinations();
        let shown: Vec<(&str, Screen)> = DESTINATIONS
            .iter()
            .filter(|(_, s)| offered.contains(s))
            .map(|(n, s)| (*n, *s))
            .collect();
        if shown.is_empty() {
            return;
        }
        let sense = if blocked { Sense::hover() } else { Sense::click() };
        egui::Area::new(Id::unique("mobile-bottom-tabs"))
            .order(egui::Order::Middle)
            .fixed_pos(bar.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_min_size(bar.size());
                let mut out = Vec::new();
                glass::surface(&mut out, ctx, bar, bar_h / 2.0, glass::Material::Chrome);
                extend(ui, out);
                let pad = 4.0;
                let inner_w = (bar.width() - pad * 2.0).max(1.0);
                let tab_w = inner_w / (shown.len() as f32);
                let r = (bar_h - pad * 2.0) / 2.0;
                for (idx, (name, screen)) in shown.iter().enumerate() {
                    let tab = Rect::from_min_size(
                        pos2(bar.left() + pad + tab_w * idx as f32, bar.top() + pad),
                        vec2(tab_w, bar_h - pad * 2.0),
                    );
                    let is_marked = marked == *screen;
                    if is_marked {
                        let mut sel = Vec::new();
                        glass::solid(&mut sel, ctx, tab, r, shade::TINT_SELECTED_FILL.get());
                        extend(ui, sel);
                    }
                    let resp = ui.interact(tab, Id::unique(("bottom-nav", *name)), sense);
                    let ink = if is_marked { *ACCENT_TEXT } else { secondary() };
                    let icon_rect = Rect::from_center_size(
                        pos2(tab.center().x, tab.top() + 16.0),
                        Vec2::splat(20.0),
                    );
                    icons::paint(ui.painter(), destination_icon(*screen), icon_rect, ink);
                    ui.painter().text(
                        pos2(tab.center().x, tab.bottom() - 10.0),
                        Align2::CENTER_CENTER,
                        tr(name),
                        semibold(11.0),
                        if is_marked { on_selected() } else { secondary() },
                    );
                    if resp.clicked() && self.screen != *screen {
                        self.go_destination(*screen, commands);
                    }
                }
            });
    }

    /// Enter on an empty field: as Escape, without leaving the page's filter or focus behind.
    pub(super) fn close_search(&mut self) {
        // The page stays, so it is no longer one a later Escape leaves.
        self.search_pushed = false;
        self.search_open = false;
        self.library_query.clear();
        self.focus_screen = true;
    }
}

mod capsules;
pub(super) use capsules::{
    capsule_width, control_capsule, danger_capsule, icon_capsule, info_chip, info_chip_width,
    pc_dot, play_button, play_width,
};
