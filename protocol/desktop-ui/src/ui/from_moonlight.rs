//! Moonlight's PCs, offered once on the first run and always under Add PC. Both say before the
//! click what taking them over means; the click only returns a command.

use super::design_tokens as t;
use super::dialogs::pairing_panel;
use super::first_run::{self, Action};
use super::*;
use std::sync::Arc;

/// The first run's card, at the widest.
const CARD_W: f32 = 560.0;
const PAD: f32 = 20.0;
const TITLE_TO_BODY: f32 = space::S;
const BODY_TO_ACTIONS: f32 = space::L;

const TAKE: &str = en("Use its PCs");
const CHOOSE: &str = en("Choose file…");
const NO_PIN: &str = en("The PCs Moonlight knows can work here without pairing again.");
const ONE_DEVICE: &str = en(
    "Each PC then sees Moonlight and Nightjar as one device with one set of permissions. Unpairing one unpairs both.",
);

const TAKE_KEY: &str = "first-run-moonlight";
const LATER_KEY: &str = "first-run-moonlight-later";

/// Where Nightjar can take Moonlight's PCs from. Only whether its settings exist is known before
/// the click.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FromMoonlight {
    /// Moonlight's settings are where Nightjar can read them.
    pub found: bool,
    /// Nightjar can't look outside its sandbox: the folder to name for the file dialog.
    pub folder: Option<String>,
}

impl FromMoonlight {
    /// Which file to choose, where Nightjar has to be shown it.
    fn file_words(&self) -> Option<String> {
        let folder = self.folder.as_ref().filter(|_| !self.found)?;
        Some(trf(
            "Choose the file Moonlight.conf. It is usually in {}.",
            &[folder],
        ))
    }

    /// The dialog's paragraphs. With a PC paired here (`paired`) Nightjar's own key stays.
    fn dialog_words(&self, paired: bool) -> Vec<String> {
        let mut words = if paired {
            vec![
                tr("Nightjar already has a paired PC, so its own pairing stays. The PCs Moonlight knows are added with their addresses. Pair each of them once.")
                    .to_owned(),
            ]
        } else {
            vec![tr(NO_PIN).to_owned(), tr(ONE_DEVICE).to_owned()]
        };
        if let Some(file) = self.file_words() {
            words.push(file);
        } else if !self.found {
            words.push(
                tr("Moonlight was not found on this computer. A portable copy keeps its PCs in the file Moonlight.ini, in a folder beside portable.dat.")
                    .to_owned(),
            );
        }
        words
    }
}

/// The first run's card, measured before the page places it.
pub(super) struct Card {
    title: Arc<egui::Galley>,
    body: Arc<egui::Galley>,
    actions: Vec<Action>,
    /// Where they go, from the start of the first.
    places: Vec<Rect>,
    width: f32,
}

impl Card {
    /// None where no Moonlight was found, which a sandboxed Nightjar can't tell, once it was
    /// answered, and while Nightjar has no key it could replace.
    pub(super) fn of(ui: &Ui, launcher: &Launcher) -> Option<Self> {
        launcher.from_moonlight.as_ref().filter(|m| m.found)?;
        if launcher.settings.moonlight_offer_seen
            || !launcher.identity_ready
            || launcher.identity_error.is_some()
        {
            return None;
        }
        let width = ui.max_rect().width().min(CARD_W);
        let room = (width - 2.0 * PAD).max(120.0);
        let lay = |words: String, font, ink| ui.painter().layout(words, font, ink, room);
        let title = tr("Moonlight is on this computer").to_owned();
        // No PC is paired here while the card shows.
        let body = [tr(NO_PIN), tr(ONE_DEVICE)].join("\n");
        let action = |words, tone, key| Action {
            count: None,
            icon: None,
            words,
            tone,
            size: Size::CONTROL,
            id: Id::unique(key),
            key,
        };
        let actions = vec![
            action(tr(TAKE), Tone::Quiet, TAKE_KEY),
            action(tr("Not now"), Tone::Bare, LATER_KEY),
        ];
        let places = first_run::rows(ui, &actions, room);
        Some(Self {
            title: lay(title, bold(text::SECTION), *ON_SURFACE),
            body: lay(body, regular(text::BODY), *ON_SURFACE_VARIANT),
            actions,
            places,
            width,
        })
    }

    fn height(&self) -> f32 {
        let actions = self.places.iter().map(|r| r.bottom()).fold(0.0, f32::max);
        let words = self.title.size().y + TITLE_TO_BODY + self.body.size().y;
        PAD + words + BODY_TO_ACTIONS + actions + PAD
    }
}

impl Launcher {
    /// Draws the first run's card from `at`, the surface a PC's card has; where it ends.
    pub(super) fn moonlight_card(
        &mut self,
        ui: &mut Ui,
        card: Card,
        at: Pos2,
        commands: &mut Vec<Command>,
    ) -> f32 {
        let rect = Rect::from_min_size(at, vec2(card.width, card.height()));
        let mut out = Vec::new();
        glass::group(&mut out, ui.ctx(), rect, t::RADIUS_PANEL, group_fill());
        ui.painter().extend(out);
        let mut at = rect.min + Vec2::splat(PAD);
        let (title_h, body_h) = (card.title.size().y, card.body.size().y);
        let (key, role) = ("first-run-moonlight-title", egui::Role::Heading);
        first_run::message(ui, key, role, at, card.title, *ON_SURFACE);
        at.y += title_h + TITLE_TO_BODY;
        let (key, role) = ("first-run-moonlight-words", egui::Role::Label);
        first_run::message(ui, key, role, at, card.body, *ON_SURFACE_VARIANT);
        at.y += body_h + BODY_TO_ACTIONS;
        for (action, place) in card.actions.iter().zip(&card.places) {
            let place = place.translate(at.to_vec2());
            let response = button_in(ui, place, action.id, action.face(), true);
            self.focus_item(&response, action.key, false);
            if !response.clicked() {
                continue;
            }
            if action.key == TAKE_KEY {
                self.focused_key = Some(TAKE_KEY.into());
                commands.push(Command::FromMoonlight);
            } else {
                self.settings.moonlight_offer_seen = true;
                // The button goes with its card: the focus moves to the page's first.
                self.focus_screen = true;
                commands.push(Command::SaveSettings);
            }
        }
        rect.bottom()
    }

    /// Add PC → From Moonlight. Whether it closes, and whether it took the focus.
    pub(super) fn moonlight_dialog(
        &self,
        ui: &mut Ui,
        paired: bool,
        focus_first: bool,
        commands: &mut Vec<Command>,
    ) -> (bool, bool) {
        let Some(offer) = &self.from_moonlight else {
            return (true, false);
        };
        let (mut close, mut focused) = (false, false);
        fit_width(ui, 460.0);
        dialog_title(ui, tr("From Moonlight"));
        let take = tr(if paired { en("Add its PCs") } else { TAKE });
        let mut choices = Vec::new();
        if offer.found {
            choices.push((take, Tone::Primary, Some(Command::FromMoonlight)));
        }
        let tone = if offer.found {
            Tone::Quiet
        } else {
            Tone::Primary
        };
        choices.push((tr(CHOOSE), tone, Some(Command::ChooseMoonlightFile)));
        choices.push((tr("Cancel"), Tone::Quiet, None));
        let rows = pairing_panel::form_rows(ui, choices.iter().map(|(words, ..)| *words));
        pairing_panel::body(ui, rows, focus_first, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            for words in offer.dialog_words(paired) {
                ui.add(
                    egui::Label::new(
                        RichText::new(words)
                            .font(regular(text::BODY))
                            .color(ON_SURFACE_VARIANT),
                    )
                    .wrap(),
                );
            }
        });
        dialog_buttons(ui, |ui| {
            for (n, (words, tone, command)) in choices.into_iter().enumerate() {
                let button = pairing_panel::form_button(ui, words, tone, true);
                if focus_first && n == 0 {
                    button.request_focus();
                    focused = true;
                }
                if button.clicked() {
                    commands.extend(command);
                    close = true;
                }
            }
        });
        (close, focused)
    }
}
