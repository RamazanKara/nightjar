//! Generated frames in the stream menu, the same on every client: Lossless Scaling on the PC
//! shows frames of its own between the game's (`docs/native-api.md`, "Generated frames").
//! The PC decides and does it; this only says what the menu offers and words it in the player's
//! language. Each [`Words`] has a `key` naming Android's `frame_generation_<key>` string and the
//! English desktop Nightjar translates with `tr`.
use crate::quick_suspend::Words;
use rubylight_native_api::frame_generation::{
    BASE_FPS, FrameGenerationReason as Reason, FrameGenerationState as State,
    FrameGenerationStatus as Status,
};

const fn w(key: &'static str, en: &'static str) -> Words {
    Words { key, en }
}

/// The PC switch label (kept for compatibility).
pub const TITLE: Words = w("title", "Frame generation on the PC");
/// The unified stream menu entry heading.
pub const MENU_TITLE: Words = w("menu_title", "Frame generation");
/// Unified choice: generated frames on the player's own device.
pub const SOURCE_DEVICE: Words = w("source_device", "This device");
/// Unified choice: Lossless Scaling on the PC.
pub const SOURCE_PC: Words = w("source_pc", "The PC");
/// Dual-on warning when both this device and the PC are generating frames.
pub const BOTH: Words = w(
    "both",
    "The PC generates frames too. Small errors add up, so one of the two is usually enough.",
);
/// The base rates' heading.
pub const BASE: Words = w("base", "Game frame rate");
/// The base rate that follows the target, with [`half`].
pub const HALF: Words = w("half", "Half of the stream ({} fps)");
/// What the base rate is for.
pub const BASE_HINT: Words = w(
    "base_hint",
    "The PC holds the game at this frame rate. Lossless Scaling fills in the rest.",
);
/// The device may look but not change it.
pub const NOT_ALLOWED: Words = w(
    "not_allowed",
    "To change this, allow Host control for this device in the Rubylight console.",
);
const OFF: Words = w("off", "Off");
const STARTING: Words = w("starting", "Lossless Scaling starts on the PC…");
/// With the frame rate generated up to.
const ON: Words = w("on", "Up to {} fps with Lossless Scaling");
const NEXT_START: Words = w("next_start", "Applies the next time the game starts");
const FAILED: Words = w(
    "failed",
    "Lossless Scaling isn’t running on the PC, so generated frames are off.",
);
const NEVER_OPENED: Words = w(
    "never_opened",
    "Open Lossless Scaling once on the PC, then try again.",
);
const NO_HOTKEY: Words = w(
    "no_hotkey",
    "Set a hotkey in Lossless Scaling on the PC first.",
);
const CLOSED: Words = w("closed", "It closed on the PC.");
const NOT_IN_FRONT: Words = w("not_in_front", "The game has to be in front on the PC.");

/// Beside the switch before it is turned on, where [`replaces`] says so.
pub const REPLACES: Words = w(
    "replaces",
    "The game is set to generate its own frames. Turning this on replaces that until you turn it off again.",
);

/// Every text, for the clients' tests.
pub const WORDS: [Words; 19] = [
    TITLE,
    MENU_TITLE,
    SOURCE_DEVICE,
    SOURCE_PC,
    BOTH,
    BASE,
    HALF,
    BASE_HINT,
    NOT_ALLOWED,
    OFF,
    STARTING,
    ON,
    NEXT_START,
    FAILED,
    NEVER_OPENED,
    NO_HOTKEY,
    CLOSED,
    NOT_IN_FRONT,
    REPLACES,
];

/// Which side generates frames in the unified stream-menu entry, in menu order (`Off`,
/// `This device`, `The PC`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Off,
    Device,
    Pc,
}

/// The unified Frame generation choices offered by a stream: always `Off`, then `This device`
/// (above `The PC`) when the client can generate frames on this stream, then `The PC` when the
/// host offers Lossless Scaling for the running game.
pub fn sources(device_offered: bool, pc_offered: bool) -> Vec<Source> {
    let mut offered = Vec::with_capacity(3);
    offered.push(Source::Off);
    if device_offered {
        offered.push(Source::Device);
    }
    if pc_offered {
        offered.push(Source::Pc);
    }
    offered
}

/// Which source stands selected in the unified entry. When both are active simultaneously (for
/// example enabled externally on the PC), returns `Source::Device` so device controls stay
/// reachable while [`both_on`] keeps the dual-on warning visible.
pub fn active_source(device_on: bool, pc_on: bool) -> Source {
    match (device_on, pc_on) {
        (true, _) => Source::Device,
        (false, true) => Source::Pc,
        (false, false) => Source::Off,
    }
}

/// Whether both this device and the PC are generating frames at the same time.
pub fn both_on(device_on: bool, pc_on: bool) -> bool {
    device_on && pc_on
}

/// The label for a unified [`Source`] choice.
pub fn source_label(source: Source) -> Words {
    match source {
        Source::Off => OFF,
        Source::Device => SOURCE_DEVICE,
        Source::Pc => SOURCE_PC,
    }
}

/// The base rates games are locked to or people choose, slowest first.
const BASES: [u32; 11] = [30, 40, 45, 48, 50, 60, 72, 80, 90, 100, 120];

/// Whether the menu has the switch: not for a stream without a game to generate frames for, and
/// not for a state of a later PC that this version cannot name.
pub fn shown(status: &Status) -> bool {
    !matches!(status.state, State::Unavailable | State::Unknown)
}

/// Whether the switch stands at on.
pub fn is_on(status: &Status) -> bool {
    matches!(status.state, State::Starting | State::On | State::NextStart)
}

/// The line under the switch.
pub fn note(status: &Status) -> Words {
    match status.state {
        State::Starting => STARTING,
        State::On => ON,
        State::NextStart => NEXT_START,
        State::Failed => FAILED,
        State::Off | State::Unavailable | State::Unknown => OFF,
    }
}

/// The line after [`note`] that says why Lossless Scaling does not run, and with that what to do.
/// None where the PC has nothing to say that would help.
pub fn why(status: &Status) -> Option<Words> {
    let reason = status.reason.filter(|_| status.state == State::Failed)?;
    match reason {
        Reason::NeverOpened => Some(NEVER_OPENED),
        Reason::NoHotkey => Some(NO_HOTKEY),
        Reason::Closed => Some(CLOSED),
        Reason::NotInFront => Some(NOT_IN_FRONT),
        Reason::NotStarted => None,
    }
}

/// Whether turning the switch on would replace the game's own generated frames: [`REPLACES`] says
/// it before that happens, to whoever could do it.
pub fn replaces(status: &Status) -> bool {
    status.replaces_game_frames && status.can_change && !is_on(status)
}

/// The base rates to choose from, `None` for half the target, and empty where there is nothing to
/// choose. Only rates below the target, which leaves something to generate, and the one the PC
/// holds now, whatever it is.
pub fn bases(status: &Status) -> Vec<Option<u32>> {
    if !is_on(status) || !status.holds_base {
        return Vec::new();
    }
    let mut rates: Vec<u32> = BASES
        .into_iter()
        .filter(|fps| *fps < status.target_fps)
        .chain(status.base_fps)
        .collect();
    rates.sort_unstable();
    rates.dedup();
    std::iter::once(None)
        .chain(rates.into_iter().map(Some))
        .collect()
}

/// Half of what is generated up to, as [`HALF`] names it.
pub fn half(status: &Status) -> String {
    let whole = status.target_fps / 2;
    if status.target_fps.is_multiple_of(2) {
        whole.to_string()
    } else {
        format!("{whole}.5")
    }
}

/// Whether the PC takes `base_fps`.
pub fn accepts(base_fps: Option<u32>) -> bool {
    base_fps.is_none_or(|fps| BASE_FPS.contains(&fps))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: State, target_fps: u32, base_fps: Option<u32>) -> Status {
        Status {
            state,
            enabled: true,
            base_fps,
            target_fps,
            holds_base: true,
            replaces_game_frames: false,
            can_change: true,
            reason: None,
            app: "Game".into(),
        }
    }

    #[test]
    fn the_switch_shows_only_where_a_game_can_take_generated_frames() {
        for (state, seen, on) in [
            (State::Unavailable, false, false),
            (State::Unknown, false, false),
            (State::Off, true, false),
            (State::Starting, true, true),
            (State::On, true, true),
            (State::NextStart, true, true),
            // The PC may still hold the choice for the game's next start; now nothing runs.
            (State::Failed, true, false),
        ] {
            let status = status(state, 120, None);
            assert_eq!((shown(&status), is_on(&status)), (seen, on), "{state:?}");
        }
        assert_eq!(
            note(&status(State::NextStart, 120, None)).en,
            "Applies the next time the game starts"
        );
    }

    #[test]
    fn a_failure_says_what_to_do_where_something_helps() {
        for (reason, words) in [
            (Reason::NeverOpened, Some("never_opened")),
            (Reason::NoHotkey, Some("no_hotkey")),
            (Reason::Closed, Some("closed")),
            (Reason::NotInFront, Some("not_in_front")),
            (Reason::NotStarted, None),
        ] {
            let mut failed = status(State::Failed, 120, None);
            failed.reason = Some(reason);
            assert_eq!(why(&failed).map(|words| words.key), words, "{reason:?}");
            failed.state = State::On;
            assert_eq!(why(&failed), None, "{reason:?}");
        }
        assert_eq!(why(&status(State::Failed, 120, None)), None);
    }

    #[test]
    fn replacing_the_games_own_frames_is_said_before_it_happens_and_only_then() {
        for (state, said) in [
            (State::Off, true),
            (State::Failed, true),
            (State::Starting, false),
            (State::On, false),
            (State::NextStart, false),
        ] {
            let mut status = status(state, 120, None);
            assert!(!replaces(&status), "{state:?}");
            status.replaces_game_frames = true;
            assert_eq!(replaces(&status), said, "{state:?}");
            status.can_change = false;
            assert!(!replaces(&status), "{state:?}");
        }
    }

    #[test]
    fn a_game_locked_to_sixty_can_be_held_there_in_any_stream() {
        for (target, last) in [(90, 80), (120, 100), (165, 120)] {
            let offered = bases(&status(State::On, target, None));
            assert_eq!(offered[0], None, "half comes first");
            assert!(offered.contains(&Some(60)), "{target}");
            assert_eq!(offered.last(), Some(&Some(last)), "{target}");
            assert!(offered.iter().all(|base| accepts(*base)));
        }
        assert_eq!(half(&status(State::On, 120, None)), "60");
        assert_eq!(half(&status(State::On, 165, None)), "82.5");
        // Nothing to generate below the slowest rate, and no rate at or above the target.
        assert_eq!(bases(&status(State::On, 30, None)), [None]);
        // The console's own rate stays in the list.
        let own = bases(&status(State::On, 60, Some(57)));
        assert_eq!(
            own,
            [
                None,
                Some(30),
                Some(40),
                Some(45),
                Some(48),
                Some(50),
                Some(57)
            ]
        );
        assert_eq!(
            bases(&status(State::On, 90, Some(60)))
                .iter()
                .filter(|b| **b == Some(60))
                .count(),
            1
        );
    }

    #[test]
    fn a_pc_that_cannot_hold_a_frame_rate_offers_none() {
        let mut without = status(State::On, 120, None);
        without.holds_base = false;
        assert!(bases(&without).is_empty());
        assert!(bases(&status(State::Off, 120, None)).is_empty());
        assert!(!accepts(Some(9)) && !accepts(Some(481)) && accepts(None));
    }

    #[test]
    fn every_text_has_a_key_of_its_own() {
        let keys: std::collections::BTreeSet<_> = WORDS.iter().map(|w| w.key).collect();
        assert_eq!(keys.len(), WORDS.len());
    }

    #[test]
    fn unified_sources_put_this_device_above_the_pc_and_gate_the_pc() {
        assert_eq!(sources(false, false), [Source::Off]);
        assert_eq!(sources(true, false), [Source::Off, Source::Device]);
        assert_eq!(sources(false, true), [Source::Off, Source::Pc]);
        assert_eq!(
            sources(true, true),
            [Source::Off, Source::Device, Source::Pc]
        );
        assert_eq!(source_label(Source::Off).en, "Off");
        assert_eq!(source_label(Source::Device).en, "This device");
        assert_eq!(source_label(Source::Pc).en, "The PC");
    }

    #[test]
    fn unified_active_source_and_dual_on_warning() {
        assert_eq!(active_source(false, false), Source::Off);
        assert!(!both_on(false, false));
        assert_eq!(active_source(true, false), Source::Device);
        assert!(!both_on(true, false));
        assert_eq!(active_source(false, true), Source::Pc);
        assert!(!both_on(false, true));
        assert_eq!(active_source(true, true), Source::Device);
        assert!(both_on(true, true));
    }
}
