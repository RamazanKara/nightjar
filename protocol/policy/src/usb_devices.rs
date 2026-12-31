//! USB devices plugged in here: what each one is, who asks to use it on the PC, and how its row in the
//! one list "USB devices" reads. One table for every app, so a wheel is a wheel on a laptop and on a TV.
//!
//! Only play gear that does not work through the stream already gets the question when it is plugged in
//! ([`Way::Ask`]). Everything else waits in the list, or stays out of it when lending it would break this
//! device or the stream. Nothing here attaches anything: the apps do, and the PC checks the device itself.

pub mod json;
mod models;

use serde::{Deserialize, Serialize};

/// A card that has just come up, or whose window has just changed its shape, takes no press that began
/// before this long: the hand was on something else.
pub const CARD_STILL_MS: u64 = 500;
/// How long the question stays over a stream before it closes with nothing decided.
pub const CARD_IN_STREAM_MS: u64 = 15_000;
/// How long a plugged-in device has to stay before it gets the question: some wheels come up as one
/// model, are switched on by their driver and come back as another.
pub const SETTLED_MS: u64 = 1_500;
/// How long a start waits for the devices that come along before the game starts without them.
pub const ATTACH_WAIT_MS: u64 = 5_000;

/// What a device is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Racing wheels, and shifters and handbrakes, which belong to them.
    Wheel,
    Pedals,
    /// Flight sticks and yokes.
    Stick,
    Throttle,
    /// Drawing tablets.
    Tablet,
    SecurityKey,
    Drive,
    Camera,
    /// Headsets, microphones, sound cards.
    Sound,
    Controller,
    Keyboard,
    Mouse,
    /// A receiver for keyboards, mice or controllers, or a Bluetooth adapter.
    Receiver,
    Network,
    Hub,
    Other,
}

/// How a device gets to the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Asked about once, then by itself.
    Ask,
    /// In the list, by hand.
    List,
    /// Works through the stream already; "…" still offers it.
    Stream,
    /// Behind "…" only, because it stops working here.
    Behind,
    /// Not in the list unless it was marked before ([`listed`]): this device or the stream needs it here.
    Stays,
}

/// What an app knows of a device without opening it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Facts {
    pub vid: u16,
    pub pid: u16,
    /// As the device calls itself.
    pub name: String,
    pub device_class: u8,
    /// Class, subclass and protocol of every interface; empty when they could not be read.
    pub interfaces: Vec<(u8, u8, u8)>,
    /// The app reads it as a controller now.
    pub gamepad: bool,
    /// The system reads it as a pen, which goes through the stream with its pressure.
    pub pen: bool,
    /// Soldered into this device rather than plugged in.
    pub built_in: bool,
    /// The system started from it.
    pub start_drive: bool,
    /// A network adapter that is known not to carry the stream. Not known counts as carrying it.
    pub spare_network: bool,
}

/// What a device is, how it gets to the PC, and what to call it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub kind: Kind,
    pub way: Way,
    /// Not translated.
    pub name: String,
}

const AUDIO: u8 = 0x01;
const HID: u8 = 0x03;
const STORAGE: u8 = 0x08;
const HUB: u8 = 0x09;
const SMART_CARD: u8 = 0x0b;
const VIDEO: u8 = 0x0e;
const WIRELESS: u8 = 0xe0;
const VENDOR: u8 = 0xff;

impl Facts {
    fn has(&self, class: u8) -> bool {
        self.device_class == class || self.interfaces.iter().any(|i| i.0 == class)
    }

    /// The boot protocol of a keyboard (1) or a mouse (2).
    fn boot(&self, protocol: u8) -> bool {
        self.interfaces.contains(&(HID, 1, protocol))
    }

    fn network(&self) -> bool {
        use rubylight_protocol::usb::network::{is_class, is_model};
        is_model(self.vid, self.pid)
            || self
                .interfaces
                .iter()
                .any(|&(class, sub, protocol)| is_class(class, sub, protocol))
    }

    fn bluetooth(&self) -> bool {
        self.interfaces.contains(&(WIRELESS, 1, 1))
    }

    /// Xbox controllers' own interfaces: XInput and GIP.
    fn xbox(&self) -> bool {
        self.interfaces
            .iter()
            .any(|i| i.0 == VENDOR && matches!(i.1, 0x5d | 0x47))
    }
}

/// What play gear a name says it is. "Wheel" alone is also a mouse with a wheel, and "joystick" also
/// many a plain controller, so both count only for a device that is not one ([`kind`]).
fn by_words(name: &str) -> Option<Kind> {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["pedal", "rudder"]) {
        Some(Kind::Pedals)
    } else if has(&["throttle"]) {
        Some(Kind::Throttle)
    } else if has(&["wheel", "handbrake", "shifter"]) {
        Some(Kind::Wheel)
    } else if has(&["joystick", "flight stick", "hotas", "yoke", "sidestick"]) {
        Some(Kind::Stick)
    } else {
        None
    }
}

/// The kind of a device, from what it is known as, what it calls itself and what its interfaces say.
pub fn kind(facts: &Facts) -> Kind {
    if let Some(&(.., kind, _)) = model(facts.vid, facts.pid) {
        return kind;
    }
    if facts.has(HUB) {
        return Kind::Hub;
    }
    if facts.network() {
        return Kind::Network;
    }
    let (keyboard, mouse) = (facts.boot(1), facts.boot(2));
    let words = by_words(&facts.name);
    let types = keyboard || mouse || facts.has(AUDIO) || facts.has(VIDEO) || facts.has(STORAGE);
    if let Some(kind) = words.filter(|kind| !types && !(facts.gamepad && *kind == Kind::Stick)) {
        return kind;
    }
    if let Some(&(_, kind)) = models::MAKERS.iter().find(|maker| maker.0 == facts.vid) {
        return words.filter(|_| kind != Kind::Tablet).unwrap_or(kind);
    }
    let name = facts.name.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if says(&["security key", "fido"]) {
        return Kind::SecurityKey;
    }
    if facts.gamepad || facts.xbox() {
        return Kind::Controller;
    }
    if facts.bluetooth() {
        return Kind::Receiver;
    }
    if keyboard || mouse {
        // Most gaming mice also type and most gaming keyboards also point, so the name decides first.
        return if says(&["receiver", "dongle", "2.4g"]) {
            Kind::Receiver
        } else if says(&["keyboard"]) {
            Kind::Keyboard
        } else if says(&["mouse"]) {
            Kind::Mouse
        } else if keyboard && mouse {
            Kind::Receiver
        } else if keyboard {
            Kind::Keyboard
        } else {
            Kind::Mouse
        };
    }
    if facts.has(STORAGE) {
        Kind::Drive
    } else if facts.has(VIDEO) {
        Kind::Camera
    } else if facts.has(AUDIO) {
        Kind::Sound
    } else if facts.has(SMART_CARD) {
        Kind::SecurityKey
    } else {
        Kind::Other
    }
}

fn model(vid: u16, pid: u16) -> Option<&'static (u16, u16, Kind, &'static str)> {
    models::MODELS.iter().find(|m| (m.0, m.1) == (vid, pid))
}

/// What the lists show for `facts`.
pub fn device(facts: &Facts) -> Device {
    let kind = kind(facts);
    let way = match kind {
        _ if facts.built_in || facts.start_drive => Way::Stays,
        Kind::Hub => Way::Stays,
        Kind::Network if !facts.spare_network => Way::Stays,
        Kind::Tablet if facts.pen => Way::Stream,
        Kind::Wheel | Kind::Pedals | Kind::Stick | Kind::Throttle | Kind::Tablet => Way::Ask,
        Kind::SecurityKey | Kind::Drive | Kind::Camera | Kind::Sound | Kind::Other => Way::List,
        Kind::Controller => Way::Stream,
        Kind::Keyboard | Kind::Mouse | Kind::Receiver | Kind::Network => Way::Behind,
    };
    let known = model(facts.vid, facts.pid).map_or("", |m| m.3);
    let own = facts.name.trim();
    let name = match (known, own) {
        ("", "") => format!("USB {:04x}:{:04x}", facts.vid, facts.pid),
        ("", own) => own.to_owned(),
        (known, _) => known.to_owned(),
    };
    Device { kind, way, name }
}

impl Kind {
    /// Whether "Use on PC" keeps for this model from then on. Everything else goes for one stream: a
    /// security key must not be lent unnoticed, and a drive loses files when it leaves by itself.
    pub fn remembers(self) -> bool {
        matches!(
            self,
            Kind::Wheel | Kind::Pedals | Kind::Stick | Kind::Throttle | Kind::Tablet
        )
    }

    /// Whether "…" offers to bring it along by itself. A model on that list already may leave it.
    pub fn may_come_along(self) -> bool {
        !matches!(
            self,
            Kind::SecurityKey | Kind::Drive | Kind::Network | Kind::Hub
        )
    }

    /// Whether lending it takes away what this device is used with.
    pub fn stops_here(self) -> bool {
        matches!(self, Kind::Keyboard | Kind::Mouse | Kind::Receiver)
    }
}

/// Where a device stands with the PC now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stand {
    #[default]
    Here,
    OnItsWay,
    OnPc,
    /// The PC takes it by itself later, for example once somebody signs in there.
    Waiting,
    Failed,
}

/// What was answered about a device's model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct Answers {
    /// Comes along by itself.
    pub along: bool,
    /// Comes along with the next stream only.
    pub once: bool,
    /// "Keep here".
    pub keep: bool,
}

/// The one line under a device's name. The apps have the words, in every language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    ComesAlong,
    ComesOnce,
    StaysHere,
    InStream,
    OnItsWay,
    OnPc,
    /// The app says what the PC waits for.
    Waiting,
    /// The app says why in one line.
    Failed,
}

/// How a state line reads: what runs on the PC in full ink, what stays here muted, what needs a look warm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Weight {
    Quiet,
    Full,
    Warn,
}

/// What a row's one button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// Also after it failed: the state line says why, and the same button tries again.
    Use,
    GiveBack,
    /// A device that would come along, not any more.
    Keep,
}

/// Whether the list has the device: one that stays only while it would come along all the same, as a
/// model marked in an older version does, or while the PC has it.
pub fn listed(way: Way, answers: Answers, stand: Stand) -> bool {
    way != Way::Stays
        || (answers.along && !answers.keep)
        || answers.once
        || matches!(stand, Stand::OnItsWay | Stand::OnPc | Stand::Waiting)
}

/// How a device's row reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Row {
    pub state: State,
    pub weight: Weight,
    pub act: Option<Act>,
}

/// The row of a device on `way` that was answered about with `answers` and stands at `stand`. `playing`:
/// during a stream, where a device that is still here can go to the PC now, whatever it does next time.
pub fn row(way: Way, answers: Answers, stand: Stand, playing: bool) -> Row {
    let (state, weight, act) = match stand {
        Stand::OnPc => (State::OnPc, Weight::Full, Some(Act::GiveBack)),
        Stand::OnItsWay => (State::OnItsWay, Weight::Quiet, Some(Act::GiveBack)),
        Stand::Waiting => (State::Waiting, Weight::Warn, Some(Act::GiveBack)),
        Stand::Failed if way == Way::Stays => (State::Failed, Weight::Warn, Some(Act::Keep)),
        Stand::Failed => (State::Failed, Weight::Warn, Some(Act::Use)),
        Stand::Here if playing && way != Way::Stays && (answers.along || answers.once) => {
            (State::StaysHere, Weight::Quiet, Some(Act::Use))
        }
        Stand::Here if answers.along && !answers.keep => {
            (State::ComesAlong, Weight::Full, Some(Act::Keep))
        }
        Stand::Here if answers.once => (State::ComesOnce, Weight::Full, Some(Act::Keep)),
        Stand::Here => match way {
            Way::Ask | Way::List => (State::StaysHere, Weight::Quiet, Some(Act::Use)),
            Way::Stream => (State::InStream, Weight::Quiet, None),
            Way::Behind | Way::Stays => (State::StaysHere, Weight::Quiet, None),
        },
    };
    Row { state, weight, act }
}

/// Whether a device that was just plugged in gets the question. `ask` is the setting "Ask about USB
/// devices"; `takes` whether the PC it would ask about takes USB devices, now or after its one step.
pub fn asks(way: Way, answers: Answers, ask: bool, takes: bool) -> bool {
    ask && takes && way == Way::Ask && answers == Answers::default()
}

/// Whether the PC in this state can be asked about: it takes USB devices, or will after a step somebody
/// can do. A PC that does not tell is an older one, which keeps the way it always had.
pub fn takes(state: Option<rubylight_native_api::usb::UsbHostState>) -> bool {
    use rubylight_native_api::usb::UsbHostState::*;
    matches!(
        state,
        Some(Ready | NeedsSetup | SettingUp | NeedsRestart | NeedsAdministrator)
    )
}

/// Takes an answer about the model `key` into the lists of who comes along, who does so with the next
/// stream only, and who stays. Play gear is remembered either way; everything else goes once, and "Keep
/// here" only takes it off again. Without "Automatic USB forwarding" (`automatic`) every yes is for the
/// next stream, and what was to come along by itself is so again once that is back on.
pub fn answer(
    kind: Kind,
    key: &str,
    yes: bool,
    automatic: bool,
    along: &mut Vec<String>,
    once: &mut Vec<String>,
    keep: &mut Vec<String>,
) {
    let was_along = along.iter().any(|k| k == key);
    if automatic || !yes {
        along.retain(|k| k != key);
    }
    for list in [&mut *once, &mut *keep] {
        list.retain(|k| k != key);
    }
    let into = match (yes, kind.remembers()) {
        (true, remembers) if automatic && (remembers || was_along) => along,
        (true, _) => once,
        (false, true) => keep,
        (false, false) => return,
    };
    into.push(key.to_owned());
}

/// What the lists say about the model `key`.
pub fn answers(key: &str, along: &[String], once: &[String], keep: &[String]) -> Answers {
    let has = |list: &[String]| list.iter().any(|k| k == key);
    Answers {
        along: has(along),
        once: has(once),
        keep: has(keep),
    }
}

/// What a model is remembered by, so that an answer counts on any port.
pub fn key(vid: u16, pid: u16) -> String {
    format!("{vid:04x}:{pid:04x}")
}

/// Which plugged-in devices still get their question: each once, after it has stayed
/// [`SETTLED_MS`], and again only when it was unplugged in between.
#[derive(Clone, Debug, Default)]
pub struct Arrivals {
    /// Where the device sits, its model, since when, and whether its question was up.
    seen: Vec<(String, String, u64, bool)>,
}

impl Arrivals {
    /// Takes in what is plugged in at `now_ms` as `(where it sits, model)`.
    pub fn look<'a>(&mut self, now_ms: u64, plugged: impl IntoIterator<Item = (&'a str, &'a str)>) {
        let before = std::mem::take(&mut self.seen);
        self.seen = plugged
            .into_iter()
            .map(|(at, model)| {
                let known = before.iter().find(|s| s.0 == at && s.1 == model);
                let (since, asked) = known.map_or((now_ms, false), |s| (s.2, s.3));
                (at.to_owned(), model.to_owned(), since, asked)
            })
            .collect();
    }

    /// Whether the device at `at` may be asked about now.
    pub fn ready(&self, now_ms: u64, at: &str) -> bool {
        self.seen
            .iter()
            .any(|s| s.0 == at && !s.3 && now_ms.saturating_sub(s.2) >= SETTLED_MS)
    }

    /// The question about it is up, or was: it does not come back while the device stays.
    pub fn asked(&mut self, at: &str) {
        for seen in self.seen.iter_mut().filter(|s| s.0 == at) {
            seen.3 = true;
        }
    }
}

/// Whether the question takes a press: only one that began after the card had stood still for
/// [`CARD_STILL_MS`]. A finger that was already down when the card came up, or when the window was
/// folded or turned under it, answers nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stillness {
    since: Option<u64>,
    shape: (i32, i32),
}

impl Stillness {
    /// The card was drawn at `now_ms` in a window of this size.
    pub fn drawn(&mut self, now_ms: u64, shape: (i32, i32)) {
        if self.since.is_none() || self.shape != shape {
            *self = Self {
                since: Some(now_ms),
                shape,
            };
        }
    }

    /// Whether a press that began at `at_ms` counts.
    pub fn takes(&self, at_ms: u64) -> bool {
        self.since
            .is_some_and(|since| at_ms >= since.saturating_add(CARD_STILL_MS))
    }

    /// How long until presses count, for the next frame.
    pub fn left(&self, now_ms: u64) -> u64 {
        self.since.map_or(CARD_STILL_MS, |since| {
            (since + CARD_STILL_MS).saturating_sub(now_ms)
        })
    }
}

#[cfg(test)]
mod tests;
