//! The magnifier over the stream (nightjar #309, `docs/designs/38-magnifier.md`): the mouse, touch
//! and pen on its lens, the frame and buttons around it, and where the player left it.
//! `nightjar_policy::magnifier` decides where it is and whose a pointer is, `stream::render::lens`
//! draws the enlarged picture in it.

use nightjar_policy::magnifier::{Lift, Magnifier, Placement, Rect, Saved, View};

use super::*;

/// The model's pointers: a finger by SDL's number for it, the mouse and each pen by one no finger has.
const MOUSE: i64 = i64::MIN;

fn finger_id(finger: SDL_FingerID) -> i64 {
    (finger.0 & i64::MAX as u64) as i64
}

fn pen_id(pen: SDL_PenID) -> i64 {
    MOUSE + 1 + i64::from(pen.0)
}

/// An input event as the lens sees it, its place in pixels of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Contact {
    /// The mouse moved; `held`: with a button down, whoever has it.
    Pointed {
        at: (f32, f32),
        held: bool,
    },
    Pressed {
        button: u8,
        at: (f32, f32),
    },
    Released {
        button: u8,
        at: (f32, f32),
    },
    Turned {
        at: (f32, f32),
        steps: f32,
    },
    /// The mouse SDL makes of a finger or a pen, beside their own events.
    EchoPressed {
        at: (f32, f32),
    },
    EchoMoved,
    EchoReleased,
    /// A finger or a pen's tip.
    Down {
        id: i64,
        at: (f32, f32),
    },
    Moved {
        id: i64,
        at: (f32, f32),
    },
    Up {
        id: i64,
        at: (f32, f32),
    },
    /// The system took it away.
    Cancelled {
        id: i64,
    },
    /// A pen above the screen.
    Hovered {
        at: (f32, f32),
    },
    PenPressed {
        button: (u32, u8),
        at: (f32, f32),
    },
    PenReleased {
        button: (u32, u8),
    },
}

impl Contact {
    /// Where it is, for one that asks whose it becomes; None for what an owner already has.
    fn begins_at(self) -> Option<(f32, f32)> {
        match self {
            Self::Pressed { at, .. }
            | Self::Turned { at, .. }
            | Self::EchoPressed { at }
            | Self::Down { at, .. }
            | Self::Hovered { at }
            | Self::PenPressed { at, .. }
            | Self::Pointed { at, held: false } => Some(at),
            _ => None,
        }
    }
}

/// Reads `event`, if the lens has to do with its kind.
fn contact(event: &SDL_Event, kind: SDL_EventType, scale: Scale) -> Option<Contact> {
    let px = |x: f32, y: f32| (x * scale.density, y * scale.density);
    let echo = |which: SDL_MouseID| matches!(which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID);
    // SAFETY: each arm reads the union member its event type has.
    unsafe {
        Some(match kind {
            SDL_EVENT_MOUSE_MOTION if echo(event.motion.which) => Contact::EchoMoved,
            SDL_EVENT_MOUSE_MOTION => Contact::Pointed {
                at: px(event.motion.x, event.motion.y),
                held: event.motion.state.0 != 0,
            },
            SDL_EVENT_MOUSE_BUTTON_DOWN if echo(event.button.which) => Contact::EchoPressed {
                at: px(event.button.x, event.button.y),
            },
            SDL_EVENT_MOUSE_BUTTON_DOWN => Contact::Pressed {
                button: event.button.button,
                at: px(event.button.x, event.button.y),
            },
            SDL_EVENT_MOUSE_BUTTON_UP if echo(event.button.which) => Contact::EchoReleased,
            SDL_EVENT_MOUSE_BUTTON_UP => Contact::Released {
                button: event.button.button,
                at: px(event.button.x, event.button.y),
            },
            SDL_EVENT_MOUSE_WHEEL => Contact::Turned {
                at: px(event.wheel.mouse_x, event.wheel.mouse_y),
                steps: sdl::wheel_turn(&event.wheel).1,
            },
            SDL_EVENT_FINGER_DOWN
            | SDL_EVENT_FINGER_MOTION
            | SDL_EVENT_FINGER_UP
            | SDL_EVENT_FINGER_CANCELED => {
                let f = event.tfinger;
                // A trackpad's fingers are not on the picture.
                if SDL_GetTouchDeviceType(f.touchID) != SDL_TOUCH_DEVICE_DIRECT {
                    return None;
                }
                let (id, at) = (
                    finger_id(f.fingerID),
                    px(f.x * scale.size.x, f.y * scale.size.y),
                );
                match kind {
                    SDL_EVENT_FINGER_DOWN => Contact::Down { id, at },
                    SDL_EVENT_FINGER_MOTION => Contact::Moved { id, at },
                    SDL_EVENT_FINGER_UP => Contact::Up { id, at },
                    _ => Contact::Cancelled { id },
                }
            }
            SDL_EVENT_PEN_DOWN => Contact::Down {
                id: pen_id(event.ptouch.which),
                at: px(event.ptouch.x, event.ptouch.y),
            },
            SDL_EVENT_PEN_UP => Contact::Up {
                id: pen_id(event.ptouch.which),
                at: px(event.ptouch.x, event.ptouch.y),
            },
            SDL_EVENT_PEN_MOTION | SDL_EVENT_PEN_AXIS => {
                let (which, state, x, y) = if kind == SDL_EVENT_PEN_MOTION {
                    let p = event.pmotion;
                    (p.which, p.pen_state, p.x, p.y)
                } else {
                    let p = event.paxis;
                    (p.which, p.pen_state, p.x, p.y)
                };
                let at = px(x, y);
                if state & SDL_PEN_INPUT_DOWN != SDL_PenInputFlags(0) {
                    Contact::Moved {
                        id: pen_id(which),
                        at,
                    }
                } else {
                    Contact::Hovered { at }
                }
            }
            SDL_EVENT_PEN_PROXIMITY_OUT => Contact::Cancelled {
                id: pen_id(event.pproximity.which),
            },
            SDL_EVENT_PEN_BUTTON_DOWN => Contact::PenPressed {
                button: (event.pbutton.which.0, event.pbutton.button),
                at: px(event.pbutton.x, event.pbutton.y),
            },
            SDL_EVENT_PEN_BUTTON_UP => Contact::PenReleased {
                button: (event.pbutton.which.0, event.pbutton.button),
            },
            _ => return None,
        })
    }
}

/// The magnifier of the running stream, and what it leaves for the next one.
pub(crate) struct StreamMagnifier {
    model: Magnifier,
    /// Where the lens stands in the picture on screen, in pixels; None while there is none.
    placed: Option<Placement>,
    /// The stream was told of a lens and not yet that it is gone.
    drawn: bool,
    /// Mouse and pen buttons that went down on the lens. Theirs is the release too.
    buttons: Vec<u8>,
    pen_buttons: Vec<(u32, u8)>,
    echo: bool,
    /// What the device has saved; None before the magnifier was ever open on it.
    stored: Option<Saved>,
    loaded: bool,
}

impl Default for StreamMagnifier {
    fn default() -> Self {
        Self {
            model: Magnifier::new(Saved::default()),
            placed: None,
            drawn: false,
            buttons: Vec::new(),
            pen_buttons: Vec::new(),
            echo: false,
            stored: None,
            loaded: false,
        }
    }
}

impl StreamMagnifier {
    /// Before a stream: what the device keeps, read once. The lens stays open over a reconnect of
    /// the same stream and starts closed in every other.
    pub(crate) fn begin(&mut self, reconnected: bool, read: impl FnOnce() -> Option<Saved>) {
        if !self.loaded {
            self.loaded = true;
            self.stored = read();
            if let Some(saved) = self.stored {
                self.model = Magnifier::new(saved);
            }
        }
        if !reconnected {
            self.model.set_open(false);
        }
        self.let_go();
        self.placed = None;
        self.drawn = false;
    }

    /// Where the player left it, if that is not saved yet.
    pub(crate) fn unsaved(&mut self) -> Option<Saved> {
        let now = self.model.saved();
        // Never open on this device: the default is not the player's.
        let changed = self.stored.is_some_and(|stored| stored != now);
        changed.then(|| {
            self.stored = Some(now);
            now
        })
    }

    pub(crate) fn is_open(&self) -> bool {
        self.model.is_open()
    }

    pub(crate) fn is_shown(&self) -> bool {
        self.placed.is_some()
    }

    /// What the overlay draws for it, as numbers that change when that does.
    pub(crate) fn drawn_at(&self) -> Option<[u32; 4]> {
        self.placed
            .map(|p| [p.lens.x, p.lens.y, p.lens.w, p.lens.h].map(f32::to_bits))
    }

    /// Lets go of every pointer: the window lost them.
    pub(crate) fn let_go(&mut self) {
        self.model.cancel();
        self.buttons.clear();
        self.pen_buttons.clear();
        self.echo = false;
    }

    fn holds(&self) -> bool {
        self.model.holds_pointers()
            || !self.buttons.is_empty()
            || !self.pen_buttons.is_empty()
            || self.echo
    }

    /// Opens or closes it from the Control Center or the quick wheel. True when it opened.
    pub(crate) fn toggle(&mut self, s: &mut Streaming, window: *mut SDL_Window) -> bool {
        if self.model.is_open() {
            self.model.set_open(false);
            self.follow(s, window);
            return false;
        }
        match s.lens_support() {
            stream::LensSupport::Available => {}
            stream::LensSupport::Starting => {
                s.show_toast(tr("The picture isn’t ready yet. Try again in a moment."));
                return false;
            }
            stream::LensSupport::Planes => {
                s.show_toast(tr(PLANES));
                return false;
            }
        }
        self.model.set_open(true);
        self.follow(s, window);
        if self.placed.is_none() {
            self.model.set_open(false);
            self.follow(s, window);
            s.show_toast(tr("The picture is too small here for the magnifier."));
            return false;
        }
        if self.stored.is_none() {
            // Unlike any place it can have, so it is saved with this stream.
            self.stored = Some(Saved {
                zoom: 0.0,
                ..Saved::default()
            });
            s.show_toast(tr(HELP));
            if !cfg!(target_os = "ios") {
                s.add_toast(tr(HELP_MOUSE));
            }
        }
        true
    }

    /// Before each frame: the picture, the window or the player moved the lens. Closed, one test.
    pub(crate) fn follow(&mut self, s: &mut Streaming, window: *mut SDL_Window) {
        if !self.model.is_open() {
            self.placed = None;
            if std::mem::take(&mut self.drawn) {
                s.set_lens(None);
            }
            return;
        }
        // Another renderer took over, or the same stream came back on one that cannot draw it.
        if s.lens_support() == stream::LensSupport::Planes {
            self.model.set_open(false);
            self.placed = None;
            self.drawn = false;
            s.set_lens(None);
            s.show_toast(tr(PLANES));
            return;
        }
        let scale = Scale::of(window);
        let (mut draw, mut placed) = (None, None);
        if !s.curtain_down()
            && !s.audio_only()
            && let Some((rect, area)) = s.mobile.last_video_rect
        {
            let surface = Rect::new(0.0, 0.0, area.0 as f32, area.1 as f32);
            // Clear of a notch and of the bar at the bottom of an iPhone.
            let safe = if cfg!(target_os = "ios") {
                s.mobile.cached_safe_insets
            } else {
                Default::default()
            };
            let inset = |points: f32| (points * scale.density).max(0.0);
            let screen = Rect::new(
                inset(safe.left),
                inset(safe.top),
                surface.w - inset(safe.left) - inset(safe.right),
                surface.h - inset(safe.top) - inset(safe.bottom),
            );
            self.model.set_view(View {
                picture: Rect::new(rect.x, rect.y, rect.w, rect.h),
                // Split screen: the other side draws its own half, so the lens stays in this one.
                screen: s.split_view().map_or(screen, |split| {
                    let half = split.area;
                    Rect::new(half.x, half.y, half.w, half.h)
                }),
                density: scale.pixels_per_point,
            });
            placed = self.model.placement();
            draw = placed.and_then(|p| p.draw(surface));
        }
        self.placed = placed;
        self.drawn = true;
        s.set_lens(draw);
    }

    /// Whether `event` is the lens's and nobody else's. `relative`: the game has the mouse, which
    /// then is nowhere on the picture.
    pub(crate) fn takes(
        &mut self,
        event: &SDL_Event,
        kind: SDL_EventType,
        scale: impl FnOnce() -> Scale,
        relative: bool,
    ) -> bool {
        if kind == SDL_EVENT_WINDOW_FOCUS_LOST {
            self.let_go();
            return false;
        }
        if self.placed.is_none() && !self.holds() {
            return false;
        }
        contact(event, kind, scale()).is_some_and(|contact| self.route(contact, relative))
    }

    /// `takes` while the Control Center is open: what is pressed where it is `covered` (pixels) is its own.
    pub(crate) fn takes_beside(
        &mut self,
        event: &SDL_Event,
        kind: SDL_EventType,
        scale: Scale,
        covered: impl Fn(f32, f32) -> bool,
    ) -> bool {
        contact(event, kind, scale).is_some_and(|contact| {
            let covered = contact.begins_at().is_some_and(|(x, y)| covered(x, y));
            !covered && self.route(contact, false)
        })
    }

    /// On the lens as it stands on the screen.
    fn over(&self, at: (f32, f32)) -> bool {
        self.placed.is_some()
            && self
                .model
                .placement()
                .is_some_and(|placement| placement.lens.contains(at))
    }

    fn route(&mut self, contact: Contact, relative: bool) -> bool {
        match contact {
            // What was pressed on the lens is let go there too, even if the game has the mouse by now.
            Contact::Released { button, at } => {
                let own = self.buttons.iter().position(|&b| b == button);
                if let Some(index) = own {
                    self.buttons.swap_remove(index);
                    if button == PRIMARY {
                        self.lift(MOUSE, at);
                    }
                }
                own.is_some()
            }
            Contact::Pointed { .. } | Contact::Pressed { .. } | Contact::Turned { .. }
                if relative =>
            {
                false
            }
            Contact::Pointed { at, held } => {
                // Dragging from the game over the lens is the game's all the way.
                self.model.moved(MOUSE, at) || !self.buttons.is_empty() || (!held && self.over(at))
            }
            Contact::Pressed { button, at } => {
                if !self.over(at) {
                    return false;
                }
                if !self.buttons.contains(&button) {
                    self.buttons.push(button);
                }
                if button == PRIMARY {
                    self.model.down(MOUSE, at);
                }
                true
            }
            Contact::Turned { at, steps } => self.over(at) && self.model.wheel(at, steps),
            Contact::EchoPressed { at } => {
                self.echo = self.over(at);
                self.echo
            }
            Contact::EchoMoved => self.echo,
            Contact::EchoReleased => std::mem::take(&mut self.echo),
            Contact::Down { id, at } => self.over(at) && self.model.down(id, at),
            Contact::Moved { id, at } => self.model.moved(id, at),
            Contact::Up { id, at } => self.lift(id, at),
            Contact::Cancelled { id } => self.lift(id, (f32::NAN, f32::NAN)),
            Contact::Hovered { at } => self.over(at),
            Contact::PenPressed { button, at } => {
                let own = self.over(at);
                if own {
                    self.pen_buttons.push(button);
                }
                own
            }
            Contact::PenReleased { button } => {
                let before = self.pen_buttons.len();
                self.pen_buttons.retain(|&held| held != button);
                self.pen_buttons.len() != before
            }
        }
    }

    fn lift(&mut self, id: i64, at: (f32, f32)) -> bool {
        self.model.up(id, at) != Lift::Elsewhere
    }

    /// The frame, the close button and the corner that changes the size, over the picture and under
    /// everything else.
    pub(crate) fn draw(&self, ctx: &egui::Context) {
        let Some(placed) = &self.placed else {
            return;
        };
        let points = ctx.pixels_per_point();
        let rect = |r: Rect| {
            egui::Rect::from_min_size(
                egui::pos2(r.x / points, r.y / points),
                egui::vec2(r.w / points, r.h / points),
            )
        };
        nightjar_desktop_ui::lens_frame::draw(
            &ctx.layer_painter(egui::LayerId::background()),
            rect(placed.lens),
            rect(placed.close),
        );
    }
}

const PRIMARY: u8 = SDL_BUTTON_LEFT as u8;

const HELP: &str = strings::en(
    "Drag the magnifier to move it and pinch it to zoom. Drag its lower corner to change its size.",
);
/// For those who have a mouse, after `HELP`.
const HELP_MOUSE: &str = strings::en(
    "The mouse wheel over it zooms too. While a game holds the mouse, open the Control Center to reach the magnifier.",
);
const PLANES: &str = strings::en("This device can’t magnify the picture of this stream.");

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (f32, f32) = (1920.0, 1080.0);

    /// Open and on the screen, as after `follow`.
    fn open() -> StreamMagnifier {
        let mut magnifier = StreamMagnifier::default();
        magnifier.model.set_view(View {
            picture: Rect::new(0.0, 0.0, WINDOW.0, WINDOW.1),
            screen: Rect::new(0.0, 0.0, WINDOW.0, WINDOW.1),
            density: 1.0,
        });
        magnifier.model.set_open(true);
        magnifier.placed = magnifier.model.placement();
        assert!(magnifier.is_shown());
        magnifier
    }

    fn middle(magnifier: &StreamMagnifier) -> (f32, f32) {
        let lens = magnifier.model.placement().unwrap().lens;
        (lens.x + lens.w / 2.0, lens.y + lens.h / 2.0)
    }

    const GAME: (f32, f32) = (100.0, 900.0);

    #[test]
    fn closed_lens_skips_window_scale_queries() {
        let event = SDL_Event { motion: SDL_MouseMotionEvent::default() };
        assert!(!StreamMagnifier::default().takes(
            &event,
            SDL_EVENT_MOUSE_MOTION,
            || panic!("idle pointer asked for the window scale"),
            false,
        ));
    }

    #[test]
    fn closed_nothing_is_the_lenss() {
        let mut magnifier = StreamMagnifier::default();
        for contact in [
            Contact::Pressed {
                button: PRIMARY,
                at: GAME,
            },
            Contact::Released {
                button: PRIMARY,
                at: GAME,
            },
            Contact::Turned {
                at: GAME,
                steps: 1.0,
            },
            Contact::Down { id: 1, at: GAME },
            Contact::EchoPressed { at: GAME },
            Contact::Hovered { at: GAME },
        ] {
            assert!(!magnifier.route(contact, false), "{contact:?}");
        }
        assert!(!magnifier.holds());
    }

    /// A press on the lens moves the lens, and its release never reaches the game, wherever it is.
    #[test]
    fn a_drag_from_the_lens_stays_the_lenss() {
        let mut magnifier = open();
        let start = middle(&magnifier);
        let before = magnifier.model.saved().spot;
        assert!(magnifier.route(
            Contact::Pressed {
                button: PRIMARY,
                at: start
            },
            false
        ));
        assert!(magnifier.route(
            Contact::Pointed {
                at: GAME,
                held: true
            },
            false
        ));
        assert_ne!(magnifier.model.saved().spot, before);
        assert!(magnifier.route(
            Contact::Released {
                button: PRIMARY,
                at: (5.0, 5.0)
            },
            false
        ));
        assert!(!magnifier.holds());
        assert!(
            !magnifier.route(
                Contact::Released {
                    button: PRIMARY,
                    at: (5.0, 5.0)
                },
                false
            ),
            "a release of the game's own"
        );
    }

    /// The other way round: a drag that began in the game is the game's over the lens as well.
    #[test]
    fn a_drag_from_the_game_crosses_the_lens() {
        let mut magnifier = open();
        let over = middle(&magnifier);
        assert!(!magnifier.route(
            Contact::Pressed {
                button: PRIMARY,
                at: GAME
            },
            false
        ));
        assert!(!magnifier.route(
            Contact::Pointed {
                at: over,
                held: true
            },
            false
        ));
        assert!(!magnifier.route(
            Contact::Released {
                button: PRIMARY,
                at: over
            },
            false
        ));
        // Without a button the mouse over the lens is not over the game.
        assert!(magnifier.route(
            Contact::Pointed {
                at: over,
                held: false
            },
            false
        ));
        assert!(!magnifier.route(
            Contact::Pointed {
                at: GAME,
                held: false
            },
            false
        ));
    }

    /// Another button on the lens does nothing there, and nothing in the game either.
    #[test]
    fn a_right_click_on_the_lens_reaches_nobody() {
        let mut magnifier = open();
        let (over, spot) = (middle(&magnifier), magnifier.model.saved());
        let button = SDL_BUTTON_RIGHT as u8;
        assert!(magnifier.route(Contact::Pressed { button, at: over }, false));
        assert!(magnifier.route(
            Contact::Pointed {
                at: GAME,
                held: true
            },
            false
        ));
        assert!(magnifier.route(Contact::Released { button, at: GAME }, false));
        assert_eq!(magnifier.model.saved(), spot);
    }

    #[test]
    fn a_mouse_the_game_holds_is_never_over_the_lens() {
        let mut magnifier = open();
        let over = middle(&magnifier);
        let zoom = magnifier.model.saved().zoom;
        for contact in [
            Contact::Pointed {
                at: over,
                held: false,
            },
            Contact::Pressed {
                button: PRIMARY,
                at: over,
            },
            Contact::Turned {
                at: over,
                steps: 1.0,
            },
        ] {
            assert!(!magnifier.route(contact, true), "{contact:?}");
        }
        assert_eq!(magnifier.model.saved().zoom, zoom);
        assert!(magnifier.route(
            Contact::Turned {
                at: over,
                steps: 1.0
            },
            false
        ));
        assert!(magnifier.model.saved().zoom > zoom);
        // A finger has a place whatever the mouse does.
        assert!(magnifier.route(Contact::Down { id: 7, at: over }, true));
        assert!(magnifier.route(Contact::Up { id: 7, at: over }, true));
    }

    /// The close button closes it, and the mouse SDL makes of the same finger stays out of the game.
    #[test]
    fn closing_by_finger_leaves_nothing_for_the_game() {
        let mut magnifier = open();
        let close = magnifier.model.placement().unwrap().close;
        let at = (close.x + close.w / 2.0, close.y + close.h / 2.0);
        assert!(magnifier.route(Contact::EchoPressed { at }, false));
        assert!(magnifier.route(Contact::Down { id: 1, at }, false));
        assert!(magnifier.route(Contact::Up { id: 1, at }, false));
        assert!(!magnifier.is_open());
        assert!(magnifier.route(Contact::EchoMoved, false));
        assert!(magnifier.route(Contact::EchoReleased, false));
        assert!(!magnifier.route(Contact::EchoMoved, false));
        assert!(!magnifier.holds());
    }

    #[test]
    fn a_pens_button_pressed_on_the_lens_is_let_go_there() {
        let mut magnifier = open();
        let over = middle(&magnifier);
        let (one, other) = ((3, 1), (3, 2));
        assert!(!magnifier.route(
            Contact::PenPressed {
                button: other,
                at: GAME
            },
            false
        ));
        assert!(magnifier.route(
            Contact::PenPressed {
                button: one,
                at: over
            },
            false
        ));
        assert!(!magnifier.route(Contact::PenReleased { button: other }, false));
        assert!(magnifier.route(Contact::PenReleased { button: one }, false));
    }

    #[test]
    fn no_pointer_shares_a_number() {
        let all = [
            MOUSE,
            pen_id(SDL_PenID(0)),
            pen_id(SDL_PenID(u32::MAX)),
            finger_id(SDL_FingerID(0)),
            finger_id(SDL_FingerID(u64::MAX)),
        ];
        for (i, a) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(a));
        }
    }

    /// It never opens by itself: only a reconnect of the stream it is open in keeps it.
    #[test]
    fn only_a_reconnect_keeps_it_open() {
        let kept = Saved {
            spot: (0.1, 0.9),
            zoom: 3.0,
            ..Saved::default()
        };
        let mut magnifier = StreamMagnifier::default();
        magnifier.begin(false, || Some(kept));
        assert_eq!(magnifier.model.saved(), kept);
        assert!(!magnifier.is_open());
        assert_eq!(magnifier.unsaved(), None);
        magnifier.model.set_open(true);
        magnifier.begin(true, || unreachable!("read once"));
        assert!(magnifier.is_open());
        assert!(!magnifier.is_shown(), "not before the new stream's picture");
        magnifier.begin(false, || unreachable!("read once"));
        assert!(!magnifier.is_open());
        magnifier.model.wheel((0.0, 0.0), 1.0);
        assert_eq!(magnifier.unsaved(), None, "not over the lens");
    }

    #[test]
    fn a_device_that_never_opened_it_saves_nothing() {
        let mut magnifier = StreamMagnifier::default();
        magnifier.begin(false, || None);
        assert_eq!(magnifier.unsaved(), None);
    }
}
