//! The host's text field notices (0x553B) and the keyboard layout report (0x553E).
//!
//! A field reached with a mouse or a real keyboard opens no keyboard by itself.
//!
//! A raise starts SDL text input with the field's type where SDL can show an on-screen
//! keyboard (a Steam Deck, a tablet), so it opens over the stream; a lower, or opening the
//! menu, stops it. A physical keyboard is untouched: without on-screen keyboard support no text
//! input starts, and with it keys still go as keys, so only text that came without a key (a
//! touch keyboard's characters) goes as UTF-8. On iOS, the field rectangle lets a tap
//! confirm focus and keeps the field visible above the keyboard.

mod chosen;
mod clearing;
#[cfg(any(target_os = "ios", test))]
mod ios;
#[cfg(any(target_os = "ios", test))]
pub(crate) use ios::KeyboardPan;

pub(super) use clearing::Out;

use std::ffi::CStr;
use std::time::{Duration, Instant};

use nightjar_policy::http::HostCapabilities;
use rubylight_protocol::keyboard_layout::{KeyboardLayout, LayoutSource, MAX_TAG_BYTES};
use rubylight_protocol::text_input::{InputType, NoticeKind, TextInputNotice, TextInputRequest};
use sdl3_sys::everything::*;

/// How SDL is asked to set up the on-screen keyboard for a field.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Props {
    pub kind: SDL_TextInputType,
    pub capitalization: SDL_Capitalization,
    pub autocorrect: bool,
    pub multiline: bool,
}

/// By value: sdl3-sys's enums have no `Debug`.
impl std::fmt::Debug for Props {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Props")
            .field("kind", &self.kind.0)
            .field("capitalization", &self.capitalization.0)
            .field("autocorrect", &self.autocorrect)
            .field("multiline", &self.multiline)
            .finish()
    }
}

pub fn props(notice: &TextInputNotice) -> Props {
    let kind = match notice.input_type {
        InputType::Number | InputType::Decimal | InputType::Phone => SDL_TEXTINPUT_TYPE_NUMBER,
        InputType::Email => SDL_TEXTINPUT_TYPE_TEXT_EMAIL,
        InputType::Password => SDL_TEXTINPUT_TYPE_TEXT_PASSWORD_HIDDEN,
        InputType::Text | InputType::Url | InputType::Search | InputType::Multiline => {
            SDL_TEXTINPUT_TYPE_TEXT
        }
    };
    let text = kind == SDL_TEXTINPUT_TYPE_TEXT;
    Props {
        kind,
        capitalization: if text && !notice.no_autocapitalize && !notice.sensitive {
            SDL_CAPITALIZE_SENTENCES
        } else {
            SDL_CAPITALIZE_NONE
        },
        autocorrect: text && !notice.no_autocorrect && !notice.sensitive,
        multiline: notice.input_type == InputType::Multiline,
    }
}

/// What a field is for, over Apple TV's keyboard, which covers the page. The host tells the kind
/// of a field only: one for a name is plain text.
fn title(props: Props) -> Option<&'static str> {
    match props.kind {
        SDL_TEXTINPUT_TYPE_TEXT_PASSWORD_HIDDEN => Some(crate::strings::tr("Password")),
        SDL_TEXTINPUT_TYPE_TEXT_EMAIL => Some(crate::strings::tr("Email")),
        _ => None,
    }
}

/// What `tvos-remote-keys.patch` puts in the raw code of the Siri Remote's buttons. What tvOS's
/// keyboard types comes from the same keyboard, with none.
pub(super) const REMOTE_BUTTON: u16 = 2;

/// Whether a key of SDL's global keyboard is for tvOS's keyboard: all of them while it is up, and
/// what it typed itself also after. Done closes it before its Return arrives.
pub fn is_tv_typing(raw: u16, active: bool) -> bool {
    active || raw == 0
}

/// What a key does while tvOS's keyboard is up.
#[derive(Debug, PartialEq)]
pub enum Typed {
    /// This Windows key goes to the PC, down and up.
    Key(u16),
    /// Delete in a password field that shows nothing: all of the password on the PC goes.
    Clear,
    /// The keyboard closes.
    Close,
    Nothing,
}

/// tvOS's keyboard sends its characters as text; only Delete and Done are keys. The remote's own
/// buttons are the keyboard's then. Once it is no longer `active`, only Done still counts: another
/// field may have the focus.
pub fn typed(key: SDL_Scancode, down: bool, raw: u16, active: bool) -> Typed {
    const BACKSPACE: u16 = 0x08;
    const ENTER: u16 = 0x0D;
    match key {
        _ if !down => Typed::Nothing,
        SDL_SCANCODE_ESCAPE => Typed::Close,
        SDL_SCANCODE_BACKSPACE if active && raw != REMOTE_BUTTON => Typed::Key(BACKSPACE),
        // `tvos-keyboard-text.patch` sends it for an empty password field only.
        SDL_SCANCODE_DELETE if active && raw != REMOTE_BUTTON => Typed::Clear,
        SDL_SCANCODE_RETURN if raw != REMOTE_BUTTON => Typed::Key(ENTER),
        _ => Typed::Nothing,
    }
}

/// The most text an Apple TV's keyboard asks to show, in bytes.
const TV_TEXT: u16 = 512;

/// What tvOS's keyboard shows as already typed: the text before the PC's cursor, as Delete takes
/// from there. Nothing for selected text, which the first letter replaces, and never a password,
/// whatever the host sends.
fn typed_before(notice: &TextInputNotice) -> String {
    use rubylight_protocol::text_input::SELECTION_UNKNOWN;
    if notice.sensitive || notice.input_type == InputType::Password {
        return String::new();
    }
    let (start, end) = (notice.selection_start, notice.selection_end);
    if start == SELECTION_UNKNOWN || end == SELECTION_UNKNOWN {
        return notice.text.clone();
    }
    if start != end {
        return String::new();
    }
    let mut units = usize::from(start);
    notice
        .text
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= units;
            units = units.saturating_sub(c.len_utf16());
            fits
        })
        .collect()
}

/// How much text a field of one line holds, in characters, and how much of it follows the cursor.
/// The TV's keyboard types at the end only, and shows no more than what is before the cursor. So the
/// cursor goes there after a click with the remote, which may put it anywhere, on a Mac to the very
/// front when it is a little too high. 0 where it stays: in other fields, for selected text, which
/// the first letter replaces, when selection is unknown, for long text, and where Right goes
/// towards the front.
fn line(notice: &TextInputNotice) -> (usize, usize) {
    use rubylight_protocol::text_input::SELECTION_UNKNOWN;
    const MAX_RIGHT: usize = 128;
    let right_to_left = |c| matches!(c, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FEFC}');
    let other = matches!(
        notice.input_type,
        InputType::Password | InputType::Multiline
    );
    if other
        || notice.sensitive
        || notice.selection_start == SELECTION_UNKNOWN
        || notice.selection_end == SELECTION_UNKNOWN
        || notice.selection_start != notice.selection_end
        || notice.text.len() + 4 > usize::from(TV_TEXT)
        || notice.text.contains(right_to_left)
    {
        return (0, 0);
    }
    let all = notice.text.chars().count();
    if all > MAX_RIGHT {
        return (0, 0);
    }
    (all, all - typed_before(notice).chars().count())
}

/// What a stream asks of a host that offers notices: raises and lowers. `place`: also where the
/// field is. A PC asks a browser about the text fields of its pages only for a device that wants
/// this, so an Apple TV asks too, though its keyboard is full screen. `tv`: also the text in the
/// field, which that keyboard covers; the PC sends it only where its own setting allows that. And
/// which field it is, as the player leaves that keyboard to reach the next one.
pub fn request(place: bool, tv: bool, capabilities: &HostCapabilities) -> TextInputRequest {
    TextInputRequest {
        notices: true,
        surrounding_text: tv,
        element_ids: tv,
        field_rect: place
            && capabilities
                .evidence()
                .is_some_and(|e| e.text_input_version >= 3),
        max_text: if tv { TV_TEXT } else { 0 },
    }
}

#[derive(Default)]
pub struct TextField {
    /// The field the host last raised, until it lowers it.
    focused: Option<Props>,
    /// The text before the cursor in that field, where the PC tells it.
    text: String,
    /// Apple TV: what opens the keyboard, until it does.
    clicked: Option<Click>,
    /// What SDL text input was started with, if this started it.
    started: Option<Props>,
    /// A key that types went to the host since the last text event, so that text is its echo.
    key_typed: bool,
    /// [`Self::put_away`] closed the keyboard: the field the host still has does not bring it back.
    away: bool,
    /// The field the host last named, 0 where it names none.
    element: u32,
    /// A mouse or a real keyboard was used last, not a finger, a pen, a controller or a remote.
    at_desk: bool,
    /// The field no keyboard opened for by itself: its element id, 0 when unknown.
    refused: Option<u32>,
    /// Apple TV: what the player chose with the remote as the mouse, until its keyboard opens.
    chosen: Option<chosen::Chosen>,
    /// The field that has the focus on the PC, also where no keyboard opened.
    host: Option<chosen::HostField>,
    /// The length of its text, and of what follows the cursor: [`line`].
    line: (usize, usize),
    /// [`typed_before`] of that field.
    before: String,
    /// Apple TV: the keyboard was seen up since it was started.
    seen: bool,
    /// Apple TV: the field the keyboard was started for, as [`Self::element`].
    opened_for: u32,
    /// Apple TV: when the last keyboard began to leave the screen.
    leaving: Option<Instant>,
    /// Apple TV: the player left the keyboard with the focus in another field already.
    next: bool,
    /// Apple TV: a password is being cleared on the PC.
    clearing: Option<clearing::Clearing>,
    /// Apple TV: what goes to the PC in portions because of that, in order.
    out: std::collections::VecDeque<Out>,
    /// Apple TV: when the keyboard closed in the field it was for. Its Done may still arrive.
    closed: Option<Instant>,
    /// When the system's keyboard last typed or deleted something, until its Done.
    typed: Option<Instant>,
    /// iPhone Duo: when the host lowered the field the keyboard is still up for.
    lowered: Option<(Props, Instant)>,
    #[cfg(any(target_os = "ios", test))]
    ios: ios::IosFocus,
    /// iPhone Duo: the keyboard is closing to open again for a password, or after one.
    closing: Option<Closing>,
    /// iPhone Duo, Apple TV: when the keyboard was asked to open, until [`Self::look`] has seen it,
    /// and how often it was asked again.
    opened: Option<(Instant, u8)>,
}

/// iPhone Duo's keyboard on its way out. iOS shows its own keyboard for a password in place of one
/// the player installed (WeChat's, for one), and asked to close and open at once it can stay closed.
#[derive(Clone, Copy)]
struct Closing {
    since: Instant,
    /// When iOS last said it covers a part of the window.
    covered: Instant,
}

impl Closing {
    /// How long after iOS says the keyboard goes it has slid out.
    const SLIDES: Duration = Duration::from_millis(350);
    /// Opens the next one at the latest then, whatever iOS says.
    const LATEST: Duration = Duration::from_millis(1500);

    fn new(now: Instant) -> Self {
        Self {
            since: now,
            covered: now,
        }
    }

    /// Whether the keyboard is gone, with the height iOS gives it `now`.
    fn over(&mut self, height: f32, now: Instant) -> bool {
        if height > 0.0 {
            self.covered = now;
        }
        now.duration_since(self.covered) >= Self::SLIDES
            || now.duration_since(self.since) >= Self::LATEST
    }
}

/// How long tvOS's keyboard takes to leave the screen. Asked for another one before that, tvOS gives
/// the field the focus and shows nothing, and the remote types on a keyboard that is not there.
const TV_LEAVES: Duration = Duration::from_millis(1000);

/// How long a keyboard waits after a click, as its text can't be changed later: the PC first tells of
/// the field, and then where the click put the cursor or that it selected the text.
const SETTLES: Duration = Duration::from_millis(200);

/// How long the cursor may take to the end after that.
const ARRIVES: Duration = Duration::from_millis(300);

/// A click with the remote that opens the keyboard.
struct Click {
    at: Instant,
    /// The cursor was sent to the end.
    passed: bool,
}

impl Click {
    fn now() -> Self {
        Self {
            at: Instant::now(),
            passed: false,
        }
    }
}

/// How long after the keyboard closed its Done may still arrive. Back sends none.
const DONE_ARRIVES: Duration = Duration::from_millis(500);

/// How long after something was typed the PC's focus moves because of it.
const MOVES_ON: Duration = Duration::from_millis(1000);

/// How long after it was asked to open iPhone Duo's keyboard should be up, and how often to ask again.
const UP: (Duration, u8) = (Duration::from_millis(900), 2);

/// tvOS can leave its keyboard closed, mostly when asked just after the last one went. Once it opens,
/// its field is being edited at once.
const TV_UP: Duration = Duration::from_millis(400);

/// Whether the keyboard for `props` is the one iOS keeps for passwords.
fn secure(props: Props) -> bool {
    props.kind == SDL_TEXTINPUT_TYPE_TEXT_PASSWORD_HIDDEN
}

/// How long iPhone Duo's keyboard outlives its field. Windows takes the focus from Start's search
/// at each touch and gives it back 0.5 to 0.8 s later, and the keyboard dropped and rose with it.
const REFOCUS: Duration = Duration::from_millis(1200);

impl TextField {
    /// The Siri Remote is a mouse for the whole enabled session, including while
    /// an overlay pauses capture. A manual keyboard can still follow field changes, and one opens
    /// for a field the remote just clicked ([`chosen`]).
    #[cfg(any(not(target_os = "ios"), test))]
    pub fn notice_from_host(
        &mut self,
        notice: &TextInputNotice,
        playing: bool,
        remote_pointer: bool,
    ) {
        self.clearing_follows(notice);
        let chosen = self.is_chosen(notice);
        if remote_pointer && self.focused.is_none() && notice.kind != NoticeKind::Lower {
            if !chosen {
                self.refused = Some(notice.element);
                // A keyboard opened by hand later is for this field.
                self.element = notice.element;
                return;
            }
            self.accept();
        }
        self.notice(notice, playing);
    }

    /// `playing`: a controller is in use for the game, see [`Self::keeps_closed`].
    #[cfg(any(not(target_os = "ios"), test))]
    pub fn notice(&mut self, notice: &TextInputNotice, playing: bool) {
        self.clearing_follows(notice);
        let other = notice.element != 0 && notice.element != self.element;
        if self.away && notice.kind == NoticeKind::Update && !other {
            return;
        }
        self.away = false;
        self.element = notice.element;
        // The boxes of a code: typing in one moves on to the next, which the keyboard is for then.
        if other && self.started.is_some() && self.typed.is_some_and(|at| at.elapsed() < MOVES_ON) {
            self.opened_for = self.element;
        }
        if self.keeps_closed(notice, playing) {
            return;
        }
        match notice.kind {
            NoticeKind::Lower => {
                eprintln!("nightjar: text field: lower");
                self.focused = None;
                self.text.clear();
            }
            NoticeKind::Raise | NoticeKind::Update => {
                eprintln!(
                    "nightjar: text field: {:?} {:?}{}",
                    notice.kind,
                    notice.input_type,
                    if notice.sensitive { " (sensitive)" } else { "" }
                );
                self.focused = Some(props(notice));
                self.text = typed_before(notice);
                self.lowered = None;
            }
        }
    }

    /// What the player used last: `by_hand` for a finger, a pen, a controller or a remote, not for a
    /// mouse or a real keyboard. A key while the system's keyboard is up may be that keyboard's own,
    /// so it says nothing.
    pub fn used(&mut self, by_hand: bool, key: bool) {
        if !(key && self.started.is_some()) {
            self.at_desk = !by_hand;
            if key && !by_hand {
                self.forget_chosen();
                // Apple TV: the next field's keyboard would cover what is typed.
                if self.next_waits() {
                    self.focused = None;
                    self.refused = Some(self.element);
                }
            }
        }
    }

    /// Whether `notice` may open no keyboard: the field was reached with a mouse or a keyboard, or
    /// it would take the controller from somebody `playing`. None opens for it later either, however
    /// that field changes; another field may open it then. A keyboard already up stays.
    fn keeps_closed(&mut self, notice: &TextInputNotice, playing: bool) -> bool {
        let same = notice.kind == NoticeKind::Update
            && self
                .refused
                .is_some_and(|element| element == 0 || element == notice.element);
        let new = playing || self.at_desk || same;
        if notice.kind == NoticeKind::Lower || self.focused.is_some() || !new {
            self.refused = None;
            return false;
        }
        if !same {
            eprintln!(
                "nightjar: text field: no keyboard by itself{}",
                if playing {
                    " over a game played with a controller"
                } else {
                    " at a mouse and keyboard"
                }
            );
            self.refused = Some(notice.element);
        }
        true
    }

    /// What SDL text input should be: the focused field's, unless the menu (egui owns text
    /// input then) is open or SDL has no on-screen keyboard here.
    fn wanted(&self, menu_visible: bool, screen_keyboard: bool) -> Option<Props> {
        self.focused.filter(|_| !menu_visible && screen_keyboard)
    }

    /// The keyboard that is up for a field the host only just lowered, while [`REFOCUS`] lasts.
    fn held(&self, menu_visible: bool) -> Option<Props> {
        let (props, at) = self.lowered.filter(|_| !menu_visible)?;
        (at.elapsed() < REFOCUS && self.started == Some(props)).then_some(props)
    }

    /// iPhone Duo, Apple TV: once the keyboard should be up, closes it to open again when the system
    /// left it closed. SDL counts a keyboard as shown from the moment it was asked for.
    fn look(&mut self, window: *mut SDL_Window) {
        let tv = cfg!(target_os = "tvos");
        let after = if tv { TV_UP } else { UP.0 };
        let Some((_, tries)) = self.opened.take_if(|opened| opened.0.elapsed() >= after) else {
            return;
        };
        if self.started.is_none() {
            return;
        }
        let up = if tv {
            self.seen
        } else {
            crate::ios_bridge::keyboard_height() > 0.0
        };
        eprintln!(
            "nightjar: text field: the keyboard is {}",
            if up { "up" } else { "not up" }
        );
        if up {
            return;
        }
        if tries < UP.1 {
            self.started = None;
            // SAFETY: an SDL keyboard call on the main thread with a live window.
            unsafe { SDL_StopTextInput(window) };
            self.closing = (!tv).then(|| Closing::new(Instant::now()));
            self.opened = Some((Instant::now(), tries + 1));
        } else if tv {
            // The next click tries again.
            self.put_away();
        }
    }

    /// Starts, restarts or stops SDL text input to match; on the main thread.
    pub fn apply(&mut self, window: *mut SDL_Window, menu_visible: bool) {
        #[cfg(target_os = "ios")]
        {
            // SAFETY: the live stream window belongs to the calling thread.
            unsafe {
                let shown = SDL_ScreenKeyboardShown(window);
                let editing = !shown
                    && self.active()
                    && crate::ios_bridge::text_field_editing(crate::ios_bridge::uikit_window(
                        window,
                    ));
                self.sync_ios(
                    SDL_TextInputActive(window),
                    shown,
                    editing,
                    SDL_HasKeyboard(),
                )
            };
        }
        self.look(window);
        if self.focused.is_none() {
            self.clicked = None;
        }
        if self.focused.is_none() && self.started.is_none() {
            return;
        }
        // SAFETY: SDL keyboard calls on the main thread with a live window.
        unsafe {
            let wanted = self
                .wanted(menu_visible, SDL_HasScreenKeyboardSupport())
                .or_else(|| self.held(menu_visible));
            if wanted == self.started && !self.next {
                return;
            }
            if cfg!(target_os = "tvos") && self.leaves_first(Instant::now()) {
                if !SDL_StopTextInput(window) {
                    eprintln!(
                        "nightjar: text field: could not stop text input: {}",
                        sdl_error()
                    );
                }
                return;
            }
            if cfg!(target_os = "tvos") && self.leaving.is_some_and(|at| at.elapsed() < TV_LEAVES) {
                return;
            }
            if self.closing.as_mut().is_some_and(|closing| {
                !closing.over(crate::ios_bridge::keyboard_height(), Instant::now())
            }) {
                return;
            }
            if cfg!(target_os = "tvos") && wanted.is_some() && !self.settled(Instant::now()) {
                return;
            }
            self.closing = None;
            if crate::ios_bridge::known_foldable()
                && let (Some(before), Some(after)) = (self.started, wanted)
                && secure(before) != secure(after)
            {
                self.started = None;
                SDL_StopTextInput(window);
                self.closing = Some(Closing::new(Instant::now()));
                return;
            }
            if self.started.take().is_some() && !SDL_StopTextInput(window) {
                eprintln!(
                    "nightjar: text field: could not stop text input: {}",
                    sdl_error()
                );
            }
            let Some(props) = wanted else {
                return;
            };
            let id = SDL_CreateProperties();
            if id == 0 {
                eprintln!(
                    "nightjar: text field: could not start text input: {}",
                    sdl_error()
                );
                return;
            }
            SDL_SetNumberProperty(id, SDL_PROP_TEXTINPUT_TYPE_NUMBER, i64::from(props.kind.0));
            SDL_SetNumberProperty(
                id,
                SDL_PROP_TEXTINPUT_CAPITALIZATION_NUMBER,
                i64::from(props.capitalization.0),
            );
            SDL_SetBooleanProperty(
                id,
                SDL_PROP_TEXTINPUT_AUTOCORRECT_BOOLEAN,
                props.autocorrect,
            );
            SDL_SetBooleanProperty(id, SDL_PROP_TEXTINPUT_MULTILINE_BOOLEAN, props.multiline);
            if cfg!(target_os = "ios") {
                // A stale egui caret would make UIKit shift the entire view a second time.
                SDL_SetTextInputArea(window, std::ptr::null(), 0);
            }
            if cfg!(target_os = "tvos") {
                // `tvos-keyboard-text.patch` reads them all.
                if let Ok(text) = std::ffi::CString::new(self.text.as_str()) {
                    SDL_SetStringProperty(id, c"nightjar.textinput.text".as_ptr(), text.as_ptr());
                }
                let set = |name: &std::ffi::CStr, value: &str| {
                    if let Ok(value) = std::ffi::CString::new(value) {
                        SDL_SetStringProperty(id, name.as_ptr(), value.as_ptr());
                    }
                };
                if let Some(title) = title(props) {
                    set(c"nightjar.textinput.title", title);
                }
                if secure(props) {
                    // Nobody can see here that the PC's field has a password, nor that it is gone.
                    use crate::strings::tr;
                    set(
                        c"nightjar.textinput.note",
                        tr("If the PC already has a password here, Delete clears it"),
                    );
                    set(
                        c"nightjar.textinput.cleared",
                        tr("The password on the PC is empty now"),
                    );
                }
            }
            let started = SDL_StartTextInputWithProperties(window, id);
            SDL_DestroyProperties(id);
            if started {
                self.started = Some(props);
                self.key_typed = false;
                self.seen = false;
                self.closed = None;
                self.typed = None;
                self.opened_for = self.element;
                if cfg!(target_os = "tvos") || crate::ios_bridge::known_foldable() {
                    let tries = self.opened.map_or(0, |(_, tries)| tries);
                    self.opened = Some((Instant::now(), tries));
                }
            } else {
                eprintln!(
                    "nightjar: text field: could not start text input: {}",
                    sdl_error()
                );
            }
        }
    }

    /// Apple TV: whether the keyboard may open now. After a click the cursor first goes to the end,
    /// and the PC tells of it. A PC may take the words in an empty field for its text: no cursor
    /// passes those, so they never show.
    fn settled(&mut self, now: Instant) -> bool {
        const RIGHT: u16 = 0x27;
        let Some(click) = &mut self.clicked else {
            return true;
        };
        let (all, after) = self.line;
        let age = now.duration_since(click.at);
        // With no text there is nothing to see, nor to pass.
        if all > 0 && age < SETTLES {
            return false;
        }
        if !std::mem::replace(&mut click.passed, true) {
            self.out
                .extend(std::iter::repeat_n(clearing::Out::Cursor(RIGHT), all));
        }
        if after > 0 && age < SETTLES + ARRIVES {
            return false;
        }
        self.clicked = None;
        true
    }

    /// Whether SDL text input is actively running for a host text field (OSK).
    pub fn active(&self) -> bool {
        self.started.is_some()
    }

    /// Apple TV: whether a field has the focus and its keyboard opens as soon as the last is gone.
    pub(super) fn next_waits(&self) -> bool {
        self.focused.is_some()
            && self.started.is_none()
            && self.leaving.is_some_and(|at| at.elapsed() < TV_LEAVES)
    }

    /// Apple TV: whether a keyboard has to close now, before anything else. The next one waits
    /// [`TV_LEAVES`] from here.
    fn leaves_first(&mut self, now: Instant) -> bool {
        self.next = false;
        let up = self.started.take().is_some();
        if up {
            self.leaving = Some(now);
        }
        up
    }

    /// tvOS closes its keyboard at Back and Done without a word to SDL: once it was up and SDL's
    /// field is no longer `editing`, the player is done with it. Not with the next field, where the
    /// PC told of that one first.
    #[cfg_attr(not(target_os = "tvos"), allow(dead_code))]
    pub fn left(&mut self, editing: bool) {
        if editing {
            self.seen = true;
        } else if std::mem::take(&mut self.seen) {
            if self.focused.is_some() && self.element != self.opened_for {
                self.next = true;
            } else {
                // Its Done may have arrived already.
                let (clearing, chosen) = (self.clearing.take(), self.chosen.take());
                let out = std::mem::take(&mut self.out);
                self.put_away();
                self.chosen = chosen;
                self.closed = Some(Instant::now());
                (self.clearing, self.out) = (clearing, out);
            }
        }
    }

    /// Whether the host currently reports a focused text field that has not been put away.
    pub fn is_focused(&self) -> bool {
        self.focused.is_some()
    }

    /// Manually opens the system on-screen keyboard (e.g. from mobile Control Center or gesture).
    pub fn open_manual(&mut self, window: *mut SDL_Window) {
        self.focus_manual();
        self.apply(window, false);
    }

    fn focus_manual(&mut self) {
        self.text.clear();
        #[cfg(any(target_os = "ios", test))]
        {
            self.dismiss_ios();
            if let Some(password) = self.ios.host.filter(|p| secure(*p)) {
                self.focused = Some(password);
                return;
            }
        }
        self.focused = Some(Props {
            kind: SDL_TEXTINPUT_TYPE_TEXT,
            capitalization: SDL_CAPITALIZE_NONE,
            autocorrect: false,
            multiline: false,
        });
    }

    /// Toggles the manual system on-screen keyboard open or closed.
    pub fn toggle_manual(&mut self, window: *mut SDL_Window) {
        if self.active() {
            self.put_away();
            self.apply(window, true);
        } else {
            self.open_manual(window);
        }
    }

    /// The player is done with the keyboard: the next [`Self::apply`] closes it, and it stays
    /// closed until the host raises a field again, though the host's field keeps its focus.
    pub fn put_away(&mut self) {
        self.focused = None;
        self.text.clear();
        self.clicked = None;
        self.lowered = None;
        #[cfg(any(target_os = "ios", test))]
        self.dismiss_ios();
        self.closing = None;
        self.opened = None;
        self.next = false;
        self.drop_clearing();
        self.drop_cursor();
        self.closed = None;
        self.forget_chosen();
        self.away = true;
    }

    /// Stops the text input this started, at the end of the stream or on background suspend.
    pub fn stop(&mut self, window: *mut SDL_Window) {
        self.host = None;
        self.line = (0, 0);
        self.before.clear();
        self.put_away();
        self.apply(window, true);
    }

    /// A key went to the host (or repeats there); `types` when it can type a character, as
    /// [`types`] says.
    pub fn key_down(&mut self, types: bool) {
        self.key_typed |= types;
    }

    /// The text an SDL text event should send as UTF-8: only while this started text input,
    /// and only text no key typed already.
    pub fn text<'a>(&mut self, text: &'a str) -> Option<&'a str> {
        let echo = std::mem::take(&mut self.key_typed);
        let goes = self.started.is_some()
            && !echo
            && !text.is_empty()
            && !text.chars().any(char::is_control);
        if goes {
            self.typed = Some(Instant::now());
            // What is typed is in this field now, so Delete and Done are for it too.
            self.opened_for = self.element;
        }
        goes.then_some(text)
    }

    /// Whether `key` of tvOS's keyboard goes to the PC: only in the field that keyboard was for.
    /// Done also just after the keyboard closed.
    pub fn takes_key(&mut self, key: u16, now: Instant) -> bool {
        let here =
            self.started.is_some() && self.focused.is_some() && self.element == self.opened_for;
        if key != clearing::ENTER {
            if here {
                self.typed = Some(now);
            }
            return here;
        }
        self.typed = None;
        let closed = self.closed.take();
        here || closed.is_some_and(|at| now.duration_since(at) < DONE_ARRIVES)
    }
}

fn sdl_error() -> String {
    // SAFETY: SDL returns a NUL-terminated string.
    unsafe {
        CStr::from_ptr(SDL_GetError())
            .to_string_lossy()
            .into_owned()
    }
}

/// Whether a key can type a character with these modifiers: a printable keycode (not a
/// modifier, an arrow, Enter or Backspace), without Ctrl or the Windows key unless with Alt
/// (AltGr is Ctrl+Alt on Windows). A held key's repeats type too.
pub fn types(key: SDL_Keycode, held: SDL_Keymod) -> bool {
    let has = |flag: SDL_Keymod| held.0 & flag.0 != 0;
    key.0 & SDLK_SCANCODE_MASK.0 == 0
        && key.0 >= SDLK_SPACE.0
        && key != SDLK_DELETE
        && !has(SDL_KMOD_GUI)
        && (!has(SDL_KMOD_CTRL) || has(SDL_KMOD_ALT))
}

/// Tracks reported keyboard layouts and coalesces concurrent off-thread layout probes so
/// rapid keymap updates never launch overlapping `gsettings` processes.
#[derive(Default)]
pub struct KeyboardLayoutState {
    last: Option<KeyboardLayout>,
    #[cfg(any(target_os = "linux", test))]
    probing: bool,
    #[cfg(any(target_os = "linux", test))]
    reprobe: bool,
    unknown_logged: bool,
}

impl KeyboardLayoutState {
    /// Starts an asynchronous layout probe; returns `false` if one is already running (marking
    /// a pending re-probe to run when the current one completes).
    #[cfg(any(target_os = "linux", test))]
    pub fn begin_probe(&mut self) -> bool {
        if self.probing {
            self.reprobe = true;
            return false;
        }
        self.probing = true;
        self.reprobe = false;
        true
    }

    /// Completes an asynchronous layout probe, returning a layout to send if it changed from the
    /// last reported layout and whether another probe was queued while this one ran.
    #[cfg(any(target_os = "linux", test))]
    pub fn finish_probe(
        &mut self,
        layout: Option<KeyboardLayout>,
    ) -> (Option<KeyboardLayout>, bool) {
        self.probing = false;
        let reprobe = std::mem::take(&mut self.reprobe);
        let candidate = self.candidate(layout);
        (candidate, reprobe)
    }

    /// Filters a synchronously read layout to only `Some` when it differs from the last sent one.
    pub fn candidate(&mut self, layout: Option<KeyboardLayout>) -> Option<KeyboardLayout> {
        let layout = layout?;
        if self.last.as_ref() == Some(&layout) {
            return None;
        }
        Some(layout)
    }

    /// Records a successfully sent layout so duplicate reports are suppressed.
    pub fn mark_sent(&mut self, layout: KeyboardLayout) {
        self.last = Some(layout);
        self.unknown_logged = false;
    }

    /// Returns `true` the first time an unknown layout is observed without a reported layout.
    pub fn note_unknown_once(&mut self) -> bool {
        if self.last.is_some() || self.unknown_logged {
            return false;
        }
        self.unknown_logged = true;
        true
    }
}

/// The keyboard layout this client types with, for hosts that take a report.
pub fn current_layout() -> Option<KeyboardLayout> {
    #[cfg(windows)]
    {
        windows_layout()
    }
    #[cfg(target_os = "linux")]
    {
        linux_session_layout().or_else(|| {
            ["/etc/default/keyboard", "/etc/vconsole.conf"]
                .iter()
                .find_map(|path| {
                    std::fs::read_to_string(path)
                        .ok()
                        .and_then(|text| xkb_layout(&text))
                })
        })
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
fn linux_session_layout() -> Option<KeyboardLayout> {
    if let Ok(layout) = std::env::var("XKB_DEFAULT_LAYOUT") {
        let variant = std::env::var("XKB_DEFAULT_VARIANT").ok();
        if let Some(found) = xkb_from_parts(
            layout.split(',').next().unwrap_or(""),
            variant.as_deref().and_then(|v| v.split(',').next()),
        ) {
            return Some(found);
        }
    }
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    if let Some(kxkbrc) =
        config_dir.and_then(|dir| std::fs::read_to_string(dir.join("kxkbrc")).ok())
        && let Some(found) = parse_kxkbrc_layout(&kxkbrc)
    {
        return Some(found);
    }
    for key in ["mru-sources", "sources"] {
        if let Ok(out) = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.input-sources", key])
            .output()
            && out.status.success()
            && let Some(found) = parse_gsettings_sources(&String::from_utf8_lossy(&out.stdout))
        {
            return Some(found);
        }
    }
    None
}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn GetKeyboardLayoutNameW(name: *mut u16) -> i32;
}

#[cfg(windows)]
fn windows_layout() -> Option<KeyboardLayout> {
    let mut name = [0u16; 9];
    // SAFETY: KL_NAMELENGTH (9) wide characters, as the call requires.
    if unsafe { GetKeyboardLayoutNameW(name.as_mut_ptr()) } == 0 {
        eprintln!(
            "nightjar: could not read the keyboard layout: {}",
            std::io::Error::last_os_error()
        );
        return None;
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    klid_layout(&String::from_utf16_lossy(&name[..len]))
}

/// A Windows layout name such as `00000407` (German) as a report.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn klid_layout(name: &str) -> Option<KeyboardLayout> {
    if name.len() != 8 {
        return None;
    }
    let klid = u32::from_str_radix(name, 16).ok()?;
    Some(KeyboardLayout {
        source: LayoutSource::Klid,
        klid,
        tag: name.to_ascii_uppercase(),
    })
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn xkb_from_parts(layout: &str, variant: Option<&str>) -> Option<KeyboardLayout> {
    let layout = layout.trim();
    if layout.is_empty() {
        return None;
    }
    let tag = match variant.map(str::trim).filter(|variant| !variant.is_empty()) {
        Some(variant) => format!("{layout}({variant})"),
        None => layout.to_owned(),
    };
    (tag.len() <= MAX_TAG_BYTES && tag.bytes().all(|b| b.is_ascii_graphic())).then_some(
        KeyboardLayout {
            source: LayoutSource::Xkb,
            klid: 0,
            tag,
        },
    )
}

/// First KDE Plasma XKB layout from `~/.config/kxkbrc` (`LayoutList=de,us`, `VariantList=nodeadkeys,`).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn parse_kxkbrc_layout(text: &str) -> Option<KeyboardLayout> {
    let value = |key: &str| {
        text.lines()
            .filter_map(|line| {
                line.trim()
                    .strip_prefix(key)?
                    .trim_start()
                    .strip_prefix('=')
            })
            .next_back()
            .map(|value| value.split(',').next().unwrap_or("").trim().to_owned())
    };
    let layout = value("LayoutList")?;
    let variant = value("VariantList");
    xkb_from_parts(&layout, variant.as_deref())
}

/// First `('xkb', '...')` source from `gsettings get org.gnome.desktop.input-sources ...`.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn parse_gsettings_sources(text: &str) -> Option<KeyboardLayout> {
    let mut rest = text;
    while let Some(pos) = rest.find("('xkb'") {
        let after = &rest[pos + "('xkb'".len()..];
        let Some(first_quote) = after.find('\'') else {
            break;
        };
        let after_open = &after[first_quote + 1..];
        let Some(end_quote) = after_open.find('\'') else {
            break;
        };
        let spec = &after_open[..end_quote];
        let (layout, variant) = match spec.split_once('+') {
            Some((layout, variant)) => (layout, Some(variant)),
            None => (spec, None),
        };
        if let Some(found) = xkb_from_parts(layout, variant) {
            return Some(found);
        }
        rest = &after_open[end_quote + 1..];
    }
    None
}

/// The first layout and its variant from `/etc/default/keyboard` or `/etc/vconsole.conf`
/// (`XKBLAYOUT="de,us"`, `XKBVARIANT="nodeadkeys,"`), as `de(nodeadkeys)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn xkb_layout(text: &str) -> Option<KeyboardLayout> {
    let value = |key: &str| {
        text.lines()
            .filter_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
            .next_back()
            .map(|value| {
                let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
                value.split(',').next().unwrap_or("").trim().to_owned()
            })
    };
    let layout = value("XKBLAYOUT")?;
    let variant = value("XKBVARIANT");
    xkb_from_parts(&layout, variant.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn notice(kind: NoticeKind, input_type: InputType) -> TextInputNotice {
        TextInputNotice {
            kind,
            input_type,
            sensitive: false,
            no_autocorrect: false,
            no_autocapitalize: false,
            enter_action: false,
            serial: 1,
            selection_start: rubylight_protocol::text_input::SELECTION_UNKNOWN,
            selection_end: rubylight_protocol::text_input::SELECTION_UNKNOWN,
            text: String::new(),
            element: 0,
            rect: None,
        }
    }

    #[test]
    fn remote_pointer_blocks_auto_open_but_allows_manual_typing() {
        let mut field = TextField::default();
        let raise = notice(NoticeKind::Raise, InputType::Search);
        let update = notice(NoticeKind::Update, InputType::Search);
        field.notice_from_host(&raise, false, true);
        field.notice_from_host(&update, false, true);
        assert!(field.wanted(false, true).is_none());
        field.notice_from_host(&update, false, false);
        assert!(
            !field.is_focused(),
            "no delayed opening after switching off"
        );
        field.notice_from_host(&raise, false, false);
        assert!(field.is_focused());
        field.put_away();
        field.notice_from_host(&raise, false, true);
        assert!(!field.is_focused());
        field.focus_manual();
        field.notice_from_host(&update, false, true);
        assert!(field.wanted(false, true).is_some());
        field.notice_from_host(&notice(NoticeKind::Lower, InputType::Search), false, true);
        assert!(!field.is_focused());
    }

    #[test]
    fn the_tvs_keyboard_shows_what_is_before_the_cursor() {
        let mut raise = notice(NoticeKind::Raise, InputType::Search);
        raise.text = "猫 😀 cats".to_owned();
        assert_eq!(typed_before(&raise), "猫 😀 cats", "no cursor known");
        for (start, end, shown) in [
            (9, 9, "猫 😀 cats"),
            (4, 4, "猫 😀"),
            (3, 3, "猫 "),
            (0, 0, ""),
            (0, 9, ""),
        ] {
            (raise.selection_start, raise.selection_end) = (start, end);
            assert_eq!(typed_before(&raise), shown, "{start} {end}");
        }

        let mut field = TextField::default();
        (raise.selection_start, raise.selection_end) = (9, 9);
        field.notice(&raise, false);
        assert_eq!(field.text, raise.text);
        field.notice(&notice(NoticeKind::Lower, InputType::Search), false);
        assert!(field.text.is_empty());

        let mut secret = raise.clone();
        secret.sensitive = true;
        field.notice(&secret, false);
        assert!(field.text.is_empty(), "sensitive");
        secret.sensitive = false;
        secret.input_type = InputType::Password;
        field.notice(&secret, false);
        assert!(field.text.is_empty(), "a password");

        let asked = request(true, true, &HostCapabilities::UNKNOWN);
        assert!(asked.surrounding_text && asked.max_text > 0 && asked.element_ids);
        let asked = request(true, false, &HostCapabilities::UNKNOWN);
        assert!(!asked.surrounding_text && !asked.element_ids);
    }

    #[test]
    fn the_cursor_passes_the_rest_of_a_line() {
        let mut told = notice(NoticeKind::Update, InputType::Email);
        told.text = "a 😀 c".to_owned();
        for (at, after) in [(0, 5), (2, 3), (4, 2), (6, 0)] {
            (told.selection_start, told.selection_end) = (at, at);
            assert_eq!(line(&told), (5, after), "{at}");
        }
        told.selection_start = 0;
        assert_eq!(line(&told), (0, 0), "selected");
        told.selection_end = 0;
        for other in [InputType::Multiline, InputType::Password] {
            let mut told = told.clone();
            told.input_type = other;
            assert_eq!(line(&told), (0, 0), "{other:?}");
        }
        told.text = "שלום".to_owned();
        assert_eq!(line(&told), (0, 0), "right to left");
    }

    #[test]
    fn the_tvs_keyboard_sends_delete_and_done_and_keeps_the_remotes_buttons() {
        for (key, down, raw, does) in [
            (SDL_SCANCODE_BACKSPACE, true, 0, Typed::Key(0x08)),
            (SDL_SCANCODE_BACKSPACE, false, 0, Typed::Nothing),
            (SDL_SCANCODE_DELETE, true, 0, Typed::Clear),
            (SDL_SCANCODE_RETURN, true, 0, Typed::Key(0x0D)),
            (SDL_SCANCODE_RETURN, true, REMOTE_BUTTON, Typed::Nothing),
            (SDL_SCANCODE_LEFT, true, REMOTE_BUTTON, Typed::Nothing),
            (SDL_SCANCODE_A, true, 0, Typed::Nothing),
            (SDL_SCANCODE_ESCAPE, true, REMOTE_BUTTON, Typed::Close),
            (SDL_SCANCODE_ESCAPE, false, REMOTE_BUTTON, Typed::Nothing),
        ] {
            assert_eq!(typed(key, down, raw, true), does, "{} {down} {raw}", key.0);
        }
    }

    #[test]
    fn done_reaches_the_pc_after_the_keyboard_closed() {
        assert!(is_tv_typing(0, false));
        assert!(is_tv_typing(REMOTE_BUTTON, true));
        assert!(!is_tv_typing(REMOTE_BUTTON, false));
        assert!(!is_tv_typing(crate::stream::remote_keys::SWIPE, false));
        let after = |key| typed(key, true, 0, false);
        assert_eq!(after(SDL_SCANCODE_RETURN), Typed::Key(0x0D));
        assert_eq!(after(SDL_SCANCODE_BACKSPACE), Typed::Nothing);
        assert_eq!(after(SDL_SCANCODE_DELETE), Typed::Nothing);
    }

    #[test]
    fn a_keyboard_left_on_the_tv_closes_and_opens_for_the_next_raise() {
        let mut field = TextField::default();
        let raise = notice(NoticeKind::Raise, InputType::Text);
        field.notice(&raise, false);
        field.started = field.focused;
        field.left(false);
        assert!(field.is_focused(), "it is still on its way up");
        field.left(true);
        assert!(field.is_focused());
        field.left(false);
        assert!(!field.is_focused());
        field.notice(&notice(NoticeKind::Update, InputType::Text), false);
        assert!(!field.is_focused());
        field.notice(&raise, false);
        assert!(field.is_focused());
    }

    #[test]
    fn a_keyboard_put_away_stays_away_until_the_host_raises_a_field() {
        let mut field = TextField::default();
        field.notice(&notice(NoticeKind::Raise, InputType::Search), false);
        assert!(field.wanted(false, true).is_some());
        field.put_away();
        assert!(field.wanted(false, true).is_none());
        field.notice(&notice(NoticeKind::Update, InputType::Search), false);
        assert!(
            field.wanted(false, true).is_none(),
            "the same field does not bring it back"
        );
        field.notice(&notice(NoticeKind::Raise, InputType::Search), false);
        assert!(
            field.wanted(false, true).is_some(),
            "another tap into a field does"
        );
        field.notice(&notice(NoticeKind::Update, InputType::Number), false);
        assert_eq!(
            field.focused.map(|p| p.kind.0),
            Some(SDL_TEXTINPUT_TYPE_NUMBER.0)
        );
    }

    /// Done in a user name and on to the password: the host only updates, as the focus went from
    /// field to field.
    #[test]
    fn a_keyboard_left_on_the_tv_opens_for_the_next_field() {
        let in_element = |kind, input, element| TextInputNotice {
            element,
            ..notice(kind, input)
        };
        let mut field = TextField::default();
        field.notice(&in_element(NoticeKind::Raise, InputType::Text, 5), false);
        (field.started, field.opened_for) = (field.focused, field.element);
        field.left(true);
        field.left(false);
        field.notice(&in_element(NoticeKind::Update, InputType::Text, 5), false);
        assert!(!field.is_focused(), "the field the player is done with");
        field.notice(
            &in_element(NoticeKind::Update, InputType::Password, 7),
            false,
        );
        assert!(field.is_focused(), "the next one");
    }

    #[test]
    fn a_password_and_an_address_are_named_over_the_keyboard() {
        let title = |kind| title(props(&notice(NoticeKind::Raise, kind)));
        assert_eq!(title(InputType::Password), Some("Password"));
        assert_eq!(title(InputType::Email), Some("Email"));
        assert_eq!(title(InputType::Text), None);
    }

    /// The same with the PC faster than tvOS: its keyboard still counts as up as the password has
    /// the focus.
    #[test]
    fn a_keyboard_left_after_the_next_field_had_the_focus_opens_again() {
        let in_element = |kind, element| TextInputNotice {
            element,
            ..notice(kind, InputType::Text)
        };
        let mut field = TextField::default();
        field.notice(&in_element(NoticeKind::Raise, 5), false);
        (field.started, field.opened_for) = (field.focused, 5);
        field.left(true);
        field.notice(&in_element(NoticeKind::Update, 7), false);
        field.left(false);
        assert!(
            field.is_focused() && field.next,
            "the next field is not left"
        );
        let now = Instant::now();
        assert!(!field.next_waits());
        assert!(field.leaves_first(now), "the last keyboard goes first");
        assert!(field.next_waits(), "no Enter for the page now");
        assert!(!field.leaves_first(now + TV_LEAVES), "once");
        assert_eq!((field.leaving, field.started), (Some(now), None));
        // Left in the field it was opened for, it stays closed.
        (field.started, field.opened_for) = (field.focused, 7);
        field.left(true);
        field.left(false);
        assert!(!field.is_focused() && !field.next);
    }

    /// The keyboard is up in field 5.
    fn up() -> (TextField, impl Fn(NoticeKind, u32) -> TextInputNotice) {
        let in_element = |kind, element| TextInputNotice {
            element,
            ..notice(kind, InputType::Text)
        };
        let mut field = TextField::default();
        field.notice(&in_element(NoticeKind::Raise, 5), false);
        (field.started, field.opened_for) = (field.focused, 5);
        field.left(true);
        (field, in_element)
    }

    #[test]
    fn delete_and_done_stay_in_the_field_the_keyboard_was_for() {
        const BACKSPACE: u16 = 0x08;
        const ENTER: u16 = 0x0D;
        let now = Instant::now();
        let (mut field, _) = up();
        assert!(field.takes_key(BACKSPACE, now) && field.takes_key(ENTER, now));
        for (kind, element) in [(NoticeKind::Lower, 5), (NoticeKind::Update, 7)] {
            for key in [BACKSPACE, ENTER] {
                let (mut field, in_element) = up();
                field.notice(&in_element(kind, element), false);
                assert!(!field.takes_key(key, now), "{kind:?} {key:#x}, still up");
                let (mut field, in_element) = up();
                field.left(false);
                field.notice(&in_element(kind, element), false);
                assert!(!field.takes_key(key, now), "{kind:?} {key:#x}, closed");
            }
        }
        // tvOS closes the keyboard before its Done arrives.
        let (mut field, in_element) = up();
        field.left(false);
        field.notice(&in_element(NoticeKind::Update, 5), false);
        assert!(!field.takes_key(BACKSPACE, Instant::now()));
        assert!(field.takes_key(ENTER, Instant::now()));
        assert!(!field.takes_key(ENTER, Instant::now()), "once");
        let (mut field, _) = up();
        field.left(false);
        assert!(!field.takes_key(ENTER, Instant::now() + DONE_ARRIVES));
    }

    /// A code with a box for each digit: the page moves the focus while the keyboard stays up.
    #[test]
    fn delete_and_done_follow_what_is_typed() {
        const ENTER: u16 = 0x0D;
        let (mut field, in_element) = up();
        assert!(field.text("1").is_some());
        field.notice(&in_element(NoticeKind::Update, 6), false);
        assert!(field.takes_key(0x08, Instant::now()), "moved by typing");
        assert!(field.takes_key(ENTER, Instant::now()));
        // Done moves on too: the next field is not the one it was for.
        field.notice(&in_element(NoticeKind::Update, 7), false);
        assert!(!field.takes_key(ENTER, Instant::now()));
        assert!(field.text("2").is_some());
        assert!(field.takes_key(ENTER, Instant::now()), "typed there");
    }

    #[test]
    fn a_paired_keyboard_keeps_the_next_fields_keyboard_closed() {
        for by_hand in [false, true] {
            let (mut field, in_element) = up();
            field.notice(&in_element(NoticeKind::Update, 7), false);
            field.left(false);
            assert!(field.leaves_first(Instant::now()) && field.next_waits());
            field.used(by_hand, true);
            assert_eq!(field.wanted(false, true).is_some(), by_hand);
            field.notice(&in_element(NoticeKind::Update, 7), false);
            assert_eq!(field.is_focused(), by_hand, "nor later");
        }
    }

    #[test]
    fn no_keyboard_opens_over_a_game_and_none_comes_late() {
        let in_element = |kind, element| TextInputNotice {
            element,
            ..notice(kind, InputType::Text)
        };
        // An older PC names no field: 0.
        for element in [0, 7] {
            let mut field = TextField::default();
            field.notice(&in_element(NoticeKind::Raise, element), true);
            assert!(!field.is_focused() && field.wanted(false, true).is_none());
            // The player has stopped, and the field moves or changes.
            for _ in 0..2 {
                field.notice(&in_element(NoticeKind::Update, element), false);
                assert!(!field.is_focused(), "late, for a field from back then");
            }
            field.notice(&in_element(NoticeKind::Lower, 0), false);
            assert!(!field.is_focused());
            field.notice(&in_element(NoticeKind::Raise, element), false);
            assert!(field.is_focused(), "the focus came to it anew");
        }
        let mut field = TextField::default();
        field.notice(&in_element(NoticeKind::Raise, 7), true);
        field.notice(&in_element(NoticeKind::Update, 8), false);
        assert!(field.is_focused(), "another field, with nobody playing");
        // One that is up follows its field, whatever the controller does.
        field.notice(&notice(NoticeKind::Update, InputType::Number), true);
        assert_eq!(
            field.focused.map(|p| p.kind.0),
            Some(SDL_TEXTINPUT_TYPE_NUMBER.0)
        );
    }

    #[test]
    fn a_keyboard_opens_by_itself_only_for_a_field_reached_by_hand() {
        let raise = |element| TextInputNotice {
            element,
            ..notice(NoticeKind::Raise, InputType::Text)
        };
        // (by hand, key): a mouse click and typing, then a finger and a controller.
        for (by_hand, key, opens) in [
            (false, false, false),
            (false, true, false),
            (true, false, true),
        ] {
            let mut field = TextField::default();
            field.used(by_hand, key);
            field.notice(&raise(7), false);
            assert_eq!(
                field.wanted(false, true).is_some(),
                opens,
                "{by_hand} {key}"
            );
            // Another device in hand brings nothing up for a field from back then.
            field.used(true, false);
            field.notice(
                &TextInputNotice {
                    kind: NoticeKind::Update,
                    ..raise(7)
                },
                false,
            );
            assert_eq!(field.is_focused(), opens);
            field.notice(&raise(8), false);
            assert!(field.is_focused(), "a field reached anew by hand");
            // One that is up follows its field, whatever is used.
            field.used(false, false);
            field.notice(&raise(9), false);
            assert!(field.is_focused());
        }
    }

    #[test]
    fn the_keys_of_the_keyboard_that_is_up_are_not_somebody_typing() {
        let mut field = TextField::default();
        field.notice(&notice(NoticeKind::Raise, InputType::Text), false);
        field.started = field.focused;
        field.used(false, true);
        field.notice(&notice(NoticeKind::Lower, InputType::Text), false);
        field.notice(&notice(NoticeKind::Raise, InputType::Text), false);
        assert!(field.is_focused(), "Enter on it led to the next field");
        field.started = None;
        field.used(false, true);
        field.notice(&notice(NoticeKind::Lower, InputType::Text), false);
        field.notice(&notice(NoticeKind::Raise, InputType::Text), false);
        assert!(!field.is_focused(), "a real keyboard's Enter");
    }

    #[test]
    fn the_next_keyboard_waits_for_the_last_to_leave() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut closing = Closing::new(start);
        assert!(!closing.over(300.0, at(200)));
        assert!(!closing.over(0.0, at(500)), "still sliding out");
        assert!(closing.over(0.0, at(551)));
        let mut stuck = Closing::new(start);
        assert!(!stuck.over(300.0, at(1400)));
        assert!(stuck.over(300.0, at(1500)), "never waits for good");
    }

    #[test]
    fn only_a_password_takes_another_keyboard() {
        let of = |kind| secure(props(&notice(NoticeKind::Raise, kind)));
        assert!(of(InputType::Password));
        assert!(!of(InputType::Text) && !of(InputType::Url) && !of(InputType::Number));
    }

    #[test]
    fn a_keyboard_outlives_its_field_only_for_a_moment() {
        let search = props(&notice(NoticeKind::Raise, InputType::Search));
        let mut field = TextField {
            lowered: Some((search, Instant::now())),
            started: Some(search),
            ..Default::default()
        };
        assert_eq!(
            field.held(false),
            Some(search),
            "the field may come straight back"
        );
        assert!(field.held(true).is_none(), "the menu still closes it");
        field.lowered = Instant::now().checked_sub(REFOCUS).map(|at| (search, at));
        assert!(field.held(false).is_none());
        field.lowered = Some((search, Instant::now()));
        field.started = None;
        assert!(
            field.held(false).is_none(),
            "a closed keyboard is not opened for it"
        );
        field.started = Some(search);
        field.put_away();
        assert!(field.held(false).is_none(), "the player's close is at once");
    }

    #[test]
    fn fields_set_up_the_keyboard() {
        let text = props(&notice(NoticeKind::Raise, InputType::Text));
        assert_eq!(
            text,
            Props {
                kind: SDL_TEXTINPUT_TYPE_TEXT,
                capitalization: SDL_CAPITALIZE_SENTENCES,
                autocorrect: true,
                multiline: false
            }
        );
        let password = props(&notice(NoticeKind::Raise, InputType::Password));
        assert_eq!(password.kind.0, SDL_TEXTINPUT_TYPE_TEXT_PASSWORD_HIDDEN.0);
        assert!(
            !password.autocorrect,
            "nothing typed into a password is suggested"
        );
        assert_eq!(password.capitalization.0, SDL_CAPITALIZE_NONE.0);
        for input_type in [InputType::Number, InputType::Decimal, InputType::Phone] {
            assert_eq!(
                props(&notice(NoticeKind::Raise, input_type)).kind.0,
                SDL_TEXTINPUT_TYPE_NUMBER.0
            );
        }
        assert_eq!(
            props(&notice(NoticeKind::Raise, InputType::Email)).kind.0,
            SDL_TEXTINPUT_TYPE_TEXT_EMAIL.0
        );
        assert!(props(&notice(NoticeKind::Raise, InputType::Multiline)).multiline);
        let mut quiet = notice(NoticeKind::Raise, InputType::Text);
        quiet.no_autocorrect = true;
        quiet.no_autocapitalize = true;
        assert_eq!(
            props(&quiet),
            Props {
                kind: SDL_TEXTINPUT_TYPE_TEXT,
                capitalization: SDL_CAPITALIZE_NONE,
                autocorrect: false,
                multiline: false
            }
        );
        let mut sensitive = notice(NoticeKind::Raise, InputType::Text);
        sensitive.sensitive = true;
        assert!(!props(&sensitive).autocorrect);
    }

    #[test]
    fn the_request_asks_for_notices_only() {
        let wire = request(false, false, &HostCapabilities::UNKNOWN).encode();
        assert_eq!(
            TextInputRequest::decode(&wire),
            Some(TextInputRequest {
                notices: true,
                surrounding_text: false,
                element_ids: false,
                field_rect: false,
                max_text: 0
            })
        );
    }

    #[test]
    fn text_input_follows_the_field_but_not_over_the_menu() {
        let mut field = TextField::default();
        assert_eq!(field.wanted(false, true), None);
        field.notice(&notice(NoticeKind::Raise, InputType::Number), false);
        assert_eq!(
            field.wanted(false, true).map(|p| p.kind.0),
            Some(SDL_TEXTINPUT_TYPE_NUMBER.0)
        );
        assert_eq!(
            field.wanted(true, true),
            None,
            "egui owns text input over the menu"
        );
        assert_eq!(
            field.wanted(false, false),
            None,
            "no on-screen keyboard: a physical one types"
        );
        field.notice(&notice(NoticeKind::Update, InputType::Password), false);
        assert_eq!(
            field.wanted(false, true).map(|p| p.kind.0),
            Some(SDL_TEXTINPUT_TYPE_TEXT_PASSWORD_HIDDEN.0)
        );
        field.notice(&notice(NoticeKind::Lower, InputType::Text), false);
        assert_eq!(field.wanted(false, true), None);
    }

    #[test]
    fn only_text_without_a_key_goes_as_text() {
        let mut field = TextField::default();
        assert_eq!(field.text("a"), None, "text input this did not start");
        field.started = Some(props(&notice(NoticeKind::Raise, InputType::Text)));
        assert_eq!(field.text("ä"), Some("ä"), "a touch keyboard's character");
        field.key_down(false);
        assert_eq!(
            field.text("Ä"),
            Some("Ä"),
            "after Shift, still no key typed it"
        );
        field.key_down(true);
        assert_eq!(field.text("a"), None, "the key already typed it");
        assert_eq!(field.text("b"), Some("b"), "one echo per key");
        assert_eq!(field.text("\r"), None);
        assert_eq!(field.text(""), None);
        // An arrow sets nothing, so a touch keyboard's next character still goes.
        field.key_down(types(SDLK_RIGHT, SDL_KMOD_NONE));
        assert_eq!(field.text("c"), Some("c"));
    }

    #[test]
    fn session_xkb_layouts_parse_gnome_and_kde_configs() {
        assert_eq!(
            parse_gsettings_sources("[('xkb', 'de+nodeadkeys'), ('xkb', 'us')]"),
            Some(KeyboardLayout {
                source: LayoutSource::Xkb,
                klid: 0,
                tag: "de(nodeadkeys)".into()
            })
        );
        assert_eq!(
            parse_gsettings_sources("[('ibus', 'mozc-jp'), ('xkb', 'jp')]"),
            Some(KeyboardLayout {
                source: LayoutSource::Xkb,
                klid: 0,
                tag: "jp".into()
            })
        );
        assert_eq!(
            parse_kxkbrc_layout("[Layout]\nLayoutList=fr,us\nVariantList=oss,\n"),
            Some(KeyboardLayout {
                source: LayoutSource::Xkb,
                klid: 0,
                tag: "fr(oss)".into()
            })
        );
        assert_eq!(
            parse_kxkbrc_layout("[Layout]\nLayoutList=us\n"),
            Some(KeyboardLayout {
                source: LayoutSource::Xkb,
                klid: 0,
                tag: "us".into()
            })
        );
    }

    #[test]
    fn only_keys_that_type_count() {
        assert!(types(SDLK_A, SDL_KMOD_NONE));
        assert!(types(SDLK_A, SDL_KMOD_LSHIFT));
        assert!(types(SDLK_SPACE, SDL_KMOD_NONE));
        assert!(
            types(SDLK_Q, SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_RALT.0)),
            "AltGr+Q types @ on a German layout"
        );
        for key in [
            SDLK_LSHIFT,
            SDLK_RALT,
            SDLK_LGUI,
            SDLK_CAPSLOCK,
            SDLK_RIGHT,
            SDLK_F5,
            SDLK_RETURN,
            SDLK_BACKSPACE,
            SDLK_TAB,
            SDLK_ESCAPE,
            SDLK_DELETE,
        ] {
            assert!(!types(key, SDL_KMOD_NONE), "keycode {:#x}", key.0);
        }
        assert!(!types(SDLK_A, SDL_KMOD_LCTRL), "Ctrl+A is a shortcut");
        assert!(!types(SDLK_A, SDL_KMOD_LGUI));
    }

    #[test]
    fn layouts_are_read_for_the_report() {
        assert_eq!(
            klid_layout("00000407"),
            Some(KeyboardLayout {
                source: LayoutSource::Klid,
                klid: 0x0407,
                tag: "00000407".into()
            })
        );
        assert_eq!(klid_layout("0001040c").unwrap().klid, 0x0001_040C);
        assert_eq!(klid_layout("407"), None);
        assert_eq!(klid_layout("0000040G"), None);
        let debian = "# KEYBOARD CONFIGURATION FILE\nXKBMODEL=\"pc105\"\nXKBLAYOUT=\"de,us\"\nXKBVARIANT=\"nodeadkeys,\"\nXKBOPTIONS=\"\"\n";
        assert_eq!(
            xkb_layout(debian),
            Some(KeyboardLayout {
                source: LayoutSource::Xkb,
                klid: 0,
                tag: "de(nodeadkeys)".into()
            })
        );
        assert_eq!(
            xkb_layout("KEYMAP=de-latin1\nXKBLAYOUT=ch\n").unwrap().tag,
            "ch"
        );
        assert_eq!(
            xkb_layout("XKBLAYOUT=\"fr\"\nXKBVARIANT=\"\"\n")
                .unwrap()
                .tag,
            "fr"
        );
        assert_eq!(xkb_layout("KEYMAP=us\n"), None);
        assert_eq!(xkb_layout("XKBLAYOUT=\"\"\n"), None);
        assert_eq!(
            xkb_layout("XKBLAYOUT=\"de fr\"\n"),
            None,
            "not a tag the wire carries"
        );
    }

    #[test]
    fn keyboard_layout_state_coalesces_probes_and_dedups_sent_layouts() {
        let de = KeyboardLayout {
            source: LayoutSource::Xkb,
            klid: 0,
            tag: "de".into(),
        };
        let us = KeyboardLayout {
            source: LayoutSource::Xkb,
            klid: 0,
            tag: "us".into(),
        };
        let mut state = KeyboardLayoutState::default();
        assert!(state.note_unknown_once());
        assert!(
            !state.note_unknown_once(),
            "unknown layout log emits only once"
        );

        assert!(state.begin_probe());
        assert!(
            !state.begin_probe(),
            "overlapping probe coalesces into reprobe"
        );
        let (candidate, reprobe) = state.finish_probe(Some(de.clone()));
        assert_eq!(candidate.as_ref(), Some(&de));
        assert!(reprobe);
        state.mark_sent(de.clone());

        assert!(state.begin_probe());
        let (dup, reprobe) = state.finish_probe(Some(de));
        assert_eq!(dup, None, "unchanged layout is suppressed");
        assert!(!reprobe);

        assert!(state.begin_probe());
        let (changed, _) = state.finish_probe(Some(us.clone()));
        assert_eq!(changed, Some(us));
    }
}
