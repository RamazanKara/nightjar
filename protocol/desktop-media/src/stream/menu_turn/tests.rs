//! Tests of a menu that closes: it leaves at once or never, and nothing waits for it for ever.

use super::*;

const MS: Duration = Duration::from_millis(1);

#[test]
fn a_closed_menu_leaves_at_once_or_never() {
    let now = Instant::now();
    let mut turn = MenuTurn::default();
    assert!(!turn.leaves(now) && !turn.going(), "never opened");
    turn.turned(true, false, now);
    assert!(!turn.leaves(now) && !turn.going(), "open");
    turn.turned(false, false, now);
    assert!(turn.leaves(now) && turn.leaves(now + 150 * MS));
    assert!(!turn.leaves(now + 200 * MS), "not with a toast later");
    turn.is_gone();
    assert!(!turn.leaves(now) && !turn.going(), "drawn without it");
}

#[test]
fn on_display_planes_it_just_goes() {
    let now = Instant::now();
    let mut turn = MenuTurn::default();
    turn.turned(true, true, now);
    turn.turned(false, true, now);
    assert!(!turn.leaves(now) && !turn.going());
}

/// A window minimized during the fade draws nothing: the stream must not go on asking for its next frame.
#[test]
fn a_fade_no_frame_finished_ends_with_one_more_frame() {
    let now = Instant::now();
    let mut turn = MenuTurn::default();
    turn.turned(false, false, now);
    assert!(!turn.overdue(now + 150 * MS) && turn.going());
    assert!(turn.overdue(now + 200 * MS), "one frame without the menu");
    assert!(
        !turn.going() && !turn.overdue(now + 201 * MS),
        "and no more"
    );
}

#[test]
fn each_opening_is_a_new_one_but_split_screens_handover_is_not() {
    let now = Instant::now();
    let (mut left, mut right) = (MenuTurn::default(), MenuTurn::default());
    left.turned(true, false, now);
    let first = left.opening();
    left.turned(false, false, now);
    left.turned(true, false, now + 50 * MS);
    assert_ne!(left.opening(), first, "opened again during its fade");
    right.turned(true, false, now);
    assert_ne!(right.opening(), left.opening(), "another stream's");
    right.turned(false, false, now);
    right.goes_on(&mut left);
    assert_eq!(right.opening(), left.opening());
    assert!(!right.going() && !left.going(), "no fade between the two");
}

/// Where the stream follows it. A frame loop cannot run here, so this reads the code, as other tests of
/// the loop do.
#[test]
fn the_stream_asks_it_everywhere_it_matters() {
    // A checkout on Windows may have CRLF.
    let toggle = &include_str!("../controls.rs").replace("\r\n", "\n");
    let toggle = &toggle[toggle.find("pub fn toggle_menu(").expect("toggle_menu")..];
    let toggle = &toggle[..toggle.find("\n    }\n").expect("its end")];
    assert!(toggle.contains(".turned(self.menu_visible, planes, Instant::now())"));
    assert!(toggle.contains("let planes = self.kms_overlay_engaged();"));
    let flip = include_str!("../render/flip.rs");
    let meshes = &flip[flip
        .find("pub fn draws_overlay_meshes(")
        .expect("the frame's test")..];
    assert!(meshes[..300].contains("self.overlay_visible || self.menu_leaves()"));
}
