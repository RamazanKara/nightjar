//! What a phone answers a finger with in the launcher, in touches of its motor.

use super::*;
use crate::ui::feedback_hook;
use nightjar_policy::ui_feedback_contract::{Feedback, Haptic};

/// A phone's All games, last used with a finger or with a controller.
fn phone(finger: bool) -> Frames {
    let mut f = home_with_games(40);
    f.l.ios = true;
    f.size = vec2(390.0, 844.0);
    let mobile = safe_area::MobileContext {
        form: safe_area::classify_form_factor(true, false, 390.0, 844.0),
        touch_device: true,
        finger,
        ..Default::default()
    };
    safe_area::set_mobile_context(&f.ctx, mobile);
    f.l.open(Screen::AllGames);
    f.settle();
    feedback_hook::drain(&f.ctx);
    f
}

fn text_at(f: &Frames, starts: &str) -> Pos2 {
    let clear = frame::bar_end(&f.ctx)..=f.size.y;
    f.placed
        .iter()
        .find(|(t, r, _)| t.starts_with(starts) && clear.contains(&r.center().y))
        .unwrap_or_else(|| panic!("{starts:?} is not drawn: {:?}", f.drawn))
        .1
        .center()
}

/// The last thing felt, focus moves aside, as `touch_style` in the desktop crate picks it.
fn felt(items: &[Feedback]) -> Option<Haptic> {
    let mut haptics = items.iter().rev().filter_map(|item| item.haptic);
    haptics.find(|haptic| *haptic != Haptic::Tick)
}

fn click(f: &mut Frames, at: Pos2) -> feedback_hook::Batch {
    f.click_at(at, egui::PointerButton::Primary);
    feedback_hook::drain(&f.ctx)
}

#[test]
fn a_tapped_game_and_the_way_back_are_felt() {
    let mut f = phone(true);
    let game = text_at(&f, "Game ");
    let items = click(&mut f, game);
    assert!(matches!(f.l.screen, Screen::Game { .. }));
    assert_eq!(felt(&items), Some(Haptic::Press), "{items:?}");
    assert_eq!(
        items.iter().filter(|item| item.sound.is_some()).count(),
        1,
        "{items:?}"
    );
    f.l.back_pressed = true;
    f.settle();
    let items = feedback_hook::drain(&f.ctx);
    assert_eq!(f.l.screen, Screen::AllGames);
    assert_eq!(felt(&items), Some(Haptic::Click), "{items:?}");
}

#[test]
fn a_tap_beside_everything_is_not_felt() {
    let mut f = phone(true);
    let items = click(&mut f, pos2(2.0, 400.0));
    assert_eq!(f.l.screen, Screen::AllGames);
    assert_eq!(felt(&items), None, "{items:?}");
}

#[test]
fn a_held_game_is_felt_once_as_its_menu_opens() {
    let mut f = phone(true);
    let at = text_at(&f, "Game ");
    let touch = |phase| egui::Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos: at,
        force: None,
    };
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    f.frame(vec![
        touch(egui::TouchPhase::Start),
        egui::Event::PointerMoved(at),
        button(true),
    ]);
    let mut items = Vec::new();
    for _ in 0..30 {
        f.frame(Vec::new());
        items.extend(feedback_hook::drain(&f.ctx));
    }
    assert!(!f.no_dialog(), "the menu opens under the finger");
    let presses = |items: &[Feedback]| {
        let press = |item: &&Feedback| item.haptic == Some(Haptic::Press);
        items.iter().filter(press).count()
    };
    assert_eq!(presses(&items), 1, "{items:?}");
    assert!(
        items
            .iter()
            .all(|item| item.sound.is_none() || item.haptic == Some(Haptic::Tick))
    );
    f.frame(vec![touch(egui::TouchPhase::End), button(false)]);
    f.settle();
    let after = feedback_hook::drain(&f.ctx);
    assert_eq!(presses(&after), 0, "the finger lifts: {after:?}");
}

#[test]
fn a_controllers_press_on_a_game_reports_no_more_than_before() {
    let mut f = phone(false);
    let game = text_at(&f, "Game ");
    let items = click(&mut f, game);
    assert!(matches!(f.l.screen, Screen::Game { .. }));
    assert_eq!(felt(&items), None, "{items:?}");
    assert_eq!(
        items.iter().filter(|item| item.sound.is_some()).count(),
        1,
        "{items:?}"
    );
}

#[test]
fn a_tapped_switch_is_lighter_than_a_button() {
    let ctx = egui::Context::default();
    let mobile = safe_area::MobileContext {
        touch_device: true,
        finger: true,
        ..Default::default()
    };
    safe_area::set_mobile_context(&ctx, mobile);
    let at = pos2(20.0, 20.0);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut on = false;
    for events in [
        Vec::new(),
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
    ] {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_size(pos2(10.0, 10.0), vec2(80.0, 40.0))),
                |ui| toggle(ui, &mut on),
            );
            feedback_hook::report_taps(ui.ctx());
        });
        let mut delta = output.textures_delta;
        delta.clear();
    }
    assert!(on);
    assert_eq!(felt(&feedback_hook::drain(&ctx)), Some(Haptic::Click));
}
