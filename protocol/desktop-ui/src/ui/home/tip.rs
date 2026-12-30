//! Home's stream tip: one sentence from this device's own streams, one button that changes the
//! PC's setting, "No thanks" and "Why?" with the numbers. After a change it offers Undo until it is
//! closed or the next evenings have shown whether it helped. The decision is `rubylight_native_api::advice`'s;
//! the app puts the tip into [`Launcher::tip`] and carries out [`TipAction`].

use rubylight_native_api::advice::{Arg, Change, Codec, Finding, Pacing, Side, Template};

use super::*;
use crate::ui::doctor_card::copy::decimal;

/// The card's width at most; its left edge is the page's.
const CARD_W: f32 = 560.0;
/// Its buttons, as the focus knows them.
pub(super) const KEYS: [&str; 3] = ["tip-main", "tip-other", "tip-why"];
/// What to do about a router that keeps leaving its channel.
const FIXED_CHANNEL: &str = en("A fixed Wi-Fi channel in the router’s settings may stop this.");

/// What Home says about the streams of one PC.
#[derive(Clone, Debug, PartialEq)]
pub struct TipView {
    /// The PC's name as the launcher shows it.
    pub pc: String,
    pub says: TipSays,
    /// Home is about to make the change. Wait for its result before offering any actions.
    pub(super) automatic: bool,
    /// Home drew it: the app was told once ([`TipAction::Seen`]).
    seen: bool,
    /// It came while Home was open already. It waits until Home opens again, so that Play never
    /// moves away under the pointer.
    pub(in crate::ui) late: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TipSays {
    /// A suggestion, or a change that did not help.
    Finding(Box<Finding>),
    /// The change just made, which can be undone.
    Done(Change),
}

/// What the player did with the tip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipAction {
    /// It is on the screen.
    Seen,
    Accept,
    /// "No thanks", "Keep" for a change that did not help, or "Got it" for a hint without a setting.
    Dismiss,
    Undo,
    /// "OK" after a change: read, nothing to undo.
    Close,
}

impl TipView {
    pub fn new(pc: String, says: TipSays) -> Self {
        Self {
            pc,
            says,
            automatic: false,
            seen: false,
            late: false,
        }
    }

    /// `next` in place of this tip; the same one stays seen.
    pub fn replaced_by(self, next: Option<Self>) -> Option<Self> {
        next.map(|next| Self {
            seen: self.seen && self.says == next.says,
            late: self.late,
            ..next
        })
    }
}

fn number(value: f32) -> String {
    // As `advice::Arg::english` rounds: a tenth says something only below 10.
    let decimals = usize::from(value < 9.95 && (value * 10.0).round() % 10.0 != 0.0);
    decimal(value, decimals)
}

/// A value of the sentence in the player's language.
fn words(arg: Arg) -> String {
    match arg {
        Arg::Ms(ms) => number(ms),
        Arg::Count(count) => count.to_string(),
        Arg::Codec(Codec::H264) => "H.264".into(),
        Arg::Codec(Codec::Hevc) => "HEVC".into(),
        Arg::Codec(Codec::Av1) => "AV1".into(),
        Arg::Codec(Codec::Pyrowave | Codec::Unknown) => en("PyroWave").into(),
        Arg::Pacing(pacing) => tr(match pacing {
            Pacing::Latency | Pacing::Other => crate::config::FramePacing::Latency,
            Pacing::Balanced => crate::config::FramePacing::Balanced,
            Pacing::Capped => crate::config::FramePacing::CapFps,
            Pacing::Smoothest => crate::config::FramePacing::Smoothness,
        }
        .label())
        .to_owned(),
        Arg::Fps(fps) => trf("{} fps", &[&fps]),
        Arg::Kbps(kbps) => trf("{} Mbps", &[&number(kbps as f32 / 1000.0)]),
        Arg::Hdr(on) => if on { en("HDR") } else { "SDR" }.into(),
    }
}

/// The sentences, marked for translation. They equal [`Template::english`].
fn template(template: Template) -> &'static str {
    match template {
        Template::Sooner => en("On this device, {} pictures are shown {} ms sooner than {}."),
        Template::SoonerPacing => {
            en("On this device, “{}” shows pictures {} ms sooner than “{}”, and as evenly.")
        }
        Template::Steadier => en("On this device, the picture is steadier with {} than with {}."),
        Template::Loss => en("Pictures were lost in {} of the last {} streams at {}."),
        Template::Decoder => {
            en("This device needs {} ms for one {} picture, but a new one comes every {} ms.")
        }
        Template::Heat => en("This device gets hot after {} minutes at {}."),
        Template::HeatSteady => en("This device gets hot after {} minutes at {}. {} held steady."),
        Template::RoomWifi => en("Your Wi-Fi carries {} without loss. You use {}."),
        Template::Room => en("Your network carries {} without loss. You use {}."),
        Template::Missed => en("{} did not bring what was expected here. Go back to {}?"),
        Template::Router => en(
            "Your Wi-Fi router leaves its channel every {} seconds to look at others, and the picture stalls each time.",
        ),
    }
}

/// The finding's sentence.
fn sentence(finding: &Finding) -> String {
    let sentence = finding.sentence();
    let values: Vec<String> = sentence.args.iter().map(|&arg| words(arg)).collect();
    let values: Vec<&dyn std::fmt::Display> =
        values.iter().map(|v| v as &dyn std::fmt::Display).collect();
    trf(template(sentence.template), &values)
}

/// A button's words and what it does.
type Choice = (String, TipAction);

/// The main button and the one that leaves things as they are.
fn choices(finding: &Finding) -> (Choice, Option<Choice>) {
    let Some((from, to)) = finding.change.values() else {
        return ((tr("Got it").to_owned(), TipAction::Dismiss), None);
    };
    let to = words(to);
    let (main, keep) = if finding.missed {
        (
            trf("Go back to {}", &[&to]),
            trf("Keep {}", &[&words(from)]),
        )
    } else if finding.other.is_some() {
        (trf("Switch to {}", &[&to]), tr("No thanks").to_owned())
    } else {
        (trf("Try {}", &[&to]), tr("No thanks").to_owned())
    };
    ((main, TipAction::Accept), Some((keep, TipAction::Dismiss)))
}

/// One side's numbers, the value they belong to first.
fn side_lines(value: Arg, side: &Side) -> Vec<String> {
    let share = |share: u16| number(f32::from(share) / 10.0);
    let mut lines = vec![trf(
        "{} · Streams: {} · {} min",
        &[&words(value), &side.streams, &side.minutes],
    )];
    let numbers = [
        side.shown_ms
            .map(|ms| trf("Shown after {} ms", &[&number(ms)])),
        side.decode_ms
            .map(|ms| trf("Decoded in {} ms", &[&number(ms)])),
        side.uneven
            .map(|s| trf("Pictures missing in {} % of the seconds", &[&share(s)])),
        side.lossy
            .map(|s| trf("Pictures lost in {} % of the seconds", &[&share(s)])),
        side.hot_after_minutes
            .map(|minutes| trf("Hot after {} min", &[&minutes])),
        side.room_kbps
            .map(|kbps| trf("Large pictures arrived at {}", &[&words(Arg::Kbps(kbps))])),
    ];
    lines.extend(numbers.into_iter().flatten());
    lines
}

impl Launcher {
    /// Whether Home shows the tip now: it waits while a device asks to pair, while the setup card has
    /// its place, and while a dialog is open.
    pub(in crate::ui) fn tip_shows(&self, view: &View<'_>) -> bool {
        let pairing = view
            .hosts
            .list
            .iter()
            .any(|host| !host.waiting_to_pair().is_empty());
        self.tip.as_ref().is_some_and(|tip| !tip.late)
            && matches!(self.dialog, Dialog::None)
            && !pairing
            && self.setup_card_words(view).is_none()
    }

    /// The tip between the stage and the first shelf, where the setup card stands after a pairing. It
    /// takes no focus: whoever comes back to play goes on as before. True while the focus is on a button
    /// with another line of them below, as a narrow window has.
    pub(in crate::ui) fn tip_card(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        commands: &mut Vec<Command>,
    ) -> bool {
        if !self.tip_shows(view) {
            return false;
        }
        let Some(tip) = self.tip.as_mut() else {
            return false;
        };
        if !std::mem::replace(&mut tip.seen, true) {
            commands.push(Command::Tip(TipAction::Seen));
            if tip.automatic {
                ui.ctx().request_repaint();
                return false;
            }
        }
        let (text, hint, main, other, why) = match &tip.says {
            TipSays::Finding(finding) => {
                let (main, keep) = choices(finding);
                let hint = (finding.change == Change::Router).then(|| tr(FIXED_CHANNEL));
                (sentence(finding), hint, main, keep, true)
            }
            TipSays::Done(change) => {
                let Some((_, to)) = change.values() else {
                    return false;
                };
                (
                    trf("{} is now set for {}.", &[&words(to), &tip.pc]),
                    None,
                    (tr("Undo").to_owned(), TipAction::Undo),
                    Some((tr("OK").to_owned(), TipAction::Close)),
                    false,
                )
            }
        };
        let heading = format!("{} · {}", tr("Stream tip"), tip.pc);
        let width = CARD_W.min(ui.available_width()).max(200.0);
        let place = ui.painter().add(egui::Shape::Noop);
        let [main_key, other_key, why_key] = KEYS;
        let mut buttons: Vec<Response> = Vec::new();
        let mut answered = false;
        let shown = Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(width - 36.0);
                ui.spacing_mut().item_spacing = vec2(
                    crate::theme::plugin_metrics::gap(space::S),
                    crate::theme::plugin_metrics::gap(space::XS),
                );
                let line = |ui: &mut Ui, words: &str, font: egui::FontId, ink: Color32| {
                    ui.add(egui::Label::new(RichText::new(words).font(font).color(ink)).wrap());
                };
                line(ui, &heading, regular(text::LABEL), *ON_SURFACE_VARIANT);
                line(ui, &text, semibold(text::BODY), *ON_SURFACE);
                if let Some(hint) = hint {
                    line(ui, hint, regular(text::BODY), *ON_SURFACE);
                }
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.horizontal_wrapped(|ui| {
                    let mut answer = |ui: &mut Ui, (words, action): Choice, tone, key| {
                        let button = button(ui, None, &words, tone, Size::CONTROL);
                        self.focus_item(&button, key, false);
                        if button.clicked() {
                            commands.push(Command::Tip(action));
                            answered |= button.has_focus();
                        }
                        buttons.push(button);
                    };
                    answer(ui, main, Tone::Quiet, main_key);
                    if let Some(other) = other {
                        answer(ui, other, Tone::Plain, other_key);
                    }
                    if why {
                        let why = button(ui, None, tr("Why?"), Tone::Plain, Size::CONTROL);
                        self.focus_item(&why, why_key, false);
                        if why.clicked() {
                            self.ask(Dialog::TipReason);
                        }
                        buttons.push(why);
                    }
                });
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
        if let Some(entry) = buttons.first() {
            self.stop_on_card(ui, rect, entry);
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        // Its buttons go or say something else: a controller goes on at the page's first item.
        self.focus_screen |= answered;
        let last_line = buttons.last().map_or(rect.top(), |b| b.rect.top());
        buttons
            .iter()
            .any(|b| b.has_focus() && b.rect.bottom() <= last_line)
    }

    /// "Why?": both sides in numbers and where they come from. True when it is done with.
    pub(in crate::ui) fn tip_reason(&self, ctx: &egui::Context, focus: bool) -> bool {
        let Some(TipView {
            pc,
            says: TipSays::Finding(finding),
            ..
        }) = &self.tip
        else {
            return true;
        };
        let sides = match finding.change.values() {
            Some((from, to)) => vec![
                side_lines(from, &finding.now),
                finding
                    .other
                    .as_ref()
                    .map_or_else(Vec::new, |other| side_lines(to, other)),
            ],
            None => vec![vec![trf(
                "Seen in streams: {} of {}",
                &[&finding.now.troubled, &finding.now.streams],
            )]],
        };
        let mut close = false;
        modal(ctx, "tip-reason", |ui| {
            dialog_width(ui, 480.0);
            dialog_title(ui, tr("Why this tip?"));
            ui.label(RichText::new(sentence(finding)).color(ON_SURFACE));
            if finding.change == Change::Router {
                ui.label(RichText::new(tr(FIXED_CHANNEL)).color(ON_SURFACE));
            }
            for lines in sides.into_iter().filter(|lines| !lines.is_empty()) {
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                for (n, line) in lines.into_iter().enumerate() {
                    let line = RichText::new(line);
                    ui.label(if n == 0 {
                        line.font(semibold(text::BODY)).color(ON_SURFACE)
                    } else {
                        line.color(ON_SURFACE_VARIANT)
                    });
                }
            }
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            let source = trf(
                "Measured by this device in your own streams from {}. Nothing was sent anywhere.",
                &[pc],
            );
            ui.label(RichText::new(source).color(ON_SURFACE_VARIANT));
            if !finding.missed && finding.change != Change::Router {
                let promise = trf(
                    "The change applies to {} from the next stream. Nightjar then checks whether it helped.",
                    &[pc],
                );
                ui.label(RichText::new(promise).color(ON_SURFACE_VARIANT));
            }
            dialog_buttons(ui, |ui| {
                let back = primary_button(ui, "Back");
                if focus {
                    back.request_focus();
                }
                close = back.clicked();
            });
        });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sentences_are_the_shared_ones() {
        for each in Template::ALL {
            assert_eq!(template(each), each.english());
        }
        assert_eq!(FIXED_CHANNEL, rubylight_native_api::advice::ROUTER_HINT);
    }

    #[test]
    fn numbers_read_as_the_shared_english_does() {
        for value in [0.04, 0.35, 3.0, 3.04, 9.94, 9.96, 16.67, 120.0] {
            assert_eq!(number(value), Arg::Ms(value).english(), "{value}");
        }
        assert_eq!(words(Arg::Kbps(40_000)), "40 Mbps");
        assert_eq!(words(Arg::Fps(90)), "90 fps");
    }
}
