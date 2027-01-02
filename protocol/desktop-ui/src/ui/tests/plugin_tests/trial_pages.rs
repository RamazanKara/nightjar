//! The foot of real launcher pages, including the update notice drawn by the app.
use super::*;
use nightjar_policy::plugin::Event;

fn shoot(f: &Frames, name: &str) {
    if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS") {
        f.shoot(std::path::Path::new(&dir), name);
    }
}

fn trial(f: &mut Frames) {
    f.l.select_plugin(
        &f.ctx,
        Event::Try {
            choice: choice("ledger"),
        },
    );
    f.settle();
    if f.l.tv {
        pad_press(f, Key::ArrowUp);
    }
}

#[test]
fn plugin_trial_scrolls_to_the_last_row_above_the_bar() {
    use demo::Page;
    for zoom in [100, 130] {
        for (page, name) in [
            (Page::Home, "home"),
            (Page::AllGames, "all"),
            (Page::Settings, "settings"),
        ] {
            let mut f = scene("tv", [960., 540.], false);
            f.l.auto_zoom = Some(zoom);
            f.size /= zoom as f32 / 100.;
            demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
            (f.l.settings_view.rail_more, f.l.settings_view.section) = (true, "Video");
            f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
            demo_page(&mut f, page);
            // Refocusing Video after leaving Keep can scroll by itself. Start
            // measuring at the top of each page, before any trial keypress.
            f.l.page_to_top = ToTop::Now;
            f.frame(Vec::new());
            let start = f.l.page_scrolled;
            assert!(start < 0.5, "{name} {zoom}% starts at {start}");
            trial(&mut f);
            if name == "settings" && !f.l.settings_view.stacked {
                pad_press(&mut f, Key::ArrowRight);
            }
            let mut last = f.ctx.memory(|m| m.focused());
            let mut walked = 0;
            for _ in 0..80 {
                // Capture the final page row, before Down enters the trial prompt.
                let previous = std::mem::take(&mut f.shapes);
                pad_press(&mut f, Key::ArrowDown);
                f.settle();
                let id = f.ctx.memory(|m| m.focused());
                if id == last || f.l.plugins.focused_trial_bar() {
                    f.shapes = previous;
                    break;
                }
                walked += 1;
                last = id;
                let row = f.ctx.read_response(id.expect("focus")).expect("row").rect;
                let page = frame::page_rect(&f.ctx);
                let prompt = f.ctx.read_response(Id::unique("plugin-confirm")).unwrap();
                assert!(
                    row.bottom() <= page.bottom() + 0.5 && page.bottom() < prompt.rect.top(),
                    "{name} {zoom}% step {walked} {:?} {row:?} {page:?} {:?}",
                    f.l.focused_key,
                    prompt.rect
                );
            }
            shoot(&f, &format!("tv-last-{name}-{zoom}"));
            assert!(
                (3..80).contains(&walked) && f.l.page_scrolled > start + 50.,
                "{name} {zoom}% walked {walked} scrolled {start} -> {} at {:?}",
                f.l.page_scrolled,
                f.l.focused_key
            );
        }
    }
}

#[test]
fn plugin_trial_keeps_pc_cover_sizes_when_kept() {
    use demo::Page;
    for height in [400, 540] {
        let mut f = scene("tv", [960., height as f32], false);
        demo_page(&mut f, Page::Apps);
        trial(&mut f);
        let width = |f: &Frames| {
            let id = f.ctx.memory(|m| m.focused()).expect("first app");
            let r = f.ctx.read_response(id).unwrap();
            assert!(
                f.l.focused_key
                    .as_ref()
                    .is_some_and(|s| s.starts_with("app:")),
                "{:?}",
                f.l.focused_key
            );
            r.rect.width()
        };
        let during = width(&f);
        shoot(&f, &format!("tv-apps-trial-{height}"));
        f.l.select_plugin(&f.ctx, Event::Keep);
        f.settle();
        let kept = width(&f);
        shoot(&f, &format!("tv-apps-kept-{height}"));
        assert!(
            (kept - during).abs() < 0.5,
            "height {height}: {during} -> {kept}"
        );
    }
}

#[test]
fn plugin_update_notice_clears_the_trial_bar() {
    use crate::update_banner::{UpdateBannerState, show};
    let mut f = scene("desktop", [710., 520.], false);
    demo_page(&mut f, demo::Page::Home);
    trial(&mut f);
    let notice = UpdateBannerState {
        version: "99.88.77".into(),
        url: String::new(),
        progress: None,
        failure_text: None,
        can_install: true,
        opens_page: true,
        held: false,
        install_command: None,
    };
    for _ in 0..5 {
        f.frame_with(Vec::new(), |ctx| {
            show(ctx, &notice);
        });
    }
    shoot(&f, "desktop-update-trial");
    let area = |name| f.ctx.memory(|m| m.area_rect(Id::unique(name))).unwrap();
    let banner = area("update-notice");
    let trial = area("keep-look");
    assert!(banner.bottom() <= trial.top(), "{banner:?} {trial:?}");
}

#[test]
fn plugin_shelves_keep_their_small_pictures_when_wide_art_arrives() {
    for id in ["showcase", "panorama", "high-score"] {
        let mut f = scene("tv", [960., 540.], false);
        f.l.select_plugin(&f.ctx, Event::Use { choice: choice(id) });
        demo_page(&mut f, demo::Page::Home);
        let tiles = |f: &Frames| {
            let end = f
                .ctx
                .read_response(Id::unique("hero-play"))
                .unwrap()
                .rect
                .bottom();
            meshes_drawn(f)
                .into_iter()
                .filter_map(|(mesh, _)| {
                    let r = mesh.calc_bounds();
                    (r.top() > end
                        && r.width() > 50.
                        && r.height() > 45.
                        && f.hosts.list.iter().any(|pc| {
                            pc.art.values().chain(pc.card_art.art.values()).any(
                                |a| matches!(a, Art::Ready(image) if image.id() == mesh.texture_id),
                            )
                        }))
                    .then_some(mesh.texture_id)
                })
                .collect::<Vec<_>>()
        };
        let with = tiles(&f);
        assert!(with.len() >= 2, "{id} {with:?}");
        for pc in &mut f.hosts.list {
            Arc::make_mut(&mut pc.hero_art).clear();
        }
        f.settle();
        assert_eq!(with, tiles(&f), "{id} covers changed with hero art");
    }
}

/// A wide card shows the small copy of its game's wide art and asks for one that is not here. The cover stands in once the
/// game is known to have none, and stays while a failed download is asked for again.
#[test]
fn plugin_wide_cards_ask_for_wide_art_and_fall_back_to_the_cover() {
    use nightjar_policy::console::pictures::{Chosen, PcApp};
    let mut f = scene("tv", [960., 540.], false);
    let choice = choice("showcase");
    f.l.select_plugin(&f.ctx, Event::Use { choice });
    demo_page(&mut f, demo::Page::Home);
    f.settle();
    let texture = |art: &Art| match art {
        Art::Ready(texture) => texture.id(),
        _ => panic!("a picture"),
    };
    // Its middle, where a cover stands: a row also draws cards partly or wholly past its end.
    let shows = |f: &Frames, id| {
        let seen = |m: &egui::epaint::Mesh, clip: Rect| clip.contains(m.calc_bounds().center());
        let drawn = meshes_drawn(f);
        drawn
            .iter()
            .any(|(m, clip)| m.texture_id == id && seen(m, *clip))
    };
    let pc = &f.hosts.list[0];
    // Not the one whose art is on the stage.
    let in_a_card = |app: &&i32| shows(&f, texture(&pc.card_art.art[app]));
    let app = *pc.card_art.art.keys().filter(in_a_card).max().unwrap();
    let wide = texture(&pc.card_art.art[&app]);
    let cover = texture(&pc.art[&app]);
    let asks = |commands: &[Command]| {
        let of = |c: &&Command| matches!(c, Command::RequestCardArt { app: a, .. } if *a == app);
        commands.iter().filter(of).count()
    };
    assert!(shows(&f, wide) && !shows(&f, cover));

    // Also when its cover was chosen on this device.
    let pc = &mut f.hosts.list[0];
    let mut games = pc.library().unwrap().games.iter();
    let game = games.find(|g| g.app_id as i32 == app).unwrap();
    let chosen = Chosen {
        app: PcApp {
            host: pc.record.unique_id.clone(),
            app_id: game.app_id,
            title: game.title.clone(),
            ..PcApp::default()
        },
        picture: Some("mine".into()),
    };
    pc.chosen = Arc::new(vec![chosen]);
    assert!(pc.chosen_art(app).is_some());
    f.settle();
    assert!(shows(&f, wide) && !shows(&f, cover));
    f.hosts.list[0].chosen = Arc::default();

    // Its PC says that it has some.
    let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
    for game in &mut library.games {
        game.artwork.hero = Some("/wide".into());
    }
    f.hosts.list[0].card_art.forget(app);
    let version = f.hosts.list[0]
        .card_picture(app, true)
        .1
        .expect("wanted")
        .to_owned();
    assert_eq!(asks(&f.frame(Vec::new())), 1);
    assert!(!shows(&f, cover), "its wide art may still come");
    let soon = std::time::Instant::now();
    let begin = |f: &mut Frames| f.hosts.list[0].card_art.begin(app, &version, true);
    begin(&mut f);
    assert_eq!(asks(&f.frame(Vec::new())), 0, "asked once");
    assert!(!shows(&f, cover));

    f.hosts.list[0].card_art.fail(app, &version, soon);
    assert_eq!(
        asks(&f.frame(Vec::new())),
        1,
        "a failure is asked for again"
    );
    f.settle();
    assert!(shows(&f, cover));
    begin(&mut f);
    f.settle();
    assert!(shows(&f, cover), "the cover stays meanwhile");

    f.hosts.list[0].card_art.land(app, None, None);
    assert_eq!(asks(&f.frame(Vec::new())), 0, "there is none");
    f.settle();
    assert!(shows(&f, cover));
}

#[test]
fn plugin_lock_failure_reports_keep_and_restores_the_original_palette() {
    let mut f = scene("desktop", [960., 540.], false);
    f.l.plugin_lock_failed(&std::io::Error::other("no locks"));
    demo_page(&mut f, demo::Page::Home);
    trial(&mut f);
    assert!(f.l.plugins.look.is_some());
    f.l.select_plugin(&f.ctx, Event::Keep);
    f.settle();
    let (message, _) = f.l.toast.as_ref().expect("lock failure notice");
    assert_eq!(
        message,
        &trf("The settings were not saved: {}", &[&"no locks"])
    );
    assert!(f.l.plugins.look.is_none());
}

/// The foreground prompt is often closer than the next row. It is a destination
/// only below the last row, including in the columns directly over its buttons.
#[test]
fn plugin_tv_trial_walks_every_column_before_returning_to_keep() {
    use demo::Page;
    for apple in [false, true] {
        for (page, name) in [
            (Page::Apps, "apps"),
            (Page::Home, "home"),
            (Page::AllGames, "all"),
        ] {
            let mut f = scene("tv", [960., 540.], false);
            f.l.apple_tv = apple;
            f.l.favourites.clear();
            demo_page(&mut f, page);
            trial(&mut f);
            if name == "home" {
                let mut view = f.l.home_view();
                view.layout = HomeLayout::Grid;
                f.l.change_view(view, &mut Vec::new());
                f.settle();
            }
            let at = |f: &Frames| f.ctx.memory(|m| m.focused()).expect("cover focus");
            // Apple TV starts on Resume above the PC grid. Home starts on its stage.
            for _ in 0..5 {
                let r = f.ctx.read_response(at(&f)).unwrap().rect;
                if r.height() > r.width() && r.width() > 64. {
                    break;
                }
                pad_press(&mut f, Key::ArrowDown);
            }
            let horizontal = |f: &mut Frames, key: Key| {
                let was = at(f);
                pad_press(f, key);
                assert!(!f.l.plugins.focused_trial_bar(), "{name} {apple} {key:?}");
                at(f) != was
            };
            let below = |f: &Frames| {
                let rect = f.ctx.read_response(at(f)).unwrap().rect;
                f.ctx.viewport(|v| {
                    v.prev_pass
                        .widgets
                        .layers()
                        .flat_map(|(_, w)| w.iter())
                        .filter(|w| {
                            w.sense.is_focusable()
                                && w.enabled
                                && w.rect.top() > rect.bottom()
                                && (w.rect.left() - rect.left()).abs() < 1.
                                && (w.rect.width() - rect.width()).abs() < 1.
                        })
                        .min_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
                        .map(|w| w.id)
                })
            };
            for row in 0..2 {
                for _ in 0..12 {
                    if !horizontal(&mut f, Key::ArrowLeft) {
                        break;
                    }
                }
                let mut columns = 0;
                loop {
                    columns += 1;
                    let here = at(&f);
                    let rect = f.ctx.read_response(here).unwrap().rect;
                    let expected = below(&f);
                    let key = f.l.focused_key.clone();
                    pad_press(&mut f, Key::ArrowDown);
                    assert_eq!(
                        Some(at(&f)),
                        expected,
                        "{name} apple={apple} row={row} col={columns} from {key:?} {rect:?} to {:?}",
                        f.l.focused_key
                    );
                    assert!(!f.l.plugins.focused_trial_bar());
                    if columns == 5 && row == 0 && !apple {
                        shoot(&f, &format!("tv-column-{name}"));
                    }
                    pad_press(&mut f, Key::ArrowUp);
                    assert_eq!(at(&f), here, "{name} {apple} {row} {columns}");
                    if !horizontal(&mut f, Key::ArrowRight) {
                        break;
                    }
                    assert!(columns < 12);
                }
                assert!(columns >= 6, "{name} {row}: {columns} columns");
                for _ in 1..columns {
                    assert!(horizontal(&mut f, Key::ArrowLeft));
                }
                pad_press(&mut f, Key::ArrowDown);
            }
            let mut last = at(&f);
            for _ in 0..32 {
                last = at(&f);
                let next = below(&f);
                pad_press(&mut f, Key::ArrowDown);
                if f.l.plugins.focused_trial_bar() {
                    assert!(next.is_none(), "{name} {apple}: skipped a remaining row");
                    break;
                }
                assert_eq!(next, Some(at(&f)), "{name} {apple}: stayed in first column");
            }
            assert_eq!(
                at(&f),
                Id::unique("plugin-confirm"),
                "{name} {apple} {:?}",
                f.l.focused_key
            );
            pad_press(&mut f, Key::ArrowUp);
            assert_eq!(at(&f), last, "{name} {apple}: resume from Keep");
        }
    }
}

#[test]
fn wide_card_uses_the_cover_when_the_pc_removes_its_picture() {
    let mut f = scene("tv", [960., 540.], false);
    demo_page(&mut f, demo::Page::Home);
    let pc = &mut f.hosts.list[0];
    let app = *pc.card_art.art.keys().next().unwrap();
    let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
    library
        .games
        .iter_mut()
        .find(|g| g.app_id as i32 == app)
        .unwrap()
        .artwork
        .hero = None;
    assert!(pc.card_picture(app, false).0.is_none());
    Arc::make_mut(&mut pc.card_art.art).insert(app, Art::Dropped);
    assert!(pc.card_picture(app, false).0.is_none());
}
