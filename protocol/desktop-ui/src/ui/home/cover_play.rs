//! A press on a game where the stage follows the player, which is Showcase's Home. The game goes on the stage, and the focus to
//! Play there. Where that Play is out of sight, as in all games, one comes on the game's own cover, and the next press starts it.
use super::*;
use crate::ui::safe_area;

/// Play on a cover: its share of the cover's short side, its limits, and how long it takes to come.
const SHARE: f32 = 0.55;
const SIZES: std::ops::RangeInclusive<f32> = 44.0..=72.0;
const SECONDS: f64 = 0.14;
/// How dark the cover is under it.
const DARK: f32 = 0.45;
/// The button for the options, for a finger.
const SIDE: f32 = 40.0;
const INSET: f32 = 4.0;

/// What a press on Home left.
#[derive(Debug, Default)]
pub(in crate::ui) struct Pressed {
    /// The game with Play on its cover.
    pub(in crate::ui) cover: Option<CoverPlay>,
    /// The card the focus left for the stage's Play, which Back returns to.
    pub(super) from: Option<String>,
    /// The stage's Play was whole in the window.
    pub(super) stage_seen: bool,
    /// A tap moved the row last, not a swipe: the stage keeps the game that was tapped.
    pub(super) tapped: bool,
}

#[derive(Debug)]
pub(in crate::ui) struct CoverPlay {
    key: String,
    host: u64,
    app: u32,
    /// The cover as it was drawn last, and in which pass.
    image: Rect,
    pass: u64,
    since: f64,
    /// It was pressed again.
    again: bool,
}

impl Launcher {
    fn uses_keys(&self) -> bool {
        self.tv || self.input_source != crate::input_source::InputSource::None
    }

    /// Whether a press on a game of this page is for Play, not for the game's page.
    pub(super) fn press_plays(&self) -> bool {
        self.screen == Screen::Home && self.stage_is_ground()
    }

    pub(super) fn press_game(&mut self, ui: &Ui, item: &CoverItem<'_>, image: Rect) {
        let ctx = ui.ctx();
        if let Some(play) = self.pressed.cover.as_mut().filter(|p| p.key == item.key) {
            play.again = true;
            ctx.request_repaint();
            return;
        }
        let game = Hero {
            host: item.host,
            app: item.app,
            title: item.title.to_owned(),
        };
        self.follow.show(game);
        self.pressed.cover = None;
        ctx.request_repaint();
        let in_row = !item.key.contains(":game:");
        let tapped = in_row && !self.uses_keys() && safe_area::is_touch_device(ctx);
        if tapped {
            // The game comes to the middle of the row, as far as the row goes.
            let by = ctx.content_rect().center().x - image.center().x;
            ui.scroll_with_delta(vec2(by, 0.0));
            self.follow.swiped = Some(item.key.clone());
            self.pressed.tapped = true;
        }
        if in_row && self.pressed.stage_seen {
            if self.uses_keys() {
                self.walk.came = Some(item.key.clone());
                self.pressed.from = Some(item.key.clone());
                self.restore_key = Some("hero-play".to_owned());
                return;
            }
            // One Play is enough: the stage has it. A mouse had the game there before the press.
            if tapped {
                return;
            }
        }
        self.pressed.cover = Some(CoverPlay {
            key: item.key.clone(),
            host: item.host,
            app: item.app,
            image,
            pass: ctx.cumulative_pass_nr(),
            since: ctx.input(|i| i.time),
            again: false,
        });
    }

    /// Tells where a card was drawn that may have Play on it.
    pub(super) fn drew_cover(&mut self, ctx: &egui::Context, key: &str, image: Rect) {
        if let Some(play) = self.pressed.cover.as_mut().filter(|play| play.key == key) {
            play.image = image;
            play.pass = ctx.cumulative_pass_nr();
        }
    }

    /// Before the page is drawn: after a stream or a dialog the focus goes back to the cover the game was started from.
    pub(super) fn back_to_cover(&mut self) {
        if self.focus_screen
            && self.restore_key.is_none()
            && self.uses_keys()
            && let Some(play) = &self.pressed.cover
        {
            self.restore_key = Some(play.key.clone());
        }
    }

    /// Back on Home: Play goes from the cover, or the focus from the stage to the game that was pressed.
    pub(in crate::ui) fn back_from_press(&mut self) -> bool {
        if self.screen != Screen::Home {
            return false;
        }
        if self.pressed.cover.take().is_some() {
            // Escape took the focus, which the game gets back.
            if self.uses_keys() {
                self.restore_key = self.focused_key.clone();
            }
            return true;
        }
        let from = self.pressed.from.take();
        let on_stage = self
            .focused_key
            .as_deref()
            .is_some_and(|key| key.starts_with("hero-"));
        if on_stage && from.is_some() {
            self.restore_key = from;
            return true;
        }
        false
    }

    /// Whether [`Self::back_from_press`] has something to do.
    pub(in crate::ui) fn has_press(&self) -> bool {
        let on_stage = |key: &str| key.starts_with("hero-");
        self.screen == Screen::Home
            && (self.pressed.cover.is_some()
                || self.pressed.from.is_some() && self.focused_key.as_deref().is_some_and(on_stage))
    }

    /// Play on the cover that was pressed, over the games of the page.
    pub(super) fn cover_play(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        commands: &mut Vec<Command>,
    ) {
        let ctx = ui.ctx().clone();
        let Some(mut play) = self.pressed.cover.take() else {
            return;
        };
        let left = self.uses_keys()
            && matches!(self.dialog, Dialog::None)
            && self.restore_key.is_none()
            && self.focused_key.as_ref() != Some(&play.key);
        // The focus went on, the card is gone, or the page was left.
        if left || !self.press_plays() || play.pass + 2 < ctx.cumulative_pass_nr() {
            return;
        }
        let game = sources.iter().find(|s| s.id == play.host).and_then(|s| {
            let game = s.library?.games.iter().find(|g| g.app_id == play.app)?;
            Some((s, game))
        });
        let (Some(host), Some((source, game))) = (view.hosts.get(play.host), game) else {
            return;
        };
        let state = self.play_state(host, source, game);
        if state.detail.can_start && matches!(host.apps, Apps::NotLoaded) {
            commands.push(Command::LoadApps(host.id));
        }
        let main = self.main_action(ui, host, game, &state, f32::INFINITY);
        if std::mem::take(&mut play.again) && !main.working {
            if !main.enabled {
                // Its page says why it does not start.
                stage::selected(&ctx, play.host, play.app, play.image);
                self.open(Screen::Game {
                    host: play.host,
                    app: play.app,
                });
                return;
            }
            self.press_main(&ctx, host, game, &state, &main, commands);
        }
        if ui.is_rect_visible(play.image) {
            self.paint_cover_play(ui, &play, &main);
        }
        self.pressed.cover = Some(play);
    }

    fn paint_cover_play(&mut self, ui: &mut Ui, play: &CoverPlay, main: &hero::MainAction) {
        let ctx = ui.ctx().clone();
        let there = if ctx.global_style().animation_time <= 0.0 {
            1.0
        } else {
            let gone = ctx.input(|i| i.time) - play.since;
            (gone / SECONDS).clamp(0.0, 1.0) as f32
        };
        if there < 1.0 {
            ctx.request_repaint();
        }
        let image = play.image;
        let short = image.size().min_elem();
        let options = ui
            .scope(|ui| {
                ui.multiply_opacity(there);
                let radius = crate::theme::plugin::active()
                    .map_or(t::RADIUS_COVER, |look| f32::from(look.shape.cover))
                    .min(short / 2.0);
                let dark = Color32::from_black_alpha((255.0 * DARK) as u8);
                ui.painter().rect_filled(image, radius, dark);
                let size = (short * SHARE).clamp(*SIZES.start(), *SIZES.end());
                let disc = Rect::from_center_size(image.center(), Vec2::splat(size));
                let face = Size {
                    height: size,
                    ..Size::PLAY
                };
                let face = Face::new(Some(main.icon), "", Tone::Primary, face)
                    .said(main.label)
                    .working(main.working);
                // The press is the card's own.
                face_in(ui, disc, Id::unique("cover-play"), face, main.enabled);
                // A pointer has the cover's own button for them, and keys and a remote have theirs.
                safe_area::is_touch_device(&ctx).then(|| {
                    let corner = image.right_top() + vec2(-INSET - SIDE, INSET);
                    let rect = Rect::from_min_size(corner, Vec2::splat(SIDE));
                    let face = Size {
                        height: SIDE,
                        ..Size::COMPACT
                    };
                    let face = Face::new(Some(Icon::Sliders), "", Tone::Quiet, face)
                        .said(tr("Options"))
                        .on_art(true);
                    button_in(ui, rect, Id::unique("cover-options"), face, true)
                })
            })
            .inner;
        if let Some(options) = options.filter(Response::clicked) {
            let menu = Dialog::GameMenu {
                host: play.host,
                game: GameTarget::Library {
                    app: play.app,
                    favourite: false,
                },
            };
            self.open_menu(menu, Anchor::Below(options.rect), play.key.clone());
        }
    }
}
