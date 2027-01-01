use super::*;

const OWN: u32 = 3_000_000_000;
const PORTAL: u32 = 620;
const HADES: u32 = 1_145_360;

fn playing(game: u32) -> Now {
    Now {
        on: true,
        place: Place::Stream,
        game: Some(game),
        steam_pad: true,
    }
}

fn over() -> Now {
    Now {
        game: None,
        ..playing(PORTAL)
    }
}

/// A layout, and a clock that only the tests turn.
struct Test {
    layout: Layout,
    at: Instant,
}

impl Test {
    fn new() -> Self {
        Self {
            layout: Layout::new(Some(OWN)),
            at: Instant::now(),
        }
    }
    fn after(&mut self, ms: u64, now: Now) -> Vec<u32> {
        self.at += Duration::from_millis(ms);
        self.layout.update(now, self.at)
    }
    /// The game's layout is on and has buttons.
    fn holding(game: u32) -> Self {
        let mut test = Self::new();
        assert!(test.after(0, playing(game)).is_empty());
        assert_eq!(test.after(300, playing(game)), [game]);
        assert_eq!(test.layout.loaded(game, Some(true)), (vec![], None));
        test
    }
}

#[test]
fn a_stream_in_front_uses_its_games_layout_once() {
    let mut test = Test::holding(PORTAL);
    for _ in 0..5 {
        assert!(test.after(1000, playing(PORTAL)).is_empty());
    }
    assert_eq!(test.layout.held(), Some(PORTAL));
}

#[test]
fn every_way_out_puts_a_fitting_layout_before_steams_choice() {
    let to = |change: fn(&mut Now)| {
        let mut now = playing(PORTAL);
        change(&mut now);
        let mut test = Test::holding(PORTAL);
        test.after(0, now);
        let named = test.after(300, now);
        assert_eq!(test.layout.held(), None);
        assert!(test.after(1000, now).is_empty(), "given back once");
        named
    };
    // A page of Nightjar's, the game's end and another PC's stream: Nightjar is in front.
    assert_eq!(to(|now| now.place = Place::Nightjar), [OWN, 0]);
    assert_eq!(to(|now| now.game = None), [OWN, 0]);
    assert_eq!(to(|now| now.place = Place::Desktop), [DESKTOP, 0]);
    // Steam's menu and the setting don't wait, so these are done before the second look.
    for (place, on, expected) in [
        (Place::SteamMenu, true, vec![STEAM_MENU, 0]),
        (Place::Stream, false, vec![OWN, 0]),
    ] {
        let mut test = Test::holding(PORTAL);
        let now = Now {
            place,
            on,
            ..playing(PORTAL)
        };
        assert_eq!(test.after(1, now), expected);
    }
}

#[test]
fn steams_menu_closes_and_the_game_has_its_layout_again() {
    let mut test = Test::holding(PORTAL);
    let menu = Now {
        place: Place::SteamMenu,
        ..playing(PORTAL)
    };
    assert_eq!(test.after(5, menu), [STEAM_MENU, 0]);
    assert!(test.after(5, playing(PORTAL)).is_empty());
    assert_eq!(test.after(300, playing(PORTAL)), [PORTAL]);
}

#[test]
fn a_short_loss_of_the_focus_changes_nothing() {
    let mut test = Test::holding(PORTAL);
    let behind = Now {
        place: Place::Desktop,
        ..playing(PORTAL)
    };
    assert!(test.after(10, behind).is_empty());
    assert!(test.after(200, behind).is_empty());
    assert!(test.after(10, playing(PORTAL)).is_empty());
    assert!(test.after(1000, playing(PORTAL)).is_empty());
    assert_eq!(test.layout.held(), Some(PORTAL));
}

#[test]
fn two_games_within_a_moment_name_only_the_last() {
    let mut test = Test::holding(PORTAL);
    assert!(test.after(10, playing(730)).is_empty());
    assert!(test.after(100, playing(HADES)).is_empty());
    assert_eq!(test.after(300, playing(HADES)), [HADES]);
    // Steam's log still speaks of the game before: that is no other program's doing.
    test.layout.forced(PORTAL);
    assert_eq!(test.layout.held(), Some(HADES));
    assert_eq!(test.layout.loaded(PORTAL, Some(false)), (vec![], None));
    assert_eq!(test.layout.held(), Some(HADES));
}

#[test]
fn nothing_happens_without_the_setting_a_game_or_steams_controller() {
    for now in [
        Now {
            on: false,
            ..playing(PORTAL)
        },
        Now {
            game: None,
            ..playing(PORTAL)
        },
        Now {
            steam_pad: false,
            ..playing(PORTAL)
        },
        Now {
            place: Place::Nightjar,
            ..playing(PORTAL)
        },
    ] {
        let mut test = Test::new();
        assert!(test.after(0, now).is_empty());
        assert!(test.after(5000, now).is_empty());
        assert_eq!(test.layout.held(), None);
    }
    // A keyboard layout has no virtual controller, and one may be away for a moment.
    let mut test = Test::holding(PORTAL);
    let away = Now {
        steam_pad: false,
        ..playing(PORTAL)
    };
    assert!(test.after(5000, away).is_empty());
    assert_eq!(test.layout.held(), Some(PORTAL));
}

#[test]
fn a_layout_without_buttons_goes_back_at_once_and_is_not_tried_again() {
    for (sends, outcome) in [
        (Some(false), Outcome::NoButtons(PORTAL)),
        (None, Outcome::Unknown(PORTAL)),
    ] {
        let mut test = Test::new();
        test.after(0, playing(PORTAL));
        assert_eq!(test.after(300, playing(PORTAL)), [PORTAL]);
        assert_eq!(
            test.layout.loaded(PORTAL, sends),
            (vec![OWN, 0], Some(outcome))
        );
        assert!(test.after(5000, playing(PORTAL)).is_empty());
        // Another game is.
        test.after(0, playing(HADES));
        assert_eq!(test.after(300, playing(HADES)), [HADES]);
        // And so is this one in the next stream, unless the record knows it.
        test.after(0, over());
        test.after(0, playing(PORTAL));
        assert_eq!(test.after(300, playing(PORTAL)), [PORTAL]);
    }
}

#[test]
fn a_second_controller_whose_layout_has_no_buttons_ends_it_too() {
    let mut test = Test::holding(PORTAL);
    assert_eq!(
        test.layout.loaded(PORTAL, Some(false)),
        (vec![OWN, 0], Some(Outcome::NoButtons(PORTAL)))
    );
}

#[test]
fn a_steam_that_says_nothing_costs_nobody_the_controller() {
    let mut test = Test::new();
    test.after(0, playing(PORTAL));
    assert_eq!(test.after(300, playing(PORTAL)), [PORTAL]);
    assert_eq!(
        test.layout
            .overdue(test.at + ANSWER - Duration::from_millis(1)),
        (vec![], None)
    );
    assert_eq!(
        test.layout.overdue(test.at + ANSWER),
        (vec![OWN, 0], Some(Outcome::Unknown(PORTAL)))
    );
    // Telling Steam took a second: the time for its answer begins after that.
    let mut test = Test::new();
    test.after(0, playing(PORTAL));
    test.after(300, playing(PORTAL));
    let told = test.at + Duration::from_secs(1);
    test.layout.asked(told);
    assert_eq!(test.layout.overdue(test.at + ANSWER), (vec![], None));
    assert!(test.layout.overdue(told + ANSWER).1.is_some());
    // Once it has answered there is nothing to wait for.
    let mut test = Test::holding(PORTAL);
    assert_eq!(test.layout.overdue(test.at + ANSWER * 9), (vec![], None));
}

#[test]
fn an_app_that_another_program_named_is_never_taken_back() {
    let mut test = Test::holding(PORTAL);
    test.layout.forced(PORTAL);
    test.layout.forced(OWN);
    test.layout.forced(STEAM_MENU);
    assert_eq!(test.layout.held(), Some(PORTAL));
    test.layout.forced(440);
    assert_eq!(test.layout.held(), None);
    assert!(test.after(5000, playing(PORTAL)).is_empty());
    test.after(0, over());
    test.after(0, playing(PORTAL));
    assert_eq!(test.after(300, playing(PORTAL)), [PORTAL]);
}

#[test]
fn a_game_that_steam_comes_to_after_another_programs_app_is_given_back() {
    let mut test = Test::holding(PORTAL);
    test.after(0, playing(HADES));
    assert_eq!(test.after(300, playing(HADES)), [HADES]);
    // The other program was a moment earlier than Nightjar, and Steam's log says both.
    test.layout.forced(440);
    test.layout.forced(HADES);
    assert_eq!(test.layout.held(), Some(HADES));
    test.after(0, playing(HADES));
    assert_eq!(test.after(300, playing(HADES)), [OWN, 0]);
}

#[test]
fn without_a_number_of_its_own_nightjar_leaves_the_choice_to_steam() {
    assert_eq!(back_to(Place::Nightjar, None), [0]);
    assert_eq!(back_to(Place::SteamMenu, None), [STEAM_MENU, 0]);
}

#[test]
fn nightjars_own_number_is_the_entrys() {
    // An entry added by hand: Steam gives it no app number.
    let added = (u64::from(OWN) << 32 | 0x0200_0000).to_string();
    assert_eq!(own_app(Some("0"), Some(&added)), Some(OWN));
    assert_eq!(own_app(None, Some(&added)), Some(OWN));
    assert_eq!(own_app(Some("480"), Some("480")), Some(480));
    assert_eq!(own_app(Some("480"), None), Some(480));
    assert_eq!(own_app(Some("0"), Some("0")), None);
    assert_eq!(own_app(None, Some("x")), None);
}

#[test]
fn a_library_entry_from_steam_carries_the_games_number() {
    assert_eq!(library_game("steam-870780"), Some(870780));
    assert_eq!(library_game("STEAM-3000000000"), None);
    assert_eq!(library_game("steam-0"), None);
    assert_eq!(
        library_game("53544541-4D00-5000-8000-00000000026c"),
        Some(PORTAL)
    );
    for other in [
        "",
        "53544541-4d00-5000-8000-",
        "53544541-4d00-5000-8000-0000000000000",
        "53544541-4d00-5000-8000-000000000000",
        // Added by hand on the PC.
        "53544541-4d00-5000-8000-0000b0000000",
        "9f1a1b1c-0000-4000-8000-00000000026c",
    ] {
        assert_eq!(library_game(other), None, "{other}");
    }
}

#[test]
fn the_lines_of_steams_log_are_read() {
    let line = |text: &'static str| read_line(text);
    assert_eq!(
        line(
            "[2026-12-31 10:00:00] OnFocusWindowChanged URL Forcing to window type: k_EWindowTypeGame, 2476007538"
        ),
        Some(Line::Forced(2_476_007_538))
    );
    assert_eq!(
        line(
            "[2026-12-31 10:00:00] OnFocusWindowChanged to game window type: AppID 1142710, 1142710"
        ),
        Some(Line::Chosen)
    );
    assert_eq!(
        line("[2026-12-31 10:00:00] OnFocusWindowChanged to Lizard Mode"),
        None
    );
    // A path may have spaces, commas and a drive.
    assert_eq!(
        line(
            r"[t] Loaded Config for Local Selection Path for App ID 620, Controller 4: C:\games\Steam\steamapps\common\Steam Controller Configs\1\config\620, new\x.vdf"
        ),
        Some(Line::Loaded {
            app: PORTAL,
            file: r"C:\games\Steam\steamapps\common\Steam Controller Configs\1\config\620, new\x.vdf",
        })
    );
    assert_eq!(
        line(
            "[t] Loaded Config for Last Resort Path for App ID 620, Controller 0: /home/a/.local/share/Steam/controller_base/templates/controller_neptune_gamepad_fps.vdf"
        ),
        Some(Line::Loaded {
            app: PORTAL,
            file: "/home/a/.local/share/Steam/controller_base/templates/controller_neptune_gamepad_fps.vdf",
        })
    );
    // Steam Input is off for this controller.
    for off in [
        r"[t] Loaded Config for Local Override Path for App ID 620, Controller 0: C:\games\Steam/controller_base/empty.vdf",
        r"[t] Loaded Config for Local Override Path for App ID 620, Controller 1: c:\games\steam\Controller_Base\empty.vdf",
    ] {
        assert_eq!(line(off), None, "{off}");
    }
    for other in [
        "",
        "Controller 0 disconnected",
        "Loaded Config for x",
        "OnFocusWindowChanged URL Forcing to window type: a, b",
    ] {
        assert_eq!(read_line(other), None, "{other}");
    }
}

#[test]
fn what_is_still_named_is_the_last_word_of_the_log() {
    const NAMED: &str = "OnFocusWindowChanged URL Forcing to window type: k_EWindowTypeGame, 620\n";
    const LOADED: &str = "Loaded Config for x for App ID 620, Controller 0: a.vdf\n";
    const CHOSEN: &str =
        "OnFocusWindowChanged to window type: k_nGameIDControllerConfigs_Desktop, AppID 413080\n";
    assert_eq!(
        still_forced(&[CHOSEN, NAMED, LOADED].concat()),
        Some(PORTAL)
    );
    assert_eq!(still_forced(&[NAMED, CHOSEN, LOADED].concat()), None);
    assert_eq!(still_forced(LOADED), None);
}

fn layout(bindings: &str) -> String {
    format!("\"controller_mappings\"\n{{\n\t\"title\"\t\t\"A \\\"good\\\" one\"\n{bindings}\n}}\n")
}

#[test]
fn only_a_layout_that_sends_everything_itself_is_of_use() {
    const BUTTON: &str = "\"binding\"\t\t\"xinput_button A, , \"\n";
    const KEY: &str = "\"binding\"\t\t\"key_press W, , \"\n";
    const ACTION: &str = "\"binding\"\t\t\"game_action InGame jump, Jump\"\n";
    const EMPTY: &str = "\"gameactions\"\n\t\t{\n\t\t}\n";
    const STICK: &str = "\"gameactions\"\n\t\t{\n\t\t\t\"InGame\"\t\"move\"\n\t\t}\n";
    for (text, sends) in [
        (layout(BUTTON), Some(true)),
        (layout(KEY), Some(true)),
        (layout(&[BUTTON, EMPTY].concat()), Some(true)),
        (layout(ACTION), Some(false)),
        // Half a controller is worse than Nightjar's own layout.
        (layout(&[BUTTON, ACTION].concat()), Some(false)),
        (layout(&[BUTTON, STICK].concat()), Some(false)),
        (layout(""), Some(false)),
        (String::new(), None),
        (
            "\"something\" { \"binding\" \"xinput_button A\" }".into(),
            None,
        ),
        ("\u{0}\u{1}binary".into(), None),
        // Cut off in the middle.
        ("\"controller_mappings\" { \"binding\"".into(), Some(false)),
    ] {
        assert_eq!(sends_input(&text), sends, "{text}");
    }
}

#[test]
fn a_crash_is_made_good_unless_somebody_else_named_an_app_since() {
    let record = Record {
        held: Some(PORTAL),
        ..Record::default()
    };
    let left = |forced| record.left_over(forced, Place::Nightjar, Some(OWN));
    assert_eq!(left(None), [OWN, 0]);
    assert_eq!(left(Some(PORTAL)), [OWN, 0]);
    // The one that gave it back ended between the two numbers.
    assert_eq!(left(Some(STEAM_MENU)), [OWN, 0]);
    assert!(left(Some(440)).is_empty());
    assert!(
        Record::default()
            .left_over(None, Place::Nightjar, None)
            .is_empty()
    );
}

#[test]
fn a_game_without_buttons_is_tried_again_once_its_layout_changed() {
    let mut record = Record::default();
    record
        .no_buttons
        .insert(PORTAL, ("portal.vdf".into(), "a".into()));
    let state = |file: &str| {
        assert_eq!(file, "portal.vdf");
        "a".to_owned()
    };
    assert!(record.refuses(PORTAL, state));
    assert!(!record.refuses(HADES, state));
    assert!(!record.refuses(PORTAL, |_| "b".to_owned()), "chosen anew");
    let text = serde_json::to_string(&record).unwrap();
    assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), record);
    assert_eq!(
        serde_json::from_str::<Record>("{}").unwrap(),
        Record::default()
    );
}
