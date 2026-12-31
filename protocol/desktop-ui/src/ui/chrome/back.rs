//! The way back to the page above, on every page below the top level.

use super::*;

impl Launcher {
    /// The way back to the page above, at the start of every page below the top level: under the bar in words
    /// that say where it leads, on a phone an icon in the page's top row, on iPhone Duo under its rail. A TV's
    /// remote has a key for it. `top` is where the window starts on the page. Says whether it takes a line under
    /// the bar.
    pub(in crate::ui) fn way_back(&mut self, ui: &mut Ui, view: &View<'_>, top: f32) -> bool {
        const REACH: f32 = 14.0;
        const WIDEST: f32 = 320.0;
        let ctx = ui.ctx().clone();
        if self.tv || !self.has_back(&ctx) {
            return false;
        }
        let said = self.back_said();
        let id = Id::unique("back");
        let phone = Form::of(&ctx) == Form::Phone;
        let response = if safe_area::duo(&ctx).is_some() {
            self.rail_back(ui, id, said)
        } else if phone {
            let at = self.phone_top(ui, top).min;
            let face = Face::new(Some(Icon::Back), "", Tone::Quiet, Size::CONTROL).said(said);
            button_in(
                ui,
                Rect::from_min_size(at, Vec2::splat(BACK_SIZE)),
                id,
                face,
                true,
            )
        } else {
            let words = self.back_words(view);
            let size = Size {
                pad: REACH - 1.0,
                ..Size::CONTROL
            };
            let face = Face::new(Some(Icon::Back), &words, Tone::Plain, size).said(said);
            let at = pos2(ui.max_rect().left() - REACH, top + frame::bar_end(&ctx));
            let width = face.width(ui).min(WIDEST);
            button_in(
                ui,
                Rect::from_min_size(at, vec2(width, size.height)),
                id,
                face,
                true,
            )
        };
        self.focus_item(&response, "back", false);
        if response.clicked() {
            self.back_pressed = true;
        }
        self.back_takes_a_line(&ctx)
    }

    /// A finger moved in from the window's left edge goes back, as everywhere on an iPhone or iPad. `covered`
    /// says that something over the page has the touches.
    pub(in crate::ui) fn swipe_back(&mut self, ctx: &egui::Context, covered: bool) {
        const EDGE: f32 = 24.0;
        const FAR: f32 = 60.0;
        let section = self.section_over_list();
        if !self.ios || !ctx.input(|i| i.focused) {
            self.edge_finger = None;
            self.swipe_contacts.clear();
            return;
        }
        let allowed =
            !covered && matches!(self.dialog, Dialog::None) && (section || self.has_back(ctx));
        if !allowed {
            self.edge_finger = None;
        }
        let edge = ctx.content_rect().left() + EDGE;
        let touches: Vec<_> = ctx.input(|i| {
            let touch = |event: &egui::Event| match event {
                egui::Event::Touch { id, phase, pos, .. } => Some((*id, *phase, *pos)),
                _ => None,
            };
            i.events.iter().filter_map(touch).collect()
        });
        for (id, phase, pos) in touches {
            if phase == egui::TouchPhase::Start {
                // A second finger makes it something else.
                let alone = self.swipe_contacts.is_empty();
                if !self.swipe_contacts.contains(&id) {
                    self.swipe_contacts.push(id);
                }
                self.edge_finger = (allowed && alone && pos.x <= edge).then_some((id, pos));
                continue;
            }
            if matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel) {
                self.swipe_contacts.retain(|finger| *finger != id);
            }
            let Some((_, from)) = self.edge_finger.filter(|(finger, _)| *finger == id) else {
                continue;
            };
            let moved = pos - from;
            match phase {
                egui::TouchPhase::End => {
                    self.edge_finger = None;
                    // A settings section normally goes to its list. A link goes back to its source.
                    if moved.x >= FAR
                        && moved.x > 2.0 * moved.y.abs()
                        && (!section || !self.escape_search())
                    {
                        self.back_pressed = true;
                    }
                }
                egui::TouchPhase::Cancel => self.edge_finger = None,
                _ => {}
            }
        }
        // A launch scene can consume a lift while the page is hidden.
        if !self.swipe_contacts.is_empty() && !ctx.input(|i| i.any_touches()) {
            self.swipe_contacts.clear();
            self.edge_finger = None;
        }
    }

    /// Whether this page has its way back on a line of its own under the bar.
    pub(in crate::ui) fn back_takes_a_line(&self, ctx: &egui::Context) -> bool {
        !self.tv
            && self.has_back(ctx)
            && Form::of(ctx) != Form::Phone
            && safe_area::duo(ctx).is_none()
    }

    /// iPhone Duo's Back: it stands under the rail, in an area over the page.
    pub(in crate::ui) fn rail_back(&mut self, page: &mut Ui, id: Id, said: &str) -> Response {
        let ctx = page.ctx().clone();
        let screen = ctx.content_rect();
        let duo = safe_area::duo(&ctx).unwrap_or_default();
        let safe = safe_area::safe_area(&ctx);
        let rail = safe_area::nav_rail_rect(screen, safe, duo, self.places().len());
        let rect = safe_area::rail_back_rect(rail, duo, BACK_SIZE);
        let touch = safe_area::rail_touch_rect(screen, rail, rect);
        // The page passes beneath it, and the pointer reaches it first.
        let mut ui = Ui::new(
            ctx.clone(),
            Id::unique("fixed-back"),
            UiBuilder::new()
                .layer_id(bar_layer())
                .accessibility_parent(page.unique_id())
                .max_rect(rect),
        );
        // A new Ui clips to its rect, which would cut the focus ring.
        ui.set_clip_rect(screen);
        let enabled = page.is_enabled();
        // The strip up to the window's edge counts as the button, without a stop of its own.
        let edge = if enabled {
            Sense::CLICK
        } else {
            Sense::hover()
        };
        let wide = ui.interact(touch, id.with("touch"), edge);
        let face = Face::new(Some(Icon::Back), "", Tone::Quiet, Size::CONTROL).said(said);
        let response = button_in(&mut ui, rect, id, face, enabled);
        response.union(wide)
    }

    /// What the page above is called, for the way back to it.
    pub(in crate::ui) fn back_words(&self, view: &View<'_>) -> String {
        let pc = |id: u64| {
            view.hosts
                .get(id)
                .map_or(tr("PCs"), |h| h.display_name())
                .to_owned()
        };
        // A search that was opened on All games ends there.
        if self.searching() && !self.search_pushed {
            return tr("All games").to_owned();
        }
        let above = match (self.screen, self.trail.last()) {
            (Screen::HostSettings(_) | Screen::AppSettings(_) | Screen::ProfileSettings(_), _) => {
                self.settings_return.screen
            }
            (_, Some((screen, _))) => *screen,
            (_, None) => match self.screen {
                Screen::Game { .. } | Screen::AllGames | Screen::SplitScreen => Screen::Home,
                Screen::Apps(_)
                | Screen::HostDetails(_)
                | Screen::Files(_)
                | Screen::UsbDevices(_) => Screen::Hosts,
                _ => Screen::Settings,
            },
        };
        match above {
            Screen::Plugins => tr(plugins::TITLE).to_owned(),
            Screen::Home => tr("Games").to_owned(),
            Screen::AllGames => tr("All games").to_owned(),
            Screen::Hosts => tr("PCs").to_owned(),
            Screen::Help => tr("Help").to_owned(),
            Screen::Profiles => tr("Profiles").to_owned(),
            Screen::Apps(id)
            | Screen::HostDetails(id)
            | Screen::Files(id)
            | Screen::UsbDevices(id) => pc(id),
            Screen::Game { host, app } => view
                .hosts
                .get(host)
                .and_then(|h| h.library())
                .and_then(|l| l.games.iter().find(|g| g.app_id == app))
                .map_or_else(|| tr("Back").to_owned(), |g| g.title.clone()),
            _ => tr("Settings").to_owned(),
        }
    }
}
