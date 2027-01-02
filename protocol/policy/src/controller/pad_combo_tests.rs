//! Exhaustive unit tests for [`super`] covering every rule in `PLAN.md`.

use super::*;
use crate::controller::pad_shortcut::Combo as ShortcutCombo;
use crate::gamepad_constants::button::{
    A, B, BACK, LB, MISC, PADDLE1, PADDLE2, PADDLE3, PADDLE4, PLAY, RB, SPECIAL, X, Y,
};

fn rule(buttons: u32, target: u32) -> Rule {
    Rule { buttons, target }
}

#[test]
fn sdl_and_moonlight_masks_round_trip() {
    for btn in ComboButton::DISPLAY_ORDER {
        let ml = sdl_mask_to_moonlight(btn.sdl_bit());
        assert_eq!(ml, btn.flag(), "{btn:?}");
        assert_eq!(moonlight_mask_to_sdl(ml), btn.sdl_bit(), "{btn:?}");
    }
    let all_sdl = (1u32 << ComboButton::DISPLAY_ORDER.len()) - 1;
    assert_eq!(sdl_mask_to_moonlight(all_sdl), ALL_BUTTONS);
    assert_eq!(moonlight_mask_to_sdl(ALL_BUTTONS), all_sdl);
}

#[test]
fn two_paddles_hold_guide_until_first_release_and_swallow_until_all_up() {
    let rules = [rule(PADDLE1 | PADDLE2, SPECIAL)];
    let mut g = Gate::new();

    // Paddle 1 down -> held back for up to 80 ms.
    let s1 = g.step(PADDLE1, &rules, 100);
    assert_eq!(s1, Step::default());
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: 0,
            injected: 0
        }
    );
    assert_eq!(g.due_in(100), Some(CHORD_WINDOW_MS));

    // Paddle 2 joins within 80 ms -> Guide goes down immediately.
    let s2 = g.step(PADDLE1 | PADDLE2, &rules, 130);
    assert_eq!(s2.activated, Some(SPECIAL));
    assert_eq!(s2.before, None);
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: SPECIAL
        }
    );
    assert_eq!(g.due_in(130), None);

    // Held for a full second: Guide stays down (so "hold Guide" works).
    assert!(!g.tick(&rules, 1200));
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: SPECIAL
        }
    );

    // While Guide is held, pressing RB passes straight through (Steam Guide+RB chord).
    let s_chord = g.step(PADDLE1 | PADDLE2 | RB, &rules, 1250);
    assert_eq!(s_chord, Step::default());
    assert_eq!(
        g.output(PADDLE1 | PADDLE2 | RB),
        Output {
            physical: RB,
            injected: SPECIAL
        }
    );
    g.step(PADDLE1 | PADDLE2, &rules, 1280);

    // First paddle lifts -> Guide lifts immediately, remaining paddle stays swallowed.
    let s3 = g.step(PADDLE2, &rules, 1300);
    assert_eq!(s3, Step::default());
    assert_eq!(
        g.output(PADDLE2),
        Output {
            physical: 0,
            injected: 0
        }
    );

    // Re-pressing Paddle 1 before Paddle 2 lifts neither leaks nor re-triggers Guide.
    let s4 = g.step(PADDLE1 | PADDLE2, &rules, 1320);
    assert_eq!(s4, Step::default());
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: 0
        }
    );

    // Both released -> gate becomes idle, ready for the next combination.
    g.step(0, &rules, 1350);
    assert!(g.idle());
    let s5 = g.step(PADDLE1 | PADDLE2, &rules, 1400);
    assert_eq!(s5.activated, Some(SPECIAL));
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: SPECIAL
        }
    );
}

#[test]
fn non_member_buttons_are_never_delayed() {
    let rules = [rule(PADDLE1 | PADDLE2, SPECIAL)];
    let mut g = Gate::new();
    let s = g.step(A, &rules, 100);
    assert_eq!(s, Step::default());
    assert_eq!(
        g.output(A),
        Output {
            physical: A,
            injected: 0
        }
    );
    assert!(g.idle());
    assert_eq!(g.due_in(100), None);
}

#[test]
fn solo_member_quick_tap_and_hold_timeout() {
    let rules = [rule(PADDLE1 | PADDLE2, SPECIAL)];
    let mut g = Gate::new();

    // Quick tap (< 80 ms): sent immediately on release for TAP_MS (50 ms).
    g.step(PADDLE1, &rules, 100);
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: 0,
            injected: 0
        }
    );
    g.step(0, &rules, 135);
    assert_eq!(
        g.output(0),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );
    assert_eq!(g.due_in(135), Some(TAP_MS));
    assert!(!g.tick(&rules, 180));
    assert!(g.tick(&rules, 185));
    assert_eq!(
        g.output(0),
        Output {
            physical: 0,
            injected: 0
        }
    );
    assert!(g.idle());

    // Held alone past 80 ms: passes through as held; pressing Paddle 2 later does NOT fire Guide.
    g.step(PADDLE1, &rules, 200);
    assert!(!g.tick(&rules, 279));
    assert!(g.tick(&rules, 280));
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );
    // Now pressing Paddle 2 while Paddle 1 is already passed starts a fresh pending wait for P2,
    // not P1+P2!
    let s = g.step(PADDLE1 | PADDLE2, &rules, 300);
    assert_eq!(s.activated, None);
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );
    assert!(g.tick(&rules, 380));
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: PADDLE1 | PADDLE2,
            injected: 0
        }
    );
}

#[test]
fn quick_double_press_of_combo_member_registers_both_presses() {
    let rules = [rule(PADDLE1 | PADDLE2, SPECIAL)];
    let mut g = Gate::new();

    g.step(PADDLE1, &rules, 100);
    g.step(0, &rules, 120);
    assert_eq!(
        g.output(0),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );

    // Second press arrives at 140 ms (inside the 50 ms tap window of the first press).
    let s = g.step(PADDLE1, &rules, 140);
    assert_eq!(
        s.before,
        Some(Output {
            physical: 0,
            injected: 0
        }),
        "first tap must end before the second press"
    );
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: 0,
            injected: 0
        }
    );

    g.step(0, &rules, 160);
    assert_eq!(
        g.output(0),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );
    assert!(g.tick(&rules, 210));
    assert_eq!(
        g.output(0),
        Output {
            physical: 0,
            injected: 0
        }
    );
}

#[test]
fn unrelated_button_or_trigger_flushes_waiting_member_immediately() {
    let rules = [rule(PADDLE1 | PADDLE2, SPECIAL)];
    let mut g = Gate::new();

    g.step(PADDLE1, &rules, 100);
    let s = g.step(PADDLE1 | A, &rules, 120);
    assert_eq!(
        s.before,
        Some(Output {
            physical: PADDLE1,
            injected: 0
        })
    );
    assert_eq!(
        g.output(PADDLE1 | A),
        Output {
            physical: PADDLE1 | A,
            injected: 0
        }
    );
    // Releasing Paddle 1 immediately (< 50 ms after flush) keeps it down for the rest of TAP_MS.
    g.step(A, &rules, 130);
    assert_eq!(
        g.output(A),
        Output {
            physical: PADDLE1 | A,
            injected: 0
        }
    );
    assert!(g.tick(&rules, 170));
    assert_eq!(
        g.output(A),
        Output {
            physical: A,
            injected: 0
        }
    );
    g.step(0, &rules, 180);

    // Trigger pull via pass_on flushes Paddle 1 before the trigger report.
    g.step(PADDLE1, &rules, 300);
    assert!(g.pass_on(&rules, 320));
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );
    assert!(!g.pass_on(&rules, 330));
}

#[test]
fn three_and_four_button_combinations_and_incomplete_release() {
    let rules = [rule(PADDLE1 | PADDLE2 | PADDLE3 | PADDLE4, MISC)];
    let mut g = Gate::new();

    g.step(PADDLE1, &rules, 100);
    g.step(PADDLE1 | PADDLE2, &rules, 150);
    g.step(PADDLE1 | PADDLE2 | PADDLE3, &rules, 200);
    let s = g.step(PADDLE1 | PADDLE2 | PADDLE3 | PADDLE4, &rules, 250);
    assert_eq!(s.activated, Some(MISC));
    assert_eq!(
        g.output(PADDLE1 | PADDLE2 | PADDLE3 | PADDLE4),
        Output {
            physical: 0,
            injected: MISC
        }
    );
    // Lifting any one of the 4 lifts Quick Access; all 4 stay swallowed until all lift.
    g.step(PADDLE1 | PADDLE2 | PADDLE3, &rules, 300);
    assert_eq!(
        g.output(PADDLE1 | PADDLE2 | PADDLE3),
        Output {
            physical: 0,
            injected: 0
        }
    );
    g.step(0, &rules, 350);
    assert!(g.idle());

    // Incomplete 2-of-4 where one lifts: kept button passes through, released button taps.
    g.step(PADDLE1, &rules, 400);
    g.step(PADDLE1 | PADDLE2, &rules, 430);
    g.step(PADDLE1, &rules, 460);
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: PADDLE1 | PADDLE2,
            injected: 0
        }
    );
    assert!(g.tick(&rules, 510));
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );
}

#[test]
fn superset_combinations_cover_all_four_outcomes() {
    let rules = [
        rule(PADDLE1 | PADDLE2, SPECIAL),
        rule(PADDLE1 | PADDLE2 | PADDLE3, MISC),
    ];

    // 1. Third button arrives within 80 ms -> superset fires Quick Access immediately.
    let mut g = Gate::new();
    g.step(PADDLE1, &rules, 100);
    let s = g.step(PADDLE1 | PADDLE2, &rules, 120);
    assert_eq!(s.activated, None, "waits for possible superset");
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: 0
        }
    );
    let s = g.step(PADDLE1 | PADDLE2 | PADDLE3, &rules, 150);
    assert_eq!(s.activated, Some(MISC));
    assert_eq!(
        g.output(PADDLE1 | PADDLE2 | PADDLE3),
        Output {
            physical: 0,
            injected: MISC
        }
    );

    // 2. 80 ms expires without P3 -> subset activates Guide and holds it.
    let mut g = Gate::new();
    g.step(PADDLE1, &rules, 100);
    g.step(PADDLE1 | PADDLE2, &rules, 120);
    assert!(!g.tick(&rules, 199));
    assert!(g.tick(&rules, 200));
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: SPECIAL
        }
    );
    g.step(PADDLE2, &rules, 300);
    assert_eq!(
        g.output(PADDLE2),
        Output {
            physical: 0,
            injected: 0
        }
    );

    // 3. Released before 80 ms -> subset fires a 50 ms tap of Guide.
    let mut g = Gate::new();
    g.step(PADDLE1, &rules, 100);
    g.step(PADDLE1 | PADDLE2, &rules, 120);
    let s = g.step(PADDLE2, &rules, 150);
    assert_eq!(s.activated, Some(SPECIAL));
    assert_eq!(
        g.output(PADDLE2),
        Output {
            physical: 0,
            injected: SPECIAL
        }
    );
    assert!(g.tick(&rules, 200));
    assert_eq!(
        g.output(PADDLE2),
        Output {
            physical: 0,
            injected: 0
        }
    );

    // 4. Unrelated button RB pressed before 80 ms -> subset activates Guide first, then Guide+RB.
    let mut g = Gate::new();
    g.step(PADDLE1, &rules, 100);
    g.step(PADDLE1 | PADDLE2, &rules, 120);
    let s = g.step(PADDLE1 | PADDLE2 | RB, &rules, 140);
    assert_eq!(s.activated, Some(SPECIAL));
    assert_eq!(
        s.before,
        Some(Output {
            physical: 0,
            injected: SPECIAL
        })
    );
    assert_eq!(
        g.output(PADDLE1 | PADDLE2 | RB),
        Output {
            physical: RB,
            injected: SPECIAL
        }
    );
}

#[test]
fn off_releases_target_and_keeps_held_buttons_hidden_until_released() {
    let rules = [rule(PADDLE1 | PADDLE2, SPECIAL)];
    let mut g = Gate::new();

    // Active combo when menu opens / focus lost: target ALWAYS lifts, held paddles stay hidden.
    g.step(PADDLE1 | PADDLE2, &rules, 100);
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: SPECIAL
        }
    );
    g.off(PADDLE1 | PADDLE2);
    assert_eq!(
        g.output(PADDLE1 | PADDLE2),
        Output {
            physical: 0,
            injected: 0
        }
    );
    // Focus returns while paddles still held: still hidden until released.
    g.step(PADDLE2, &rules, 200);
    assert_eq!(
        g.output(PADDLE2),
        Output {
            physical: 0,
            injected: 0
        }
    );
    g.step(0, &rules, 250);
    assert!(g.idle());

    // Disconnect (held == 0): completely cleared, target lifted.
    g.step(PADDLE1 | PADDLE2, &rules, 300);
    g.off(0);
    assert!(g.idle());
    assert_eq!(
        g.output(0),
        Output {
            physical: 0,
            injected: 0
        }
    );
}

#[test]
fn pack_and_unpack_preserve_every_field() {
    let rules = [
        rule(PADDLE1 | PADDLE2, SPECIAL),
        rule(PADDLE1 | PADDLE2 | PADDLE3, MISC),
    ];
    let mut g = Gate::new();
    g.step(PADDLE1 | PADDLE2, &rules, 0x1_0000_0042);
    assert_eq!(Gate::unpack(g.pack()), g);
    g.step(PADDLE1, &rules, 0x1_0000_0060);
    assert_eq!(Gate::unpack(g.pack()), g);
}

#[test]
fn validation_refuses_reserved_and_invalid_combos_with_clear_messages() {
    let mut list = PadCombos::default();
    let reserved = Reserved {
        menu: PLAY | BACK,
        menu_also: PLAY | BACK | LB | RB,
        quit: BACK | LB | RB | Y,
        pad_shortcuts: ShortcutCombo::X.bit(),
    };

    assert_eq!(
        list.add(PADDLE1, Target::GUIDE, reserved),
        Err(Refusal::TooFewButtons)
    );
    assert_eq!(
        list.add(A | B | X | Y | LB, Target::GUIDE, reserved),
        Err(Refusal::TooManyButtons)
    );
    assert_eq!(
        list.add(PLAY | BACK, Target::GUIDE, reserved),
        Err(Refusal::MenuCombo)
    );
    assert_eq!(
        list.add(PLAY | BACK | LB | RB, Target::GUIDE, reserved),
        Err(Refusal::MenuCombo)
    );
    // Subsets of the active Control Center or Quit combo are also refused so a player can never
    // lock themselves out of Nightjar's own escape shortcuts.
    assert_eq!(
        list.add(PLAY | BACK | LB, Target::GUIDE, reserved),
        Err(Refusal::MenuCombo)
    );
    assert_eq!(
        list.add(BACK | LB | Y, Target::GUIDE, reserved),
        Err(Refusal::QuitCombo)
    );
    assert_eq!(
        list.add(BACK | LB | RB | Y, Target::GUIDE, reserved),
        Err(Refusal::QuitCombo)
    );
    assert_eq!(
        list.add(BACK | X, Target::GUIDE, reserved),
        Err(Refusal::KeyboardShortcut)
    );

    assert_eq!(list.add(PADDLE1 | PADDLE2, Target::GUIDE, reserved), Ok(()));
    assert_eq!(
        list.add(PADDLE1 | PADDLE2, Target::QuickAccess, reserved),
        Err(Refusal::Duplicate)
    );
    assert_eq!(
        list.add(PADDLE3 | PADDLE4, Target::QuickAccess, reserved),
        Ok(())
    );

    // Round-trip preserves Quick Access vs Share / Misc distinction.
    let encoded = list.encode();
    let parsed = PadCombos::parse(&encoded).unwrap();
    assert_eq!(parsed, list);
    assert_eq!(parsed.entries()[1].target, Target::QuickAccess);
    assert_eq!(parsed.entries()[1].target.wire_flag(), MISC);
    assert!(parsed.entries()[1].target.needs_steam_controller());
    assert!(!Target::Button(ComboButton::Misc).needs_steam_controller());

    // Formatting uses spaces around "+" and controller-specific back-paddle names when known.
    assert_eq!(
        format_buttons_for(PADDLE1 | PADDLE2, Style::Xbox, PaddleNames::Neutral),
        "Paddle 1 + Paddle 2"
    );
    assert_eq!(
        format_buttons_for(
            PADDLE1 | PADDLE2,
            Style::Xbox,
            PaddleNames::detect(0x28DE, 0x1302, "Steam Controller")
        ),
        "L4 + R4"
    );
    assert_eq!(
        format_buttons_for(
            PADDLE3 | PADDLE4,
            Style::Xbox,
            PaddleNames::detect(0x28DE, 0x1205, "Steam Deck")
        ),
        "L5 + R5"
    );
    // Xbox Elite printed paddles: P1=upper right (PADDLE1), P2=lower right (PADDLE3),
    // P3=upper left (PADDLE2), P4=lower left (PADDLE4).
    let elite = PaddleNames::detect(0x045E, 0x0B05, "Xbox Elite Wireless Controller Series 2");
    assert_eq!(format_buttons_for(PADDLE1 | PADDLE2, Style::Xbox, elite), "P1 + P3");
    assert_eq!(format_buttons_for(PADDLE1 | PADDLE3, Style::Xbox, elite), "P1 + P2");
    assert_eq!(format_buttons_for(PADDLE3 | PADDLE4, Style::Xbox, elite), "P2 + P4");
    let elite_order: Vec<&str> = ComboButton::display_order(elite)[..4]
        .iter()
        .map(|b| b.label_for(Style::Xbox, elite))
        .collect();
    assert_eq!(elite_order, ["P1", "P2", "P3", "P4"]);
    assert_eq!(
        PaddleNames::of_key_and_name("usb:28de:1302", "Controller"),
        PaddleNames::Steam
    );
    assert_eq!(
        PaddleNames::of_key_and_name("usb:045e:0b00", "Controller"),
        PaddleNames::XboxElite
    );
    assert_eq!(
        PaddleNames::of_key_and_name("usb:054c:0ce6", "DualSense"),
        PaddleNames::Neutral
    );
    assert_eq!(
        Target::Button(ComboButton::Paddle2).label_for(Style::Xbox, PaddleNames::Steam),
        "L4"
    );
    assert_eq!(
        Target::Button(ComboButton::Paddle1).label_for(Style::Xbox, PaddleNames::XboxElite),
        "P1"
    );
    assert_eq!(
        Target::Button(ComboButton::Paddle2).label_for(Style::Xbox, PaddleNames::XboxElite),
        "P3"
    );
    assert_eq!(
        Target::Button(ComboButton::Paddle3).label_for(Style::Xbox, PaddleNames::XboxElite),
        "P2"
    );
    assert_eq!(
        format_buttons_for(BACK | A, Style::PlayStation, PaddleNames::Neutral),
        "Share + ×"
    );

    // Unknown entries from a newer version survive round-trip.
    let newer = r#"{"version":1,"data":[{"buttons":["paddle1","paddle2"],"target":"guide"},{"buttons":["future_btn","a"],"target":"guide"}]}"#;
    let parsed = PadCombos::parse(newer).unwrap();
    assert_eq!(parsed.entries().len(), 1);
    assert!(parsed.encode().contains("future_btn"));
    assert!(PadCombos::parse(r#"{"version":2,"data":[]}"#).is_err());
    assert!(PadCombos::parse("{bad json").is_err());
    assert!(PadCombos::parse(&" ".repeat(MAX_BYTES + 1)).is_ok()); // trimmed empty
    assert!(
        PadCombos::parse(&format!(
            "{{\"version\":1,\"data\":[\"{}\"]}}",
            "a".repeat(MAX_BYTES)
        ))
        .is_err()
    );

    // Duplicate buttons in one JSON entry deduplicate cleanly and enforce MIN_BUTTONS.
    let dup_btn = r#"{"version":1,"data":[{"buttons":["paddle1","paddle1"],"target":"guide"}]}"#;
    assert!(PadCombos::parse(dup_btn).unwrap().entries().is_empty());
}

#[test]
fn add_refuses_when_unknown_entries_would_exceed_max_bytes() {
    // Build a valid JSON just under MAX_BYTES full of preserved unknown future entries.
    let filler = "x".repeat(16_300);
    let raw = format!(r#"{{"version":1,"data":[{{"future":"{filler}"}}]}}"#);
    assert!(raw.len() <= MAX_BYTES);
    let mut combos = PadCombos::parse(&raw).unwrap();
    assert_eq!(
        combos.add(PADDLE1 | PADDLE2, Target::GUIDE, Reserved::default()),
        Err(Refusal::ListFull)
    );
    let encoded = combos.encode();
    assert!(encoded.len() <= MAX_BYTES);
    assert!(PadCombos::parse(&encoded).is_ok());
}

#[test]
fn max_combos_limit_enforced_at_sixteen() {
    let mut combos = PadCombos::default();
    let pairs: [(u32, u32); 17] = [
        (PADDLE1, PADDLE2),
        (PADDLE1, PADDLE3),
        (PADDLE1, PADDLE4),
        (PADDLE2, PADDLE3),
        (PADDLE2, PADDLE4),
        (PADDLE3, PADDLE4),
        (PADDLE1, A),
        (PADDLE1, B),
        (PADDLE1, X),
        (PADDLE1, Y),
        (PADDLE2, A),
        (PADDLE2, B),
        (PADDLE2, X),
        (PADDLE2, Y),
        (PADDLE3, A),
        (PADDLE3, B),
        (PADDLE3, X),
    ];
    for (i, (a, b)) in pairs.into_iter().enumerate() {
        let res = combos.add(a | b, Target::GUIDE, Reserved::default());
        if i < MAX_COMBOS {
            assert_eq!(res, Ok(()), "slot {i}");
        } else {
            assert_eq!(res, Err(Refusal::ListFull));
        }
    }
}

#[test]
fn backward_clock_never_stalls_pending_or_tap_timers() {
    let rules = [rule(PADDLE1 | PADDLE2, SPECIAL)];
    let mut g = Gate::new();
    g.step(PADDLE1, &rules, 500);
    // Clock steps backward to 100 ms: due_in is 0 and tick expires pending immediately.
    assert_eq!(g.due_in(100), Some(0));
    assert!(g.tick(&rules, 100));
    assert_eq!(
        g.output(PADDLE1),
        Output {
            physical: PADDLE1,
            injected: 0
        }
    );

    // Same for an active 50 ms tap when clock steps backward.
    let mut g2 = Gate::new();
    g2.step(PADDLE1, &rules, 500);
    g2.step(0, &rules, 520);
    assert_eq!(g2.due_in(100), Some(0));
    assert!(g2.tick(&rules, 100));
    assert_eq!(
        g2.output(0),
        Output {
            physical: 0,
            injected: 0
        }
    );
}
