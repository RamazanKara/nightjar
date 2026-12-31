//! The list "USB devices" and its question: edges, stillness, and what each press does.

use super::*;
use crate::strings::{Lang, with_lang};
use crate::ui::usb_devices::*;
use egui::PointerButton::Primary;
use std::collections::BTreeMap;
use std::fmt::Write;

/// Where the parts of a row were drawn.
#[derive(Clone, Debug)]
struct Edges {
    row: Rect,
    icon: Rect,
    name: Rect,
    state: Rect,
    act: Option<Rect>,
    more: Option<Rect>,
}

/// What the last pass drew, the last of each where a part was drawn twice.
fn parts(ctx: &egui::Context) -> Vec<(&'static str, Rect)> {
    ctx.data(|d| d.get_temp::<Drawn>(drawn_id()))
        .map(|(_, parts)| parts)
        .unwrap_or_default()
}

fn rows(ctx: &egui::Context) -> Vec<Edges> {
    let parts = parts(ctx);
    let of_rows = parts.iter().filter(|(part, _)| !part.starts_with("card."));
    let mut rows: Vec<BTreeMap<&str, Rect>> = Vec::new();
    for (part, at) in of_rows {
        if *part == "row" {
            rows.push(BTreeMap::new());
        }
        rows.last_mut().expect("a row first").insert(part, *at);
    }
    let edges = |row: &BTreeMap<&str, Rect>| Edges {
        row: row["row"],
        icon: row["icon"],
        name: row["name"],
        state: row["state"],
        act: row.get("act").copied(),
        more: row.get("more").copied(),
    };
    rows.iter().map(edges).collect()
}

/// Where the parts of the card were drawn.
#[derive(Clone, Copy, Debug)]
struct Card {
    title: Rect,
    state: Rect,
    text: Rect,
    no: Rect,
    yes: Rect,
}

fn card(ctx: &egui::Context) -> Card {
    let parts: BTreeMap<_, _> = parts(ctx).into_iter().collect();
    Card {
        title: parts["card.title"],
        state: parts["card.state"],
        text: parts["card.text"],
        no: parts["card.no"],
        yes: parts["card.yes"],
    }
}

/// Writes where the parts of the rows and of the card were drawn, in points, beside a picture.
pub(crate) fn write_edges(ctx: &egui::Context, file: &std::path::Path) {
    let mut out = String::new();
    let mut line = |what: &str, rect: Rect| {
        let [l, r, t, b] = [rect.left(), rect.right(), rect.top(), rect.bottom()];
        writeln!(
            out,
            "{what} left {l:.1} right {r:.1} top {t:.1} bottom {b:.1}"
        )
        .unwrap();
    };
    for (index, edges) in rows(ctx).into_iter().enumerate() {
        line(&format!("row{index}.card"), edges.row);
        line(&format!("row{index}.icon"), edges.icon);
        line(&format!("row{index}.name"), edges.name);
        line(&format!("row{index}.state"), edges.state);
        if let Some(act) = edges.act {
            line(&format!("row{index}.act"), act);
        }
        if let Some(more) = edges.more {
            line(&format!("row{index}.more"), more);
        }
    }
    for (part, at) in parts(ctx) {
        if part.starts_with("card.") {
            line(part, at);
        }
    }
    if !out.is_empty() {
        std::fs::write(file, out).expect("the edges");
    }
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    ctx
}

/// Draws `add` in a window this wide.
fn draw<R>(
    ctx: &egui::Context,
    size: Vec2,
    events: Vec<egui::Event>,
    mut add: impl FnMut(&mut Ui) -> R,
) -> (R, Vec<egui::epaint::ClippedShape>) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut answer = None;
    let mut output = ctx.run_ui(input, |ui| answer = Some(add(ui)));
    output.textures_delta.clear();
    (answer.expect("a frame"), output.shapes)
}

/// A list `width` wide with everything the demo has, and where its parts ended up.
fn listed(width: f32) -> Vec<Edges> {
    let (ctx, lines) = (context(), demo_playing());
    for _ in 0..3 {
        draw(&ctx, vec2(width, 900.0), Vec::new(), |ui| {
            page_list(ui, &lines, &mut Vec::new());
        });
    }
    rows(&ctx)
}

fn mouse(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: Primary,
        pressed,
        modifiers: Default::default(),
    }
}

/// Every icon, name, state line, action and "…" stands on the same edges, and every row is as high.
#[test]
fn the_rows_share_their_edges_at_every_width() {
    for width in [280.0, 343.0, 408.0, 720.0] {
        let rows = listed(width);
        assert_eq!(rows.len(), 5);
        let same = |what: &str, at: &dyn Fn(&Edges) -> Option<f32>| {
            let all: Vec<f32> = rows.iter().filter_map(at).collect();
            let spread = all.iter().copied().fold(f32::MIN, f32::max)
                - all.iter().copied().fold(f32::MAX, f32::min);
            assert!(spread < 0.5, "{what} at {width}: {all:?}");
        };
        same("icons", &|e| Some(e.icon.left()));
        same("names", &|e| Some(e.name.left()));
        same("state lines", &|e| Some(e.state.left()));
        same("actions", &|e| e.act.map(|r| r.left()));
        same("action ends", &|e| e.act.map(|r| r.right()));
        same("more", &|e| e.more.map(|r| r.right()));
        same("heights", &|e| e.act.map(|_| e.row.height()));
        for edges in &rows {
            assert_eq!(edges.name.left(), edges.state.left());
            if let Some(act) = edges.act {
                assert!(edges.row.contains_rect(act));
                assert!(!act.intersects(edges.name) && !act.intersects(edges.state));
            }
        }
    }
}

/// A narrow list puts the action under the words in every row, a wide one in none.
#[test]
fn the_action_goes_under_the_words_for_the_whole_list_or_not_at_all() {
    let under = |width| -> Vec<bool> {
        let rows = listed(width);
        let act = |e: &Edges| e.act.map(|act| act.top() >= e.state.bottom());
        rows.iter().filter_map(act).collect()
    };
    assert!(under(280.0).iter().all(|under| *under));
    assert!(under(720.0).iter().all(|under| !under));
}

/// In the narrow Control Center no word leaves the panel, with every "…" open once and in the
/// languages with the longest words.
#[test]
fn the_control_centers_list_keeps_its_words_inside() {
    for lang in [Lang::Es, Lang::De, Lang::Ja] {
        with_lang(lang, || {
            let (ctx, lines) = (context(), demo_playing());
            for open in &lines {
                ctx.data_mut(|d| d.insert_temp(open_id(), open.at.clone()));
                let size = vec2(312.0, 1200.0);
                let list = |ui: &mut Ui| panel_list(ui, &lines, false);
                draw(&ctx, size, Vec::new(), list);
                let (_, shapes) = draw(&ctx, size, Vec::new(), list);
                let mut words = Vec::new();
                for clipped in &shapes {
                    let all = &mut words;
                    collect_placed(&clipped.shape, clipped.clip_rect, all);
                }
                assert!(
                    words.iter().any(|(text, ..)| text.starts_with("USB ")),
                    "{words:?}"
                );
                for (text, at, _) in &words {
                    assert!(
                        at.left() >= -0.5 && at.right() <= 312.5,
                        "{lang:?}: {text:?} at {at:?}"
                    );
                }
            }
        });
    }
}

/// A device unplugged while a button of another is held leaves that press with nobody.
#[test]
fn a_press_never_lands_on_the_device_that_moved_into_its_place() {
    let size = vec2(600.0, 900.0);
    let lines = demo_playing();
    let across = |after: &[Line]| {
        let ctx = context();
        let list =
            |lines: &[Line], events| draw(&ctx, size, events, |ui| panel_list(ui, lines, false)).0;
        list(&lines, Vec::new());
        list(&lines, Vec::new());
        let at = rows(&ctx)[0].act.expect("an action").center();
        list(&lines, vec![egui::Event::PointerMoved(at), mouse(at, true)]);
        list(after, Vec::new());
        list(after, vec![mouse(at, false)])
    };
    assert_eq!(across(&lines), Some((0, Press::Act(Act::GiveBack))));
    assert_eq!(across(&lines[1..]), None);
    // The same device, given back meanwhile: the row now offers something else.
    let mut changed = lines.clone();
    changed[0].act = Some(Press::Act(Act::Use));
    assert_eq!(across(&changed), None);
}

fn question(stage: Stage) -> Question {
    let device = demo_plugged().swap_remove(0);
    Question {
        device,
        host: 1,
        pc: "Living Room PC".into(),
        stage,
        once: false,
    }
}

/// Nothing in the card moves from one stage to the next, and it takes no press at first, nor right
/// after its window changed its shape.
#[test]
fn the_card_keeps_its_places_and_waits_half_a_second() {
    for over_stream in [false, true] {
        let ctx = context();
        let (mut time, mut size) = (0.0, vec2(1280.0, 800.0));
        let mut frame = |stage, events: Vec<egui::Event>, after: f64, taller: f32| {
            time += after;
            size.y += taller;
            let question = question(stage);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut answer = None;
            let mut output = ctx.run_ui(input, |ui| {
                let show = if over_stream {
                    question_over_stream
                } else {
                    question_card
                };
                answer = show(&ui.ctx().clone(), &question, None);
            });
            output.textures_delta.clear();
            (answer, card(&ctx))
        };
        let ask = || Stage::Ask;
        for _ in 0..3 {
            frame(ask(), Vec::new(), 0.016, 0.0);
        }
        let (_, first) = frame(ask(), Vec::new(), 0.016, 0.0);
        let yes = first.yes.center();
        frame(
            ask(),
            vec![egui::Event::PointerMoved(yes), mouse(yes, true)],
            0.016,
            0.0,
        );
        let (early, _) = frame(ask(), vec![mouse(yes, false)], 0.6, 0.0);
        assert_eq!(early, None, "a press that was meant for something else");
        for stage in question(ask()).stages() {
            frame(stage.clone(), Vec::new(), 0.2, 0.0);
            let (_, card) = frame(stage.clone(), Vec::new(), 0.2, 0.0);
            for (what, was, is) in [
                ("title", first.title.min, card.title.min),
                ("state", first.state.min, card.state.min),
                ("text", first.text.min, card.text.min),
                ("no", first.no.min, card.no.min),
                ("yes", first.yes.min, card.yes.min),
            ] {
                assert!((was - is).length() < 0.5, "{what} moves at {stage:?}");
            }
            assert!(card.no.right() < card.yes.left());
            assert!((card.no.left() - card.text.left()).abs() < 0.5, "{card:?}");
        }
        frame(ask(), vec![mouse(yes, true)], 0.6, 0.0);
        let (late, _) = frame(ask(), vec![mouse(yes, false)], 0.016, 0.0);
        assert_eq!(late, Some(Answer::Yes));
        // Folded or turned: the hand was on its way to where the button stood.
        frame(ask(), Vec::new(), 0.6, -100.0);
        let (_, moved) = frame(ask(), Vec::new(), 0.1, 0.0);
        let yes = moved.yes.center();
        frame(
            ask(),
            vec![egui::Event::PointerMoved(yes), mouse(yes, true)],
            0.1,
            0.0,
        );
        let (turned, _) = frame(ask(), vec![mouse(yes, false)], 0.016, 0.0);
        assert_eq!(turned, None);
    }
}

/// A paired PC in `state` in a launcher with the demo's devices plugged in.
#[test]
fn the_card_over_the_stream_is_whole_at_every_size() {
    for size in [
        (1280.0, 800.0),
        (960.0, 540.0),
        (640.0, 360.0),
        (360.0, 640.0),
    ] {
        let ctx = context();
        let size = Vec2::from(size);
        for _ in 0..4 {
            draw(&ctx, size, Vec::new(), |ui| {
                question_over_stream(&ui.ctx().clone(), &question(Stage::Ask), None);
            });
        }
        let card = card(&ctx);
        let glass = card
            .title
            .union(card.yes)
            .union(card.no)
            .expand(DIALOG_MARGIN);
        let screen = Rect::from_min_size(Pos2::ZERO, size).expand(0.5);
        assert!(
            screen.shrink(space::L).contains_rect(glass),
            "{size:?}: {glass:?}"
        );
    }
}

fn plugged(state: UsbHostState) -> Frames {
    let mut f = Frames::new(record("Couch PC", true, false), Reach::Online);
    f.hosts.list[0].info = Some(answer(true, 0));
    f.hosts.list[0].native.capabilities = Some(usb_native(state));
    let mut devices = demo_plugged();
    devices[0].asks = None;
    f.l.usb.plugged = Some(devices);
    f.settle();
    f
}

fn click(f: &mut Frames, words: &str) -> Vec<Command> {
    for _ in 0..12 {
        f.settle();
    }
    click_text(f, words)
}

#[test]
fn a_new_wheel_is_asked_about_once_and_comes_along_from_then_on() {
    let mut f = plugged(UsbHostState::Ready);
    assert_eq!(f.l.usb_ask(&f.hosts, |_| false), None, "just plugged in");
    assert_eq!(f.l.usb_ask(&f.hosts, |_| true).as_deref(), Some("1-1"));
    f.settle();
    assert!(shows(&f, "Logitech G29") && shows(&f, "Use it on Couch PC?"));
    let commands = click(&mut f, "Use on PC");
    assert!(commands.iter().any(|c| matches!(c, Command::SaveSettings)));
    assert_eq!(f.l.settings.usb_auto, ["046d:c24f"]);
    assert!(f.no_dialog() && f.l.toast.is_some());
    // The stick is next, and "Keep here" is remembered as well.
    assert_eq!(f.l.usb_ask(&f.hosts, |_| true).as_deref(), Some("1-3"));
    click(&mut f, "Keep here");
    assert_eq!(f.l.settings.usb_ignored, ["044f:b10a"]);
    assert_eq!(
        f.l.usb_ask(&f.hosts, |_| true),
        None,
        "a drive is not asked about"
    );
}

#[test]
fn nobody_is_asked_without_a_pc_that_takes_it_or_with_the_setting_off() {
    for state in [
        UsbHostState::Off,
        UsbHostState::NotAllowed,
        UsbHostState::Unknown,
    ] {
        let mut f = plugged(state);
        assert_eq!(f.l.usb_ask(&f.hosts, |_| true), None, "{state:?}");
    }
    let mut f = plugged(UsbHostState::Ready);
    f.l.settings.usb_ask = false;
    assert_eq!(f.l.usb_ask(&f.hosts, |_| true), None);
    // Something else is open.
    let mut f = plugged(UsbHostState::Ready);
    f.l.dialog = Dialog::Message {
        title: "Hello".into(),
        body: String::new(),
    };
    assert_eq!(f.l.usb_ask(&f.hosts, |_| true), None);
}

/// Yes for a PC that has never been set up leads on to its one step in the same card.
#[test]
fn the_card_goes_on_to_the_pcs_one_step_and_ends_when_it_is_done() {
    let mut f = plugged(UsbHostState::NeedsSetup);
    f.l.usb_ask(&f.hosts, |_| true);
    click(&mut f, "Use on PC");
    f.settle();
    assert!(shows(&f, "Couch PC needs one step"));
    assert!(
        f.l.settings.usb_auto.is_empty(),
        "the PC cannot take it yet"
    );
    let commands = click(&mut f, "Set up");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetUpUsb { .. }))
    );
    f.settle();
    assert!(shows(&f, "Setting up USB devices on Couch PC"));
    f.hosts.list[0].native.capabilities = Some(usb_native(UsbHostState::Ready));
    f.settle();
    assert!(f.no_dialog(), "done");
    assert_eq!(f.l.settings.usb_auto, ["046d:c24f"]);
}

/// Where the PC's step is not done, a yes promises nothing: neither in the settings nor in the list.
#[test]
fn a_yes_without_the_pcs_step_is_not_remembered() {
    let mut f = plugged(UsbHostState::NeedsSetup);
    let id = f.hosts.list[0].id;
    f.l.open(Screen::UsbDevices(id));
    f.settle();
    let at = rows(&f.ctx)[1].act.expect("an action").center();
    f.click_at(at, Primary);
    f.settle();
    assert!(shows(&f, "Couch PC needs one step"));
    f.l.dialog = Dialog::None;
    f.settle();
    assert!(f.l.settings.usb_auto.is_empty() && f.l.usb.once(id).is_empty());
    assert!(!shows(&f, "Comes along by itself"));
}

/// "Automatic USB forwarding" is off: the card asks for the next time only, and the list promises no more.
#[test]
fn without_automatic_forwarding_it_asks_for_once() {
    let mut f = plugged(UsbHostState::Ready);
    let id = f.hosts.list[0].id;
    f.l.settings.usb_auto_forwarding = false;
    f.l.settings.usb_auto = vec!["044f:b10a".into()];
    assert_eq!(f.l.usb_ask(&f.hosts, |_| true).as_deref(), Some("1-1"));
    f.settle();
    let once = "Logitech G29 comes along next time you play";
    assert!(shows(&f, once));
    click(&mut f, "Use on PC");
    assert!(matches!(&f.l.toast, Some((text, _)) if text == once));
    assert_eq!(f.l.usb.once(id), ["046d:c24f"]);
    assert_eq!(f.l.settings.usb_auto, ["044f:b10a"], "only set aside");
    f.l.open(Screen::UsbDevices(id));
    f.settle();
    assert!(shows(&f, "Comes along next time") && !shows(&f, "Comes along by itself"));
    let more = rows(&f.ctx)[0].more.expect("more").center();
    f.click_at(more, Primary);
    f.settle();
    assert!(!shows(&f, "Bring it along by itself"));
}

/// The PC's page: a drive goes once, a wheel for good, and "Keep here" takes both off again.
#[test]
fn the_page_lists_what_is_plugged_in_with_one_button_each() {
    let mut f = plugged(UsbHostState::Ready);
    f.l.open(Screen::UsbDevices(f.hosts.list[0].id));
    f.settle();
    for words in ["Logitech G29", "SanDisk Ultra", "Works in the stream"] {
        assert!(shows(&f, words), "{words}");
    }
    let press = |f: &mut Frames, row: usize| {
        let at = rows(&f.ctx)[row].act.expect("an action").center();
        f.click_at(at, Primary);
        f.settle();
    };
    press(&mut f, 0);
    press(&mut f, 1);
    assert_eq!(f.l.settings.usb_auto, ["046d:c24f"]);
    let id = f.hosts.list[0].id;
    assert_eq!(f.l.usb.once(id), ["0781:5581"]);
    assert_eq!(f.l.usb.once(id + 1), [] as [&str; 0], "for that PC alone");
    assert!(shows(&f, "Comes along by itself") && shows(&f, "Comes along next time"));
    press(&mut f, 0);
    press(&mut f, 1);
    assert!(f.l.settings.usb_auto.is_empty() && f.l.usb.once(id).is_empty());
    assert_eq!(
        f.l.settings.usb_ignored,
        ["046d:c24f"],
        "only play gear is remembered"
    );
}

/// A network adapter marked in 8.3.0 is in the list until it is kept here.
#[test]
fn the_page_lists_a_marked_device_that_otherwise_stays_out() {
    let mut f = plugged(UsbHostState::Ready);
    let facts = nightjar_policy::usb_devices::Facts {
        vid: 0x0bda,
        pid: 0x8153,
        name: "USB LAN".into(),
        interfaces: vec![(2, 6, 0)],
        ..Default::default()
    };
    f.l.usb.plugged = Some(vec![Plugged {
        at: "1-9".into(),
        vid: facts.vid,
        pid: facts.pid,
        known: nightjar_policy::usb_devices::device(&facts),
        needs: Some("One step here.".into()),
        asks: None,
    }]);
    f.l.open(Screen::UsbDevices(f.hosts.list[0].id));
    f.settle();
    assert!(rows(&f.ctx).is_empty());
    f.l.settings.usb_auto = vec!["0bda:8153".into()];
    f.settle();
    assert!(shows(&f, "Keep here") && shows(&f, "Comes along by itself"));
    let keep = rows(&f.ctx)[0].act.expect("Keep here").center();
    f.click_at(keep, Primary);
    f.settle();
    assert!(f.l.settings.usb_auto.is_empty() && !shows(&f, "Keep here"));
}

/// A PC that is not ready says so first. The devices offer nothing at one that takes none; one that waits
/// for a step gets it when a device is to be used on it.
#[test]
fn the_page_starts_with_the_pcs_own_step() {
    let offers = |state| {
        let mut f = plugged(state);
        f.l.open(Screen::UsbDevices(f.hosts.list[0].id));
        f.settle();
        let rows = rows(&f.ctx);
        let acts = rows.iter().filter(|row| row.act.is_some()).count();
        (f, rows, acts)
    };
    let (_, rows, ready) = offers(UsbHostState::Ready);
    let devices = rows.len();
    let (_, rows, off) = offers(UsbHostState::Off);
    assert_eq!((rows.len(), off), (devices + 1, 0));
    let (mut f, rows, acts) = offers(UsbHostState::NeedsSetup);
    assert_eq!((rows.len(), acts), (devices + 1, ready + 1));
    f.click_at(rows[0].act.expect("Set up").center(), Primary);
    assert!(matches!(f.l.dialog, Dialog::ConfirmUsbSetup { .. }));
    for state in [
        UsbHostState::SettingUp,
        UsbHostState::NeedsRestart,
        UsbHostState::Off,
    ] {
        assert!(
            pc_line("PC", state).expect("a line").act.is_none(),
            "{state:?}"
        );
    }
    assert!(pc_line("PC", UsbHostState::Ready).is_none());
}
