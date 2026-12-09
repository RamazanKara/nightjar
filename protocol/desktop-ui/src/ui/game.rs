//! A game's page: its cover glowing in its own ambient, the state and store over a large title, the
//! PC's line, the one moon button with Favourite and Quit game, and a few rows on the art.

use super::chrome::{capsule_width, control_capsule, danger_capsule, icon_capsule, info_chip, play_button, play_width};
use super::design_tokens as t;
use super::dialogs::hide_keys_of;
use super::game_detail_cards;
use super::hero_stage;
use super::pcs::{pc_action, pc_line_of, PcAction, PcLine};
use super::store_badges::{self, StoreKind};
use super::*;
use super::{glass, spring};
use egui::Shape;

/// Compact Game Detail cover metrics (kept for layout regression tests).
#[cfg(test)]
const COVER_SHARE: f32 = 0.22;
#[cfg(test)]
const COVER_MIN_W: f32 = 144.0;
/// The widest any cover is drawn on Game Detail (kept compact while preserving cache tier export).
#[cfg(test)]
pub(super) const COVER_MAX_W: f32 = crate::hosts::COVER_POINTS[0];
#[cfg(test)]
const DETAIL_COVER_MAX_W: f32 = 248.0;
#[cfg(test)]
const COVER_FOOT: f32 = 40.0;
/// The glow of the cover's colour and the dark shadow under it.
const GLOW_BLUR: f32 = 90.0;
const SHADOW_Y: f32 = 22.0;
const SHADOW_BLUR: f32 = 54.0;
/// Between cover and column, as a share of the page and at most.
#[cfg(test)]
const GAP_SHARE: f32 = 0.034;
#[cfg(test)]
const GAP_LEAST: f32 = 22.0;
#[cfg(test)]
const GAP_MOST: f32 = 40.0;
/// Under this width the column moves below the cover.
#[cfg(test)]
const COLUMN_LEAST: f32 = 400.0;
const COLUMN_MOST: f32 = 820.0;
const CHIP_H: f32 = 30.0;
const TITLE_LEAST: f32 = 28.0;
const TITLE_MOST: f32 = 36.0;
const TITLE_PER_WIDTH: f32 = 0.085;
const PLAY_H: f32 = 52.0;
const PLAY_LEAST_W: f32 = 196.0;
const CAPSULE_H: f32 = 48.0;
const BUTTON_GAP: f32 = 12.0;
const ROW_PAD: f32 = 18.0;
const ROW_V_PAD: f32 = 11.0;
const SWITCH: Vec2 = vec2(46.0, 28.0);
const THUMB_R: f32 = 11.0;
const SWITCH_TUNE: spring::Tune = spring::Tune {
    stiffness: t::MOTION_SWITCH_STIFFNESS,
    ratio: t::MOTION_SWITCH_RATIO,
};

/// Where a game's page puts its cover and its column in `width` from `top_left`, with the window's
/// foot at `bottom`.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GameLayout {
    pub cover: Rect,
    pub column: Rect,
}

#[cfg(test)]
pub(super) fn game_layout(top_left: Pos2, width: f32, bottom: f32) -> GameLayout {
    let tall = ((bottom - top_left.y - COVER_FOOT) / 1.5).max(COVER_MIN_W);
    let cover_w = (width * COVER_SHARE)
        .clamp(COVER_MIN_W, DETAIL_COVER_MAX_W.min(COVER_MAX_W))
        .min(tall)
        .floor();
    let cover = Rect::from_min_size(top_left, vec2(cover_w, (cover_w * 1.5).floor()));
    let gap = (width * GAP_SHARE).clamp(GAP_LEAST, GAP_MOST);
    let beside = width - cover_w - gap;
    let column = if beside >= COLUMN_LEAST {
        Rect::from_min_max(
            pos2(cover.right() + gap, cover.top()),
            pos2(cover.right() + gap + beside.min(COLUMN_MOST), f32::INFINITY),
        )
    } else {
        Rect::from_min_max(
            pos2(top_left.x, cover.bottom() + gap),
            pos2(top_left.x + width, f32::INFINITY),
        )
    };
    GameLayout { cover, column }
}

/// What a row on the art does when chosen.
enum RowAct {
    Settings(nightjar_policy::http::App),
    QuitOnLeave {
        uuid: String,
        id: i32,
        on: bool,
    },
    Hide {
        games: Vec<crate::config::Favourite>,
        on: bool,
    },
    InputOnly {
        app: i32,
        resume: bool,
    },
    Copy {
        host: u64,
        app: u32,
    },
    /// The profile the next stream uses: a list of the profiles, or, when the network's rule picks
    /// the profile (`decided`), the Profiles page where the rules are.
    Profile {
        decided: bool,
    },
    /// Frame generation in library app `game`: on, and whether the PC's notice was accepted.
    Neural {
        game: u32,
        on: bool,
        accepted: bool,
    },
    /// Settings' Controller section, the controller editor every game shares.
    ControllerEditor,
    Nothing,
}

/// One row of the group on the art. A row with a switch has it from its `act`.
struct ArtRow {
    key: String,
    label: String,
    /// The line under the label, with its ink, and what a pointer or a screen reader gets if it is cut.
    sub: Option<(String, Color32)>,
    said: Option<String>,
    /// The line under the label wraps, all of it shown, instead of being cut to one line.
    wrap: bool,
    enabled: bool,
    act: RowAct,
}

impl ArtRow {
    fn switch(&self) -> Option<bool> {
        match self.act {
            RowAct::QuitOnLeave { on, .. }
            | RowAct::Hide { on, .. }
            | RowAct::Neural { on, .. } => Some(on),
            _ => None,
        }
    }
}

/// The PC lists Neural Rendering's frame generation for this device.
fn offers_neural(host: &Host) -> bool {
    host.info.as_ref().is_some_and(|info| {
        info.capabilities
            .has(nightjar_policy::http::Feature::NeuralFrameGeneration)
    })
}

impl Launcher {
    /// The frame generation row: its switch, and the line that says why it can't change, what
    /// the PC is doing, what turning it on replaces, or what it is for.
    fn neural_row(&self, host: &Host, game: u32) -> ArtRow {
        use crate::neural_page::{
            configurable, installed_text, job_text, switch_text, with_gpu_note,
        };
        let open = self.neural.state_for(host.id, game);
        let state = open.and_then(|open| open.state.as_ref());
        let switch = state.and_then(|state| state.frame_generation());
        let busy = open.is_some_and(|open| open.writing) || state.is_some_and(|s| s.working());
        let failure = self.neural.failure_for(host.id, game).map(str::to_owned);
        let (line, ink) = if let Some(error) =
            failure.or_else(|| open.and_then(|o| o.error.clone()))
        {
            (error, *ERROR)
        } else if let Some(job) = state.and_then(job_text) {
            let failed = state
                .and_then(|s| s.job.as_ref())
                .is_some_and(|job| job.phase == nightjar_policy::http::NeuralPhase::Failed);
            (job, if failed { *ERROR } else { *ON_SURFACE_VARIANT })
        } else if let Some(switch) = switch.filter(|s| !configurable(s)) {
            (switch_text(switch), *ON_SURFACE_VARIANT)
        } else if let Some(installed) = state.and_then(installed_text) {
            (with_gpu_note(state, installed), *ON_SURFACE_VARIANT)
        } else if state.is_some_and(|s| s.replaces_earlier_upscaling)
            && !switch.is_some_and(|s| s.on)
        {
            (
                with_gpu_note(
                    state,
                    tr("Turning it on removes the earlier neural upscaling from the game’s folder first.").to_owned(),
                ),
                *ON_SURFACE_VARIANT,
            )
        } else if state.is_none() {
            (tr("Loading…").to_owned(), *ON_SURFACE_VARIANT)
        } else if switch.is_none() {
            (
                tr("The PC offers no frame generation for this game.").to_owned(),
                *ON_SURFACE_VARIANT,
            )
        } else {
            (
                with_gpu_note(
                    state,
                    tr("Frame generation for games that offer DLSS frame generation, through a mod the PC puts in the game’s folder and takes out again: turn on DLSS frame generation in the game, and this takes its place. Leave it off for online games: one may treat a mod as cheating.").to_owned(),
                ),
                *ON_SURFACE_VARIANT,
            )
        };
        ArtRow {
            key: "neural".into(),
            label: tr("Frame generation").to_owned(),
            sub: Some((line, ink)),
            said: None,
            // What it is for and why it can't change are sentences a player reads whole.
            wrap: true,
            enabled: switch.is_some_and(configurable) && !busy,
            act: match switch {
                Some(switch) => RowAct::Neural {
                    game,
                    on: switch.on,
                    accepted: state.is_some_and(|s| s.accepted),
                },
                None => RowAct::Nothing,
            },
        }
    }
}

fn detail_card_data(facts: &nightjar_policy::game_info::cache::Facts) -> game_detail_cards::DetailCardData<'static> {
    use nightjar_policy::game_info::library::hours;
    let member_count = facts
        .rating_count
        .filter(|&c| c > 0)
        .map(|c| trf("{} ratings", &[&game_detail_cards::format_count(c)]));
    let critic_count = facts
        .aggregated_rating_count
        .filter(|&c| c > 0)
        .map(|c| trf("{} reviews", &[&game_detail_cards::format_count(c)]));
    let publisher_name = facts
        .publisher
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut spec_rows = Vec::new();
    if let Some(year) = facts.release_year {
        spec_rows.push((tr("Released").to_owned(), year.to_string()));
    }
    if !facts.genres.is_empty() {
        spec_rows.push((tr("Genres").to_owned(), facts.genres.join(" · ")));
    }
    if !facts.themes.is_empty() {
        spec_rows.push((tr("Themes").to_owned(), facts.themes.join(" · ")));
    }
    let times: Vec<String> = [
        (en("Story"), facts.hastily),
        (en("Story + extras"), facts.normally),
        (en("Everything"), facts.completely),
    ]
    .into_iter()
    .filter_map(|(label, seconds)| Some(format!("{} {}", tr(label), trf("{} h", &[&hours(seconds)?]))))
    .collect();
    if !times.is_empty() {
        spec_rows.push((tr("Time to beat").to_owned(), times.join(" · ")));
    }
    game_detail_cards::DetailCardData {
        more_details: tr("More details"),
        rating_title: tr("Rating"),
        member_label: tr("Member rating"),
        member_count,
        critic_label: tr("Critic rating"),
        critic_count,
        publisher_label: tr("Publisher"),
        publisher_name,
        spec_rows,
    }
}

fn title_galley(ui: &Ui, title: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    title_galley_color(ui, title, width, *ON_SURFACE)
}

fn title_galley_color(
    ui: &Ui,
    title: &str,
    width: f32,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    let size = (width * TITLE_PER_WIDTH).clamp(TITLE_LEAST, TITLE_MOST);
    let format = egui::TextFormat {
        font_id: bold(size),
        color,
        extra_letter_spacing: t::TYPE_HERO_TRACK,
        line_height: Some((size * 1.08).round()),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(title.to_owned(), format);
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 2,
        break_anywhere: false,
        overflow_character: Some('\u{2026}'),
    };
    ui.painter().layout_job(job)
}

impl Launcher {
    pub(super) fn game(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host_id: u64,
        app_id: u32,
        commands: &mut Vec<Command>,
    ) {
        let Some(host) = view.hosts.get(host_id) else {
            self.leave();
            return;
        };
        let sources: Vec<Source> = view.hosts.list.iter().map(Source::of).collect();
        let source = sources
            .iter()
            .find(|s| s.id == host_id)
            .expect("source of a listed host");
        let Some(game) = source
            .library
            .and_then(|l| l.games.iter().find(|g| g.app_id == app_id))
        else {
            ui.label(
                RichText::new(tr("This game is no longer in the PC’s library."))
                    .font(semibold(t::TYPE_SECTION_SIZE))
                    .color(ON_SURFACE),
            );
            return;
        };
        let state = self.play_state(host, source, game);
        // Neural Rendering reads the PC while the page is open, if the PC offers it.
        if offers_neural(host) && self.neural.wanted(host_id, app_id) {
            commands.push(Command::Neural {
                host: host_id,
                game: app_id,
                app: game.install_id.clone(),
            });
        }
        // Play starts from the PC's app list: read it while the player is here, not on the press.
        if state.detail.can_start && matches!(host.apps, Apps::NotLoaded) {
            commands.push(Command::LoadApps(host_id));
        }
        let has_cover = game.artwork.cover.is_some();
        // Always check hero art (works offline from disk cache and via SteamGridDB when offered).
        hero_stage::request_hero_art(view, host_id, app_id, commands);

        let ctx = ui.ctx().clone();
        let window = ctx.content_rect();
        let width = ui.available_width();
        let origin = ui.cursor().min;

        // Unobstructed full-bleed sharp hero art banner spanning the upper ~48% of the viewport
        // with a silky obsidian bottom dissolve and zero horizontal seam.
        let art = shown_cover_art(view, host_id, app_id, has_cover);
        let banner_tex = match host.hero_art.get(&(app_id as i32)) {
            Some(Art::Ready(tex)) => {
                crate::hosts::cover_used(&ctx, tex);
                Some(tex)
            }
            _ => match art {
                Some(Art::Ready(tex)) => {
                    crate::hosts::cover_used(&ctx, tex);
                    Some(tex)
                }
                _ => None,
            },
        };
        let page_top = (origin.y - chrome::PAGE_TOP - chrome::BACK_SIZE - space::L).min(window.top());
        let banner_h = (window.height() * 0.48).clamp(280.0, 420.0);
        if let Some(tex) = banner_tex {
            let banner = Rect::from_min_max(
                pos2(window.left(), page_top),
                pos2(window.right(), page_top + banner_h),
            );
            let banner_shapes = hero_stage::hero_banner_shapes(
                banner,
                tex.id(),
                tex.size_vec2(),
                look(),
                1.0,
                true,
            );
            ui.painter()
                .with_clip_rect(window)
                .extend(banner_shapes);
        }

        // Lookup IGDB facts once so header metadata, open editorial synopsis, and More details cards share them.
        let store_ref = game.store.as_ref().map(|s| (s.source.as_str(), s.id.as_str()));
        let looked_up = crate::hosts::game_of(&game.title, game.game_id.as_deref(), store_ref);
        let facts_key = nightjar_policy::game_info::names::key(&looked_up.name, looked_up.steam);
        if view.hosts.facts_offered() && !view.hosts.facts_asked(&facts_key) {
            commands.push(Command::WantFacts(vec![looked_up]));
        }
        let facts = view.hosts.facts(&facts_key);
        let summary = facts
            .and_then(|f| f.summary.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // Let the upper hero art breathe unobstructed while keeping Publisher & Time to beat above the 800p fold.
        let hero_pad_top = if banner_tex.is_some() && window.height() >= 680.0 {
            42.0
        } else {
            0.0
        };
        let header_origin = pos2(origin.x, origin.y + hero_pad_top);
        let cover_w = (width * 0.085).clamp(84.0, 98.0).floor();
        let cover_h = (cover_w * 1.5).floor();
        let cover_radius = 12.0;
        let cover = Rect::from_min_size(header_origin, vec2(cover_w, cover_h));
        let gap = 20.0;
        let beside = width - cover_w - gap;
        let head_col = if beside >= 260.0 {
            Rect::from_min_max(
                pos2(cover.right() + gap, cover.top()),
                pos2(origin.x + width, f32::INFINITY),
            )
        } else {
            Rect::from_min_max(
                pos2(origin.x, cover.bottom() + 14.0),
                pos2(origin.x + width, f32::INFINITY),
            )
        };

        // Compact sharp mini-cover beside the title; right-click opens its game menu.
        let cover_response = ui.interact(cover, Id::unique("game-cover"), Sense::CLICK);
        cover_response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, game.title.clone()));
        let mut out = Vec::new();
        glass::cover_glow(
            &mut out,
            &ctx,
            cover,
            cover_radius,
            self.ambient.glow(),
            GLOW_BLUR * 0.55,
            SHADOW_Y * 0.5,
            SHADOW_BLUR * 0.55,
        );
        cover_shapes(
            ui,
            &mut out,
            cover,
            cover.width(),
            cover_radius,
            Id::unique(("cover-in", host_id, app_id)),
            &game.title,
            art,
            1.0,
        );
        let badge_sz = 22.0;
        let badge_rect = Rect::from_min_size(
            pos2(cover.right() - 6.0 - badge_sz, cover.bottom() - 6.0 - badge_sz),
            Vec2::splat(badge_sz),
        );
        let store_key = game.store.as_ref().map(|s| s.source.as_str());
        out.extend(store_badges::corner_badge_shapes(badge_rect, store_key));
        ui.painter().extend(out);
        if has_cover {
            request_cover(ui, view, host_id, app_id, &cover_response, commands);
        }
        let target = GameTarget::Library {
            app: app_id,
            favourite: false,
        };
        if let Some(anchor) = menu_request(ui, &cover_response, None) {
            let key = self.focused_key.clone().unwrap_or_default();
            self.open_menu(
                Dialog::GameMenu {
                    host: host_id,
                    game: target,
                },
                anchor,
                key,
            );
        }

        // Editorial title block beside the mini-cover (aligned cleanly to the mini-cover's height).
        let (h_left, h_right) = (head_col.left(), head_col.right());
        let h_room = head_col.width();
        let mut hy = head_col.top() + 4.0;
        if state.detail.state != GameState::Idle {
            let mid = hy + CHIP_H / 2.0;
            match state.detail.state {
                GameState::Running => {
                    info_chip(ui, h_left, mid, Some(*OK), tr("Running"));
                }
                GameState::Suspended => {
                    info_chip(ui, h_left, mid, Some(*WARN), tr("Suspended"));
                }
                GameState::Idle => {}
            }
            hy += CHIP_H + 8.0;
        }
        let title = title_galley(ui, &game.title, h_room);
        if look() != Look::Day && !high_contrast() {
            let shadow = title_galley_color(ui, &game.title, h_room, Color32::from_black_alpha(132));
            ui.painter()
                .galley(pos2(h_left, hy + 2.0), shadow, Color32::from_black_alpha(132));
        }
        ui.painter()
            .galley(pos2(h_left, hy), title.clone(), *ON_SURFACE);
        if title.elided {
            let _ = cover_response.clone().on_hover_text(game.title.clone());
        }
        hy += title.size().y + 8.0;

        // Single-line rich inline metadata: Store pill · Year · Genres · [Gold Star] Rating · Playtime.
        let store = game
            .store
            .as_ref()
            .map(|s| console::store_name(&s.source, &s.name))
            .filter(|n| !n.is_empty());
        let mut mx = h_left;
        let meta_mid = hy + CHIP_H / 2.0;
        if let Some(store) = &store {
            mx += store_info_chip(ui, mx, meta_mid, StoreKind::from_key(store_key), store) + 10.0;
        }
        let mut pre_star: Vec<String> = Vec::new();
        if let Some(year) = facts.and_then(|f| f.release_year) {
            pre_star.push(year.to_string());
        }
        if let Some(f) = facts {
            for g in f.genres.iter().take(2).filter(|g| !g.is_empty()) {
                pre_star.push(g.clone());
            }
        }
        if !pre_star.is_empty() && h_right - mx > 60.0 {
            let mut job = egui::text::LayoutJob::simple_singleline(
                pre_star.join(" · "),
                semibold(13.5),
                *ON_SURFACE_VARIANT,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width((h_right - mx - 4.0).max(40.0));
            let g = ui.painter().layout_job(job);
            let w = g.size().x;
            ui.painter()
                .galley(pos2(mx, meta_mid - g.size().y / 2.0), g, *ON_SURFACE_VARIANT);
            mx += w;
        }
        if let Some(score) = facts.and_then(|f| f.rating)
            && h_right - mx > 56.0
        {
            if !pre_star.is_empty() {
                let sep = ui
                    .painter()
                    .layout_no_wrap(" · ".to_owned(), semibold(13.5), *ON_SURFACE_VARIANT);
                let sw = sep.size().x;
                ui.painter().galley(
                    pos2(mx, meta_mid - sep.size().y / 2.0),
                    sep,
                    *ON_SURFACE_VARIANT,
                );
                mx += sw;
            }
            let star_rect = Rect::from_center_size(pos2(mx + 6.5, meta_mid), Vec2::splat(13.5));
            let gold = if look() == Look::Day {
                Color32::from_rgb(180, 120, 12)
            } else {
                Color32::from_rgb(245, 185, 66)
            };
            icons::paint(ui.painter(), Icon::StarOn, star_rect, gold);
            mx += 17.0;
            let score_g = ui
                .painter()
                .layout_no_wrap(score.to_string(), semibold(13.5), *ON_SURFACE);
            let sw = score_g.size().x;
            ui.painter()
                .galley(pos2(mx, meta_mid - score_g.size().y / 2.0), score_g, *ON_SURFACE);
            mx += sw;
        }
        let playtime = source
            .playtime_minutes
            .and_then(|m| m.get(&game.install_id).copied())
            .filter(|&m| m > 0)
            .and_then(hero_stage::format_playtime);
        if let Some(pt) = playtime
            && h_right - mx > 44.0
        {
            let prefix = if !pre_star.is_empty() || facts.and_then(|f| f.rating).is_some() {
                format!(" · {pt}")
            } else {
                pt
            };
            let pt_g = ui
                .painter()
                .layout_no_wrap(prefix, semibold(13.5), *ON_SURFACE_VARIANT);
            ui.painter().galley(
                pos2(mx, meta_mid - pt_g.size().y / 2.0),
                pt_g,
                *ON_SURFACE_VARIANT,
            );
        }
        hy += CHIP_H + 8.0;
        hy = self.pc_words(ui, host, &state, source.name, h_left, hy, h_room);

        // Editorial Action + Open Synopsis band cleanly anchored beneath the mini-cover header.
        let band_top = hy.max(cover.bottom()) + 16.0;
        let problem = state.list_problem(host);
        let list_problem = problem.is_some();
        let note = if let Some(why) = problem {
            Some((why, *ERROR))
        } else {
            state
                .other_running
                .as_ref()
                .filter(|_| state.detail.can_start)
                .map(|other| {
                    (
                        trf(
                            "{} is running. Playing this game quits it.",
                            &[&at_sentence_start(other)],
                        ),
                        *WARN,
                    )
                })
        };

        let band_bottom = if let Some(summary_text) = summary
            && width >= 760.0
        {
            let col_gap = 34.0;
            let action_w = ((width - col_gap) * 0.42).clamp(320.0, 480.0).floor();
            let mut ay = band_top;
            if let Some((words, ink)) = note {
                let line = ui
                    .painter()
                    .layout(words, regular(t::TYPE_SUB_SIZE), ink, action_w);
                ui.painter().galley(pos2(origin.x, ay), line.clone(), ink);
                ay += line.size().y + 10.0;
            }
            let actions_end = self.game_buttons_stacked(
                ui,
                host,
                source,
                game,
                &state,
                list_problem,
                origin.x,
                action_w,
                ay,
                commands,
            );
            // Open editorial synopsis directly beside the Play + 50/50 glass pills (no box container!).
            let syn_left = origin.x + action_w + col_gap;
            let syn_w = (origin.x + width - syn_left).max(160.0);
            let syn_ink = if look() == Look::Day {
                *ON_SURFACE
            } else {
                Color32::from_rgb(206, 212, 224)
            };
            let syn_fmt = egui::TextFormat {
                font_id: regular(15.0),
                color: syn_ink,
                line_height: Some(22.5),
                ..Default::default()
            };
            let mut syn_job =
                egui::text::LayoutJob::single_section(summary_text.to_owned(), syn_fmt);
            syn_job.wrap = egui::text::TextWrapping {
                max_width: syn_w,
                max_rows: 5,
                break_anywhere: false,
                overflow_character: Some('\u{2026}'),
            };
            let syn_galley = ui.painter().layout_job(syn_job);
            let syn_h = syn_galley.size().y;
            ui.painter()
                .galley(pos2(syn_left, band_top + 2.0), syn_galley, syn_ink);
            actions_end.max(band_top + 2.0 + syn_h)
        } else {
            let mut ay = band_top;
            if let Some((words, ink)) = note {
                let line = ui
                    .painter()
                    .layout(words, regular(t::TYPE_SUB_SIZE), ink, width);
                ui.painter().galley(pos2(origin.x, ay), line.clone(), ink);
                ay += line.size().y + 10.0;
            }
            let mut end = self.game_buttons(
                ui,
                host,
                source,
                game,
                &state,
                list_problem,
                origin.x,
                origin.x + width,
                ay,
                commands,
            );
            if let Some(summary_text) = summary {
                end += 16.0;
                let syn_fmt = egui::TextFormat {
                    font_id: regular(15.0),
                    color: *ON_SURFACE_VARIANT,
                    line_height: Some(22.0),
                    ..Default::default()
                };
                let mut syn_job =
                    egui::text::LayoutJob::single_section(summary_text.to_owned(), syn_fmt);
                syn_job.wrap = egui::text::TextWrapping {
                    max_width: width,
                    max_rows: 5,
                    break_anywhere: false,
                    overflow_character: Some('\u{2026}'),
                };
                let g = ui.painter().layout_job(syn_job);
                let h = g.size().y;
                ui.painter().galley(pos2(origin.x, end), g, *ON_SURFACE_VARIANT);
                end += h;
            }
            end
        };

        let below_y = band_bottom + 20.0;
        let has_details = facts.is_some_and(game_detail_cards::has_detail_cards);
        let rows = self.game_rows(host, source, game, &state, &sources);

        let bottom = if has_details && width >= 840.0 {
            let facts = facts.expect("checked");
            let card_data = detail_card_data(facts);
            let split_gap = 24.0;
            let left_w = ((width - split_gap) * 0.48).floor();
            let details_end = game_detail_cards::paint_more_details(
                ui,
                facts,
                &card_data,
                origin.x,
                origin.x + left_w,
                below_y,
            );
            let rows_left = origin.x + left_w + split_gap;
            let rows_heading = ui.painter().layout_no_wrap(
                tr("Stream & controls").to_owned(),
                bold(t::TYPE_SECTION_SIZE),
                *ON_SURFACE,
            );
            ui.painter()
                .galley(pos2(rows_left, below_y), rows_heading.clone(), *ON_SURFACE);
            let rows_top = below_y + rows_heading.size().y + 12.0;
            let mut rows_end = self.paint_rows(
                ui,
                &rows,
                Rect::from_min_max(pos2(rows_left, rows_top), pos2(origin.x + width, f32::INFINITY)),
                host,
                commands,
            );
            rows_end = crate::ui::hub_conflict::draw_override_notice(
                ui,
                &host.native.hub,
                game.app_id,
                rows_left,
                origin.x + width,
                rows_end,
            );
            details_end.max(rows_end)
        } else if has_details {
            let facts = facts.expect("checked");
            let card_data = detail_card_data(facts);
            let details_end = game_detail_cards::paint_more_details(
                ui,
                facts,
                &card_data,
                origin.x,
                origin.x + width,
                below_y,
            );
            let rows_top = details_end + 8.0;
            let mut rows_end = self.paint_rows(
                ui,
                &rows,
                Rect::from_min_max(pos2(origin.x, rows_top), pos2(origin.x + width, f32::INFINITY)),
                host,
                commands,
            );
            rows_end = crate::ui::hub_conflict::draw_override_notice(
                ui,
                &host.native.hub,
                game.app_id,
                origin.x,
                origin.x + width,
                rows_end,
            );
            rows_end
        } else {
            let rows_left = origin.x;
            let rows_right = (origin.x + width).min(origin.x + COLUMN_MOST);
            let mut rows_end = self.paint_rows(
                ui,
                &rows,
                Rect::from_min_max(pos2(rows_left, below_y), pos2(rows_right, f32::INFINITY)),
                host,
                commands,
            );
            rows_end = crate::ui::hub_conflict::draw_override_notice(
                ui,
                &host.native.hub,
                game.app_id,
                rows_left,
                rows_right,
                rows_end,
            );
            rows_end.max(cover.bottom())
        };

        ui.advance_cursor_after_rect(Rect::from_min_max(origin, pos2(origin.x + width, bottom + 24.0)));
    }

    /// The PC the game is on, and what keeps it from playing if something does. Returns its foot.
    #[allow(clippy::too_many_arguments)]
    fn pc_words(
        &self,
        ui: &Ui,
        host: &Host,
        state: &PlayState,
        name: &str,
        left: f32,
        y: f32,
        room: f32,
    ) -> f32 {
        const ICON: f32 = 20.0;
        let why = match pc_line_of(host) {
            PcLine::Offline => Some(tr("Offline")),
            PcLine::NotPaired => Some(tr("Not paired")),
            PcLine::Checking => Some(tr("Checking…")),
            PcLine::Online | PcLine::Running(_) | PcLine::Away(_)
                if !state.detail.can_start && !state.detail.installed =>
            {
                Some(tr("Not installed"))
            }
            PcLine::Online | PcLine::Running(_) | PcLine::Away(_) => None,
        };
        let words = why.map_or_else(|| name.to_owned(), |why| format!("{name}  \u{b7}  {why}"));
        let ink = *ON_SURFACE_VARIANT;
        let mut job =
            egui::text::LayoutJob::simple_singleline(words, regular(t::TYPE_HEADLINE_SIZE), ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room - ICON - 8.0);
        let galley = ui.painter().layout_job(job);
        let h = galley.size().y.max(ICON);
        icons::paint(
            ui.painter(),
            Icon::Monitor,
            Rect::from_min_size(pos2(left, y + (h - ICON) / 2.0), Vec2::splat(ICON)),
            ink,
        );
        ui.painter().galley(
            pos2(left + ICON + 8.0, y + (h - galley.size().y) / 2.0),
            galley,
            ink,
        );
        y + h
    }

    /// Editorial 2-tier action stack beside the open Synopsis: full-width luminous Ruby primary
    /// CTA on top, exact 50/50 split frosted liquid-glass secondary pills directly beneath.
    #[allow(clippy::too_many_arguments)]
    fn game_buttons_stacked(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        list_problem: bool,
        left: f32,
        col_w: f32,
        top: f32,
        commands: &mut Vec<Command>,
    ) -> f32 {
        let target = GameTarget::Library {
            app: game.app_id,
            favourite: false,
        };
        let away = host.reach == Reach::Offline || (host.reach == Reach::Online && !host.paired());
        let could_play = state.could_play(host);
        let mut any_first = false;

        let play_rect = Rect::from_min_size(pos2(left, top), vec2(col_w, PLAY_H));
        if away {
            let action = pc_action(host);
            let words = action.words();
            let icon = match action {
                PcAction::Pair => Icon::Lock,
                other => other.icon().unwrap_or(Icon::Refresh),
            };
            let r = play_button(ui, play_rect, Id::unique("game-play"), icon, words, true, false);
            self.focus_item(&r, "play", true);
            any_first = true;
            if r.clicked() {
                commands.push(action.command(host.id));
            }
        } else {
            let label = if state.resumes { tr("Resume") } else { tr("Play") };
            let working = self.playing_soon(host.id, game.app_id);
            let r = play_button(
                ui,
                play_rect,
                Id::unique("game-play"),
                Icon::Play,
                label,
                could_play,
                working,
            );
            self.focus_item(&r, "play", could_play);
            any_first |= could_play;
            if r.clicked() {
                self.press_play(host, game, state, commands);
            }
            let go = if state.resumes { en("Resume") } else { en("Play") };
            if let Some(anchor) = menu_request_going(ui, &r, None, go) {
                self.open_menu(
                    Dialog::GameMenu {
                        host: host.id,
                        game: target,
                    },
                    anchor,
                    "play".into(),
                );
            }
        }

        let sec_gap = 10.0;
        let sec_h = 46.0;
        let half_w = ((col_w - sec_gap) / 2.0).floor();
        let mut row_y = play_rect.bottom() + sec_gap;

        let star = console::favourite_of(source, game);
        let starred = console::is_starred(source, game, &self.favourites);
        let star_words = if starred {
            tr("Remove from favourites")
        } else {
            tr("Add to favourites")
        };
        let star_glyph = if starred { Icon::StarOn } else { Icon::Star };
        let has_end = state.detail.end != EndAction::None;
        let rows = stacked_secondary_rows(list_problem, has_end);
        let mut need_first = !any_first;

        for (row_idx, row) in rows.iter().enumerate() {
            if row_idx > 0 {
                row_y += sec_gap;
            }
            let slots: [(StackedAction, Rect); 2];
            let pair: &[(StackedAction, Rect)] = match *row {
                StackedRow::Full(act) => {
                    slots = [
                        (act, Rect::from_min_size(pos2(left, row_y), vec2(col_w, sec_h))),
                        (act, Rect::NOTHING),
                    ];
                    &slots[..1]
                }
                StackedRow::Split(a, b) => {
                    slots = [
                        (a, Rect::from_min_size(pos2(left, row_y), vec2(half_w, sec_h))),
                        (
                            b,
                            Rect::from_min_size(
                                pos2(left + half_w + sec_gap, row_y),
                                vec2(col_w - half_w - sec_gap, sec_h),
                            ),
                        ),
                    ];
                    &slots[..]
                }
            };
            for &(act, slot) in pair {
                match act {
                    StackedAction::Retry => {
                        self.list_retry(ui, slot, "game-retry", need_first, host.id, commands);
                        need_first = false;
                    }
                    StackedAction::Favourite => {
                        let r = control_capsule(
                            ui,
                            slot,
                            Id::unique("game-star"),
                            star_glyph,
                            star_words,
                            star_words,
                            star.is_some(),
                        );
                        let take_first = need_first && !has_end;
                        self.focus_item(&r, "favourite", take_first);
                        if take_first {
                            need_first = false;
                        }
                        if r.clicked()
                            && let Some(star) = star.clone()
                        {
                            commands.push(Command::ToggleFavourite(star));
                        }
                    }
                    StackedAction::Quit => {
                        let closing = host.native.acting;
                        let words = tr("Quit game");
                        let end = danger_capsule(
                            ui,
                            slot,
                            Id::unique("game-end"),
                            Icon::Power,
                            words,
                            words,
                            !closing,
                        );
                        self.focus_item(&end, "end", need_first);
                        need_first = false;
                        if closing {
                            let spin = Rect::from_min_size(
                                pos2(slot.left() + 20.0, slot.center().y - 9.5),
                                Vec2::splat(19.0),
                            );
                            ui.scope_builder(UiBuilder::new().max_rect(spin), |ui| spinner(ui, 9.0));
                        }
                        if end.clicked() {
                            self.press_end(host, game, state);
                        }
                    }
                    StackedAction::Options => {
                        let opts = control_capsule(
                            ui,
                            slot,
                            Id::unique("game-options"),
                            Icon::Dots,
                            tr("Options"),
                            tr("Options"),
                            true,
                        );
                        self.focus_item(&opts, "options", false);
                        if opts.clicked() {
                            self.open_menu(
                                Dialog::GameMenu {
                                    host: host.id,
                                    game: target,
                                },
                                Anchor::Below(opts.rect),
                                "options".into(),
                            );
                        }
                    }
                }
            }
            row_y += sec_h;
        }
        row_y
    }

    /// The hero's buttons, in as many lines as the column needs. Returns their foot.
    #[allow(clippy::too_many_arguments)]
    fn game_buttons(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        list_problem: bool,
        left: f32,
        right: f32,
        top: f32,
        commands: &mut Vec<Command>,
    ) -> f32 {
        let mut flow = Flow {
            left,
            right,
            x: left,
            top,
            line_h: PLAY_H,
        };
        let target = GameTarget::Library {
            app: game.app_id,
            favourite: false,
        };
        // A PC that cannot play yet offers what would let it: the one moon button either way.
        let away = host.reach == Reach::Offline || (host.reach == Reach::Online && !host.paired());
        let could_play = state.could_play(host);
        let mut any_first = false;
        if away {
            let action = pc_action(host);
            let words = action.words();
            let w = play_width(ui, words).max(PLAY_LEAST_W);
            let rect = flow.place(w, PLAY_H);
            let icon = match action {
                PcAction::Pair => Icon::Lock,
                other => other.icon().unwrap_or(Icon::Refresh),
            };
            let r = play_button(ui, rect, Id::unique("game-play"), icon, words, true, false);
            self.focus_item(&r, "play", true);
            any_first = true;
            if r.clicked() {
                commands.push(action.command(host.id));
            }
        } else {
            let label = if state.resumes {
                tr("Resume")
            } else {
                tr("Play")
            };
            let working = self.playing_soon(host.id, game.app_id);
            let w = play_width(ui, label).max(PLAY_LEAST_W);
            let rect = flow.place(w, PLAY_H);
            let r = play_button(
                ui,
                rect,
                Id::unique("game-play"),
                Icon::Play,
                label,
                could_play,
                working,
            );
            self.focus_item(&r, "play", could_play);
            any_first |= could_play;
            if r.clicked() {
                self.press_play(host, game, state, commands);
            }
            let go = if state.resumes { en("Resume") } else { en("Play") };
            if let Some(anchor) = menu_request_going(ui, &r, None, go) {
                self.open_menu(
                    Dialog::GameMenu {
                        host: host.id,
                        game: target,
                    },
                    anchor,
                    "play".into(),
                );
            }
        }
        if list_problem {
            let rect = flow.place(capsule_width(ui, tr("Try again")), CAPSULE_H);
            self.list_retry(ui, rect, "game-retry", !any_first, host.id, commands);
            any_first = true;
        }
        let star = console::favourite_of(source, game);
        let starred = console::is_starred(source, game, &self.favourites);
        // The button says what it does, in the game menu's words (and Android's game page).
        let words = if starred {
            tr("Remove from favourites")
        } else {
            tr("Add to favourites")
        };
        let rect = flow.place(capsule_width(ui, words), CAPSULE_H);
        let glyph = if starred { Icon::StarOn } else { Icon::Star };
        let r = control_capsule(
            ui,
            rect,
            Id::unique("game-star"),
            glyph,
            words,
            words,
            star.is_some(),
        );
        // With Play off and nothing to end, the star takes the focus, so the D-pad has somewhere to start.
        self.focus_item(
            &r,
            "favourite",
            !any_first && state.detail.end == EndAction::None,
        );
        if r.clicked()
            && let Some(star) = star {
                commands.push(Command::ToggleFavourite(star));
            }
        if state.detail.end != EndAction::None {
            let closing = host.native.acting;
            let words = tr("Quit game");
            let rect = flow.place(capsule_width(ui, words), CAPSULE_H);
            let r = danger_capsule(
                ui,
                rect,
                Id::unique("game-end"),
                Icon::Power,
                words,
                words,
                !closing,
            );
            self.focus_item(&r, "end", !any_first);
            if closing {
                let spin = Rect::from_min_size(
                    pos2(rect.left() + 20.0, rect.center().y - 9.5),
                    Vec2::splat(19.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(spin), |ui| spinner(ui, 9.0));
            }
            if r.clicked() {
                self.press_end(host, game, state);
            }
        }
        // Subtle round liquid-glass Options pill beside the primary/secondary actions.
        let opts_rect = flow.place(CAPSULE_H, CAPSULE_H);
        let opts = icon_capsule(ui, opts_rect, Id::unique("game-options"), Icon::Dots, tr("Options"), true);
        self.focus_item(&opts, "options", false);
        if opts.clicked() {
            self.open_menu(
                Dialog::GameMenu { host: host.id, game: target },
                Anchor::Below(opts.rect),
                "options".into(),
            );
        }
        flow.foot()
    }
}

/// Secondary button kinds rendered below the full-width primary CTA in the editorial layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StackedAction {
    Retry,
    Favourite,
    Quit,
    Options,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StackedRow {
    Full(StackedAction),
    Split(StackedAction, StackedAction),
}

/// Arranges secondary editorial buttons so neither `Quit game` nor `Options` ever disappears while
/// preserving the clean 50/50 `[Favourite] [Options]` row in the normal idle state.
fn stacked_secondary_rows(list_problem: bool, has_end: bool) -> Vec<StackedRow> {
    match (list_problem, has_end) {
        (false, false) => vec![StackedRow::Split(
            StackedAction::Favourite,
            StackedAction::Options,
        )],
        (false, true) => vec![
            StackedRow::Split(StackedAction::Favourite, StackedAction::Quit),
            StackedRow::Full(StackedAction::Options),
        ],
        (true, false) => vec![
            StackedRow::Split(StackedAction::Retry, StackedAction::Favourite),
            StackedRow::Full(StackedAction::Options),
        ],
        (true, true) => vec![
            StackedRow::Split(StackedAction::Retry, StackedAction::Quit),
            StackedRow::Split(StackedAction::Favourite, StackedAction::Options),
        ],
    }
}

/// A frosted liquid-glass pill displaying a vector store glyph and storefront name.
fn store_info_chip(ui: &Ui, left: f32, center_y: f32, kind: StoreKind, label: &str) -> f32 {
    const H: f32 = 30.0;
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), semibold(t::TYPE_SUB_SIZE), *ON_SURFACE);
    let w = 11.0 + 15.0 + 7.0 + galley.size().x + 12.0;
    let rect = Rect::from_min_size(pos2(left, center_y - H / 2.0), vec2(w, H));
    let mut out = Vec::new();
    glass::control(&mut out, ui.ctx(), rect, H / 2.0);
    ui.painter().extend(out);
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 11.0 + 7.5, rect.center().y), Vec2::splat(15.0));
    store_badges::paint_glyph(ui.painter(), icon_rect, kind, *ON_SURFACE);
    ui.painter().galley(
        pos2(icon_rect.right() + 7.0, rect.center().y - galley.size().y / 2.0),
        galley,
        *ON_SURFACE,
    );
    rect.width()
}

mod rows;

/// Places buttons left to right on a common centre line, starting a new line when one would not fit.
struct Flow {
    left: f32,
    right: f32,
    x: f32,
    top: f32,
    line_h: f32,
}

impl Flow {
    fn place(&mut self, w: f32, h: f32) -> Rect {
        if self.x > self.left && self.x + w > self.right {
            self.x = self.left;
            self.top += self.line_h + BUTTON_GAP;
        }
        let rect =
            Rect::from_min_size(pos2(self.x, self.top + (self.line_h - h) / 2.0), vec2(w, h));
        self.x += w + BUTTON_GAP;
        rect
    }

    fn foot(&self) -> f32 {
        self.top + self.line_h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_compact_at_1280_and_keeps_its_cover_in_a_short_window() {
        let at = pos2(48.0, 156.0);
        let wide = game_layout(at, 1184.0, 800.0);
        assert_eq!(wide.cover.size(), vec2(DETAIL_COVER_MAX_W, (DETAIL_COVER_MAX_W * 1.5).floor()));
        assert!(wide.column.left() - wide.cover.right() >= GAP_LEAST);
        assert!(
            wide.column.right() <= 48.0 + 1184.0 + 1.0,
            "{wide:?}"
        );
        // A short window shrinks the cover, not its shape.
        let short = game_layout(at, 1184.0, 520.0);
        assert!(
            short.cover.bottom() <= 520.0 - COVER_FOOT + 1.0,
            "{short:?}"
        );
        assert!((short.cover.height() / short.cover.width() - 1.5).abs() < 0.01);
        // Too narrow for a column beside it, the column goes under.
        let narrow = game_layout(at, 480.0, 800.0);
        assert!(
            narrow.column.top() >= narrow.cover.bottom() && narrow.column.width() == 480.0,
            "{narrow:?}"
        );
    }

    #[test]
    fn buttons_flow_to_a_new_line_on_a_common_centre() {
        let mut flow = Flow {
            left: 0.0,
            right: 300.0,
            x: 0.0,
            top: 10.0,
            line_h: PLAY_H,
        };
        let play = flow.place(228.0, PLAY_H);
        let star = flow.place(120.0, CAPSULE_H);
        assert_eq!(play.left(), 0.0);
        assert_eq!(star.left(), 0.0, "no room beside Play");
        assert!(star.top() > play.bottom());
        assert_eq!(flow.foot(), 10.0 + PLAY_H + BUTTON_GAP + PLAY_H);
        let mut flow = Flow {
            left: 0.0,
            right: 600.0,
            x: 0.0,
            top: 0.0,
            line_h: PLAY_H,
        };
        let (a, b) = (flow.place(228.0, PLAY_H), flow.place(120.0, CAPSULE_H));
        assert_eq!(a.center().y, b.center().y);
    }

    #[test]
    fn stacked_secondary_buttons_never_hide_quit_or_options() {
        let collect = |rows: Vec<StackedRow>| -> Vec<StackedAction> {
            let mut out = Vec::new();
            for row in rows {
                match row {
                    StackedRow::Full(a) => out.push(a),
                    StackedRow::Split(a, b) => {
                        out.push(a);
                        out.push(b);
                    }
                }
            }
            out
        };
        assert_eq!(
            stacked_secondary_rows(false, false),
            vec![StackedRow::Split(
                StackedAction::Favourite,
                StackedAction::Options
            )]
        );
        let running = collect(stacked_secondary_rows(false, true));
        assert!(running.contains(&StackedAction::Quit));
        assert!(running.contains(&StackedAction::Options));
        assert!(running.contains(&StackedAction::Favourite));

        let problem_idle = collect(stacked_secondary_rows(true, false));
        assert!(problem_idle.contains(&StackedAction::Retry));
        assert!(problem_idle.contains(&StackedAction::Favourite));
        assert!(problem_idle.contains(&StackedAction::Options));

        let problem_running = collect(stacked_secondary_rows(true, true));
        assert!(problem_running.contains(&StackedAction::Retry));
        assert!(problem_running.contains(&StackedAction::Quit));
        assert!(problem_running.contains(&StackedAction::Favourite));
        assert!(problem_running.contains(&StackedAction::Options));
    }
}
