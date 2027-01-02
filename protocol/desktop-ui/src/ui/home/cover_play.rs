//! A press on a game under a stage in the middle, which is Showcase's Home. The game goes on the stage, and the focus to
//! Play there. Where that Play is out of sight, as in all games, one comes on the game's own cover, and the next press starts it.
use super::*;
use crate::ui::safe_area;

/// Play on a cover: its share of the cover's short side, its limits, and how long it takes to come.
const SHARE: f32 = 0.55;
const SIZES: std::ops::RangeInclusive<f32> = 44.0..=72.0;
const SECONDS: f64 = 0.14;
/// How dark the cover is under it.
const DARK: f32 = 0.45;
/// The button for the options, for a finger, and the least between it and Play.
const SIDE: f32 = t::SIZE_TOUCH_MIN;
const INSET: f32 = 4.0;
const APART: f32 = 4.0;
/// How long a mouse is off the card before Play goes: it may cross the edge on its way back.
const AWAY: f64 = 0.5;

/// What a press on Home left.
#[derive(Debug, Default)]
pub(in crate::ui) struct Pressed {
    /// The game with Play on its cover.
    pub(in crate::ui) cover: Option<CoverPlay>,
    /// The card the focus left for the stage's Play, which Back returns to.
    pub(in crate::ui) from: Option<String>,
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
    /// The card with its name under it, and its id.
    card: Rect,
    id: Id,
    since: f64,
    /// A mouse pressed it, and since when that is somewhere else.
    mouse: bool,
    away: Option<f64>,
    /// It was pressed again.
    again: bool,
}

#[cfg(test)]
impl CoverPlay {
    pub(in crate::ui) fn image(&self) -> Rect {
        self.image
    }
}

impl Launcher {
    fn uses_keys(&self) -> bool {
        self.tv || self.input_source != crate::input_source::InputSource::None
    }

    /// Whether a press on a game of this page is for Play, not for the game's page.
    pub(super) fn press_plays(&self) -> bool {
        self.screen == Screen::Home && self.stage_is_center()
    }

    pub(super) fn press_game(
        &mut self,
        card: &Response,
        ui: &Ui,
        item: &CoverItem<'_>,
        image: Rect,
    ) {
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
            card: card.rect.union(image),
            id: card.id,
            since: ctx.input(|i| i.time),
            mouse: !self.uses_keys() && !safe_area::is_touch_device(ctx) && card.contains_pointer(),
            away: None,
            again: false,
        });
    }

    /// Tells where a card was drawn that may have Play on it.
    pub(super) fn drew_cover(&mut self, card: &Response, key: &str, image: Rect) {
        if let Some(play) = self.pressed.cover.as_mut().filter(|play| play.key == key) {
            play.image = image;
            play.pass = card.ctx.cumulative_pass_nr();
            play.card = card.rect.union(image);
            play.id = card.id;
        }
    }

    /// Whether the player is done with Play on this cover: they pressed somewhere else, or their mouse has gone.
    fn left_cover(&self, ctx: &egui::Context, play: &mut CoverPlay) -> bool {
        // The menu of its Options stands over other games.
        if play.again || !matches!(self.dialog, Dialog::None) || egui::Popup::is_any_open(ctx) {
            play.away = None;
            return false;
        }
        let (clicked, pos, hover, now) = ctx.input(|i| {
            let pointer = &i.pointer;
            let (pos, hover) = (pointer.interact_pos(), pointer.hover_pos());
            (pointer.any_click(), pos, hover, i.time)
        });
        let off = |pos: Option<Pos2>| !pos.is_some_and(|pos| play.card.contains(pos));
        if clicked && off(pos) {
            return true;
        }
        if !play.mouse || !off(hover) {
            play.away = None;
            return false;
        }
        let left = AWAY - (now - *play.away.get_or_insert(now));
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        left <= 0.0
    }

    /// The card that Back returns to is only good while the focus is on the stage it was left for.
    fn forget_card(&mut self) {
        let on_stage = |key: &str| key.starts_with("hero-");
        if matches!(self.dialog, Dialog::None)
            && self.restore_key.is_none()
            && !self.walk.at(&self.focused_key).is_none_or(on_stage)
        {
            self.pressed.from = None;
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
        self.forget_card();
        let Some(mut play) = self.pressed.cover.take() else {
            return;
        };
        let left = self.uses_keys()
            && matches!(self.dialog, Dialog::None)
            && self.restore_key.is_none()
            && self.focused_key.as_ref() != Some(&play.key);
        // The focus or the pointer went on, the card is gone, or the page was left.
        if left
            || self.left_cover(&ctx, &mut play)
            || !self.press_plays()
            || play.pass + 2 < ctx.cumulative_pass_nr()
        {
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
        ctx.accesskit_node_builder(play.id, |node| {
            node.set_label(format!("{}, {}", main.label, game.title));
        });
        if ui.is_rect_visible(play.image) {
            let starred = console::is_starred(source, game, &self.favourites);
            self.paint_cover_play(ui, &play, &main, starred);
        }
        self.pressed.cover = Some(play);
    }

    fn paint_cover_play(
        &mut self,
        ui: &mut Ui,
        play: &CoverPlay,
        main: &hero::MainAction,
        starred: bool,
    ) {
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
                let corner = image.right_top() + vec2(-INSET - SIDE, INSET);
                let options = safe_area::is_touch_device(&ctx)
                    .then(|| Rect::from_min_size(corner, Vec2::splat(SIDE)));
                let disc = disc(image, size, options);
                let face = Size {
                    height: size,
                    ..Size::PLAY
                };
                let face = Face::new(Some(main.icon), "", Tone::Primary, face)
                    .said(main.label)
                    .working(main.working);
                // The press is the card's own.
                face_in(ui, disc, Id::unique("cover-play"), face, main.enabled);
                if play.mouse {
                    // The cover's own button for them is under the shade.
                    let dots = covers::dots_rect(image);
                    let over = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_down()));
                    let hovered = over.0.is_some_and(|pos| dots.contains(pos));
                    covers::paint_dots(ui, dots, hovered && over.1, hovered);
                }
                // Keys and a remote have their own for them.
                options.map(|rect| {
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
                    favourite: starred,
                },
            };
            self.open_menu(menu, Anchor::Below(options.rect), play.key.clone());
        }
    }
}

/// Play in the middle of a cover, or as far from there as it takes to stay clear of the `options` in its corner.
fn disc(image: Rect, size: f32, options: Option<Rect>) -> Rect {
    let (mut at, clear) = (image.center(), size / 2.0 + APART);
    if let Some(options) = options.filter(|options| options.distance_to_pos(at) < clear) {
        if image.height() > image.width() {
            at.y = (options.bottom() + clear).min(image.bottom() - size / 2.0);
        } else {
            at.x = (options.left() - clear).max(image.left() + size / 2.0);
        }
    }
    Rect::from_center_size(at, Vec2::splat(size))
}
