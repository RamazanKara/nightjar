//! Home's cinematic full-bleed hero stage: razor-sharp widescreen key art flowing seamlessly
//! behind the floating liquid-glass top chrome, with a left-anchored editorial block (status +
//! storefront pill, bold Figtree-700 title, compact metadata, luminous Ruby primary CTA and at
//! most one frosted second action). Recent games flow cleanly into the leading cover shelf directly
//! beneath the hero rather than crowding the artwork in a side box.

mod art;

use egui::layers::ShapeIdx;
use egui::{Rangef, Shape};

use super::chrome::{capsule_width, danger_capsule, icon_capsule, info_chip, play_button, play_width};
use super::design_tokens as t;
use super::glass;
use super::home::Hero;
use super::pcs::{pc_action, PcAction};
use super::store_badges::{self, StoreKind};
use super::*;

/// Cinematic hero stage vertical height below `PAGE_TOP`: leaves ~42–46% of viewport for vivid
/// full-bleed key art while keeping the leading cover shelf visible above the fold at 720p & 800p.
const STAGE_OF_HEIGHT: f32 = 0.30;
const STAGE_LEAST_H: f32 = 206.0;
const STAGE_MOST_H: f32 = 276.0;
/// Left-anchored editorial copy max width so the right ~55–60% of the hero artwork breathes cleanly.
const EDITORIAL_MAX_W: f32 = 620.0;
const HERO_TITLE_SIZE: f32 = 42.0;
const HERO_TITLE_LINE: f32 = 48.0;
const HERO_PLAY_H: f32 = 48.0;
const HERO_PLAY_MIN_W: f32 = 160.0;
const PILL_H: f32 = 28.0;
const PILL_GAP: f32 = 8.0;
const PILLS_TO_TITLE: f32 = 10.0;
const TITLE_TO_FACTS: f32 = 6.0;
const FACTS_TO_BUTTONS: f32 = 16.0;
/// From the line that says what stops Play to the buttons.
const PROBLEM_GAP: f32 = 8.0;
/// Between Play and the second action: room for the focus ring of each.
const BUTTON_GAP: f32 = 14.0;
/// Under the hero, before the first shelf.
const FOOT: f32 = 10.0;
/// A stage without games: of the room around its line and its way to games, the share above them.
const EMPTY_ABOVE: f32 = 0.45;

/// One item in the leading Continue / Recently played cover shelf beneath the hero.
pub(super) struct RailLine {
    pub key: String,
    pub game: Option<String>,
    pub host: u64,
    pub app: u32,
    pub title: String,
    pub running: bool,
    /// Its game has a cover to ask the PC for.
    pub has_cover: bool,
}

/// What the page keeps for the hero's art: a slot painted before anything else on the page, and
/// where the page starts, which is where the art starts.
#[derive(Clone, Copy)]
pub(super) struct Under {
    pub slot: ShapeIdx,
    pub page_top: f32,
}

/// Where the stage's parts stand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Placed {
    /// The centred stage across and down to the buttons' foot.
    pub stage: Rect,
    /// The interactive hero header region (`Id::unique("hero-cover")`, opens Game Detail).
    pub header: Rect,
    /// Horizontal span of the left-anchored editorial copy and buttons.
    pub words: Rangef,
}

/// The hero stage height below `PAGE_TOP` for a window `window_h` tall.
pub(in crate::ui) fn stage_height(window_h: f32) -> f32 {
    (window_h * STAGE_OF_HEIGHT).clamp(STAGE_LEAST_H, STAGE_MOST_H).floor()
}

/// Places the cinematic hero stage on `page` within `window`.
pub(in crate::ui) fn place(page: Rect, window: Rect) -> Placed {
    let stage_w = page.width().min(t::LAYOUT_STAGE_MAX_WIDTH);
    let left = page.center().x - stage_w / 2.0;
    let height = stage_height(window.height());
    let stage = Rect::from_min_size(pos2(left, page.top()), vec2(stage_w, height));
    let words_w = (stage_w * 0.56).clamp(380.0_f32.min(stage_w), EDITORIAL_MAX_W).min(stage_w);
    let header_h = PILL_H + PILLS_TO_TITLE + HERO_TITLE_LINE + TITLE_TO_FACTS + t::TYPE_BODY_LINE;
    let header_bottom = stage.bottom() - HERO_PLAY_H - FACTS_TO_BUTTONS;
    let header = Rect::from_min_max(
        pos2(stage.left(), (header_bottom - header_h).max(stage.top())),
        pos2(stage.left() + words_w, header_bottom.max(stage.top() + 40.0)),
    );
    Placed {
        stage,
        header,
        words: Rangef::new(stage.left(), stage.left() + words_w),
    }
}

/// The one quiet action beside Play: Try again while something stops Play, else Quit game while the
/// game runs, else the star. The game's menu (F2, More, a right click) holds the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Second {
    Retry,
    End,
    Star,
    None,
}

pub(in crate::ui) fn second_action(away: bool, problem: bool, ends: bool, star: bool) -> Second {
    if !away && problem {
        Second::Retry
    } else if ends {
        Second::End
    } else if star {
        Second::Star
    } else {
        Second::None
    }
}

/// The ink of the facts line. By night the fainter label colour keeps 4.5:1 over the brightest the
/// ambient and the art may be; by day the ambient is only washed toward the page, so the line takes
/// the full label colour.
pub(in crate::ui) fn facts_ink() -> Color32 {
    if look() == Look::Day { *ON_SURFACE } else { *ON_SURFACE_VARIANT }
}

/// Formats a positive play time in minutes concisely using existing localized units ("45 min", "2.5 h", "42 h").
pub(in crate::ui) fn format_playtime(minutes: u64) -> Option<String> {
    if minutes == 0 {
        return None;
    }
    if minutes < 60 {
        return Some(trf("{} min", &[&minutes.to_string()]));
    }
    let hours = if minutes >= 600 || minutes.is_multiple_of(60) {
        ((minutes + 30) / 60).to_string()
    } else {
        let rounded = ((minutes as f64 / 60.0) * 10.0).round() / 10.0;
        if (rounded - rounded.round()).abs() < 0.05 {
            (rounded.round() as u64).to_string()
        } else {
            format!("{rounded:.1}")
        }
    };
    Some(trf("{} h", &[&hours]))
}

/// Compact metadata under the hero title: PC name, cached genres (up to two), play time, and recency.
fn played_line(
    entry: Option<&console::Entry>,
    sources: &[Source<'_>],
    recents: &[crate::config::Recent],
    game: Option<&rubylight_native_api::library::Game>,
    source: Option<&Source<'_>>,
    hosts: &crate::hosts_model::Hosts,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(game) = game {
        let store_ref = game.store.as_ref().map(|s| (s.source.as_str(), s.id.as_str()));
        let looked_up = crate::hosts::game_of(&game.title, game.game_id.as_deref(), store_ref);
        let facts_key = nightjar_policy::game_info::names::key(&looked_up.name, looked_up.steam);
        if let Some(facts) = hosts.facts(&facts_key) {
            if let Some(year) = facts.release_year {
                parts.push(year.to_string());
            }
            for genre in facts.genres.iter().take(2).filter(|g| !g.is_empty()) {
                parts.push(genre.clone());
            }
        }
        let minutes = source
            .and_then(|s| s.playtime_minutes)
            .and_then(|m| m.get(&game.install_id).copied())
            .filter(|&m| m > 0)
            .or_else(|| {
                entry.and_then(|e| {
                    e.copies
                        .iter()
                        .filter_map(|c| {
                            sources
                                .iter()
                                .find(|s| s.id == c.host)
                                .and_then(|s| s.playtime_minutes)
                                .and_then(|m| m.get(&c.install_id).copied())
                        })
                        .max()
                })
            });
        if let Some(text) = minutes.and_then(format_playtime) {
            parts.push(text);
        }
    }
    if parts.is_empty() {
        let played = entry
            .map(|e| {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                console::list_line(e, console::last_played(e, sources, recents), now)
            })
            .unwrap_or_default();
        if !played.is_empty() {
            parts.push(played);
        }
    }
    parts.join(" · ")
}

/// Draws the frosted store badge pill above the hero title.
fn hero_store_pill(ui: &Ui, left: f32, center_y: f32, kind: StoreKind, label: &str) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), semibold(t::TYPE_SUB_SIZE), *ON_SURFACE);
    let w = 10.0 + 14.0 + 6.0 + galley.size().x + 12.0;
    let rect = Rect::from_min_size(pos2(left, center_y - PILL_H / 2.0), vec2(w, PILL_H));
    let mut out = Vec::new();
    glass::control(&mut out, ui.ctx(), rect, PILL_H / 2.0);
    ui.painter().extend(out);
    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + 10.0 + 7.0, rect.center().y),
        Vec2::splat(14.0),
    );
    store_badges::paint_glyph(ui.painter(), icon_rect, kind, *ON_SURFACE);
    ui.painter().galley(
        pos2(icon_rect.right() + 6.0, rect.center().y - galley.size().y / 2.0),
        galley,
        *ON_SURFACE,
    );
    rect.width()
}

/// The title on one line in Figtree Bold with a subtle drop shadow for razor-sharp contrast over key art.
fn hero_title(ui: &Ui, left: f32, top: f32, width: f32, title: &str) -> Rect {
    let format = egui::TextFormat {
        font_id: bold(HERO_TITLE_SIZE),
        color: *ON_SURFACE,
        extra_letter_spacing: t::TYPE_HERO_TRACK,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(title.to_owned(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(40.0));
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    let pos = pos2(left, top + (HERO_TITLE_LINE - size.y) / 2.0);
    if look() != Look::Day && !high_contrast() {
        let shadow_fmt = egui::TextFormat {
            font_id: bold(HERO_TITLE_SIZE),
            color: Color32::from_black_alpha(132),
            extra_letter_spacing: t::TYPE_HERO_TRACK,
            ..Default::default()
        };
        let mut shadow_job = egui::text::LayoutJob::single_section(title.to_owned(), shadow_fmt);
        shadow_job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(40.0));
        let shadow = ui.painter().layout_job(shadow_job);
        ui.painter().galley(pos + vec2(0.0, 2.0), shadow, Color32::from_black_alpha(132));
    }
    ui.painter().galley(pos, galley, *ON_SURFACE);
    Rect::from_min_size(pos, size)
}

/// The one compact metadata line under the title: PC name, release year, genres, playtime.
fn facts_line(ui: &Ui, left: f32, top: f32, width: f32, rest: &[&str]) {
    let ink = facts_ink();
    let middle = top + t::TYPE_BODY_LINE / 2.0;
    let plain = |font: egui::FontId, color: Color32| egui::TextFormat {
        font_id: font,
        color,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    let parts: Vec<&str> = rest.iter().copied().filter(|part| !part.is_empty()).collect();
    job.append(&parts.join(" · "), 0.0, plain(regular(t::TYPE_BODY_SIZE), ink));
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(24.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(left, middle - galley.size().y / 2.0), galley, ink);
}

impl Launcher {
    /// The cinematic hero stage for `hero`. `first` goes to Play when it can start,
    /// else to the second action, else to the first shelf cover.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn hero_stage(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        hero: &Hero,
        entry: Option<&console::Entry>,
        under: Under,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        let window = ui.ctx().content_rect();
        let page = ui.available_rect_before_wrap();
        let at = place(page, window);
        let _ = ui.allocate_exact_size(vec2(page.width(), at.stage.height() + FOOT), Sense::hover());
        let source = sources.iter().find(|s| s.id == hero.host);
        let game = source
            .and_then(|s| s.library)
            .and_then(|l| l.games.iter().find(|g| g.app_id == hero.app));
        let has_cover = game.is_some_and(|g| g.artwork.cover.is_some());
        // Request wide hero art whenever host advertises hero artwork OR SteamGridDB art is enabled
        // (works offline too so cached hero textures land immediately).
        request_hero_art(view, hero.host, hero.app, commands);
        // Full-bleed hero banner extends behind floating chrome from y = page_top down past the
        // hero foot so the obsidian dissolve melts seamlessly into the cover shelves below.
        let art_stage = Rect::from_x_y_ranges(
            at.stage.x_range(),
            under.page_top..=at.stage.bottom() + FOOT + 48.0,
        );
        let art = self.hero_art(ui.ctx(), view, hero, has_cover, art_stage, window);
        ui.painter().set(under.slot, Shape::Vec(art));

        let played = played_line(entry, sources, &self.recents, game, source, view.hosts);
        let detail_rect = match (view.hosts.get(hero.host), source, game) {
            (Some(host), Some(source), Some(game)) => {
                self.hero_words(ui, host, source, game, &played, &at, first, commands)
            }
            (host, ..) => {
                let pc = host.map_or("", |h| h.display_name());
                let width = at.words.max - at.words.min;
                let facts_y = at.stage.bottom() - t::TYPE_BODY_LINE;
                facts_line(ui, at.words.min, facts_y, width, &[pc, played.as_str()]);
                let title_r = hero_title(
                    ui,
                    at.words.min,
                    facts_y - TITLE_TO_FACTS - HERO_TITLE_LINE,
                    width,
                    &hero.title,
                );
                Rect::from_min_max(
                    pos2(at.words.min, title_r.top()),
                    pos2((title_r.right() + 24.0).min(at.words.max), facts_y + t::TYPE_BODY_LINE),
                )
            }
        };
        // Clicking the hero title/header opens Game Detail; right-click opens its context menu.
        // Tab walks Play -> second action -> hero header (`hero-cover`) -> leading shelf.
        let detail = ui.interact(detail_rect, Id::unique("hero-cover"), Sense::click());
        detail.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hero.title.clone()));
        if detail.has_focus() {
            let mut out = Vec::new();
            glass::focus(&mut out, ui.ctx(), detail_rect.expand2(vec2(8.0, 4.0)), 12.0, false);
            ui.painter().extend(out);
        }
        self.focus_item(&detail, "hero-cover", false);
        if detail.clicked() {
            self.open(Screen::Game {
                host: hero.host,
                app: hero.app,
            });
        }
        if let Some(anchor) = menu_request(ui, &detail, None) {
            let target = GameTarget::Library {
                app: hero.app,
                favourite: false,
            };
            self.open_menu(
                Dialog::GameMenu {
                    host: hero.host,
                    game: target,
                },
                anchor,
                "hero-cover".into(),
            );
        }
        if has_cover {
            request_cover(ui, view, hero.host, hero.app, &detail, commands);
        }
        #[cfg(test)]
        ui.ctx().data_mut(|d| {
            let mut placed = at;
            placed.header = detail_rect;
            d.insert_temp(placed_id(), placed);
        });
    }

    /// Crisp full-bleed widescreen key art behind the hero: priority is SteamGridDB / host hero
    /// art, then a crisp upper-third focal crop of the cover art, then the tile gradient when no
    /// artwork exists.
    fn hero_art(
        &self,
        ctx: &egui::Context,
        view: &View<'_>,
        hero: &Hero,
        has_cover: bool,
        stage: Rect,
        window: Rect,
    ) -> Vec<Shape> {
        let look = look();
        let host = view.hosts.list.iter().find(|h| h.id == hero.host);
        let app_i32 = hero.app as i32;
        let host_hero = host.and_then(|h| h.hero_art.get(&app_i32));
        let source = match host_hero {
            Some(Art::Ready(texture)) => {
                crate::hosts::cover_used(ctx, texture);
                Some(art::Source::Hero(texture.id(), texture.size_vec2()))
            }
            _ => match shown_cover_art(view, hero.host, hero.app, has_cover) {
                Some(Art::Ready(texture)) => {
                    crate::hosts::cover_used(ctx, texture);
                    Some(art::Source::Hero(texture.id(), texture.size_vec2()))
                }
                Some(Art::Missing) | None => {
                    let pair = nightjar_policy::tile::tile_pair(
                        nightjar_policy::tile::title_hash(&hero.title),
                    );
                    let (top, bottom) = super::cards::tile_colors(pair);
                    Some(art::Source::Tile(top, bottom))
                }
                Some(Art::Loading | Art::Dropped) => None,
            },
        };
        let seconds = if spring::motion(ctx) {
            t::MOTION_AMBIENT_MS as f32 / 1000.0
        } else {
            0.0
        };
        let shown = ctx.animate_bool_with_time(
            Id::unique(("hero-art", hero.host, hero.app)),
            source.is_some(),
            seconds,
        );
        #[cfg(test)]
        ctx.data_mut(|d| {
            d.insert_temp(
                art_id(),
                source.as_ref().map(|s| matches!(s, art::Source::Tile(..))),
            )
        });
        match source {
            Some(art::Source::Hero(texture, size)) if art::sharp_hero(size) => {
                let banner = Rect::from_min_max(
                    pos2(window.left(), stage.top()),
                    pos2(window.right(), stage.bottom()),
                );
                art::hero_banner_shapes(banner, texture, size, look, shown, false)
            }
            // Portrait art: its baked blurred wash masked in the art rect, never a full-bleed
            // slice of the cover; with no wash registered the page's ambient carries it.
            Some(art::Source::Hero(texture, size)) => {
                let ambient_id = host.and_then(|h| h.ambient.get(&app_i32)).map(|t| t.id());
                match crate::ambient::hero_wash_texture(
                    ctx,
                    &format!("hero-wash-{texture:?}"),
                    texture,
                    ambient_id,
                    None,
                    look == Look::Day,
                ) {
                    Some(wash) => art::shapes(
                        &art::place(stage, window),
                        &art::Source::Wash(wash.id(), wash.size_vec2()),
                        look,
                        shown,
                    ),
                    None => Vec::new(),
                }
            }
            Some(source) => art::shapes(&art::place(stage, window), &source, look, shown),
            None => Vec::new(),
        }
    }

    /// Left-anchored editorial block: frosted status + store pill, bold Figtree title, compact
    /// metadata line, optional problem note, Ruby primary CTA + at most one frosted second action.
    /// Returns the interactive title/metadata rect used to open Game Detail.
    #[allow(clippy::too_many_arguments)]
    fn hero_words(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        played: &str,
        at: &Placed,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) -> Rect {
        let (left, width) = (at.words.min, at.words.max - at.words.min);
        let state = self.play_state(host, source, game);
        let buttons_y = at.stage.bottom() - HERO_PLAY_H;
        // What stops Play stands above the buttons, as on the game's page; the words above it rise.
        let problem = state.list_problem(host);
        let mut above = buttons_y;
        if let Some(why) = &problem {
            let line = ui.painter().layout(why.clone(), regular(t::TYPE_SUB_SIZE), *ERROR, width);
            above -= PROBLEM_GAP + line.size().y;
            ui.painter().galley(pos2(left, above), line, *ERROR);
        }
        let facts_y = above - FACTS_TO_BUTTONS - t::TYPE_BODY_LINE;
        facts_line(ui, left, facts_y, width, &[host.display_name(), played]);

        let title_y = facts_y - TITLE_TO_FACTS - HERO_TITLE_LINE;
        let title_rect = hero_title(ui, left, title_y, width, &game.title);

        // Frosted status & storefront pills floating cleanly above the bold hero title.
        let pills_mid = title_y - PILLS_TO_TITLE - PILL_H / 2.0;
        let mut px = left;
        match state.detail.state {
            GameState::Running => {
                px += info_chip(ui, px, pills_mid, Some(*OK), tr("Running")) + PILL_GAP;
            }
            GameState::Suspended => {
                px += info_chip(ui, px, pills_mid, Some(*WARN), tr("Suspended")) + PILL_GAP;
            }
            GameState::Idle => {}
        }
        let store_key = game.store.as_ref().map(|s| s.source.as_str());
        if let Some(store_name) = game
            .store
            .as_ref()
            .map(|s| console::store_name(&s.source, &s.name))
            .filter(|n| !n.is_empty())
        {
            px += hero_store_pill(ui, px, pills_mid, StoreKind::from_key(store_key), &store_name) + PILL_GAP;
        }
        let _ = px;

        // Play starts from the PC's app list: read it while the player is here, not on the press.
        if state.detail.can_start && matches!(host.apps, Apps::NotLoaded) {
            commands.push(Command::LoadApps(host.id));
        }
        let away = host.reach == Reach::Offline || (host.reach == Reach::Online && !host.paired());
        let (label, icon, enabled, working, away_action) = if away {
            let action = pc_action(host);
            let icon = match action {
                PcAction::Pair => Icon::Lock,
                other => other.icon().unwrap_or(Icon::Refresh),
            };
            (action.words(), icon, true, false, Some(action))
        } else {
            let label = if state.resumes { tr("Resume") } else { tr("Play") };
            (
                label,
                Icon::Play,
                state.could_play(host),
                self.playing_soon(host.id, game.app_id),
                None,
            )
        };
        let play_w = play_width(ui, label).max(HERO_PLAY_MIN_W);
        let play_rect = Rect::from_min_size(pos2(left, buttons_y), vec2(play_w, HERO_PLAY_H));
        let play = play_button(ui, play_rect, Id::unique("hero-play"), icon, label, enabled, working);
        let play_first = *first && enabled;
        if play_first {
            *first = false;
        }
        self.focus_item(&play, "hero-play", play_first);
        if play.clicked() {
            match away_action {
                Some(action) => commands.push(action.command(host.id)),
                None => self.press_play(host, game, &state, commands),
            }
        }
        let target = GameTarget::Library {
            app: game.app_id,
            favourite: false,
        };
        if away_action.is_none() {
            let go = if state.resumes { en("Resume") } else { en("Play") };
            if let Some(anchor) = menu_request_going(ui, &play, None, go) {
                self.open_menu(
                    Dialog::GameMenu {
                        host: host.id,
                        game: target,
                    },
                    anchor,
                    "hero-play".into(),
                );
            }
        }
        let star = console::favourite_of(source, game);
        let next = pos2(play_rect.right() + BUTTON_GAP, buttons_y);
        match second_action(away, problem.is_some(), state.detail.end != EndAction::None, star.is_some()) {
            Second::Retry => {
                let rect = Rect::from_min_size(next, vec2(capsule_width(ui, tr("Try again")), HERO_PLAY_H));
                self.list_retry(ui, rect, "hero-retry", std::mem::take(first), host.id, commands);
            }
            Second::End => {
                let closing = host.native.acting;
                let label = tr("Quit game");
                let rect = Rect::from_min_size(next, vec2(capsule_width(ui, label), HERO_PLAY_H));
                let end = danger_capsule(ui, rect, Id::unique("hero-end"), Icon::Power, label, label, !closing);
                let end_first = !closing && std::mem::take(first);
                self.focus_item(&end, "hero-end", end_first);
                if let Some(anchor) = menu_request_going(ui, &end, None, en("Quit game")) {
                    self.open_menu(
                        Dialog::GameMenu {
                            host: host.id,
                            game: target,
                        },
                        anchor,
                        "hero-end".into(),
                    );
                }
                if end.clicked() {
                    self.press_end(host, game, &state);
                }
            }
            Second::Star => {
                let starred = console::is_starred(source, game, &self.favourites);
                let (said, going) = if starred {
                    (tr("Remove from favourites"), en("Remove from favourites"))
                } else {
                    (tr("Add to favourites"), en("Add to favourites"))
                };
                let glyph = if starred { Icon::StarOn } else { Icon::Star };
                let rect = Rect::from_min_size(next, Vec2::splat(HERO_PLAY_H));
                let r = icon_capsule(ui, rect, Id::unique("hero-star"), glyph, said, true);
                let star_first = std::mem::take(first);
                self.focus_item(&r, "hero-star", star_first);
                if let Some(anchor) = menu_request_going(ui, &r, None, going) {
                    self.open_menu(
                        Dialog::GameMenu {
                            host: host.id,
                            game: target,
                        },
                        anchor,
                        "hero-star".into(),
                    );
                }
                if r.clicked()
                    && let Some(star) = star
                {
                    commands.push(Command::ToggleFavourite(star));
                }
            }
            Second::None => {}
        }

        Rect::from_min_max(
            pos2(left, (title_rect.top() - 4.0).max(at.stage.top())),
            pos2((title_rect.right() + 20.0).min(at.words.max), facts_y + t::TYPE_BODY_LINE),
        )
    }

    /// No games at all: the dark stage and one line, with the way to games under it.
    pub(super) fn empty_stage(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let window = ui.ctx().content_rect();
        let page = ui.available_rect_before_wrap();
        let stage_w = page.width().min(t::LAYOUT_STAGE_MAX_WIDTH);
        let height = stage_height(window.height());
        let (block, _) = ui.allocate_exact_size(vec2(page.width(), height + FOOT), Sense::hover());
        let ink = *ON_SURFACE_VARIANT;
        let words = tr("No games to show yet. They appear here once a PC that shares its game library is online.");
        let mut job = egui::text::LayoutJob::simple(
            words.to_owned(),
            regular(t::TYPE_HEADLINE_SIZE),
            ink,
            stage_w.min(t::LAYOUT_SETTINGS_MAX_WIDTH),
        );
        job.halign = Align::Center;
        let line = ui.painter().layout_job(job);
        let line_h = line.size().y;
        let top = block.top()
            + ((height - line_h - 2.0 * space::S - CONTROL_HEIGHT) * EMPTY_ABOVE).max(0.0);
        ui.painter().galley(pos2(block.center().x, top), line, ink);
        let way = Rect::from_min_max(pos2(block.left(), top + line_h + space::S), block.right_bottom());
        ui.scope_builder(
            UiBuilder::new().max_rect(way).layout(Layout::top_down(Align::Center)),
            |ui| self.empty_library_way(ui, view, commands),
        );
        let rest = block.bottom() - ui.cursor().top();
        if rest > 0.0 {
            ui.add_space(rest);
        }
    }
}

pub(in crate::ui) use art::hero_banner_shapes;

/// Requests wide hero art for `app` on `host` whenever the library advertises `artwork.hero` OR
/// SteamGridDB art lookup is configured — even while the host is offline so cached hero art loads.
pub(in crate::ui) fn request_hero_art(view: &View<'_>, host: u64, app: u32, commands: &mut Vec<Command>) {
    let Some(pc) = view.hosts.get(host) else {
        return;
    };
    if !pc.has_hero_artwork(app) && !view.hosts.art_offered() {
        return;
    }
    let version = pc.cover_version(app as i32);
    if pc.hero_art_wanted(app as i32, version) {
        commands.push(Command::RequestHeroArt {
            host,
            app: app as i32,
            version: version.to_owned(),
        });
    }
}

#[cfg(test)]
fn placed_id() -> Id {
    Id::unique("hero-stage-placed")
}

#[cfg(test)]
fn art_id() -> Id {
    Id::unique("hero-stage-art")
}

/// Where the last frame placed the stage, for a test.
#[cfg(test)]
pub(in crate::ui) fn placed(ctx: &egui::Context) -> Option<Placed> {
    ctx.data(|d| d.get_temp(placed_id()))
}

/// What the last frame laid behind the hero, for a test: the tile's gradient (true), the cover
/// (false), or nothing.
#[cfg(test)]
pub(in crate::ui) fn art_drawn(ctx: &egui::Context) -> Option<bool> {
    ctx.data(|d| d.get_temp::<Option<bool>>(art_id())).flatten()
}

#[cfg(test)]
pub(in crate::ui) use art::{day_wash, held, luminance, night_hold};

#[cfg(test)]
mod playtime_tests {
    use super::format_playtime;

    #[test]
    fn format_playtime_covers_minutes_tenths_and_whole_hours() {
        assert_eq!(format_playtime(0), None);
        assert_eq!(format_playtime(45).as_deref(), Some("45 min"));
        assert_eq!(format_playtime(60).as_deref(), Some("1 h"));
        assert_eq!(format_playtime(90).as_deref(), Some("1.5 h"));
        assert_eq!(format_playtime(150).as_deref(), Some("2.5 h"));
        assert_eq!(format_playtime(600).as_deref(), Some("10 h"));
        assert_eq!(format_playtime(2520).as_deref(), Some("42 h"));
    }
}
