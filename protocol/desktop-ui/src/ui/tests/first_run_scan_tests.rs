//! The first run's scan and what it finds: its ruby ring alone asks for frames while the page rests,
//! at most thirty a second and only while the network is searched with nothing found, and a found
//! PC is a card with the page's one ruby action.

use super::*;
use std::sync::Mutex;
use std::time::Duration;

/// The first run on the PCs page, at rest.
fn scanning() -> Frames {
    let mut f = first_run_frames(Vec::new());
    f.l.go(Screen::Hosts);
    rest(&mut f);
    f
}

/// Past every spring and fade.
fn rest(f: &mut Frames) {
    for _ in 0..4 {
        f.settle();
    }
}

/// `count` PCs found on the network being searched, none of them paired yet.
fn found(count: usize) -> Hosts {
    let records = (0..count)
        .map(|n| HostRecord {
            address: format!("192.0.2.{}", 20 + n),
            ..record(&format!("PC {n}"), false, false)
        })
        .collect();
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    hosts.discovering = true;
    for host in &mut hosts.list {
        host.reach = Reach::Online;
    }
    hosts
}

/// How soon each frame asked for from here on is wanted, as it is asked.
fn asked(f: &Frames) -> Arc<Mutex<Vec<Duration>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let sink = asked.clone();
    f.ctx
        .set_repaint_observer(move |info| sink.lock().unwrap().push(info.delay));
    asked
}

/// The scan's rings in the last frame, the standing ones from the inside out and the ruby one last, as
/// (centre, radius, line width, colour).
fn rings(f: &Frames) -> Vec<(Pos2, f32, f32, Color32)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(Pos2, f32, f32, Color32)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            egui::Shape::Circle(c)
                if c.fill == Color32::TRANSPARENT && [1.25, 1.75].contains(&c.stroke.width) =>
            {
                out.push((c.center, c.radius, c.stroke.width, c.stroke.color));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &f.shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

/// The rings that stand, and with the ruby one that runs outwards.
const STANDING: usize = 10;
const SCANNING: usize = STANDING + 1;

/// How many found PCs the scan shows: green dots on its rings.
fn dots(f: &Frames) -> usize {
    fn walk(shape: &egui::Shape, out: &mut Vec<Pos2>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            egui::Shape::Circle(c) if c.fill == *crate::theme::OK => out.push(c.center),
            _ => {}
        }
    }
    let rings = rings(f);
    let on_a_ring = |at: &&Pos2| {
        let (center, step) = (rings[0].0, rings[0].1);
        let out = (**at - center).length() / step;
        out > 0.5 && (out - out.round()).abs() < 0.01
    };
    let mut greens = Vec::new();
    for clipped in &f.shapes {
        walk(&clipped.shape, &mut greens);
    }
    greens.iter().filter(on_a_ring).count()
}

/// The last row of every sentence that takes several, in the languages that part their words by spaces.
fn last_rows(f: &Frames) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => {
                let spaces = t.galley.text().matches(' ').count();
                let last = t.galley.rows.iter().skip(1).last().filter(|_| spaces > 4);
                out.extend(last.map(|row| row.text()));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    f.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

fn at(f: &Frames, text: &str) -> Rect {
    f.placed
        .iter()
        .find(|(t, ..)| t == text)
        .map(|p| p.1)
        .unwrap_or_else(|| panic!("{text} in {:?}", f.drawn))
}

fn focused(f: &Frames) -> Rect {
    f.ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .expect("something has the focus")
        .rect
}

#[test]
fn the_scan_asks_for_thirty_frames_a_second_at_most_and_stops_with_the_search() {
    let mut f = scanning();
    let before = rings(&f);
    assert_eq!(before.len(), SCANNING, "{before:?}");
    let asked = asked(&f);
    for _ in 0..6 {
        f.frame(Vec::new());
    }
    let delays = std::mem::take(&mut *asked.lock().unwrap());
    assert!(!delays.is_empty(), "the scan asks for its next frame");
    let frame = Duration::from_secs_f32(1.0 / 30.0);
    assert!(
        delays.iter().all(|delay| *delay >= frame),
        "never sooner than a thirtieth of a second: {delays:?}"
    );
    let moved = rings(&f);
    assert_ne!(moved[STANDING], before[STANDING], "the ruby ring moves");
    assert_eq!(moved[..STANDING], before[..STANDING], "and it alone");
    // The search stops: the ruby ring is gone, and the page asks for nothing.
    f.hosts.discovering = false;
    rest(&mut f);
    asked.lock().unwrap().clear();
    let standing = rings(&f);
    assert_eq!(standing.len(), STANDING, "{standing:?}");
    for _ in 0..4 {
        f.frame(Vec::new());
    }
    assert!(
        asked.lock().unwrap().is_empty(),
        "{:?}",
        asked.lock().unwrap()
    );
    assert_eq!(rings(&f), standing);
}

#[test]
fn a_found_pc_is_a_dot_on_the_scan_and_the_page_rests() {
    let mut f = scanning();
    assert_eq!(dots(&f), 0);
    f.hosts = found(1);
    f.frame(Vec::new());
    assert_eq!(rings(&f).len(), STANDING, "the ruby ring stops at once");
    rest(&mut f);
    assert_eq!((rings(&f).len(), dots(&f)), (STANDING, 1));
    let asked = asked(&f);
    for _ in 0..4 {
        f.frame(Vec::new());
    }
    assert!(
        asked.lock().unwrap().is_empty(),
        "{:?}",
        asked.lock().unwrap()
    );
    // The PC is gone again: so is its card, and the scan is back.
    let mut none = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    none.discovering = true;
    f.hosts = none;
    rest(&mut f);
    assert_eq!((rings(&f).len(), dots(&f)), (SCANNING, 0));
    assert!(!shows(&f, "Pair"), "{:?}", f.drawn);
}

/// A standing scan repaints only for the change to guidance after 10 seconds.
fn assert_standing_repaints(asked: &Mutex<Vec<Duration>>) {
    let delays = asked.lock().unwrap();
    assert!(
        !delays.is_empty(),
        "empty search schedules the change to guidance"
    );
    assert!(
        delays
            .iter()
            .all(|d| *d >= Duration::from_secs(5) && *d <= Duration::from_secs(11)),
        "expected only the 10 s settle timer, got {delays:?}"
    );
}

#[test]
fn with_reduced_motion_the_scan_stands_without_animation_repaints() {
    let mut f = first_run_frames(Vec::new());
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    f.l.go(Screen::Hosts);
    rest(&mut f);
    let standing = rings(&f);
    assert_eq!(standing.len(), SCANNING, "{standing:?}");
    assert!(
        standing[..STANDING]
            .windows(2)
            .all(|w| w[0].0 == w[1].0 && w[1].1 > w[0].1 + 20.0),
        "one centre, apart from one another: {standing:?}"
    );
    let asked = asked(&f);
    for _ in 0..4 {
        f.frame(Vec::new());
    }
    assert_standing_repaints(&asked);
    assert_eq!(rings(&f), standing);
}

#[test]
fn high_contrast_shows_a_scan_that_stands() {
    let mut f = first_run_frames(Vec::new());
    f.l.settings.high_contrast = true;
    f.l.go(Screen::Hosts);
    rest(&mut f);
    let ring = rings(&f);
    assert_eq!(ring.len(), SCANNING, "{ring:?}");
    let asked = asked(&f);
    for _ in 0..4 {
        f.frame(Vec::new());
    }
    assert_standing_repaints(&asked);
    assert_eq!(rings(&f), ring);
}

/// The scan's bird stands clear of the bar and of the page's words, which start at the page's margin
/// with Add PC and the link under them, whole in the window, in the design's window, the smallest and
/// an ultrawide.
#[test]
fn the_scan_and_its_words_fit_every_window() {
    for size in [
        vec2(1280.0, 800.0),
        vec2(720.0, 480.0),
        vec2(2560.0, 1080.0),
    ] {
        let mut f = first_run_frames(Vec::new());
        f.l.settings.reduce_motion = ReduceMotion::Reduce;
        f.size = size;
        f.l.go(Screen::Hosts);
        rest(&mut f);
        let (center, step, ..) = rings(&f)[0];
        let bird = Rect::from_center_size(center, Vec2::splat(2.0 * step));
        let (words, add, link) = (
            at(&f, "Searching for PCs\u{2026}"),
            at(&f, "Add PC"),
            at(&f, "How to connect"),
        );
        assert!(
            bird.top() >= frame::bar_end(&f.ctx) - 0.5 && bird.right() <= size.x,
            "{size:?}: under the bar, {bird:?}"
        );
        for text in [words, add, link] {
            assert!(!bird.intersects(text), "{size:?}: {bird:?} {text:?}");
        }
        let left = frame::margins(&f.ctx).0;
        assert!((words.left() - left).abs() < 2.0, "{size:?}: {words:?}");
        assert!(
            words.bottom() <= add.top() && link.bottom() <= size.y && link.right() <= size.x,
            "{size:?}: {words:?} {add:?} {link:?}"
        );
        assert!(
            focused(&f).contains(add.center()),
            "{size:?}: Add PC has the focus"
        );
        // The link's words keep 12 points clear of that focus ring, at its widest (high contrast's).
        let ring =
            focused(&f).expand(design_tokens::HC_FOCUS_GAP + design_tokens::HC_FOCUS_RING_WIDTH);
        assert!(
            !ring.expand(12.0).intersects(link),
            "{size:?}: {link:?} beside a ring that ends at {ring:?}"
        );
    }
}

/// The way to a first PC is whole in sight: its steps and actions stand clear of the scan's bird with nothing
/// to scroll for, on phones and TVs, with large text (a smaller window here) and in long words too.
#[test]
fn the_steps_and_their_actions_fit_every_window() {
    use super::super::safe_area::{MobileContext, SafeAreaInsets, set_mobile_context};
    use crate::config::Language;
    let (computer, phone, tv) = ((false, false), (true, false), (false, true));
    // What the phone's own bars take at the top and the bottom.
    let whole = (0.0, 0.0);
    let mut wrong = Vec::new();
    for (size, (top, bottom), (ios, tv)) in [
        (vec2(1440.0, 900.0), whole, computer),
        (vec2(960.0, 600.0), whole, computer),
        (vec2(720.0, 480.0), whole, computer),
        (vec2(393.0, 852.0), (47.0, 34.0), phone),
        (vec2(375.0, 667.0), (20.0, 0.0), phone),
        (vec2(844.0, 390.0), (0.0, 21.0), phone),
        (vec2(667.0, 375.0), whole, phone),
        (vec2(832.0, 750.0), (30.0, 20.0), phone),
        (vec2(750.0, 832.0), (30.0, 20.0), phone),
        (vec2(960.0, 540.0), whole, tv),
        (vec2(768.0, 432.0), whole, tv),
        (vec2(640.0, 360.0), whole, tv),
    ] {
        for language in Language::ALL {
            for searching in [true, false] {
                let mut f = first_run_frames(Vec::new());
                f.l.settings.reduce_motion = ReduceMotion::Reduce;
                f.l.settings.language = language;
                (f.l.ios, f.l.tv) = (ios, tv);
                if tv {
                    f.l.input_source = crate::input_source::InputSource::Remote;
                }
                f.l.network.offline = !searching;
                let mobile = MobileContext {
                    safe: SafeAreaInsets {
                        top,
                        bottom,
                        ..SafeAreaInsets::ZERO
                    },
                    touch_device: ios,
                    ..Default::default()
                };
                set_mobile_context(&f.ctx, mobile);
                f.size = size;
                f.l.go(Screen::Hosts);
                rest(&mut f);
                let what = format!("{size:?} {language:?} searching {searching}");
                let (center, step, ..) = rings(&f)[0];
                let bird = Rect::from_center_size(center, Vec2::splat(1.6 * step));
                let page = frame::page_top(&f.ctx);
                let seen: Vec<_> = f.placed.iter().filter(|p| p.1.top() > page).collect();
                assert!(seen.len() >= 5, "{what}: {:?}", f.drawn);
                for (text, rect, _) in seen {
                    if bird.intersects(*rect) || rect.bottom() > size.y || rect.right() > size.x {
                        wrong.push(format!("{what}: {text} at {rect:?}, the bird at {bird:?}"));
                    }
                }
                for row in last_rows(&f) {
                    if !row.trim().contains(' ') {
                        wrong.push(format!("{what}: {row} stands alone"));
                    }
                }
                let last = f.ctx.read_response(Id::unique("first-run-help"));
                // With the ring around it, which a finger never shows.
                let ring = if ios {
                    0.0
                } else {
                    design_tokens::FOCUS_GAP_TV + design_tokens::FOCUS_RING_WIDTH_TV
                };
                let last = last.expect("the last action").rect.bottom() + ring;
                let end = size.y - frame::foot(&f.ctx).max(bottom);
                if last > end || f.l.page_scrolled >= 0.5 {
                    let scrolled = f.l.page_scrolled;
                    wrong.push(format!(
                        "{what}: {} past the end, scrolled by {scrolled}",
                        last - end
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A heading that takes two rows starts both at the page's edge.
#[test]
fn a_wrapped_headings_rows_start_at_one_edge() {
    fn starts(shape: &egui::Shape, out: &mut Vec<(char, f32)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| starts(s, out)),
            egui::Shape::Text(t) if t.galley.text() == "Searching for PCs\u{2026}" => {
                let first = |row: &egui::epaint::text::PlacedRow| {
                    let glyph = row.glyphs.first().expect("a row has letters");
                    (glyph.chr, row.pos.x + glyph.pos.x)
                };
                out.extend(t.galley.rows.iter().map(first));
            }
            _ => {}
        }
    }
    for width in [860.0, 900.0, 960.0, 1000.0] {
        let mut f = first_run_frames(Vec::new());
        f.size = vec2(width, 600.0);
        f.l.go(Screen::Hosts);
        rest(&mut f);
        let mut rows = Vec::new();
        f.shapes.iter().for_each(|s| starts(&s.shape, &mut rows));
        assert!(!rows.is_empty(), "{width}: {:?}", f.drawn);
        assert!(
            rows.iter().all(|row| row.0 != ' ' && row.1.abs() < 0.5),
            "{width}: {rows:?}"
        );
    }
}

#[test]
fn several_found_pcs_share_a_row_with_the_one_ruby_action_on_the_first() {
    let mut f = scanning();
    f.hosts = found(3);
    rest(&mut f);
    let ids: Vec<u64> = f.hosts.list.iter().map(|host| host.id).collect();
    let place = |f: &Frames, id: Id| f.ctx.read_response(id).expect("it is drawn").rect;
    let card = |id: u64| Id::unique(("found-card", id));
    let cards: Vec<Rect> = ids.iter().map(|id| place(&f, card(*id))).collect();
    assert!(
        cards.windows(2).all(|w| w[1].left() > w[0].right()
            && w[1].top() == w[0].top()
            && w[1].size() == w[0].size()),
        "one row of cards the same size: {cards:?}"
    );
    let page = frame::margins(&f.ctx);
    assert!(
        cards[0].left() >= page.0 - 0.5 && cards[2].right() <= f.size.x - page.1 + 0.5,
        "{cards:?}"
    );
    let actions: Vec<Rect> = ids
        .iter()
        .map(|id| place(&f, card(*id).with("pair")))
        .collect();
    for (n, (card, action)) in cards.iter().zip(&actions).enumerate() {
        let name = at(&f, &format!("PC {n}"));
        assert!(
            card.contains_rect(name)
                && card.contains_rect(*action)
                && name.bottom() <= action.top(),
            "{card:?} {name:?} {action:?}"
        );
    }
    // Ruby once: the first card's Pair is the solid one.
    let mut inks = Vec::new();
    for clipped in &f.shapes {
        galley_inks(&clipped.shape, "Pair", &mut inks);
    }
    assert_eq!(inks.len(), 3, "{:?}", f.drawn);
    assert_eq!(
        inks.iter().filter(|ink| **ink == glass::on_play()).count(),
        1,
        "{inks:?}"
    );
    assert!(
        focused(&f).contains(actions[0].center()),
        "the first has the focus"
    );
    // Over the first card's options to the next card.
    f.press(Key::ArrowRight);
    f.press(Key::ArrowRight);
    assert!(
        focused(&f).contains(actions[1].center()),
        "Right goes to the next card's: {:?}",
        focused(&f)
    );
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Pair(host) if *host == ids[1])),
        "and Enter pairs with that PC"
    );
}

#[test]
fn a_found_card_says_how_the_pc_stands_and_where_and_takes_the_mouse() {
    let mut f = scanning();
    f.hosts = found(1);
    rest(&mut f);
    let id = f.hosts.list[0].id;
    assert!(shows(&f, "Not paired \u{b7} 192.0.2.20"), "{:?}", f.drawn);
    let card = f
        .ctx
        .read_response(Id::unique(("found-card", id)))
        .expect("the card")
        .rect;
    let (name, pair) = (at(&f, "PC 0"), at(&f, "Pair"));
    assert!(
        card.contains_rect(name) && card.contains_rect(pair),
        "{card:?} {name:?} {pair:?}"
    );
    // The card itself pairs too, and its options open beside it.
    let commands = f.click_at(name.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Pair(host) if *host == id)),
        "a click on the card"
    );
    let commands = f.click_at(pair.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Pair(host) if *host == id)),
        "a click on Pair"
    );
    f.click_at(name.center(), egui::PointerButton::Secondary);
    assert!(f.options_open(), "the other button opens the PC's options");
}

/// A window few points wide (the smallest one at the largest interface size) stacks the cards and
/// keeps each whole.
#[test]
fn found_cards_in_a_narrow_window_stand_under_each_other() {
    let mut f = scanning();
    f.hosts = found(2);
    f.size = vec2(480.0, 480.0);
    rest(&mut f);
    let cards: Vec<Rect> = f
        .hosts
        .list
        .iter()
        .map(|host| Id::unique(("found-card", host.id)))
        .map(|id| f.ctx.read_response(id).expect("the card").rect)
        .collect();
    assert!(
        cards[1].top() >= cards[0].bottom() && cards[1].left() == cards[0].left(),
        "{cards:?}"
    );
    assert!(cards.iter().all(|c| c.left() >= 0.0 && c.right() <= 480.0));
    let (name, pair) = (at(&f, "PC 0"), at(&f, "Pair"));
    assert!(pair.top() >= name.bottom(), "{name:?} {pair:?}");
    assert!(name.right() <= cards[0].right() && pair.right() <= cards[0].right());
}
