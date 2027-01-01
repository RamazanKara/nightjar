//! What the bar holds beside the destinations: Search, the PC picker, Help and Quit.

use super::*;

/// The search field's width in the bar.
pub(super) const FIELD_W: f32 = 216.0;
/// The picker's sides, its dot, and the air between its parts.
const PICKER_PAD: f32 = 18.0;
const PICKER_GAP: f32 = 9.0;
const DOT: f32 = 8.0;
const CHEVRON: f32 = 17.0;
/// The picker's sides where it has no field.
pub(super) const BARE_PAD: f32 = 12.0;
/// There the chevron is small and close to the name. Its glyph has this much air at each side.
const BARE_CHEVRON: f32 = 15.0;
const BARE_CHEVRON_GAP: f32 = 4.0;
const BARE_CHEVRON_AIR: f32 = 3.0;
/// How much closer to its edge a chevron stands than words.
const CHEVRON_INSET: f32 = 4.0;
/// A PC's name is cut here however much room there is.
const NAME_MOST: f32 = 200.0;

/// The keys that open the search, where a keyboard is at hand.
fn search_keys(source: crate::input_source::InputSource) -> &'static str {
    use crate::input_source::InputSource;
    match source {
        // A pointer has a keyboard beside it; a finger, a pad or a remote has none.
        InputSource::Pad(_) | InputSource::Remote => "",
        InputSource::None if cfg!(target_os = "ios") => "",
        InputSource::Keyboard | InputSource::None if cfg!(target_os = "macos") => "Cmd K",
        InputSource::Keyboard | InputSource::None => "Ctrl K",
    }
}

impl Launcher {
    /// Whether the app can be left from here: a phone, a tablet and a TV have their own way out.
    pub(super) fn quits_here(&self) -> bool {
        !self.ios && !self.tv
    }

    /// Search as a field where the bar has the room, which is the one to type in while the search is open; else
    /// its icon.
    pub(super) fn search_button(&mut self, ui: &mut Ui, rect: Rect, field: bool) {
        let searching = self.searching();
        if field && searching {
            self.search_input(ui, rect);
            return;
        }
        let id = Id::unique("top-search-button");
        let response = if field {
            self.bar_search(ui, rect, id)
        } else {
            let tone = if searching {
                Tone::Selected
            } else if crate::theme::plugin::art_page() {
                Tone::Bare
            } else {
                Tone::Quiet
            };
            let face = Face::new(Some(Icon::Search), "", tone, Size::CONTROL).said(tr("Search"));
            button_in(ui, rect, id, face, true).on_hover_text(tr("Search"))
        };
        self.focus_chrome(&response, "top-search");
        if response.clicked() {
            self.open_search();
        }
    }

    /// Search as a field at rest, with the keys that open it.
    fn bar_search(&self, ui: &mut Ui, rect: Rect, id: Id) -> Response {
        let enabled = ui.is_enabled();
        let response = ui
            .interact(rect, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tr("Search")));
        let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
        let room = search::ground(ui, rect, feel.lift);
        let ink = *ON_SURFACE_VARIANT;
        let line = |text: &str, size: f32, ink: Color32| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), regular(size), ink)
        };
        let keys = line(
            search_keys(self.input_source),
            t::TYPE_CAPTION_SIZE,
            *OUTLINE,
        );
        let mut job = egui::text::LayoutJob::simple_singleline(
            tr("Search").to_owned(),
            regular(text::CONTROL),
            ink,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.width() - keys.size().x - 8.0);
        let word = ui.painter().layout_job(job);
        let middle = |height: f32| rect.center().y - height / 2.0;
        let y = middle(word.size().y);
        ui.painter().galley(pos2(room.left(), y), word, ink);
        let at = pos2(room.right() - keys.size().x, middle(keys.size().y));
        ui.painter().galley(at, keys, *OUTLINE);
        focus_ring(
            ui,
            rect,
            &response,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        response
    }

    /// The PC the bar speaks of: the page's, else the one Home is about, else the first that is up and
    /// paired, else the first.
    pub(in crate::ui) fn capsule_host<'a>(&self, view: &'a View<'_>) -> Option<&'a Host> {
        let page = match self.screen {
            Screen::Apps(id)
            | Screen::HostDetails(id)
            | Screen::Files(id)
            | Screen::UsbDevices(id)
            | Screen::HostSettings(id) => Some(id),
            Screen::Game { host, .. } => Some(host),
            Screen::Home => self.work_host,
            _ => None,
        };
        page.and_then(|id| view.hosts.get(id))
            .or_else(|| {
                self.hero
                    .as_ref()
                    .and_then(|hero| view.hosts.get(hero.host))
                    .filter(|host| self.in_library(host))
            })
            .or_else(|| {
                view.hosts
                    .list
                    .iter()
                    .find(|h| self.in_library(h) && h.reach == Reach::Online && h.paired())
            })
            .or_else(|| view.hosts.list.iter().find(|h| self.in_library(h)))
    }

    /// Whether the picker opens a choice of PCs. With one it opens that PC's options.
    fn has_choice(&self, view: &View<'_>) -> bool {
        let pcs = view.hosts.list.iter().filter(|h| self.in_library(h));
        pcs.take(2).count() > 1
    }

    /// The picker's width with the whole of its PC's name.
    pub(super) fn picker_width(&self, ui: &Ui, view: &View<'_>) -> f32 {
        let name = self.capsule_host(view).map_or("", |h| h.display_name());
        let name = measure(ui, name, semibold(text::CONTROL)).min(NAME_MOST);
        if crate::theme::plugin::art_page() {
            let choice = if self.has_choice(view) {
                BARE_CHEVRON_GAP + BARE_CHEVRON - BARE_CHEVRON_AIR
            } else {
                0.0
            };
            return 2.0 * BARE_PAD + DOT + PICKER_GAP + name + 1.0 + choice;
        }
        2.0 * PICKER_PAD - CHEVRON_INSET + DOT + CHEVRON + 2.0 * PICKER_GAP + name
    }

    /// The selected PC: its state, its name, and the list of the others.
    pub(super) fn pc_picker(&mut self, ui: &mut Ui, rect: Rect, view: &View<'_>) {
        let Some(host) = self.capsule_host(view) else {
            return;
        };
        let ctx = ui.ctx().clone();
        let r = crate::theme::plugin::control(t::RADIUS_CONTROL, rect.height());
        let response = ui
            .interact(rect, Id::unique("top-pc"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let feel = glass::feel(&ctx, &response, 1.0, 1.0);
        let shown = glass::scaled_rect(rect, feel.scale);
        let (status, ..) = host_status(host);
        let enabled = ui.is_enabled();
        response.widget_info(|| {
            let said = format!("{}, {status}", host.display_name());
            egui::WidgetInfo::labeled(egui::Role::Button, enabled, said)
        });
        let mut out = Vec::new();
        let bare = crate::theme::plugin::art_page();
        let many = self.has_choice(view);
        if !bare {
            glass::control(&mut out, &ctx, shown, r);
        }
        paint_lift(&mut out, &ctx, shown, r, feel.lift);
        // A picker cut to its dot and chevron stands them closer.
        let pad = if bare {
            BARE_PAD
        } else {
            PICKER_PAD.min((rect.width() - DOT - PICKER_GAP - CHEVRON) / 2.0)
        };
        let dot = pos2(shown.left() + pad + DOT / 2.0, shown.center().y);
        pc_dot(&mut out, dot, host);
        // On artwork it is small, and there only where there is something to choose. Its glyph ends where the page does.
        let (side, near, overhang) = if bare {
            (BARE_CHEVRON, BARE_CHEVRON_GAP, BARE_CHEVRON_AIR)
        } else {
            (CHEVRON, PICKER_GAP, CHEVRON_INSET)
        };
        let chevron = Rect::from_min_size(
            pos2(
                shown.right() - pad + overhang - side,
                shown.center().y - side / 2.0,
            ),
            Vec2::splat(side),
        );
        let arrow = !bare || many;
        if arrow {
            out.extend(icons::shapes(Icon::Down, chevron, *ON_SURFACE));
        }
        let left = dot.x + DOT / 2.0 + PICKER_GAP;
        let room = if arrow {
            chevron.left() - near - left
        } else {
            shown.right() - pad - left
        };
        let mut whole = false;
        if room >= 24.0 {
            let mut job = egui::text::LayoutJob::simple_singleline(
                host.display_name().to_owned(),
                semibold(text::CONTROL),
                *ON_SURFACE,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(room + 0.5);
            let name = ui.painter().layout_job(job);
            whole = !name.elided;
            let at = pos2(left, shown.center().y - name.size().y / 2.0);
            out.push(Shape::galley(at, name, *ON_SURFACE));
        }
        ui.painter().extend(out);
        focus_ring(
            ui,
            rect,
            &response,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        let response = if whole {
            response
        } else {
            response.on_hover_text(host.display_name())
        };
        let id = host.id;
        self.focus_chrome(&response, "top-pc");
        if response.clicked() {
            let dialog = if many {
                Dialog::PcSheet { current: id }
            } else {
                Dialog::HostOptions { host: id }
            };
            self.open_menu(dialog, Anchor::Below(rect), "top-pc".into());
            // The ring on its first row is for who came by keys; the next key starts there.
            if many && response.clicked_by(egui::PointerButton::Primary) {
                self.focus_dialog = false;
            }
        }
        if let Some(anchor) = menu_request(ui, &response, None) {
            self.open_menu(Dialog::HostOptions { host: id }, anchor, "top-pc".into());
        }
    }

    /// Split screen's setup, beside the PC picker, once there are two PCs to share the screen.
    pub(super) fn split_button(&mut self, ui: &mut Ui, rect: Rect) {
        let on = self.screen == Screen::SplitScreen;
        let said = tr("Split screen");
        let tone = match on {
            true => Tone::Selected,
            false if crate::theme::plugin::art_page() => Tone::Bare,
            false => Tone::Quiet,
        };
        let face = Face::new(Some(Icon::Split), "", tone, Size::CONTROL).said(said);
        let id = Id::unique("top-split-screen");
        let response = button_in(ui, rect, id, face, true).on_hover_text(said);
        self.focus_chrome(&response, "top-split-screen");
        if response.clicked() && !on {
            self.open(Screen::SplitScreen);
        }
    }

    /// Help, `on` while it is the page. True when it was pressed.
    pub(super) fn help_button(&mut self, ui: &mut Ui, rect: Rect, on: bool) -> bool {
        let tone = if on { Tone::Selected } else { Tone::Bare };
        let face = Face::new(Some(Icon::Help), "", tone, Size::CONTROL).said(tr("Help"));
        let id = Id::unique(("nav", en("Help")));
        let enabled = ui.is_enabled();
        let response = button_in(ui, rect, id, face, true).on_hover_text(tr("Help"));
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, on, tr("Help"))
        });
        self.focus_chrome(&response, "top-Help");
        response.clicked()
    }

    /// Quit: asks first, and offers sleep and shutdown where the system does.
    pub(super) fn quit_button(&mut self, ui: &mut Ui, rect: Rect) {
        let said = tr("Close Nightjar");
        let face = Face::new(Some(Icon::Power), "", Tone::Bare, Size::CONTROL).said(said);
        let id = Id::unique("top-power");
        let response = button_in(ui, rect, id, face, true).on_hover_text(said);
        self.focus_chrome(&response, "top-power");
        if response.clicked() {
            self.ask(Dialog::ConfirmExit);
        }
    }
}

/// A PC's state as a dot. The words beside it or the button's own say the same.
pub(in crate::ui) fn pc_dot(out: &mut Vec<Shape>, at: Pos2, host: &Host) {
    let up = host.reach == Reach::Online && host.paired();
    let ink = if up { *OK } else { shade::COLOR_OFFLINE.get() };
    out.push(Shape::circle_filled(at, DOT / 2.0, ink));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_source::InputSource;

    #[test]
    fn the_search_names_its_keys_only_where_a_keyboard_is_at_hand() {
        let keys = if cfg!(target_os = "macos") {
            "Cmd K"
        } else {
            "Ctrl K"
        };
        assert_eq!(search_keys(InputSource::Keyboard), keys);
        assert_eq!(search_keys(InputSource::None), keys);
        assert_eq!(search_keys(InputSource::Remote), "");
    }

    #[test]
    fn a_bar_first_gives_up_what_it_says_twice_and_its_words_last() {
        let words = [51.0, 31.0, 31.0, 61.0];
        let parts = Parts {
            mark: 54.0,
            name: 92.0,
            words: &words,
            icon: 29.0,
            pads: 28.0,
            current: Some(0),
            field: FIELD_W,
            picker: 144.0,
            split: 0.0,
            tools: 87.0,
        };
        let all = Fit {
            field: true,
            name: true,
            icons: true,
            picker: 144.0,
            words: true,
        };
        assert_eq!(fit(&parts, 1200.0, true), all);
        assert_eq!(
            fit(&parts, 900.0, true),
            Fit {
                field: false,
                ..all
            }
        );
        let narrow = fit(&parts, 780.0, true);
        assert_eq!((narrow.name, narrow.icons), (false, true));
        let bare = fit(&parts, 700.0, true);
        assert_eq!((bare.icons, bare.words, bare.picker), (false, true, 144.0));
        let cut = fit(&parts, 600.0, true);
        assert!(cut.words && cut.picker < 144.0 && cut.picker >= PICKER_LEAST);
        let least = fit(&parts, 520.0, true);
        assert_eq!((least.icons, least.words), (true, false));
        // Split screen's button takes its room from the same parts, in the same order.
        let split = Parts {
            split: 60.0,
            ..parts
        };
        assert_eq!(fit(&split, 1200.0, true), all);
        assert_eq!(fit(&split, 960.0, true), fit(&parts, 900.0, true));
    }
}
