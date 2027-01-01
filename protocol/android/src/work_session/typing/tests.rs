//! Typing and tapping against a fake PC, as Java does it: the next picture first, then the input.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_core::http::native_api::workstation::WorkstationCapabilities;
use nightjar_core::work_connection::{Error, Route, ServerTransport};
use nightjar_core::work_input::{Event, PenSample};
use nightjar_core::work_video::Track;
use nightjar_policy::workstation::Role;
use nightjar_policy::workstation::windows::PointerAction;
use serde_json::json;

use super::TypingNote;
use crate::slab::lock;
use crate::work_session::tests::{LoopbackFixture, build_encrypted_rwvd_idr, default_test_track};
use crate::work_session::*;

const TOKEN: &str = "android_work_typing";
const GENERATION: u64 = 61;
const LETTER: u64 = 0x0A11_CE00_0000_0001;
const DIALOG: u64 = 0x0B0B_0B00_0000_0002;

const A: u32 = 0x04;
const B: u32 = 0x05;
const C: u32 = 0x06;
const SHIFT: u32 = 0xE1;

/// The PC's windows and what it does next. Like one with 8.1.0, it ends the input over a release
/// whose press it never got.
#[derive(Default)]
struct Desk {
    windows: Vec<(u64, u32)>,
    lists: u64,
    answers: u8,
    /// It leaves requests without an answer.
    busy: bool,
    refuses: u8,
    ends_input: bool,
    /// The window changes: its picture ends, and its input with it, first if this is true.
    changes: Option<bool>,
    picture_end: Vec<u8>,
    got: Vec<String>,
}

type Open = Box<dyn FnMut(&[u8]) -> Event>;

struct Input {
    route: Route,
    open: Open,
    window: char,
    held: BTreeSet<u16>,
}

/// Answers with the next list, or gives the input that this returns.
fn answer(pc: &mut ServerTransport, desk: &mut Desk, request: &[u8]) -> Option<Input> {
    desk.answers += 1;
    let id = [desk.answers; 16];
    if request[5] == 5 {
        desk.lists += 1;
        let list = desk.lists;
        let tracks: Vec<_> = (desk.windows.iter().zip(1..))
            .map(|(&(window, width), place)| Track {
                width,
                x: place,
                base: 1000 * place as u64,
                ..default_test_track(window, list)
            })
            .collect();
        let streams = pc.respond(|server, raw, send| -> Result<_, Error> {
            let request = server.receive(TOKEN, GENERATION, raw)?;
            let (streams, reply) = request.video(id, &tracks, &[], None)?;
            send(&reply).then_some(streams).ok_or(Error::Unavailable)
        });
        let streams = streams.unwrap();
        for (stream, track) in streams.iter().zip(&tracks) {
            let key = &*stream.key;
            let picture = build_encrypted_rwvd_idr(GENERATION, track.window, list, key, 1, 1);
            pc.send(&picture).unwrap();
        }
        let first = &tracks[0];
        let mut end = b"RWVD\x01\0\0\0".to_vec();
        for part in [GENERATION, first.window, list] {
            end.extend_from_slice(&part.to_le_bytes());
        }
        let key = &*streams[0].key;
        end.extend_from_slice(&nightjar_core::work_video::end_of_track(key, first));
        desk.picture_end = end;
        return None;
    }
    let refuses = desk.refuses > 0;
    desk.refuses = desk.refuses.saturating_sub(1);
    let channel = pc.respond(|server, raw, send| -> Result<_, Error> {
        let request = server.receive(TOKEN, GENERATION, raw)?;
        if refuses {
            return Err(Error::Denied);
        }
        let (channel, reply) = request.input(id)?;
        send(&reply).then_some(channel).ok_or(Error::Unavailable)
    });
    let mut channel = channel.ok()?;
    let has = |window: u64| request.windows(8).any(|part| part == window.to_le_bytes());
    Some(Input {
        route: pc.route(Service::Input)?.clone(),
        open: Box::new(move |record| channel.open(record).unwrap().1),
        window: if has(LETTER) { 'L' } else { 'D' },
        held: BTreeSet::new(),
    })
}

fn run(mut pc: ServerTransport, desk: &Mutex<Desk>) {
    let mut request = None;
    let mut input: Option<Input> = None;
    // Until the phone hangs up.
    while let Ok(record) = pc.receive_if_ready() {
        let mut desk = lock(desk);
        let record = record.unwrap_or_default();
        if record.starts_with(b"RWBN") {
            request = Some(record);
        } else if record.starts_with(b"RWST") {
            input = None;
        } else if record.starts_with(b"RWIP")
            && let Some(on) = input.as_mut()
        {
            let what = match (on.open)(&record) {
                Event::Key { code, down } => {
                    if down {
                        on.held.insert(code);
                    } else {
                        desk.ends_input |= !on.held.remove(&code);
                    }
                    let key = match u32::from(code) {
                        A => "a",
                        B => "b",
                        C => "c",
                        _ => "shift",
                    };
                    Some((key.to_owned(), down))
                }
                Event::Button { x, down, .. } => Some((x.to_string(), down)),
                _ => None,
            };
            if let Some((what, down)) = what {
                let sign = if down { '+' } else { '-' };
                desk.got.push(format!("{}:{what}{sign}", on.window));
            }
        }
        if std::mem::take(&mut desk.ends_input)
            && let Some(on) = input.take()
        {
            pc.stop(&on.route).unwrap();
        }
        if let Some(input_first) = desk.changes
            && let Some(on) = input.take()
        {
            desk.changes = None;
            if input_first {
                pc.stop(&on.route).unwrap();
            }
            pc.send(&desk.picture_end).unwrap();
            if !input_first {
                pc.stop(&on.route).unwrap();
            }
        }
        if !desk.busy
            && let Some(request) = request.take()
        {
            input = answer(&mut pc, &mut desk, &request);
        }
        drop(desk);
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Does what Java does with every poll.
struct Phone {
    handle: i64,
    pc: LoopbackFixture,
    desk: Arc<Mutex<Desk>>,
    /// The window on the screen, its number in the last list and its width.
    shown: Option<(u64, u64, u32)>,
    /// Shows no picture that comes.
    slow: bool,
    asked: bool,
    input_released: bool,
    lists: u32,
    held_back: bool,
    note: Option<TypingNote>,
}

impl Phone {
    fn new(windows: &[(u64, u32)]) -> Self {
        let mut phone = Self::with(Role::Control, windows);
        phone.until("the first input", Self::has_input);
        phone
    }

    fn with(role: Role, windows: &[(u64, u32)]) -> Self {
        let desk = Arc::new(Mutex::new(Desk {
            windows: windows.to_vec(),
            ..Desk::default()
        }));
        let seen = desk.clone();
        let pc = LoopbackFixture::spawn_scripted(TOKEN, GENERATION, move |pc| run(pc, &seen));
        let opened = open_session(pc.open_params(TOKEN, GENERATION, role, false));
        let handle = opened.unwrap().handle;
        let capabilities = WorkstationCapabilities {
            pen_input: true,
            window_end: true,
            ..Default::default()
        };
        set_capabilities(handle, capabilities, true).unwrap();
        begin_video(handle, false).unwrap();
        Self {
            handle,
            pc,
            desk,
            shown: None,
            slow: false,
            asked: false,
            input_released: false,
            lists: 0,
            held_back: false,
            note: None,
        }
    }

    fn has_input(&self) -> bool {
        surface_snapshot(self.handle).unwrap().input_live
    }

    fn tick(&mut self) {
        let poll = poll_session(self.handle).unwrap();
        self.held_back = poll.input_held_back;
        self.note = poll.typing_note;
        match (poll.event.as_str(), poll.service.as_deref()) {
            ("video_bound", _) => {
                self.asked = false;
                self.lists += 1;
            }
            ("stopped" | "refused", Some("input")) => self.asked = false,
            _ => {}
        }
        let mut picture = vec![0; 4096];
        while !self.slow
            && let Some(frame) = drain_video_frame(self.handle, &mut picture).unwrap()
        {
            let (window, incarnation) = (frame.window, frame.incarnation);
            self.ask(json!({"op": "confirm_video_presented", "window": window,
                "incarnation": incarnation, "revision": frame.revision}));
            let list = surface_snapshot(self.handle).unwrap().surfaces;
            let width = list.iter().find(|one| one.window == window).unwrap().width;
            self.shown = Some((window, incarnation, width));
        }
        let now = surface_snapshot(self.handle).unwrap();
        if let Some((window, incarnation, _)) = self.shown
            && !self.held_back
            && !self.input_released
            && !self.asked
            && !now.input_live
            && now.surfaces.iter().any(|one| one.presented)
        {
            focus_surface(self.handle, window, incarnation).unwrap();
            let op = json!({"op": "begin_input", "window": window, "incarnation": incarnation});
            self.asked = control_channel(self.handle, &op.to_string()).is_ok();
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(Instant::now() < end, "{what} never came: {:?}", self.got());
            self.tick();
        }
    }

    fn ask(&self, op: serde_json::Value) {
        control_channel(self.handle, &op.to_string()).unwrap();
    }

    fn got(&self) -> Vec<String> {
        lock(&self.desk).got.clone()
    }

    fn until_got(&mut self, what: &[&str]) {
        self.until("this", |phone| phone.got().len() >= what.len());
        // Whatever comes too much comes right after it.
        for _ in 0..20 {
            self.tick();
        }
        assert_eq!(self.got(), what);
        lock(&self.desk).got.clear();
    }

    /// From here on the window has no input: a new list is on its way, and the PC is busy.
    fn lose_input(&mut self, next: &[(u64, u32)]) {
        let mut desk = lock(&self.desk);
        desk.busy = true;
        desk.windows = next.to_vec();
        drop(desk);
        self.ask(json!({"op": "request_keyframe"}));
        assert!(!self.has_input());
    }

    /// The list is here, and its first picture not yet on the screen.
    fn get_list(&mut self) {
        let lists = self.lists;
        self.slow = true;
        lock(&self.desk).busy = false;
        self.until("the next list", |phone| phone.lists > lists);
    }

    /// The next picture is on the screen, and the PC doesn't answer the question for the input yet.
    fn wait_for_answer(&mut self) {
        self.get_list();
        lock(&self.desk).busy = true;
        self.slow = false;
        self.until("the question", |phone| phone.asked);
    }

    fn get_answer(&mut self) {
        let mut desk = lock(&self.desk);
        let before = desk.answers;
        desk.busy = false;
        drop(desk);
        self.until("the answer", |phone| lock(&phone.desk).answers > before);
        for _ in 0..50 {
            self.tick();
        }
    }

    // Like the Android controller, keep polling but do not ask for input just because a
    // picture is still visible. Only coming back to Work should start a fresh request.
    fn release_input(&mut self) {
        release_input(self.handle).unwrap();
        self.input_released = true;
        self.asked = false;
    }

    fn show(&mut self) {
        self.input_released = false;
        self.slow = false;
        lock(&self.desk).busy = false;
        self.until("the input", Self::has_input);
    }

    fn key(&self, code: u32, down: bool) {
        assert!(send_key(self.handle, code, down).unwrap());
    }

    fn types(&self, code: u32) {
        self.key(code, true);
        self.key(code, false);
    }

    /// On the picture that is on the screen.
    fn touch(&self, x: f32, action: PointerAction) {
        let (window_id, incarnation, view_width) = self.shown.unwrap();
        let touch = PointerInput {
            window_id,
            incarnation,
            view_width,
            view_height: 720,
            x,
            y: 9.0,
            action,
        };
        send_pointer(self.handle, touch).unwrap();
    }

    fn taps(&self, x: f32) {
        self.touch(x, PointerAction::Down(1));
        self.touch(x, PointerAction::Up(1));
    }

    fn done(self) {
        close_session(self.handle, CloseReason::Disconnect).unwrap();
        self.pc.stop();
    }
}

#[test]
fn what_is_typed_while_the_list_changes_arrives_in_order_and_no_release_without_its_press() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    phone.key(SHIFT, true);
    phone.key(A, true);
    phone.until_got(&["L:shift+", "L:a+"]);

    phone.lose_input(&[(LETTER, 1280), (DIALOG, 640)]);
    // The PC let go of both, and Shift is still down here.
    phone.key(A, false);
    phone.types(B);
    phone.key(SHIFT, false);
    phone.get_list();
    // The list doesn't say which window is in use. It is the one on the screen.
    phone.types(A);
    phone.taps(50.0);
    phone.key(C, true);
    phone.show();
    phone.key(C, false);
    phone.until_got(&[
        "L:shift+", "L:b+", "L:b-", "L:shift-", "L:a+", "L:a-", "L:50+", "L:50-", "L:c+", "L:c-",
    ]);
    assert_eq!((phone.note, phone.held_back), (None, false));
    phone.done();
}

#[test]
fn nothing_typed_for_one_window_reaches_the_next_and_the_person_hears_of_it() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    phone.key(A, true);
    phone.until_got(&["L:a+"]);
    // A dialog takes the place of the window.
    phone.lose_input(&[(DIALOG, 640)]);
    phone.types(B);
    phone.tick();
    assert_eq!(phone.note, None);
    phone.get_list();
    assert_eq!(phone.note, Some(TypingNote::Lost));
    // The letter is still on the screen.
    phone.types(B);
    phone.show();
    // A key that is held down doesn't go on in the dialog.
    phone.key(A, true);
    phone.key(A, false);
    phone.types(C);
    phone.until_got(&["D:c+", "D:c-"]);
    assert_eq!(
        (phone.note, phone.held_back),
        (Some(TypingNote::Lost), false)
    );
    phone.done();
}

/// A dialog that opens has the focus on the PC before anybody sees it.
#[test]
fn a_key_held_since_the_window_before_never_goes_on_in_the_next() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    phone.lose_input(&[(DIALOG, 640)]);
    phone.get_list();
    phone.key(A, true);
    phone.show();
    phone.key(A, true);
    phone.key(A, false);
    phone.types(B);
    phone.until_got(&["D:b+", "D:b-"]);
    phone.done();
}

#[test]
fn a_viewer_keeps_and_asks_nothing_and_hears_of_nothing() {
    let mut phone = Phone::with(Role::Viewer, &[(LETTER, 1280)]);
    phone.until("the picture", |phone| phone.shown.is_some());
    let asked = lock(&phone.desk).answers;
    assert!(send_key(phone.handle, A, true).is_err());
    assert!(send_key(phone.handle, A, false).is_err());
    let (window_id, incarnation, view_width) = phone.shown.unwrap();
    let tap = PointerInput {
        window_id,
        incarnation,
        view_width,
        view_height: 720,
        x: 50.0,
        y: 9.0,
        action: PointerAction::Down(1),
    };
    assert!(send_pointer(phone.handle, tap).is_err());
    for _ in 0..50 {
        phone.tick();
        assert_eq!((phone.note, phone.held_back), (None, false));
    }
    let answers = lock(&phone.desk).answers;
    assert_eq!((answers, phone.got().len()), (asked, 0));
    phone.done();
}

#[test]
fn an_input_that_the_pc_ended_comes_back_with_the_next_key_and_then_with_a_tap() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    let end = |phone: &mut Phone| {
        lock(&phone.desk).ends_input = true;
        phone.until("the end", |phone| !phone.has_input());
    };
    end(&mut phone);
    phone.tick();
    assert!(phone.held_back, "asks although nobody types");
    phone.types(A);
    phone.until_got(&["L:a+", "L:a-"]);

    end(&mut phone);
    phone.types(B);
    phone.until("the note", |phone| phone.note == Some(TypingNote::Tap));
    assert!(phone.held_back);
    phone.taps(70.0);
    phone.types(C);
    phone.until_got(&["L:70+", "L:70-", "L:c+", "L:c-"]);
    assert_eq!((phone.note, phone.held_back), (None, false));
    phone.done();
}

/// As when a dialog opens over it. That is no reason to wait for a tap.
#[test]
fn a_window_that_changes_twice_goes_on_without_a_tap() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    for input_first in [false, true] {
        let lists = phone.lists;
        lock(&phone.desk).changes = Some(input_first);
        phone.until("the next list", |phone| phone.lists > lists);
        phone.until("the input", Phone::has_input);
        phone.types(A);
        phone.until_got(&["L:a+", "L:a-"]);
        assert_eq!((phone.note, phone.held_back), (None, false));
    }
    phone.done();
}

/// The PC may not have taken the last letters, except when the window only changed its size.
#[test]
fn whoever_types_while_the_window_changes_hears_of_it_unless_it_has_another_size() {
    for input_first in [true, false] {
        for (width, note) in [(1280, Some(TypingNote::Lost)), (900, None)] {
            let mut phone = Phone::new(&[(LETTER, 1280)]);
            for code in [A, B, C] {
                phone.types(code);
            }
            phone.until("the letters", |phone| phone.got().len() == 6);
            let lists = phone.lists;
            let mut desk = lock(&phone.desk);
            desk.windows = vec![(LETTER, width)];
            desk.changes = Some(input_first);
            drop(desk);
            phone.until("the next list", |phone| phone.lists > lists);
            phone.until("the input", Phone::has_input);
            assert_eq!(phone.note, note, "{input_first} {width}");
            phone.done();
        }
    }
}

#[test]
fn an_input_that_comes_after_a_lost_tap_is_given_back_until_the_next_one() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    let older = phone.shown;
    phone.lose_input(&[(LETTER, 1280)]);
    phone.wait_for_answer();
    let last = std::mem::replace(&mut phone.shown, older);
    phone.taps(50.0);
    phone.types(A);
    phone.shown = last;
    phone.get_answer();
    assert!(!phone.has_input());
    assert_eq!((phone.note, phone.held_back), (Some(TypingNote::Tap), true));
    phone.types(C);
    phone.taps(70.0);
    phone.types(B);
    phone.until_got(&["L:70+", "L:70-", "L:b+", "L:b-"]);
    phone.done();
}

#[test]
fn a_refused_input_is_asked_for_once_more_and_after_that_the_person_is_asked_to_tap() {
    for refuses in [1, 2] {
        let mut phone = Phone::new(&[(LETTER, 1280)]);
        phone.lose_input(&[(LETTER, 1280)]);
        lock(&phone.desk).refuses = refuses;
        phone.types(A);
        lock(&phone.desk).busy = false;
        if refuses == 1 {
            phone.until_got(&["L:a+", "L:a-"]);
        } else {
            phone.until("the note", |phone| phone.note == Some(TypingNote::Tap));
            // Java says so when the person comes back to the window.
            phone.ask(json!({"op": "choose_window"}));
            phone.types(B);
            phone.until_got(&["L:b+", "L:b-"]);
        }
        assert_eq!((phone.note, phone.held_back), (None, false));
        phone.done();
    }
}

/// The picture from before the list stays on the screen until the next one comes.
#[test]
fn letters_after_a_tap_that_no_longer_fits_never_go_to_the_place_before() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    phone.lose_input(&[(LETTER, 900)]);
    phone.get_list();
    phone.taps(60.0);
    phone.types(A);
    phone.tick();
    assert_eq!((phone.note, phone.held_back), (Some(TypingNote::Tap), true));
    phone.slow = false;
    phone.until("the picture", |phone| {
        phone.shown.is_some_and(|(.., width)| width == 900)
    });
    phone.taps(450.0);
    phone.types(B);
    phone.until_got(&["L:450+", "L:450-", "L:b+", "L:b-"]);

    // Two lists later the same size says nothing any more.
    let older = phone.shown;
    phone.lose_input(&[(LETTER, 900)]);
    phone.show();
    phone.lose_input(&[(LETTER, 900)]);
    phone.shown = older;
    phone.taps(450.0);
    phone.types(A);
    phone.tick();
    assert_eq!(phone.note, Some(TypingNote::Tap));
    phone.done();
}

#[test]
fn a_finger_that_lifts_only_after_the_gap_comes_up_on_the_pc() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    let touched = phone.shown;
    phone.lose_input(&[(LETTER, 1280)]);
    phone.touch(50.0, PointerAction::Down(1));
    phone.show();
    phone.until_got(&["L:50+"]);
    // Java names the picture where the touch began.
    phone.shown = touched;
    phone.touch(50.0, PointerAction::Up(1));
    phone.until_got(&["L:50-"]);
    phone.done();
}

#[test]
fn a_pen_that_lands_in_a_gap_arrives_as_a_click_before_the_letters() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    phone.lose_input(&[(LETTER, 1280)]);
    let (window, incarnation, _) = phone.shown.unwrap();
    for (buttons, x) in [(0, 38), (4, 40), (4, 41), (0, 41)] {
        let sample = PenSample {
            x,
            y: 9,
            pressure: 0,
            tilt_x: 0,
            tilt_y: 0,
            buttons,
            flags: 1,
        };
        assert!(send_pen(phone.handle, window, incarnation, sample).unwrap());
    }
    phone.types(A);
    phone.show();
    phone.until_got(&["L:40+", "L:40-", "L:a+", "L:a-"]);
    phone.done();
}

/// Nobody polls while Work is paused, and no note shows.
#[test]
fn a_note_goes_on_where_it_stopped_when_the_person_comes_back_to_work() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    phone.lose_input(&[(LETTER, 1280)]);
    phone.types(A);
    phone.release_input();
    let left = Instant::now();
    // The last poll can still be on its way.
    phone.tick();
    std::thread::sleep(Duration::from_secs(1));
    phone.show();
    let later = left + Duration::from_secs(6);
    let note = SESSIONS.with(phone.handle, |state| state.settle_typing(later).1);
    assert_eq!(note, Some(Some(TypingNote::Lost)));
    phone.done();
}

#[test]
fn letters_that_wait_are_gone_when_the_person_leaves() {
    let mut phone = Phone::new(&[(LETTER, 1280)]);
    phone.lose_input(&[(LETTER, 1280)]);
    phone.types(A);
    phone.release_input();
    phone.show();
    phone.types(B);
    phone.until_got(&["L:b+", "L:b-"]);
    assert_eq!(phone.note, Some(TypingNote::Lost));

    // The PC's answer to a question from before is no end of an input.
    phone.lose_input(&[(LETTER, 1280)]);
    phone.wait_for_answer();
    phone.release_input();
    let before = lock(&phone.desk).answers;
    phone.get_answer();
    assert!(!phone.has_input() && !phone.held_back);
    assert_eq!(lock(&phone.desk).answers, before + 1);
    let list = surface_snapshot(phone.handle).unwrap().surfaces;
    assert!(list.iter().any(|surface| surface.presented));
    phone.show();
    phone.types(C);
    phone.until_got(&["L:c+", "L:c-"]);
    phone.done();
}
