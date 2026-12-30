//! The card after the first pairing, on that PC's page and on Home: nothing is left to set up, and how
//! to start. It stays until dismissed or until the first stream.

use super::*;

/// The setup card's width at most; its left edge is the page's.
const SETUP_CARD_W: f32 = 420.0;
const SETUP_CARD_CLOSE: f32 = 36.0;

impl Launcher {
    /// A pairing succeeded and `paired_pcs` PCs are paired now: the first one on this install
    /// (exactly one paired, no pairing seen before) gets the setup card. Every pairing counts
    /// as seen, so one made beside another PC leaves none for later either. True when the
    /// settings changed and want saving.
    pub fn offer_setup_card(&mut self, host: u64, paired_pcs: usize) -> bool {
        if self.settings.setup_card_seen {
            return false;
        }
        self.settings.setup_card_seen = true;
        if paired_pcs == 1 {
            self.settings.setup_card_host = Some(host);
        }
        true
    }

    /// The app starts with a PC paired. With no pairing seen, the install comes from a version
    /// before the card and made its first pairing long ago: pairing that PC again offers nothing.
    /// True when the settings changed and want saving. `nothing_saved`: it never wrote its settings,
    /// so the Stream exit shortcut it had, the default of its time, is kept here.
    pub fn paired_before_setup_card(&mut self, nothing_saved: bool) -> bool {
        if std::mem::replace(&mut self.settings.setup_card_seen, true) {
            return false;
        }
        if nothing_saved {
            self.settings.gamepad_quit_combo = crate::config::GamepadQuitCombo::StartSelectLbRb;
        }
        true
    }

    /// The setup card's title and line while it shows: its PC is still paired, no device waits to
    /// pair (that banner goes first), and the settings are what "Auto (recommended)" writes in all
    /// three Recommended choices. With Custom settings it says nothing, and stays for later.
    /// Resolution, bitrate and codec stay out: they mean nothing to a first-time player, and the
    /// game page has them.
    pub(in crate::ui) fn setup_card_words(&self, view: &View<'_>) -> Option<(String, String)> {
        let host = view.hosts.get(self.settings.setup_card_host?)?;
        if !host.paired()
            || !self.in_library(host)
            || view
                .hosts
                .list
                .iter()
                .any(|h| !h.waiting_to_pair().is_empty())
        {
            return None;
        }
        let vrr_capable = self.vrr_capable();
        let caps = settings::simple_caps(&self.display, self.hdr_display, vrr_capable);
        let (choices, custom) =
            settings::simple_state(&self.settings, &self.display, &caps, vrr_capable);
        if custom || choices != nightjar_policy::simple_profile::recommended(&caps) {
            return None;
        }
        Some((
            tr("Everything is ready").to_owned(),
            trf(
                "Choose a game to play it. Nightjar has already picked the settings for this device and {}, so you don’t need to change anything.",
                &[&host.display_name()],
            ),
        ))
    }

    /// The card after the first pairing: the first content of that PC's page, which pairing opens,
    /// and of Home, where the pairing banner stands. What follows starts beneath it and scrolls with it. Its
    /// close button is the only control, reached by Tab and the arrow keys as Home's others are.
    /// True when it was dismissed.
    pub(in crate::ui) fn setup_card(&mut self, ui: &mut Ui, view: &View<'_>) -> bool {
        if self.settings.setup_card_host.is_none() {
            return false;
        }
        // HDR Auto depends on the screen: read it as the Recommended section does, once.
        if !std::mem::replace(&mut self.setup_card_probed, true)
            && let Some(probe) = self.hdr_display_probe
        {
            self.hdr_display = probe();
        }
        let Some((title, line)) = self.setup_card_words(view) else {
            return false;
        };
        let width = SETUP_CARD_W.min(ui.available_width()).max(200.0);
        let place = ui.painter().add(egui::Shape::Noop);
        // The close button ends the card, as on Android: above the hero's buttons, where Up from them lands.
        let margin = Margin {
            left: 18,
            right: (SETUP_CARD_CLOSE + 18.0) as i8,
            top: 14,
            bottom: 14,
        };
        let shown = Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.set_width(width - f32::from(margin.left) - f32::from(margin.right));
            ui.spacing_mut().item_spacing.y = crate::theme::plugin_metrics::gap(space::XS);
            ui.label(
                RichText::new(&title)
                    .font(semibold(text::BODY))
                    .color(ON_SURFACE),
            );
            ui.label(
                RichText::new(&line)
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
        });
        let rect = shown.response.rect;
        let mut shapes = Vec::new();
        glass::without_backdrop(
            &mut shapes,
            ui.ctx(),
            rect,
            crate::theme::plugin_metrics::surface(t::RADIUS_GROUP),
            glass::Material::Menu,
        );
        ui.painter().set(place, egui::Shape::Vec(shapes));
        let close = Rect::from_min_size(
            pos2(rect.right() - 8.0 - SETUP_CARD_CLOSE, rect.top() + 8.0),
            Vec2::splat(SETUP_CARD_CLOSE),
        );
        let close = round_button(ui, close, Icon::Close, tr("Dismiss"));
        self.focus_item(&close, "setup-card-dismiss", false);
        self.stop_on_card(ui, rect, &close);
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        if close.clicked() {
            self.settings.setup_card_host = None;
            // Its button goes with it: a controller goes on at the page's first item.
            self.focus_screen |= close.has_focus();
        }
        close.clicked()
    }

    /// A card's buttons are small and stand between the stage and the shelves: egui's arrow keys pick
    /// what lies straight above or below and would pass them. A move by Up or Down from one side of the
    /// card at `rect` to the other stops on its button `entry` instead.
    pub(super) fn stop_on_card(&mut self, ui: &Ui, rect: Rect, entry: &Response) {
        let focused = ui
            .ctx()
            .memory(|m| m.focused())
            .and_then(|id| ui.ctx().read_response(id))
            .map(|r| r.rect);
        if let (Some(from), Some(now)) = (self.setup_card_from.take(), focused) {
            let crossed = (from.top() >= rect.bottom() && now.bottom() <= rect.top())
                || (from.bottom() <= rect.top() && now.top() >= rect.bottom());
            if crossed && matches!(self.dialog, Dialog::None) && !egui::Popup::is_any_open(ui.ctx())
            {
                entry.request_focus();
            }
        }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowUp) || i.key_pressed(egui::Key::ArrowDown)) {
            self.setup_card_from = focused;
        }
    }
}
