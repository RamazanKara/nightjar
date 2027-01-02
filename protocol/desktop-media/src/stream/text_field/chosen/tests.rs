use rubylight_protocol::text_input::InputType;

use super::super::{ARRIVES, SETTLES, tests::notice};
use super::*;

const INSIDE: Option<(u16, u16)> = Some((200, 150));
const BESIDE: Option<(u16, u16)> = Some((50, 150));

fn tells(kind: NoticeKind, element: u32) -> TextInputNotice {
    TextInputNotice {
        element,
        rect: Some(FieldRect {
            left: 100,
            top: 100,
            right: 300,
            bottom: 200,
        }),
        ..notice(kind, InputType::Email)
    }
}

/// The remote is the mouse, and the page has put the focus in field 5.
fn mouse_mode() -> TextField {
    let mut field = TextField::default();
    field.put_away();
    hears(&mut field, NoticeKind::Raise, 5);
    assert!(!field.is_focused(), "no keyboard by itself");
    field
}

fn hears(field: &mut TextField, kind: NoticeKind, element: u32) {
    field.notice_from_host(&tells(kind, element), false, true);
}

fn click(field: &mut TextField, at: Option<(u16, u16)>) {
    field.remote_down();
    field.remote_up(at, false);
}

/// The keyboard of the focused field is up, as `apply` starts it.
fn up(field: &mut TextField) {
    (field.started, field.opened_for) = (field.focused, field.element);
    field.left(true);
}

/// tvOS has closed it, and `apply` follows.
fn down(field: &mut TextField) {
    field.left(false);
    field.started = None;
}

fn long_ago(field: &mut TextField) {
    field.chosen.as_mut().expect("a click").at = Instant::now().checked_sub(ANSWER).unwrap();
}

#[test]
fn a_click_opens_the_keyboard_of_its_field_as_the_button_goes_up() {
    // The PC tells of it after the click.
    for (kind, element, opens) in [
        (NoticeKind::Update, 7, true),
        (NoticeKind::Raise, 7, true),
        (NoticeKind::Raise, 5, true),
        (NoticeKind::Update, 5, false),
        (NoticeKind::Lower, 0, false),
    ] {
        let mut field = mouse_mode();
        click(&mut field, BESIDE);
        assert!(!field.is_focused());
        // tvOS makes a mouse of the finger on the clickpad.
        field.used(false, false);
        hears(&mut field, kind, element);
        assert_eq!(field.is_focused(), opens, "{kind:?} {element}");

        // And while the button is still down.
        let mut field = mouse_mode();
        field.remote_down();
        hears(&mut field, kind, element);
        assert!(!field.is_focused(), "it may become a drag");
        field.remote_up(BESIDE, false);
        assert_eq!(field.is_focused(), opens, "{kind:?} {element}, held");
    }
    // The field that has the focus already, of which the PC says nothing.
    for (at, opens) in [(INSIDE, true), (BESIDE, false), (None, false)] {
        let mut field = mouse_mode();
        click(&mut field, at);
        assert_eq!(field.is_focused(), opens, "{at:?}");
    }
    let mut field = mouse_mode();
    hears(&mut field, NoticeKind::Lower, 0);
    click(&mut field, INSIDE);
    assert!(!field.is_focused(), "it lost the focus");
    // Without its place nobody knows.
    let mut field = mouse_mode();
    let mut update = tells(NoticeKind::Update, 5);
    update.rect = None;
    field.notice_from_host(&update, false, true);
    click(&mut field, INSIDE);
    assert!(!field.is_focused());
}

#[test]
fn whatever_ends_a_click_or_a_done_leaves_no_keyboard_for_later() {
    type End = fn(&mut TextField);
    let ends: [(&str, End); 5] = [
        ("used once", |field| {
            hears(field, NoticeKind::Raise, 6);
            assert!(field.is_focused());
            up(field);
            down(field);
        }),
        ("too long ago", long_ago),
        // Also on the way to the background and at the end of the stream.
        ("put away", TextField::put_away),
        // Back, the menu, the other mode, the focus, an overlay.
        ("the remote left the PC", TextField::forget_chosen),
        ("a paired keyboard", |field| field.used(false, true)),
    ];
    for (what, end) in ends {
        for done in [false, true] {
            let mut field = mouse_mode();
            if done {
                field.done();
            } else {
                click(&mut field, BESIDE);
            }
            end(&mut field);
            // Back in a mode where the remote is the mouse, or still there.
            field.used(true, false);
            hears(&mut field, NoticeKind::Raise, 7);
            assert!(!field.is_focused(), "{what}, done: {done}");
        }
        // With the button still down, neither the field nor the place counts.
        if what != "used once" {
            let mut field = mouse_mode();
            field.remote_down();
            hears(&mut field, NoticeKind::Update, 7);
            end(&mut field);
            field.remote_up(INSIDE, false);
            assert!(!field.is_focused(), "{what}, held");
        }
    }
}

#[test]
fn a_drag_opens_nothing_and_a_trembling_finger_still_clicks() {
    for (moves, opens) in [
        (vec![(DRAG, DRAG)], false),
        (vec![(DRAG + 1.0, 0.0), (-DRAG, 0.0)], false),
        (vec![(4.0, -3.0), (-4.0, 3.0), (5.0, 5.0)], true),
    ] {
        let mut field = mouse_mode();
        field.remote_down();
        for (dx, dy) in moves.clone() {
            field.remote_moved(dx, dy);
        }
        field.remote_up(INSIDE, false);
        assert_eq!(field.is_focused(), opens, "{moves:?}");
        if !opens {
            hears(&mut field, NoticeKind::Raise, 7);
            assert!(!field.is_focused(), "{moves:?}, later");
        }
    }
    let mut field = mouse_mode();
    click(&mut field, BESIDE);
    field.remote_moved(500.0, 0.0);
    hears(&mut field, NoticeKind::Raise, 7);
    assert!(field.is_focused(), "moved on after the click");
}

#[test]
fn no_click_opens_a_keyboard_over_a_game_played_with_a_controller() {
    let mut field = mouse_mode();
    field.remote_down();
    field.remote_up(INSIDE, true);
    assert!(!field.is_focused());
    click(&mut field, BESIDE);
    field.notice_from_host(&tells(NoticeKind::Raise, 7), true, true);
    assert!(!field.is_focused());
    hears(&mut field, NoticeKind::Update, 7);
    assert!(!field.is_focused(), "nor late");
}

/// Return may come before or after the stream notices that tvOS closed the keyboard, and the PC
/// may be faster than both.
#[test]
fn done_opens_the_next_field_once_and_never_its_own_again() {
    for done_first in [false, true] {
        let left = || {
            let mut field = mouse_mode();
            click(&mut field, INSIDE);
            up(&mut field);
            if done_first {
                field.done();
                down(&mut field);
            } else {
                down(&mut field);
                field.done();
            }
            field
        };
        let mut field = left();
        for kind in [NoticeKind::Update, NoticeKind::Lower, NoticeKind::Raise] {
            hears(&mut field, kind, 5);
            assert!(!field.is_focused(), "{kind:?}, the field it was pressed in");
        }
        hears(&mut field, NoticeKind::Update, 7);
        assert!(field.is_focused(), "the next one");
        // A PC that names no field may mean the same one.
        let mut field = left();
        hears(&mut field, NoticeKind::Raise, 0);
        assert!(!field.is_focused());
    }

    let mut field = mouse_mode();
    click(&mut field, INSIDE);
    up(&mut field);
    field.done();
    hears(&mut field, NoticeKind::Update, 7);
    field.left(false);
    assert!(field.is_focused() && field.next, "the PC was faster");
    (field.started, field.next) = (None, false);
    field.put_away();
    hears(&mut field, NoticeKind::Update, 7);
    assert!(!field.is_focused(), "left with Back, it stays closed");
}

/// Back on a keyboard the player opened by hand for a field none opened for by itself.
#[test]
fn a_keyboard_opened_by_hand_does_not_open_again_for_its_own_field() {
    let mut field = mouse_mode();
    field.focus_manual();
    up(&mut field);
    hears(&mut field, NoticeKind::Update, 5);
    down(&mut field);
    assert!(!field.is_focused());
}

/// A click on the focused field, of which the PC told `text` with the cursor at `cursor`.
fn clicked_with(text: &str, cursor: (u16, u16)) -> (TextField, TextInputNotice, Instant) {
    let mut update = tells(NoticeKind::Update, 5);
    update.text = text.to_owned();
    (update.selection_start, update.selection_end) = cursor;
    let mut field = mouse_mode();
    field.notice_from_host(&update, false, true);
    click(&mut field, INSIDE);
    assert!(field.is_focused());
    let at = field.clicked.as_ref().unwrap().at;
    (field, update, at)
}

#[test]
fn a_clicked_keyboard_waits_until_the_cursor_is_at_the_end() {
    let (mut field, mut update, at) = clicked_with("abc", (1, 1));
    assert!(!field.settled(at));
    assert!(field.out.is_empty(), "the click may have selected it");
    assert!(!field.settled(at + SETTLES));
    assert!(!field.settled(at + SETTLES));
    assert_eq!(field.out.len(), 3, "once past all of it");
    (update.selection_start, update.selection_end) = (3, 3);
    field.notice_from_host(&update, false, true);
    assert!(field.settled(at + SETTLES));
    assert_eq!(field.text, "abc");

    // The cursor is where it was, of which the PC says nothing.
    let (mut field, _, at) = clicked_with("abc", (3, 3));
    assert!(field.settled(at + SETTLES));
    assert_eq!(field.text, "abc");
}

#[test]
fn words_no_cursor_passes_are_not_the_fields_text() {
    let (mut field, _, at) = clicked_with("Search", (0, 0));
    assert!(!field.settled(at + SETTLES));
    assert!(field.settled(at + SETTLES + ARRIVES));
    assert!(field.text.is_empty());
}

#[test]
fn a_click_that_selects_opens_an_empty_keyboard() {
    let (mut field, mut update, at) = clicked_with("abc", (0, 0));
    update.selection_end = 3;
    field.notice_from_host(&update, false, true);
    assert!(field.settled(at));
    assert!(field.text.is_empty() && field.out.is_empty());
    // A field that is not clicked opens as the PC tells of it.
    let mut field = TextField::default();
    field.notice(&update, false);
    assert!(field.settled(at));
}

#[test]
fn stored_text_never_keeps_sensitive_or_multiline_and_clears_on_focus_or_stream_end() {
    for (input_type, sensitive) in [
        (InputType::Password, false),
        (InputType::Text, true),
        (InputType::Multiline, false),
    ] {
        let mut update = tells(NoticeKind::Update, 5);
        update.input_type = input_type;
        update.sensitive = sensitive;
        update.text = "secret".to_owned();
        (update.selection_start, update.selection_end) = (6, 6);
        let mut field = mouse_mode();
        field.notice_from_host(&update, false, true);
        assert!(field.before.is_empty(), "{input_type:?} sensitive={sensitive}");
        assert_eq!(field.line, (0, 0));
    }

    let (mut field, _, at) = clicked_with("abc", (1, 1));
    assert!(!field.settled(at + SETTLES));
    assert_eq!(field.out.len(), 3);
    // Focus leaving or switching drops queued cursor-Right keys and stored text.
    field.notice_from_host(&tells(NoticeKind::Lower, 5), false, true);
    assert!(field.before.is_empty() && field.text.is_empty() && field.out.is_empty());

    let (mut field, _, at) = clicked_with("abc", (1, 1));
    assert!(!field.settled(at + SETTLES));
    assert_eq!(field.out.len(), 3);
    field.notice_from_host(&tells(NoticeKind::Raise, 9), false, true);
    assert!(field.out.is_empty(), "field changed mid-drain");

    let (mut field, _, at) = clicked_with("abc", (1, 1));
    assert!(!field.settled(at + SETTLES));
    field.stop(std::ptr::null_mut());
    assert!(field.before.is_empty() && field.text.is_empty() && field.out.is_empty());
    assert!(field.host.is_none() && field.clicked.is_none());
}

#[test]
fn cursor_right_skips_unknown_selection_and_long_fields() {
    use rubylight_protocol::text_input::SELECTION_UNKNOWN;
    let (mut field, _, at) = clicked_with("abc", (SELECTION_UNKNOWN, SELECTION_UNKNOWN));
    assert!(field.settled(at));
    assert!(field.out.is_empty());

    let long = "x".repeat(200);
    let (mut field, _, at) = clicked_with(&long, (50, 50));
    assert!(field.settled(at));
    assert!(field.out.is_empty());
}
