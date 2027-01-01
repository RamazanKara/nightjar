//! Remote-access checks, pairing approvals, and incoming PIN dialog tests.

use super::*;

/// Home's setup card: its words while the settings are Auto, nothing with Custom settings (kept
/// for later), the page's first content with the hero and the shelves beneath it, and a close button
/// the arrow keys reach and Enter presses, which clears and saves it.
#[test]
fn the_setup_card_says_what_auto_chose_and_is_dismissed_from_the_keys() {
    let mut f = home_with_games(3);
    let id = f.hosts.list[0].id;
    let before: Vec<(String, Rect)> = f.placed.iter().map(|(t, r, _)| (t.clone(), *r)).collect();
    f.l.settings.setup_card_host = Some(id);
    f.l.settings.setup_card_seen = true;
    f.settle();
    let line = setup_card_line("Desk");
    assert!(
        shows(&f, "Everything is ready") && shows(&f, &line),
        "{:?}",
        f.drawn
    );
    // It is part of the page: what follows starts beneath it, lower than without it by one amount.
    let title = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Everything is ready")
        .map(|p| p.1)
        .expect("the card is drawn");
    let line_bottom = f
        .placed
        .iter()
        .find(|(t, ..)| t == &line)
        .map(|p| p.1.bottom())
        .expect("its line");
    // Every text drawn once both times either kept its place (the chrome) or moved down by the card's height and gap.
    let once = |placed: &[(String, Rect)], text: &str| {
        let mut all = placed.iter().filter(|(t, _)| t == text);
        all.next().filter(|_| all.next().is_none()).map(|p| p.1)
    };
    let after: Vec<(String, Rect)> = f.placed.iter().map(|(t, r, _)| (t.clone(), *r)).collect();
    let moved: Vec<(String, f32, f32)> = before
        .iter()
        .filter_map(|(text, _)| {
            Some((
                text.clone(),
                once(&before, text)?.top(),
                once(&after, text)?.top(),
            ))
        })
        .filter(|(_, was, now)| (now - was).abs() > 0.5)
        .collect();
    let pushed = moved
        .first()
        .map(|m| m.2 - m.1)
        .expect("the page's content moved");
    assert!(pushed > title.height(), "down by the card: {moved:?}");
    for (text, was, now) in &moved {
        assert!(
            (now - was - pushed).abs() < 0.5 && *now > line_bottom,
            "{text} starts beneath the card, as far down as the rest: {was} {now}"
        );
    }

    // Custom settings: no card, and it waits.
    f.l.settings.fps = 30;
    f.settle();
    assert!(!shows(&f, "Everything is ready") && f.l.settings.setup_card_host == Some(id));
    f.l.settings.fps = Settings::default().fps;
    f.settle();
    assert!(shows(&f, "Everything is ready"));

    // The arrow keys (a controller's D-pad) reach its close button; Enter dismisses it for good.
    let title_at_rest = title;
    let mut reached = false;
    let mut walked = Vec::new();
    for step in 0..36 {
        f.press(if step < 6 {
            Key::ArrowUp
        } else {
            Key::ArrowDown
        });
        let focused = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect);
        walked.push(focused);
        // The close button ends the card, right of its words' start and on their line, wherever the page
        // scrolled them.
        let title = f.placed.iter().find(|(t, ..)| t == "Everything is ready");
        let title = title.map_or(title_at_rest, |p| p.1);
        if focused.is_some_and(|r| {
            r.width() < 50.0
                && r.left() > title.left()
                && (r.center().y - title.center().y).abs() < 30.0
        }) {
            reached = true;
            break;
        }
    }
    assert!(
        reached,
        "the arrow keys reach the card's Dismiss: title {title:?}, focus went {walked:?}"
    );
    let commands = f.press(Key::Enter);
    assert_eq!(f.l.settings.setup_card_host, None);
    assert!(f.l.settings.setup_card_seen, "it never returns");
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "and that is saved"
    );
    assert!(!shows(&f, "Everything is ready"));
}

/// Home with the setup card after the first pairing:
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop setup_card_screenshot -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn setup_card_screenshot() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let mut f = home_with_games(8);
    f.l.settings.setup_card_host = Some(f.hosts.list[0].id);
    f.settle();
    f.shoot(&dir, "desktop-home-setup-card");
}

/// The card waits while a device asks to pair: that banner goes first.
#[test]
fn the_setup_card_yields_to_a_device_waiting_to_pair() {
    let mut f = approving_frames(true);
    let id = f.hosts.list[0].id;
    f.l.screen = Screen::Home;
    f.l.settings.setup_card_host = Some(id);
    let name = setup_card_line(f.hosts.list[0].display_name());
    f.settle();
    assert!(shows(&f, &name), "{:?}", f.drawn);
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    f.settle();
    assert!(shows(&f, "TV wants to pair") && !shows(&f, &name));
}

/// Pairing opens the PC's page, not Home: the card is there too, over the games, and only on the
/// page of the PC just paired. Dismissed with the keys, the focus goes on at the first game.
#[test]
fn the_page_pairing_opens_says_that_everything_is_ready() {
    let mut f = app_grid(3, 0);
    let id = f.hosts.list[0].id;
    assert!(!shows(&f, "Everything is ready"));
    f.l.settings.setup_card_host = Some(id);
    f.settle();
    let at = |f: &Frames, text: &str| f.placed.iter().find(|(t, ..)| t == text).map(|p| p.1);
    let line = at(&f, &setup_card_line("Den")).expect("the card is on the PC's page");
    let game = at(&f, "App 1").expect("its games are listed");
    assert!(game.top() > line.bottom(), "{game:?} beneath {line:?}");

    // The card of another PC says nothing here.
    f.l.settings.setup_card_host = Some(id + 1);
    f.settle();
    assert!(!shows(&f, "Everything is ready"));

    f.l.settings.setup_card_host = Some(id);
    f.settle();
    f.l.restore_key = Some("setup-card-dismiss".into());
    f.settle();
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(|c| matches!(c, Command::SaveSettings)));
    assert_eq!(f.l.settings.setup_card_host, None);
    f.settle();
    assert_eq!(f.l.focused_key.as_deref(), Some("app:1"));
}

/// What the setup card says under its title for the PC `name`.
fn setup_card_line(name: &str) -> String {
    format!(
        "Choose a game to play it. Nightjar has already picked the settings for this device and {name}, so you don’t need to change anything."
    )
}

/// nightjar#51: the Home grid follows the focus down and back up when the arrow keys (or the
/// D-pad, which sends the same keys) move it, as it already did for Tab.
#[test]
fn home_scrolls_to_the_game_the_arrow_keys_focus() {
    let mut f = home_with_games(36);
    // The layout with lines of games to walk down; a shelf runs sideways.
    f.l.settings.home_layout = HomeLayout::Grid;
    f.settle();
    let focused = |f: &Frames| {
        let id = f.ctx.memory(|m| m.focused()).expect("a game is focused");
        (
            id,
            f.ctx
                .read_response(id)
                .expect("the focused widget was drawn")
                .rect,
        )
    };
    let (start, first) = focused(&f);
    assert!(
        first.top() >= 0.0 && first.bottom() <= 720.0,
        "the first game starts on screen: {first:?}"
    );
    let mut seen = vec![start];
    // Scrolling animates for up to 0.3 s; the frames run 0.05 s apart.
    let scrolled = |f: &mut Frames| {
        f.settle();
        f.settle();
    };
    for step in 0..8 {
        f.press(Key::ArrowDown);
        scrolled(&mut f);
        let (id, rect) = focused(&f);
        if id == seen[seen.len() - 1] {
            break;
        }
        seen.push(id);
        assert!(
            rect.top() >= frame::bar_end(&f.ctx) - 8.0 && rect.bottom() <= 720.0,
            "row {step}: the focused game is clear of the chrome: {rect:?}"
        );
    }
    assert!(
        seen.len() >= 4,
        "the focus walked down past the first screen: {} rows",
        seen.len()
    );
    for step in 0..seen.len() - 1 {
        f.press(Key::ArrowUp);
        scrolled(&mut f);
        let (_, rect) = focused(&f);
        assert!(
            rect.top() >= 0.0 && rect.bottom() <= 720.0,
            "back up {step}: on screen: {rect:?}"
        );
    }
    // Up from the top reaches the chrome; the page is back at its start under it.
    for _ in 0..6 {
        let (_, rect) = focused(&f);
        if rect.top() < frame::bar_end(&f.ctx) - 8.0 {
            break;
        }
        f.press(Key::ArrowUp);
        scrolled(&mut f);
    }
    let play = f.ctx.read_response(start).expect("Play is drawn").rect;
    assert!(
        play.top() >= frame::bar_end(&f.ctx),
        "back at the top: {play:?}, focus on {:?}",
        focused(&f)
    );
}

/// Every cover has its game's name under it, whether it is focused or not, and nothing over its art.
/// A game without art has the name on its tile as well.
#[test]
fn every_cover_has_its_games_name_under_it() {
    let mut f = home_with_games(4);
    let count = |f: &Frames, title: &str| f.drawn.iter().filter(|t| *t == title).count();
    assert_eq!(
        (
            count(&f, "Game 01"),
            count(&f, "Game 02"),
            count(&f, "Game 03")
        ),
        (2, 2, 2),
        "without art a title is on the tile and under it: {:?}",
        f.drawn
    );

    // Mixed row: Game 01 gains cover art, Game 02 stays no-art.
    let texture = f.ctx.load_texture(
        "art",
        egui::ColorImage::new([3, 4], vec![Color32::GRAY; 12]),
        egui::TextureOptions::LINEAR,
    );
    let pc = &mut f.hosts.list[0];
    let game01_id = {
        let g = &mut Arc::make_mut(pc.native.library.as_mut().expect("a library")).games[1];
        g.artwork = rubylight_native_api::library::Artwork {
            cover: Some(format!("/cover/{}", g.app_id)),
            hero: None,
            version: "1".into(),
        };
        g.app_id as i32
    };
    Arc::make_mut(&mut pc.art).insert(game01_id, Art::Ready(texture.clone()));
    f.settle();
    assert_eq!(
        (count(&f, "Game 01"), count(&f, "Game 02")),
        (1, 2),
        "art is named under it alone: {:?}",
        f.drawn
    );

    // All games does the same, and the focus changes neither the words nor the slot.
    f.l.go(Screen::AllGames);
    f.settle();
    let slot = |f: &Frames| {
        let focused = f.ctx.memory(|m| m.focused()).expect("a cover has focus");
        f.ctx.read_response(focused).expect("its slot").rect
    };
    let first = slot(&f);
    assert_eq!(
        first.height(),
        super::covers::cover_height(first.width())
            + super::covers::Caption::name(first.width()).height(),
        "a 2:3 cover and its name"
    );
    assert_eq!(count(&f, "Game 01"), 1, "not focused: {:?}", f.drawn);
    f.press(Key::ArrowRight);
    f.settle();
    assert_eq!(count(&f, "Game 01"), 1, "focused: {:?}", f.drawn);
    let art = slot(&f);
    assert_eq!(art.size(), first.size(), "the slot keeps its size");
    let name = f.placed.iter().find(|(t, ..)| t == "Game 01");
    let name = name.map(|p| p.1).expect("Game 01's name");
    assert!(
        name.top() >= art.top() + super::covers::cover_height(art.width()),
        "under the art: {name:?} in {art:?}"
    );
}

/// An online PC's game without a cover to send shows its named tile at once instead of a grey placeholder:
/// on Home's stage, on the shelf and on its own page. A single shelf keeps its games in one row.
#[test]
fn games_without_cover_url_render_named_tiles_in_one_row_at_once() {
    // The toolbar and loading placeholder share a neutral fill. Only a
    // cover-shaped mesh can be a loading cover.
    let no_placeholders = |f: &Frames| {
        meshes_holding(&f.shapes, design_tokens::COVER_PLACEHOLDER)
            .iter()
            .all(|rect| {
                rect.height() < 60.0
                    || (rect.aspect_ratio() - design_tokens::COVER_ASPECT).abs() > 0.03
            })
    };
    let mut f = home_with_games(8);
    f.l.settings.setup_card_host = Some(f.hosts.list[0].id);
    f.settle();
    assert!(
        no_placeholders(&f),
        "Home must not draw grey COVER_PLACEHOLDER boxes when games have no cover URL"
    );
    let library = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Library")
        .expect("the shelf's heading")
        .1;
    assert!(
        library.bottom() < 720.0 - 48.0,
        "the shelf starts in the window: {library:?}"
    );
    f.size = vec2(1280.0, 1200.0);
    f.settle();
    assert!(no_placeholders(&f), "nor on the shelf");
    // The names under the covers, below the ones their tiles say.
    let under = |name: &str| {
        f.placed
            .iter()
            .filter(|(t, ..)| t == name)
            .map(|p| p.1)
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap_or_else(|| panic!("{name}: {:?}", f.drawn))
    };
    let first = under("Game 00");
    for name in ["Game 01", "Game 02", "Game 03"] {
        assert!(
            (under(name).top() - first.top()).abs() < 0.5 && under(name).left() > first.left(),
            "{name} stands beside the first: {:?} {first:?}",
            under(name)
        );
    }

    // Game detail page for Game 00 also renders gradient tile without COVER_PLACEHOLDER.
    let pc = f.hosts.list[0].id;
    f.l.open(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    assert!(
        no_placeholders(&f),
        "Game detail page must not draw grey COVER_PLACEHOLDER when artwork.cover is None"
    );
}

/// Cover art that is not 3:4 fills its box without being squashed: its middle shows, cut at the
/// sides (wide art) or at top and bottom (tall art).
#[test]
fn cover_art_fills_its_box_cropped_never_squashed() {
    let close = |uv: Rect, x: (f32, f32), y: (f32, f32)| {
        (uv.min.x - x.0).abs() < 1e-4
            && (uv.max.x - x.1).abs() < 1e-4
            && (uv.min.y - y.0).abs() < 1e-4
            && (uv.max.y - y.1).abs() < 1e-4
    };
    let poster = vec2(3.0, 4.0);
    assert!(
        close(cover_uv(vec2(300.0, 400.0), poster), (0.0, 1.0), (0.0, 1.0)),
        "3:4 art shows whole"
    );
    assert!(
        close(
            cover_uv(vec2(600.0, 400.0), poster),
            (0.25, 0.75),
            (0.0, 1.0)
        ),
        "wide art loses its sides"
    );
    assert!(
        close(
            cover_uv(vec2(300.0, 800.0), poster),
            (0.0, 1.0),
            (0.25, 0.75)
        ),
        "tall art loses top and bottom"
    );
    // And Home draws it that way on its shelf covers: wide art is cropped to its middle half.
    let mut f = home_with_games(2);
    let texture = f.ctx.load_texture(
        "wide",
        egui::ColorImage::new([6, 4], vec![Color32::GRAY; 24]),
        egui::TextureOptions::LINEAR,
    );
    let pc = &mut f.hosts.list[0];
    let app_id = {
        let g = &mut Arc::make_mut(pc.native.library.as_mut().expect("a library")).games[1];
        g.artwork = rubylight_native_api::library::Artwork {
            cover: Some("/cover/1".into()),
            hero: None,
            version: "1".into(),
        };
        g.app_id as i32
    };
    Arc::make_mut(&mut pc.art).insert(app_id, Art::Ready(texture.clone()));
    f.settle();
    let primitives = f.ctx.tessellate(f.shapes.clone(), f.ctx.pixels_per_point());
    let us: Vec<f32> = primitives
        .iter()
        .filter_map(|p| match &p.primitive {
            egui::epaint::Primitive::Mesh(mesh)
                if mesh.texture_id == texture.id() && mesh.calc_bounds().aspect_ratio() < 1.0 =>
            {
                Some(mesh.vertices.iter().map(|v| v.uv.x))
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!us.is_empty(), "the cover was drawn");
    let (lo, hi) = us
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), u| (lo.min(*u), hi.max(*u)));
    assert!(
        lo > 0.2 && hi < 0.8,
        "the wide art is cropped to its middle: u from {lo} to {hi}"
    );
}

/// Every dialog lays its buttons out the same way: the one primary action at the right edge,
/// Cancel leftmost, all on one line at the foot; Escape (B on a controller) cancels.
#[test]
fn dialogs_put_the_primary_action_right_and_cancel_left_and_escape_cancels() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    let id = f.hosts.list[0].id;
    let dialogs = [
        (
            "Save",
            Dialog::Rename {
                host: id,
                text: String::new(),
            },
        ),
        (
            "Remove PC",
            Dialog::ConfirmRemove {
                host: id,
                name: "Desk".into(),
            },
        ),
        (
            "Unpair",
            Dialog::ConfirmUnpair {
                host: id,
                name: "Desk".into(),
            },
        ),
        (
            "Add",
            Dialog::AddHost {
                text: String::new(),
                error: None,
            },
        ),
        (
            "Quit game",
            Dialog::ConfirmClose {
                host: id,
                name: "Game".into(),
            },
        ),
    ];
    let buttons = [
        "Save",
        "Remove PC",
        "Unpair",
        "Add",
        "Quit game",
        "Paste link",
        "Cancel",
    ];
    for (primary, dialog) in dialogs {
        f.l.dialog = dialog;
        f.l.focus_dialog = true;
        f.settle();
        let placed: Vec<Rect> = f
            .placed
            .iter()
            .filter(|(t, ..)| buttons.contains(&t.as_str()))
            .map(|p| p.1)
            .collect();
        let at = |label: &str| {
            f.placed
                .iter()
                .find(|(t, ..)| t == label)
                .map(|p| p.1)
                .unwrap_or_else(|| panic!("{primary}: {label} is drawn"))
        };
        let (main, cancel) = (at(primary), at("Cancel"));
        assert!(
            placed
                .iter()
                .all(|r| r.right() <= main.right() && r.left() >= cancel.left()),
            "{primary}: primary right, Cancel left: {placed:?}"
        );
        assert!(
            placed
                .iter()
                .all(|r| (r.center().y - main.center().y).abs() < 2.0),
            "{primary}: one line of buttons: {placed:?}"
        );
        let commands = f.press(Key::Escape);
        assert!(
            f.no_dialog() && commands.is_empty(),
            "{primary}: Escape cancels"
        );
    }
}

/// Settings' scroll bar sits next to its rows, and the wheel scrolls them from anywhere beside.
#[test]
fn settings_scroll_beside_their_column_on_a_wide_window() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    f.size = vec2(1920.0, 860.0);
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    video_settings(&mut f);
    let top = |f: &Frames| {
        f.placed
            .iter()
            .find(|(t, ..)| t == "Bitrate")
            .map(|p| p.1.top())
            .expect("the Bitrate row")
    };
    let before = top(&f);
    let beside = Pos2::new(1500.0, 600.0);
    f.frame(vec![egui::Event::PointerMoved(beside)]);
    f.frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -200.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    }]);
    for _ in 0..5 {
        f.settle();
    }
    assert!(
        top(&f) < before - 50.0,
        "the wheel beside the rows scrolls them: {before} to {}",
        top(&f)
    );
}

/// Two controllers of one model look alike in the list but for the player each one is; with One
/// player both are player 1, and with Controllers Off neither is a player.
#[test]
fn a_controller_is_listed_with_its_player() {
    use crate::pads_view::player_line;
    use nightjar_policy::controllers::Controllers;
    let lines = |controllers: Controllers| {
        [0, 1].map(|index| player_line(controllers.sent_index(index), "Xbox Controller"))
    };
    assert_eq!(
        lines(Controllers::PlayerEach),
        ["Player 1: Xbox Controller", "Player 2: Xbox Controller"]
    );
    assert_eq!(
        lines(Controllers::OnePlayer),
        ["Player 1: Xbox Controller", "Player 1: Xbox Controller"]
    );
    assert_eq!(
        lines(Controllers::Off),
        ["Xbox Controller", "Xbox Controller"]
    );
}

#[test]
fn controller_test_exits_only_after_one_continuous_physical_hold() {
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    let buttons = Arc::new(AtomicU32::new(0));
    let input = buttons.clone();
    f.pads.pads.push(crate::pads_view::PadEntry {
        id: 1,
        index: 0,
        key: "pad".into(),
        name: "Pad".into(),
        brand: crate::pads_view::PadBrand::Xbox,
        read_raw: Some(Arc::new(move || (input.load(Ordering::Relaxed), [0; 6]))),
    });
    f.l.go(Screen::Controllers);
    f.l.controller_key = "pad".into();
    f.l.controller_mapping.buttons[1] = Some(0);
    f.l.controller_test.start();
    f.frame(vec![]);
    buttons.store(2, Ordering::Relaxed);
    f.frame(vec![]);
    f.time += 0.8;
    buttons.store(0, Ordering::Relaxed);
    f.frame(vec![]);
    buttons.store(2, Ordering::Relaxed);
    f.frame(vec![]);
    f.time += 0.65;
    f.frame(vec![]);
    assert!(f.l.controller_test.running());
    f.time += 0.65;
    f.frame(vec![]);
    assert!(!f.l.controller_test.running() && f.l.controllers_captured());
    buttons.store(0, Ordering::Relaxed);
    f.frame(vec![]);
    assert!(!f.l.controllers_captured());
    assert_eq!(f.l.screen, Screen::Controllers);
}

/// A controller's mapping scrolls as settings do: the wheel beside it scrolls it.
#[test]
fn controller_mappings_scroll_beside_their_column() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    f.size = vec2(1920.0, 640.0);
    f.l.go(Screen::Controllers);
    f.l.controller_key = "pad".into();
    f.l.controller_mapping = crate::gamepad_types::Mapping {
        name: "Pad".into(),
        ..Default::default()
    };
    f.settle();
    let top = |f: &Frames| {
        f.placed
            .iter()
            .find(|(t, ..)| t == "Press a control on the picture to change it.")
            .map(|p| p.1.top())
            .expect("the instruction above the controller picture")
    };
    let before = top(&f);
    f.frame(vec![egui::Event::PointerMoved(Pos2::new(1500.0, 600.0))]);
    f.frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -200.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    }]);
    for _ in 0..5 {
        f.settle();
    }
    assert!(
        top(&f) < before - 50.0,
        "the wheel beside the rows scrolls them: {before} to {}",
        top(&f)
    );
}

/// Home says a PC's state once: an offline PC reads "Offline", never "Offline · Offline". The PCs are a
/// destination of the bar, not a shelf of their own.
#[test]
fn home_says_an_offline_pcs_state_once() {
    let mut f = home_with_games(1);
    f.hosts.list[0].reach = Reach::Offline;
    f.settle();
    let lines: Vec<&String> = f.drawn.iter().filter(|t| t.contains("Offline")).collect();
    assert!(
        !lines.is_empty() && lines.iter().all(|t| t.matches("Offline").count() == 1),
        "{lines:?} in {:?}",
        f.drawn
    );
    assert!(
        f.placed
            .iter()
            .all(|(t, r, _)| t != "PCs" || r.bottom() < frame::bar_end(&f.ctx)),
        "{:?}",
        f.drawn
    );
}

/// One line over the title says that the game runs and where, once. A game that isn't running has no such
/// line: the bar names the PC.
#[test]
fn the_game_page_says_where_its_game_runs_over_the_title() {
    let mut f = home_with_games(2);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].info = Some(answer(true, 1000));
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    Arc::make_mut(
        f.hosts.list[0]
            .native
            .library
            .as_mut()
            .expect("the library"),
    )
    .games[0]
        .running = true;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    // The last of a text: the cover without art shows the title too, before the page does.
    let at = |f: &Frames, text: &str| {
        f.placed
            .iter()
            .rfind(|(t, r, _)| t == text && r.top() > frame::bar_end(&f.ctx))
            .map(|p| p.1)
            .unwrap_or_else(|| panic!("{text} in {:?}", f.drawn))
    };
    let (line, title) = (at(&f, "Running on Desk"), at(&f, "Game 00"));
    assert!(
        line.bottom() <= title.top() && line.left() == title.left() + 16.0,
        "over the title, after its dot: {line:?} {title:?}"
    );
    assert_eq!(
        f.drawn.iter().filter(|t| t.contains("Running")).count(),
        1,
        "{:?}",
        f.drawn
    );
    f.l.go(Screen::Game {
        host: pc,
        app: 1001,
    });
    f.settle();
    assert!(
        shows(&f, "Desk")
            && !f
                .drawn
                .iter()
                .any(|t| t.contains("Running on") || t.contains("Suspended")),
        "{:?}",
        f.drawn
    );
}

/// A game's page: the title over one Play with Favourite on its line, its rows under them, and no sentence
/// with nothing to know. Quit game is under Options, and only for a game that runs.
#[test]
fn a_games_page_is_one_play_beside_favourite_over_its_rows() {
    let mut f = home_with_games(2);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    let at = |f: &Frames, text: &str| {
        f.placed
            .iter()
            .rfind(|(t, r, _)| t == text && r.top() > frame::bar_end(&f.ctx))
            .map(|p| p.1)
            .unwrap_or_else(|| panic!("{text} in {:?}", f.drawn))
    };
    assert!(!shows(&f, "Controller") && !shows(&f, "Quit game when I leave"));
    assert!(!f.drawn.iter().any(|line| line.contains(" fps")));
    let (title, play, star, settings) = (
        at(&f, "Game 00"),
        at(&f, "Play"),
        at(&f, "Favourite"),
        at(&f, "Stream settings"),
    );
    assert!(
        title.bottom() <= play.top() && play.bottom() <= settings.top(),
        "{title:?} {play:?} {settings:?}"
    );
    assert!(
        (play.center().y - star.center().y).abs() < 2.0 && play.right() < star.left(),
        "{play:?} {star:?}"
    );
    assert!(!shows(&f, "Quit game"), "{:?}", f.drawn);
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|i| f.ctx.read_response(i))
        .expect("Play has focus")
        .rect;
    assert!(focused.contains(play.center()), "{focused:?}");
    // The rows do what they say.
    let commands = f.click_at(at(&f, "Hide game").center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetHidden { hidden: true, games } if !games.is_empty()))
    );
    click_text(&mut f, "Stream settings");
    assert!(f.drawn.iter().any(|line| line.contains("Use default")));
    let commands = f.click_at(
        at(&f, "Quit game when I leave").center(),
        egui::PointerButton::Primary,
    );
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetQuitOnLeave { enabled: true, .. }))
    );
    f.settle();
    let commands = f.click_at(
        at(&f, "Game settings").center(),
        egui::PointerButton::Primary,
    );
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::AppSettings { .. }))
    );
    open_options(&mut f, "game-options");
    assert!(!shows(&f, "Quit game"), "{:?}", f.drawn);
    f.press(Key::Escape);
    // Running, the stage's words change in place and Quit game joins its options.
    f.settle();
    f.hosts.list[0].info = Some(answer(true, 1000));
    Arc::make_mut(
        f.hosts.list[0]
            .native
            .library
            .as_mut()
            .expect("the library"),
    )
    .games[0]
        .running = true;
    f.settle();
    let resume = at(&f, "Resume");
    assert!(
        (resume.center().y - play.center().y).abs() < 2.0,
        "{resume:?}"
    );
    assert!(!shows(&f, "Quit game"), "{:?}", f.drawn);
    assert_eq!(
        at(&f, "Stream settings").top(),
        settings.top(),
        "no jump for a line that was not there"
    );
    open_options(&mut f, "game-options");
    assert!(shows(&f, "Quit game"), "{:?}", f.drawn);
}

/// nightjar#61: the game's page switches the profile before the stream starts.
#[test]
fn a_games_page_offers_the_profile_only_with_profiles() {
    let mut f = game_page_with_profiles(&[]);
    click_text(&mut f, "Stream settings");
    assert!(!shows(&f, "Active profile"), "{:?}", f.drawn);
    f.l.profiles
        .entries
        .push(crate::config::Profile::new(1, "Quiet", Default::default()));
    f.settle();
    assert!(
        shows(&f, "Active profile") && shows(&f, "Main settings"),
        "{:?}",
        f.drawn
    );
    f.l.profiles.active = Some(1);
    f.settle();
    assert!(
        shows(&f, "Active profile") && shows(&f, "Quiet"),
        "{:?}",
        f.drawn
    );
}

#[test]
fn picking_a_profile_on_the_games_page_sets_and_saves_it() {
    let mut f = game_page_with_profiles(&["Quiet", "Sharp"]);
    assert!(!shows(&f, "Active profile"));
    click_text(&mut f, "Stream settings");
    let at = last_text_at(&f, "Active profile");
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
    assert!(
        shows(&f, "Quiet") && shows(&f, "Sharp"),
        "the list names each profile: {:?}",
        f.drawn
    );
    let at = last_text_at(&f, "Sharp");
    let commands = f.click_at(at, egui::PointerButton::Primary);
    assert_eq!(f.l.profiles.active, Some(2));
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveProfiles)),
        "{} commands",
        commands.len()
    );
    f.settle();
    let at = last_text_at(&f, "Active profile");
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
    let at = last_text_at(&f, "Main settings");
    f.click_at(at, egui::PointerButton::Primary);
    assert_eq!(f.l.profiles.active, None, "Main settings is a choice too");
}

#[test]
fn a_network_rule_decides_the_profile_and_the_row_opens_the_profiles_page() {
    let mut f = game_page_with_profiles(&["Quiet", "Sharp"]);
    click_text(&mut f, "Stream settings");
    f.l.network.wifi = true;
    f.l.profiles.automatic = true;
    f.l.profiles.active = Some(1);
    f.l.profiles.wifi = Some(2);
    f.settle();
    assert!(
        shows(&f, "Sharp") && !shows(&f, "Quiet"),
        "the next stream uses the rule's profile: {:?}",
        f.drawn
    );
    let at = last_text_at(&f, "Active profile");
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
    assert_eq!(f.l.screen, Screen::Profiles);
    assert_eq!(f.l.profiles.active, Some(1), "nothing was changed");
}

/// The game page's profile row and its list (nightjar#61):
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop game_profile_screenshots -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn game_profile_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let mut f = game_page_with_profiles(&["Couch", "Hotel Wi-Fi"]);
    click_text(&mut f, "Stream settings");
    f.size = vec2(1280.0, 800.0);
    f.l.profiles.active = Some(1);
    f.settle();
    f.shoot(&dir, "game-profile");
    let at = last_text_at(&f, "Active profile");
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
    f.shoot(&dir, "game-profile-list");
}

/// A window that changes size on a game page keeps its one canvas: nothing fades behind the
/// settings card for it, at any frame.
#[test]
fn a_game_page_that_changes_size_keeps_its_one_canvas() {
    let mut f = home_with_games(1);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    Arc::make_mut(&mut f.hosts.list[0].art).insert(1000, Art::Missing);
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    for _ in 0..6 {
        f.settle();
    }
    f.size = vec2(1280.0, 1000.0);
    for n in 0..24 {
        f.frame(Vec::new());
        assert_eq!(canvas_fill(&f), *NIGHT, "frame {n}");
        assert_eq!(
            glass::backdrop_of(&f.ctx),
            glass::Backdrop::default(),
            "frame {n}"
        );
    }
}

/// Play pressed before the PC's app list arrives holds, then starts when it lands; it asks for it too.
#[test]
fn play_before_the_list_arrives_starts_when_it_lands() {
    let mut f = home_with_games(1);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::NotLoaded;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::LoadApps(host) if *host == pc))
    );
    assert!(!commands.iter().any(|c| matches!(c, Command::Launch { .. })));
    assert!(f.l.playing_soon(pc, 1000));
    f.hosts.list[0].apps = Apps::Loading;
    let commands = f.frame(Vec::new());
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Launch { .. })),
        "still on its way"
    );
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    let commands = f.frame(Vec::new());
    assert!(
        commands.iter().any(
            |c| matches!(c, Command::Launch { host, app: 1000, resume: false } if *host == pc)
        )
    );
    assert!(!f.l.playing_soon(pc, 1000));
    let commands = f.frame(Vec::new());
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Launch { .. })),
        "once"
    );
}

/// A Play that waited says why when it cannot start, and leaving the page lets it go.
#[test]
fn play_before_the_list_is_loud_when_it_cannot_start_and_ends_with_the_page() {
    let press = |apps: Apps| {
        let mut f = home_with_games(1);
        let pc = f.hosts.list[0].id;
        f.hosts.list[0].apps = Apps::Loading;
        f.l.go(Screen::Game {
            host: pc,
            app: 1000,
        });
        f.settle();
        f.press(Key::Enter);
        assert!(f.l.playing_soon(pc, 1000));
        f.hosts.list[0].apps = apps;
        f
    };
    let mut f = press(Apps::Failed("The PC did not answer".into()));
    f.settle();
    assert!(
        shows(&f, "The stream could not start")
            && shows(
                &f,
                "The app list could not be loaded. The PC did not answer"
            ),
        "{:?}",
        f.drawn
    );
    let mut f = press(Apps::Loaded(Arc::new(vec![game(77)])));
    f.settle();
    assert!(
        shows(&f, "The stream could not start")
            && shows(&f, "The PC’s app list has no entry for this game."),
        "{:?}",
        f.drawn
    );
    // Gone from the page, nothing starts behind the player's back.
    let mut f = press(Apps::Loading);
    f.l.go(Screen::Home);
    f.frame(Vec::new());
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    let commands = f.frame(Vec::new());
    assert!(!commands.iter().any(|c| matches!(c, Command::Launch { .. })));
}

/// Down from the search field goes to the games it filters, as a controller's D-pad does.
#[test]
fn down_from_the_search_field_reaches_the_games() {
    let mut f = home_with_games(4);
    f.l.go(Screen::AllGames);
    f.settle();
    f.l.open_search();
    f.settle();
    assert!(f.ctx.text_edit_focused(), "the field has the keyboard");
    f.press(Key::ArrowDown);
    f.settle();
    assert!(!f.ctx.text_edit_focused(), "Down left the field");
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|i| f.ctx.read_response(i))
        .expect("something has focus")
        .rect;
    assert!(
        focused.top() > frame::bar_end(&f.ctx),
        "a game below the bar: {focused:?}"
    );
}

/// A PC that was set up again never answers its card again. The card says so, and leads to
/// pairing it again and to removing the card.
#[test]
fn a_card_whose_pc_was_set_up_again_offers_pair_again_and_remove() {
    use crate::ui::pcs::PcAction;
    const WHY: &str = "This PC was set up again, or another PC has its address.";
    let mut f = Frames::new(record("Den", true, true), Reach::Offline);
    let id = f.hosts.list[0].id;
    let remove = egui::Id::unique(("pc-action", id)).with("remove");
    f.hosts.list[0].error = Some("The PC did not answer.".into());
    f.settle();
    assert_eq!(f.l.pc_action(&f.hosts.list[0]), PcAction::Wake);
    assert!(!shows(&f, WHY));

    f.hosts.list[0].error = Some(crate::hosts::ANOTHER_PC_ANSWERS.into());
    // One narrow card, and a wide one.
    for width in [360.0, 1280.0] {
        f.size.x = width;
        f.settle();
        assert_eq!(f.l.pc_action(&f.hosts.list[0]), PcAction::PairAgain);
        assert!(shows(&f, WHY), "{:?}", f.drawn);
        let commands = click_text(&mut f, "Pair again");
        assert!(matches!(commands.as_slice(), [Command::PairAgain(pc)] if *pc == id));

        let button = f.ctx.read_response(remove).expect("Remove is on the card");
        let commands = f.click_at(button.rect.center(), egui::PointerButton::Primary);
        assert!(!removes(&commands), "it asks first");
        assert!(matches!(&f.l.dialog, Dialog::ConfirmRemove { host, .. } if *host == id));
        f.l.dialog = Dialog::None;
        f.settle();
    }

    // Unpair lets go of it on this device alone, and says so before.
    let menu = |f: &Frames| HostMenuPage::Manage.options(&f.hosts.list[0]);
    assert!(menu(&f).contains(&HostOption::Unpair));
    f.l.dialog = Dialog::ConfirmUnpair {
        host: id,
        name: "Den".into(),
    };
    f.settle();
    assert!(
        f.drawn
            .iter()
            .any(|t| t.contains("only this device forgets"))
    );
    f.l.dialog = Dialog::None;
    f.hosts.list[0].error = Some("The PC did not answer.".into());
    assert!(!menu(&f).contains(&HostOption::Unpair), "it may only sleep");
    f.hosts.list[0].error = Some(crate::hosts::ANOTHER_PC_ANSWERS.into());

    // One that was known but never paired is no different.
    f.hosts.list[0].record.server_certificate = None;
    f.settle();
    let commands = click_text(&mut f, "Pair again");
    assert!(matches!(commands.as_slice(), [Command::PairAgain(pc)] if *pc == id));
    assert!(shows(&f, WHY) && f.ctx.read_response(remove).is_some());
}

/// The ring of a line of Home's list may leave the scroll area, whose edge would cut it: it is deferred, in a
/// clip wider than the area's.
#[test]
fn a_lines_ring_is_deferred_past_the_scroll_edge() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut deferred = None;
    for pass in 0..2 {
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let area = ui.clip_rect();
            let line = crate::ui::cards::list_row(
                ui,
                "line",
                Id::unique("line"),
                "Portal",
                "Steam",
                None,
                crate::ui::covers::Badge::None,
            );
            if pass == 0 {
                line.request_focus();
            } else {
                deferred = Some((area, glass::take_deferred(ui)));
            }
        });
        let mut delta = output.textures_delta;
        delta.clear();
    }
    let (area, deferred) = deferred.expect("two passes");
    assert_eq!(deferred.len(), 1, "the ring");
    assert!(
        deferred[0].0.width() > area.width() && !deferred[0].1.is_empty(),
        "{:?}",
        deferred[0].0
    );
}
