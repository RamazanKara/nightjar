use super::*;
use rubylight_native_api::usb::UsbHostState;

fn facts(vid: u16, pid: u16, name: &str, interfaces: &[(u8, u8, u8)]) -> Facts {
    Facts {
        vid,
        pid,
        name: name.to_owned(),
        interfaces: interfaces.to_vec(),
        ..Facts::default()
    }
}

const PAD: (u8, u8, u8) = (3, 0, 0);
const KEYS: (u8, u8, u8) = (3, 1, 1);
const POINTER: (u8, u8, u8) = (3, 1, 2);

#[test]
fn the_table_has_each_model_once_and_no_blank_names() {
    let mut keys: Vec<_> = models::MODELS.iter().map(|m| (m.0, m.1)).collect();
    keys.sort_unstable();
    let count = keys.len();
    keys.dedup();
    assert_eq!(keys.len(), count);
    for (.., name) in models::MODELS {
        assert_eq!(*name, name.trim());
        // The PC takes at most 64 bytes of a name.
        assert!(name.len() <= rubylight_protocol::usb::MAX_NAME_BYTES);
    }
}

/// Who gets the question, who waits in the list, who is behind "…" and who stays.
#[test]
fn every_kind_goes_the_way_the_design_gives_it() {
    let cdc = (2, 6, 0);
    for (what, device_facts, kind, way) in [
        (
            "a G29",
            facts(0x046d, 0xc24f, "G29 Driving Force Racing Wheel", &[PAD]),
            Kind::Wheel,
            Way::Ask,
        ),
        (
            "an unknown wheel",
            facts(0x1234, 1, "ACME Racing Wheel", &[PAD]),
            Kind::Wheel,
            Way::Ask,
        ),
        (
            "a handbrake",
            facts(0x1234, 2, "SIM Handbrake", &[PAD]),
            Kind::Wheel,
            Way::Ask,
        ),
        (
            "pedals",
            facts(0x1234, 3, "USB Pedals", &[PAD]),
            Kind::Pedals,
            Way::Ask,
        ),
        (
            "pedals of a wheel's maker",
            facts(0x0eb7, 0x6204, "ClubSport Pedals V3", &[PAD]),
            Kind::Pedals,
            Way::Ask,
        ),
        (
            "a T.16000M",
            facts(0x044f, 0xb10a, "T.16000M", &[PAD]),
            Kind::Stick,
            Way::Ask,
        ),
        (
            "a new VKB",
            facts(0x231d, 0x7777, "VKBSim", &[PAD]),
            Kind::Stick,
            Way::Ask,
        ),
        (
            "a throttle",
            facts(0x044f, 0xb687, "TWCS Throttle", &[PAD]),
            Kind::Throttle,
            Way::Ask,
        ),
        (
            "a tablet",
            facts(0x056a, 0x0374, "Intuos S", &[PAD, POINTER]),
            Kind::Tablet,
            Way::Ask,
        ),
        (
            "a YubiKey",
            facts(
                0x1050,
                0x0407,
                "YubiKey OTP+FIDO+CCID",
                &[KEYS, PAD, (0x0b, 0, 0)],
            ),
            Kind::SecurityKey,
            Way::List,
        ),
        (
            "a flash drive",
            facts(0x0781, 0x5581, "Ultra", &[(8, 6, 0x50)]),
            Kind::Drive,
            Way::List,
        ),
        (
            "a webcam",
            facts(
                0x046d,
                0x082d,
                "HD Pro Webcam C920",
                &[(0x0e, 1, 0), (1, 1, 0)],
            ),
            Kind::Camera,
            Way::List,
        ),
        (
            "a headset",
            facts(0x1038, 0x12ad, "Arctis 7", &[(1, 1, 0), PAD]),
            Kind::Sound,
            Way::List,
        ),
        (
            "a printer",
            facts(0x04b8, 1, "Printer", &[(7, 1, 2)]),
            Kind::Other,
            Way::List,
        ),
        (
            "a DualSense",
            facts(0x054c, 0x0ce6, "Wireless Controller", &[(1, 1, 0), PAD]),
            Kind::Controller,
            Way::Stream,
        ),
        (
            "an Xbox controller",
            facts(0x045e, 0x0b12, "Controller", &[(0xff, 0x47, 0xd0)]),
            Kind::Controller,
            Way::Stream,
        ),
        (
            "a keyboard",
            facts(0x3434, 0x0121, "Keychron Q3", &[KEYS]),
            Kind::Keyboard,
            Way::Behind,
        ),
        (
            "a gaming mouse",
            facts(0x1532, 0x0084, "DeathAdder V2 Mouse", &[POINTER, KEYS]),
            Kind::Mouse,
            Way::Behind,
        ),
        (
            "a mouse with a wheel in its name",
            facts(0x1234, 5, "USB Wheel Mouse", &[POINTER]),
            Kind::Mouse,
            Way::Behind,
        ),
        (
            "a receiver",
            facts(0x046d, 0xc548, "USB Receiver", &[KEYS, POINTER]),
            Kind::Receiver,
            Way::Behind,
        ),
        (
            "a receiver without a name",
            facts(0x1234, 6, "", &[KEYS, POINTER]),
            Kind::Receiver,
            Way::Behind,
        ),
        (
            "the Xbox adapter",
            facts(0x045e, 0x02fe, "XBOX ACC", &[(0xff, 0xff, 0xff)]),
            Kind::Receiver,
            Way::Behind,
        ),
        (
            "Bluetooth",
            facts(0x0e8d, 0x0616, "Wireless_Device", &[(0xe0, 1, 1)]),
            Kind::Receiver,
            Way::Behind,
        ),
        (
            "Ethernet by its class",
            facts(0x1234, 7, "Dock", &[cdc]),
            Kind::Network,
            Way::Stays,
        ),
        (
            "Ethernet by its number",
            facts(0x0bda, 0x8153, "USB 10/100/1000 LAN", &[(0xff, 0xff, 0)]),
            Kind::Network,
            Way::Stays,
        ),
        (
            "a hub",
            Facts {
                device_class: 9,
                ..facts(0x05e3, 0x0610, "USB2.1 Hub", &[])
            },
            Kind::Hub,
            Way::Stays,
        ),
    ] {
        let device = device(&device_facts);
        assert_eq!((device.kind, device.way), (kind, way), "{what}");
    }
}

#[test]
fn what_this_device_needs_is_never_offered() {
    let drive = facts(0x0781, 0x5581, "Ultra", &[(8, 6, 0x50)]);
    let start = Facts {
        start_drive: true,
        ..drive
    };
    assert_eq!(device(&start).way, Way::Stays);
    let bluetooth = facts(0x0e8d, 0x0616, "", &[(0xe0, 1, 1)]);
    let inside = Facts {
        built_in: true,
        ..bluetooth
    };
    assert_eq!(device(&inside).way, Way::Stays);
    // An adapter that is known to be spare may go behind "…"; the PC has the last word.
    let lan = facts(0x0bda, 0x8153, "", &[]);
    assert_eq!(device(&lan).way, Way::Stays);
    let spare = Facts {
        spare_network: true,
        ..lan
    };
    assert_eq!(device(&spare).way, Way::Behind);
}

#[test]
fn a_tablet_the_system_reads_as_a_pen_works_through_the_stream() {
    let tablet = Facts {
        pen: true,
        ..facts(0x056a, 0x0374, "Intuos S", &[PAD])
    };
    assert_eq!(device(&tablet).way, Way::Stream);
}

/// SDL reads a cheap controller that calls itself a joystick; a stick it does not read stays one.
#[test]
fn a_controller_that_calls_itself_a_joystick_is_one() {
    let pad = facts(0x0079, 0x0006, "Generic USB Joystick", &[PAD]);
    assert_eq!(kind(&pad), Kind::Stick);
    assert_eq!(
        kind(&Facts {
            gamepad: true,
            ..pad
        }),
        Kind::Controller
    );
}

#[test]
fn known_models_have_the_name_people_use() {
    let name = |vid, pid, own: &str| device(&facts(vid, pid, own, &[PAD])).name;
    assert_eq!(
        name(0x046d, 0xc24f, "G29 Driving Force Racing Wheel"),
        "Logitech G29"
    );
    assert_eq!(name(0x0583, 0xb005, " PC Wheel "), "PC Wheel");
    assert_eq!(name(0x1234, 0x00ab, ""), "USB 1234:00ab");
}

#[test]
fn a_row_says_where_the_device_stands_and_has_one_button() {
    let along = Answers {
        along: true,
        ..Answers::default()
    };
    let once = Answers {
        once: true,
        ..Answers::default()
    };
    let keep = Answers {
        keep: true,
        ..Answers::default()
    };
    let none = Answers::default();
    for (way, answers, stand, state, act) in [
        (
            Way::Ask,
            none,
            Stand::Here,
            State::StaysHere,
            Some(Act::Use),
        ),
        (
            Way::Ask,
            keep,
            Stand::Here,
            State::StaysHere,
            Some(Act::Use),
        ),
        (
            Way::Ask,
            along,
            Stand::Here,
            State::ComesAlong,
            Some(Act::Keep),
        ),
        (
            Way::List,
            once,
            Stand::Here,
            State::ComesOnce,
            Some(Act::Keep),
        ),
        (
            Way::List,
            none,
            Stand::Here,
            State::StaysHere,
            Some(Act::Use),
        ),
        (Way::Stream, none, Stand::Here, State::InStream, None),
        (Way::Behind, none, Stand::Here, State::StaysHere, None),
        (
            Way::Behind,
            none,
            Stand::OnPc,
            State::OnPc,
            Some(Act::GiveBack),
        ),
        (
            Way::Ask,
            along,
            Stand::OnItsWay,
            State::OnItsWay,
            Some(Act::GiveBack),
        ),
        (
            Way::Ask,
            along,
            Stand::Waiting,
            State::Waiting,
            Some(Act::GiveBack),
        ),
        (
            Way::Ask,
            along,
            Stand::Failed,
            State::Failed,
            Some(Act::Use),
        ),
    ] {
        let row = row(way, answers, stand, false);
        assert_eq!(
            (row.state, row.act),
            (state, act),
            "{way:?} {answers:?} {stand:?}"
        );
    }
    // Given back during a stream, it can go again.
    for answers in [along, once] {
        let row = row(Way::Ask, answers, Stand::Here, true);
        assert_eq!((row.state, row.act), (State::StaysHere, Some(Act::Use)));
    }
}

#[test]
fn only_an_unanswered_model_is_asked_about_and_only_for_a_pc_that_takes_it() {
    let none = Answers::default();
    assert!(asks(Way::Ask, none, true, true));
    assert!(!asks(Way::Ask, none, false, true), "turned off in Settings");
    assert!(!asks(Way::Ask, none, true, false), "the PC takes none");
    assert!(!asks(Way::List, none, true, true));
    assert!(!asks(Way::Stream, none, true, true));
    for answers in [
        Answers {
            along: true,
            ..none
        },
        Answers { keep: true, ..none },
        Answers { once: true, ..none },
    ] {
        assert!(!asks(Way::Ask, answers, true, true));
    }
    assert!(takes(Some(UsbHostState::Ready)));
    assert!(takes(Some(UsbHostState::NeedsSetup)));
    for state in [
        None,
        Some(UsbHostState::Off),
        Some(UsbHostState::NotAllowed),
        Some(UsbHostState::Unknown),
    ] {
        assert!(!takes(state), "{state:?}");
    }
}

/// A wheel that comes up as one model and returns as another gets one question, about the second; and a
/// question that was closed comes back only after the device was unplugged.
#[test]
fn a_device_is_asked_about_once_after_it_settled() {
    let mut arrivals = Arrivals::default();
    arrivals.look(0, [("1-2", "046d:c260")]);
    assert!(!arrivals.ready(500, "1-2"));
    arrivals.look(1_000, [("1-2", "046d:c24f")]);
    assert!(
        !arrivals.ready(2_000, "1-2"),
        "another model on the same port starts again"
    );
    assert!(arrivals.ready(2_500, "1-2"));
    arrivals.asked("1-2");
    arrivals.look(10_000, [("1-2", "046d:c24f")]);
    assert!(!arrivals.ready(10_000, "1-2"));
    arrivals.look(11_000, []);
    arrivals.look(12_000, [("1-2", "046d:c24f")]);
    assert!(arrivals.ready(13_500, "1-2"));
}

#[test]
fn a_press_counts_only_when_it_began_after_the_card_stood_still() {
    let mut still = Stillness::default();
    assert!(!still.takes(1_000), "a card that was never drawn");
    still.drawn(1_000, (1280, 800));
    still.drawn(1_200, (1280, 800));
    assert!(!still.takes(1_499));
    assert!(still.takes(1_500));
    // Folded: the same card, in another window.
    still.drawn(2_000, (640, 800));
    assert!(!still.takes(1_900), "a press from before the fold");
    assert!(!still.takes(2_499));
    assert_eq!(still.left(2_100), 400);
    assert!(still.takes(2_500));
}

/// 8.3.0 could mark a network adapter. It goes to the PC until that is taken back, so its row stays.
#[test]
fn what_stays_is_listed_while_it_is_marked_or_on_the_pc() {
    let marked = Answers {
        along: true,
        ..Answers::default()
    };
    let none = Answers::default();
    assert!(!listed(Way::Stays, none, Stand::Here));
    assert!(!listed(Way::Stays, none, Stand::Failed));
    assert!(!listed(
        Way::Stays,
        Answers {
            keep: true,
            ..marked
        },
        Stand::Here
    ));
    assert!(listed(Way::Stays, none, Stand::OnPc));
    assert!(listed(Way::Behind, none, Stand::Here));
    for playing in [false, true] {
        for stand in [Stand::Here, Stand::Failed] {
            assert!(listed(Way::Stays, marked, stand));
            let row = row(Way::Stays, marked, stand, playing);
            assert_eq!(row.act, Some(Act::Keep), "{stand:?} {playing}");
        }
    }
}

#[test]
fn the_json_call_answers_for_every_device_in_order() {
    let request = r#"{"ask": true, "pc": "needs_setup", "devices": [
        {"vid": 1133, "pid": 49743, "name": "G29", "interfaces": [[3, 0, 0]]},
        {"vid": 1921, "pid": 21889, "name": "Ultra", "interfaces": [[8, 6, 80]],
         "answers": {"once": true}, "stand": "here"}]}"#;
    let told: serde_json::Value = serde_json::from_str(&json::call(request)).unwrap();
    assert_eq!(told[0]["kind"], "wheel");
    assert_eq!(told[0]["name"], "Logitech G29");
    assert_eq!(told[0]["key"], "046d:c24f");
    assert_eq!(told[0]["asks"], true);
    assert_eq!(told[0]["listed"], true);
    assert_eq!(told[0]["state"], "stays_here");
    assert_eq!(told[0]["act"], "use");
    assert_eq!(told[1]["state"], "comes_once");
    assert_eq!(told[1]["asks"], false);
    assert_eq!(told[1]["may_come_along"], false);
    // On its way already, or it did not work: its row says so, and nobody asks again.
    for stand in ["on_its_way", "on_pc", "waiting", "failed"] {
        let request = request.replacen(
            "\"name\": \"G29\"",
            &format!("\"stand\": \"{stand}\", \"name\": \"G29\""),
            1,
        );
        let told: serde_json::Value = serde_json::from_str(&json::call(&request)).unwrap();
        assert_eq!(told[0]["asks"], false, "{stand}");
    }
    assert_eq!(json::call("nonsense"), "[]");
}

#[test]
fn an_answer_moves_the_model_between_the_lists() {
    let (mut along, mut once, mut keep) = (Vec::new(), Vec::new(), Vec::new());
    let mut say = |kind, key: &str, yes| {
        answer(kind, key, yes, true, &mut along, &mut once, &mut keep);
        answers(key, &along, &once, &keep)
    };
    let is = |along, once, keep| Answers { along, once, keep };
    assert_eq!(say(Kind::Wheel, "046d:c24f", true), is(true, false, false));
    assert_eq!(say(Kind::Wheel, "046d:c24f", false), is(false, false, true));
    assert_eq!(say(Kind::Wheel, "046d:c24f", true), is(true, false, false));
    // A drive goes once, and staying is no answer to keep: nobody asks about it.
    assert_eq!(say(Kind::Drive, "0781:5567", true), is(false, true, false));
    assert_eq!(
        say(Kind::Drive, "0781:5567", false),
        is(false, false, false)
    );
    // One that was marked to come along by itself keeps doing so.
    along.push("046d:0825".into());
    answer(
        Kind::Camera,
        "046d:0825",
        true,
        true,
        &mut along,
        &mut once,
        &mut keep,
    );
    assert!(answers("046d:0825", &along, &once, &keep).along && once.is_empty());
}

/// "Automatic USB forwarding" is off: a yes is for the next stream, and the lasting mark waits.
#[test]
fn without_automatic_forwarding_a_yes_counts_once() {
    let (mut along, mut once) = (vec!["046d:c24f".to_owned()], Vec::new());
    let mut keep = vec!["044f:b10a".to_owned()];
    let mut say = |key: &str, yes| {
        let kind = Kind::Wheel;
        answer(kind, key, yes, false, &mut along, &mut once, &mut keep);
        answers(key, &along, &once, &keep)
    };
    let is = |along, once, keep| Answers { along, once, keep };
    assert_eq!(say("044f:b10a", true), is(false, true, false));
    assert_eq!(say("046d:c24f", true), is(true, true, false));
    assert_eq!(say("046d:c24f", false), is(false, false, true));
}
