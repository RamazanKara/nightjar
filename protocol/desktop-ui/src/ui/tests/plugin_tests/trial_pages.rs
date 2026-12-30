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
fn plugin_shelves_keep_the_small_cover_when_wide_art_arrives() {
    for id in ["showcase", "high-score"] {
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
                            pc.art.values().any(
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
