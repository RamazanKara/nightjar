//! Apple TV: the keyboard for a text field the player chose with the Siri Remote as the mouse, in a
//! stream that has the TV remote mode. A click chooses the field it reaches, and Done on the
//! keyboard the next one.
//!
//! One click or one Done opens one keyboard at most. Whatever takes the remote away from the PC
//! ends it ([`TextField::forget_chosen`]), so that no keyboard opens later by itself.
#![cfg_attr(target_os = "ios", allow(dead_code))]

use std::time::{Duration, Instant};

use rubylight_protocol::text_input::{FieldRect, NoticeKind, TextInputNotice};

use super::{Click, Props, TextField, line, props, typed_before};

/// How long after the click the field it chose may come. A page can bring up its next field only
/// once it has loaded.
const ANSWER: Duration = Duration::from_millis(3000);

/// A press this long is no click: it began a drag, or let go of it.
const HELD: Duration = Duration::from_millis(400);

/// How far the pointer goes with the button down before it drags, in pixels of a 1080p picture. The
/// press itself moves the finger a little.
const DRAG: f32 = 24.0;

/// The text field that has the focus on the PC. Never its text.
#[derive(Clone, Copy)]
pub(super) struct HostField {
    element: u32,
    props: Props,
    rect: Option<FieldRect>,
}

impl HostField {
    fn holds(&self, (x, y): (u16, u16)) -> bool {
        self.rect
            .filter(|rect| rect.is_valid())
            .is_some_and(|r| (r.left..=r.right).contains(&x) && (r.top..=r.bottom).contains(&y))
    }
}

#[derive(Clone, Copy)]
enum Step {
    /// The button is down: how far the pointer went, and whether the PC told of the field already.
    Down {
        moved: (f32, f32),
        answered: bool,
    },
    Clicked,
    Done,
}

/// A click or a Done that has opened no keyboard yet.
#[derive(Clone, Copy)]
pub(super) struct Chosen {
    step: Step,
    at: Instant,
    /// The field that had the focus before: its element id, 0 when unknown.
    before: Option<u32>,
}

impl Chosen {
    /// Whether the PC tells of the field that was chosen. An update of the one before says nothing,
    /// and Done never means the field it was pressed in, also where the page gives it the focus anew.
    fn means(&self, notice: &TextInputNotice) -> bool {
        let other = Some(notice.element) != self.before;
        match (self.step, notice.kind) {
            (_, NoticeKind::Lower) => false,
            (Step::Done, _) => other && notice.element != 0,
            (_, NoticeKind::Raise) => true,
            (_, NoticeKind::Update) => other,
        }
    }
}

impl TextField {
    /// The remote's button went down on the PC.
    pub fn remote_down(&mut self) {
        if self.focused.is_none() && self.started.is_none() {
            self.chosen = Some(Chosen {
                step: Step::Down {
                    moved: (0.0, 0.0),
                    answered: false,
                },
                at: Instant::now(),
                before: self.host.map(|host| host.element),
            });
        }
    }

    /// The remote moved the pointer: with the button down, that may be a drag.
    pub fn remote_moved(&mut self, dx: f32, dy: f32) {
        if let Some(Chosen {
            step: Step::Down { moved, .. },
            ..
        }) = &mut self.chosen
        {
            (moved.0, moved.1) = (moved.0 + dx, moved.1 + dy);
            if moved.0.hypot(moved.1) > DRAG {
                self.chosen = None;
            }
        }
    }

    /// The button went up `at`, normalized as a field's rectangle, where that is known. The PC says
    /// nothing new of a click on the field that has the focus already. `playing`: see
    /// [`Self::notice`].
    pub fn remote_up(&mut self, at: Option<(u16, u16)>, playing: bool) {
        let Some(mut chosen) = self.chosen else {
            return;
        };
        let Step::Down { answered, .. } = chosen.step else {
            return;
        };
        self.chosen = None;
        if chosen.at.elapsed() >= HELD {
            return;
        }
        let here = at.zip(self.host).is_some_and(|(at, host)| host.holds(at));
        match self.host.filter(|_| answered || here) {
            Some(host) if !playing => self.open_chosen(host),
            Some(_) => {}
            None => {
                (chosen.step, chosen.at) = (Step::Clicked, Instant::now());
                self.chosen = Some(chosen);
            }
        }
    }

    /// Done on the keyboard of a field: the next one may open its own. It opens anyway where the PC
    /// told of it before tvOS closed this keyboard.
    pub fn done(&mut self) {
        if self.focused.is_none() || self.element == self.opened_for {
            self.chosen = Some(Chosen {
                step: Step::Done,
                at: Instant::now(),
                before: Some(self.opened_for),
            });
        }
    }

    /// The last click or Done opens no keyboard any more.
    pub fn forget_chosen(&mut self) {
        self.chosen = None;
    }

    /// Whether the PC tells of the field the player chose, which uses the click up.
    #[cfg(any(not(target_os = "ios"), test))]
    pub(super) fn is_chosen(&mut self, notice: &TextInputNotice) -> bool {
        let prev = self.host.map(|host| host.element);
        self.host = (notice.kind != NoticeKind::Lower).then(|| HostField {
            element: notice.element,
            props: props(notice),
            rect: notice.rect,
        });
        let same = self.host.is_some() && prev == Some(notice.element);
        (self.line, self.before) = if cfg!(any(target_os = "tvos", test))
            && self.host.is_some()
            && notice.input_type != rubylight_protocol::text_input::InputType::Multiline
        {
            (line(notice), typed_before(notice))
        } else {
            Default::default()
        };
        if !same || (self.clicked.as_ref().is_some_and(|c| c.passed) && self.line.1 == 0) {
            self.drop_cursor();
        }
        let Some(chosen) = &mut self.chosen else {
            return false;
        };
        let means = chosen.means(notice);
        if let Step::Down { answered, .. } = &mut chosen.step {
            *answered = means || (*answered && notice.kind != NoticeKind::Lower);
            return false;
        }
        let late = chosen.at.elapsed() >= ANSWER;
        let clicked = matches!(chosen.step, Step::Clicked);
        if means || late {
            self.chosen = None;
        }
        if means && !late && clicked {
            self.clicked = Some(Click::now());
        }
        means && !late
    }

    /// With the text the PC told of last, until it tells where the click put the cursor.
    fn open_chosen(&mut self, host: HostField) {
        eprintln!("nightjar: text field: clicked");
        self.accept();
        self.element = host.element;
        self.text.clone_from(&self.before);
        self.clicked = Some(Click::now());
        self.lowered = None;
        self.focused = Some(host.props);
    }

    /// The field may open its keyboard, also the one it was put away for or never opened for.
    pub(super) fn accept(&mut self) {
        self.away = false;
        self.refused = None;
        // tvOS makes mouse events of its own from the finger on the clickpad.
        self.at_desk = false;
    }
}

#[cfg(test)]
mod tests;
