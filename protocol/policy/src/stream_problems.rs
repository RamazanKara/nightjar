//! What the PC says is wrong with the running stream ([`HostProblem`], from `GET /stream/doctor`),
//! as the top of the Control Center's first page shows it. The apps keep warnings off the picture
//! by default, so this is where a player with no sound, a controller the game ignores or a picture
//! that stands still finds the reason and the way out. Shared by desktop and Android; each says a
//! problem in its own text for [`key`]. Nothing here acts: the page offers Reconnect where
//! [`reconnect_helps`].
//!
//! The colour problems of a game that switches HDR on through the graphics card's own interface
//! come with a remedy of the PC's ([`Colour`]): one button right at the text, then its Undo. The
//! Stream Doctor's card shows the same lines. A controller games can't see comes with one too
//! ([`pad`]), on this page only.

use rubylight_native_api::doctor::{ActiveTrial, DoctorSnapshot, HostProblem, RemedyId};

use crate::overlay::Health;

/// How long an answer counts: older problems may be over, so a page reopened later, or one whose
/// reads fail, says nothing.
pub const FRESH_MS: u64 = 10_000;
/// How often the open page reads the PC again.
pub const READ_EVERY_MS: u64 = 3_000;

/// What this device takes from the stream and gives it. A problem of a part it does not use is
/// none of the player's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    /// The stream's picture shows here.
    pub picture: bool,
    /// The stream's sound plays here.
    pub sound: bool,
    /// This device controls the PC.
    pub input: bool,
    /// A controller, connected or on the screen, plays through it.
    pub controller: bool,
}

/// The part of the stream a problem breaks: only the first problem of each is shown, as the others
/// follow from it or say the same.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Picture,
    Sound,
    Input,
    Place,
    /// A controller that works, as another type.
    PadType,
    /// An Xbox controller games can't see: another type is one press away ([`pad`]).
    XboxPad,
    Colour,
}

fn part(problem: HostProblem) -> Option<Part> {
    Some(match problem {
        HostProblem::PictureStopped | HostProblem::DisplayLost | HostProblem::WindowLost => {
            Part::Picture
        }
        HostProblem::SoundStopped
        | HostProblem::SoundUnavailable
        | HostProblem::AppSoundMissing
        | HostProblem::SoundNotConnected => Part::Sound,
        HostProblem::ControllerAdmin
        | HostProblem::ControllerRepair
        | HostProblem::ControllerDriver
        | HostProblem::ControllerUnseen
        | HostProblem::InputNotReady
        | HostProblem::InputBlocked
        | HostProblem::InputNotAllowed => Part::Input,
        HostProblem::GamesOnMonitor => Part::Place,
        HostProblem::XboxControllersFull | HostProblem::XboxStandIn => Part::PadType,
        HostProblem::XboxControllerUnseen => Part::XboxPad,
        HostProblem::HdrPictureUnlabelled | HostProblem::HdrNeedsRealDisplay => Part::Colour,
        HostProblem::Unknown => return None,
    })
}

/// Whether the problem is about the picture's colours: the stream plays, so it comes last.
fn of_colour(problem: HostProblem) -> bool {
    part(problem) == Some(Part::Colour)
}

/// The problems to show, in the PC's order, one of the picture's colours after the others.
pub fn shown(problems: &[HostProblem], uses: Uses) -> Vec<HostProblem> {
    let mut parts = Vec::new();
    let mut shown: Vec<_> = problems
        .iter()
        .copied()
        .filter(|&problem| {
            let Some(part) = part(problem) else {
                return false;
            };
            let used = match part {
                Part::Picture | Part::Place | Part::Colour => uses.picture,
                Part::Sound => uses.sound,
                Part::Input
                    if matches!(
                        problem,
                        HostProblem::ControllerDriver
                            | HostProblem::ControllerAdmin
                            | HostProblem::ControllerRepair
                            | HostProblem::ControllerUnseen
                    ) =>
                {
                    uses.controller
                }
                Part::Input => uses.input,
                Part::PadType | Part::XboxPad => uses.controller,
            };
            let first = used && !parts.contains(&part);
            if first {
                parts.push(part);
            }
            first
        })
        .collect();
    shown.sort_by_key(|&problem| of_colour(problem));
    shown
}

/// A remedy's button: apply it, or undo its trial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub remedy: RemedyId,
    pub undo: bool,
}

/// A line about the picture's colours or a controller's type, with the button that goes with it ([`Self::press`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Colour {
    /// The problem alone: there is no remedy for this device to press, so the text says what else
    /// helps.
    Plain(HostProblem),
    /// The picture looks like HDR10; the PC can read it as such.
    LooksLikeHdr10,
    /// The PC reads the picture as HDR10 for this stream.
    ReadAsHdr10,
    /// The PC can play the game on this HDR display from its next start.
    CanPlayOn(String),
    /// It can, once this device has the Host control permission.
    PlayOnNeedsHostControl(String),
    /// It can, but the choice is the device's that started the stream.
    PlayOnIsTheOwners(String),
    /// The PC plays the game on its HDR display from the game's next start.
    PlaysOnHdrDisplay,
    /// Games can't see the Xbox controller; the PC can give it a type they see.
    PadUnseen,
    /// It has that type for this stream.
    PadInstead,
    /// The PC's gamepad driver is too old for the type games see.
    PadNeedsSetup,
    /// All of Windows' places for such controllers are taken.
    PadsFull,
}

impl Colour {
    /// The line's name for the apps' texts.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Plain(problem) => key(*problem),
            Self::LooksLikeHdr10 => "looks_like_hdr10",
            Self::ReadAsHdr10 => "read_as_hdr10",
            Self::CanPlayOn(_) => "can_play_on",
            Self::PlayOnNeedsHostControl(_) => "play_on_needs_host_control",
            Self::PlayOnIsTheOwners(_) => "play_on_is_the_owners",
            Self::PlaysOnHdrDisplay => "plays_on_hdr_display",
            Self::PadUnseen => "pad_unseen",
            Self::PadInstead => "pad_instead",
            Self::PadNeedsSetup => "pad_needs_setup",
            Self::PadsFull => "pads_full",
        }
    }

    /// The display the line names.
    pub fn display(&self) -> Option<&str> {
        match self {
            Self::CanPlayOn(display)
            | Self::PlayOnNeedsHostControl(display)
            | Self::PlayOnIsTheOwners(display) => Some(display),
            Self::Plain(_)
            | Self::LooksLikeHdr10
            | Self::ReadAsHdr10
            | Self::PlaysOnHdrDisplay
            | Self::PadUnseen
            | Self::PadInstead
            | Self::PadNeedsSetup
            | Self::PadsFull => None,
        }
    }

    /// What the line's button does; None for a line without one.
    pub fn press(&self) -> Option<Press> {
        let (remedy, undo) = match self {
            Self::LooksLikeHdr10 => (RemedyId::Hdr10Picture, false),
            Self::ReadAsHdr10 => (RemedyId::Hdr10Picture, true),
            Self::CanPlayOn(_) => (RemedyId::HdrDisplay, false),
            Self::PlaysOnHdrDisplay => (RemedyId::HdrDisplay, true),
            Self::PadUnseen => (RemedyId::XinputPad, false),
            Self::PadInstead => (RemedyId::XinputPad, true),
            Self::Plain(_)
            | Self::PlayOnNeedsHostControl(_)
            | Self::PlayOnIsTheOwners(_)
            | Self::PadNeedsSetup
            | Self::PadsFull => {
                return None;
            }
        };
        Some(Press { remedy, undo })
    }
}

/// The PC's trial of `remedy` that may be undone.
pub fn undoable(snapshot: &DoctorSnapshot, remedy: RemedyId) -> Option<&ActiveTrial> {
    snapshot
        .active_trials
        .iter()
        .find(|trial| trial.remedy == remedy && trial.can_undo)
}

/// Whether this device may apply `remedy` now: it owns the stream and the PC lets it.
pub fn applies(snapshot: &DoctorSnapshot, remedy: RemedyId) -> bool {
    snapshot.caller_is_owner
        && snapshot
            .eligible_remedies
            .iter()
            .any(|eligible| eligible.id == remedy && eligible.configurable)
}

/// The lines about the picture's colours for a device that shows it: a remedy in force with its
/// Undo, which stays when the PC no longer sees the problem it solved, and the PC's first problem
/// without one.
pub fn colour(snapshot: &DoctorSnapshot) -> Vec<Colour> {
    let in_force = |remedy| undoable(snapshot, remedy).is_some();
    let mut lines = Vec::new();
    if snapshot.caller_is_owner {
        if in_force(RemedyId::Hdr10Picture) {
            lines.push(Colour::ReadAsHdr10);
        }
        if in_force(RemedyId::HdrDisplay) {
            lines.push(Colour::PlaysOnHdrDisplay);
        }
    }
    let open = snapshot.problems.iter().find_map(|&problem| match problem {
        HostProblem::HdrPictureUnlabelled if !in_force(RemedyId::Hdr10Picture) => {
            Some(if applies(snapshot, RemedyId::Hdr10Picture) {
                Colour::LooksLikeHdr10
            } else {
                Colour::Plain(problem)
            })
        }
        HostProblem::HdrNeedsRealDisplay if !in_force(RemedyId::HdrDisplay) => {
            Some(real_display(snapshot))
        }
        _ => None,
    });
    lines.extend(open);
    lines
}

/// The line about an Xbox controller games can't see, or about the type it has instead. Beside
/// that one, a further controller may have found no place for it.
fn pad(snapshot: &DoctorSnapshot) -> Vec<Colour> {
    let problem = HostProblem::XboxControllerUnseen;
    let unseen = snapshot.problems.contains(&problem);
    let instead = snapshot.caller_is_owner && undoable(snapshot, RemedyId::XinputPad).is_some();
    let refused = (snapshot.eligible_remedies.iter())
        .find(|eligible| eligible.id == RemedyId::XinputPad)
        .and_then(|eligible| eligible.reason.as_deref());
    let open = match refused {
        _ if !unseen => None,
        Some("xbox_controllers_full") => Some(Colour::PadsFull),
        _ if instead => None,
        Some("gamepad_driver_outdated") => Some(Colour::PadNeedsSetup),
        _ if applies(snapshot, RemedyId::XinputPad) => Some(Colour::PadUnseen),
        _ => Some(Colour::Plain(problem)),
    };
    instead
        .then_some(Colour::PadInstead)
        .into_iter()
        .chain(open)
        .collect()
}

/// The line for a game that offers HDR only on a real display.
fn real_display(snapshot: &DoctorSnapshot) -> Colour {
    let named = snapshot
        .eligible_remedies
        .iter()
        .find(|eligible| eligible.id == RemedyId::HdrDisplay)
        .and_then(|eligible| {
            let display = eligible.display.as_deref()?.trim();
            (!display.is_empty()).then(|| (eligible, display.to_owned()))
        });
    match named {
        Some((_, display)) if !snapshot.caller_is_owner => Colour::PlayOnIsTheOwners(display),
        Some((eligible, display)) if eligible.configurable => Colour::CanPlayOn(display),
        Some((eligible, display))
            if eligible.reason.as_deref() == Some("host_control_required") =>
        {
            Colour::PlayOnNeedsHostControl(display)
        }
        _ => Colour::Plain(HostProblem::HdrNeedsRealDisplay),
    }
}

/// What the page shows of one answer of the PC's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// The problems that say it all in their own text, first.
    pub problems: Vec<HostProblem>,
    /// The lines that may have a button, after them: a controller's type, then the picture's
    /// colours.
    pub colour: Vec<Colour>,
    /// The page offers a reconnect.
    pub reconnect: bool,
}

/// The page for `snapshot` on a device that uses `uses` of the stream.
pub fn page(snapshot: &DoctorSnapshot, uses: Uses) -> Page {
    let mut problems = shown(&snapshot.problems, uses);
    problems.retain(|&problem| !of_colour(problem) && problem != HostProblem::XboxControllerUnseen);
    let mut lines = Vec::new();
    if uses.controller {
        lines.extend(pad(snapshot));
    }
    if uses.picture {
        lines.extend(colour(snapshot));
    }
    Page {
        reconnect: reconnect_helps(&problems),
        problems,
        colour: lines,
    }
}

/// The problem's name for the apps' texts, as on the wire.
pub fn key(problem: HostProblem) -> &'static str {
    match problem {
        HostProblem::PictureStopped => "picture_stopped",
        HostProblem::DisplayLost => "display_lost",
        HostProblem::WindowLost => "window_lost",
        HostProblem::SoundStopped => "sound_stopped",
        HostProblem::SoundUnavailable => "sound_unavailable",
        HostProblem::AppSoundMissing => "app_sound_missing",
        HostProblem::SoundNotConnected => "sound_not_connected",
        HostProblem::ControllerAdmin => "controller_admin",
        HostProblem::ControllerRepair => "controller_repair",
        HostProblem::ControllerDriver => "controller_unavailable",
        HostProblem::ControllerUnseen => "controller_unseen",
        HostProblem::XboxControllerUnseen => "xbox_controller_unseen",
        HostProblem::InputNotReady => "input_not_ready",
        HostProblem::InputBlocked => "input_blocked",
        HostProblem::InputNotAllowed => "input_not_allowed",
        HostProblem::GamesOnMonitor => "games_on_monitor",
        HostProblem::XboxControllersFull => "xbox_controllers_full",
        HostProblem::XboxStandIn => "xbox_stand_in",
        HostProblem::HdrPictureUnlabelled => "hdr_picture_unlabelled",
        HostProblem::HdrNeedsRealDisplay => "hdr_needs_real_display",
        HostProblem::Unknown => "unknown",
    }
}

/// The PC says there is no picture to stream. The other problems leave the picture and the
/// connection alone.
pub fn picture_gone(shown: &[HostProblem]) -> bool {
    shown
        .iter()
        .any(|&problem| part(problem) == Some(Part::Picture))
}

/// The Control Center's light: how the stream is `measured`, but poor without a picture, whatever
/// was measured. A silent stream or a missing controller is no weak one.
pub fn light(measured: Health, shown: &[HostProblem]) -> Health {
    if picture_gone(shown) {
        Health::Poor
    } else {
        measured
    }
}

/// Whether the texts end in a reconnect, so the page offers one: all but a PC that is locked or
/// asks for permission, where the new stream would meet the same screen, a controller that plays as
/// another type, which it would again, and the picture's colours, which a new stream shows the same.
pub fn reconnect_helps(shown: &[HostProblem]) -> bool {
    shown.iter().any(|&problem| {
        !of_colour(problem)
            && !matches!(
                problem,
                HostProblem::InputBlocked
                    | HostProblem::ControllerAdmin
                    | HostProblem::XboxControllersFull
                    | HostProblem::XboxStandIn
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use HostProblem::*;
    use rubylight_native_api::doctor::EligibleRemedy;

    const PLAYER: Uses = Uses {
        picture: true,
        sound: true,
        input: true,
        controller: true,
    };

    #[test]
    fn controller_causes_only_reach_players_using_a_controller() {
        for problem in [ControllerAdmin, ControllerRepair, ControllerDriver] {
            assert!(
                shown(
                    &[problem],
                    Uses {
                        controller: false,
                        ..PLAYER
                    }
                )
                .is_empty()
            );
            assert_eq!(shown(&[problem], PLAYER), [problem]);
        }
        assert!(!reconnect_helps(&[ControllerAdmin]));
    }

    #[test]
    fn only_a_missing_picture_makes_the_light_poor() {
        for measured in [Health::Unknown, Health::Good, Health::Fair, Health::Poor] {
            for gone in [PictureStopped, DisplayLost, WindowLost] {
                assert_eq!(light(measured, &[SoundStopped, gone]), Health::Poor);
            }
            for note in [
                SoundStopped,
                SoundUnavailable,
                ControllerAdmin,
                InputBlocked,
                GamesOnMonitor,
                HdrPictureUnlabelled,
                Unknown,
            ] {
                assert_eq!(light(measured, &[note]), measured, "{note:?}");
            }
            assert_eq!(light(measured, &[]), measured);
        }
    }

    #[test]
    fn each_part_of_the_stream_is_named_once_with_its_first_problem() {
        let all = [
            PictureStopped,
            DisplayLost,
            SoundStopped,
            SoundUnavailable,
            ControllerDriver,
            InputNotAllowed,
            HdrNeedsRealDisplay,
            HdrPictureUnlabelled,
            GamesOnMonitor,
            Unknown,
        ];
        assert_eq!(
            shown(&all, PLAYER),
            [
                PictureStopped,
                SoundStopped,
                ControllerDriver,
                GamesOnMonitor,
                HdrNeedsRealDisplay
            ],
            "the colours last, wherever the PC names them"
        );
        assert!(shown(&[Unknown], PLAYER).is_empty());
        assert!(shown(&[], PLAYER).is_empty());
    }

    #[test]
    fn a_part_this_device_does_not_use_is_not_its_problem() {
        let keyboard_only = Uses {
            controller: false,
            ..PLAYER
        };
        assert_eq!(
            shown(&[ControllerDriver, InputNotAllowed], keyboard_only),
            [InputNotAllowed],
            "a missing controller driver hides nothing from a player without a controller"
        );
        let muted = Uses {
            sound: false,
            ..PLAYER
        };
        assert!(shown(&[SoundNotConnected], muted).is_empty());
        let controller_for_the_tv = Uses {
            picture: false,
            sound: false,
            ..PLAYER
        };
        assert_eq!(
            shown(
                &[
                    PictureStopped,
                    SoundStopped,
                    InputNotReady,
                    GamesOnMonitor,
                    HdrPictureUnlabelled
                ],
                controller_for_the_tv
            ),
            [InputNotReady]
        );
    }

    /// It says something else than a broken driver, so neither hides the other.
    #[test]
    fn a_fifth_xbox_controller_is_told_to_players_with_a_controller() {
        let problems = [ControllerDriver, XboxControllersFull];
        assert_eq!(shown(&problems, PLAYER), problems);
        let keyboard_only = Uses {
            controller: false,
            ..PLAYER
        };
        assert!(shown(&[XboxControllersFull], keyboard_only).is_empty());
    }

    #[test]
    fn a_reconnect_is_offered_unless_the_pc_waits_for_someone_to_sign_in() {
        assert!(!reconnect_helps(&[]));
        assert!(!reconnect_helps(&[InputBlocked]));
        assert!(!reconnect_helps(&[XboxControllersFull]));
        assert!(reconnect_helps(&[SoundStopped, InputBlocked]));
        assert!(!reconnect_helps(&[HdrPictureUnlabelled]));
        assert!(!reconnect_helps(&[InputBlocked, HdrNeedsRealDisplay]));
        assert!(reconnect_helps(&[HdrNeedsRealDisplay, SoundStopped]));
    }

    fn remedy(id: RemedyId, configurable: bool, reason: Option<&str>) -> EligibleRemedy {
        EligibleRemedy {
            id,
            configurable,
            target_kbps: None,
            display: (id == RemedyId::HdrDisplay).then(|| "Living room TV".into()),
            reason: reason.map(Into::into),
            message: None,
        }
    }

    fn trial(remedy: RemedyId, can_undo: bool) -> ActiveTrial {
        ActiveTrial {
            trial_id: "t-7".into(),
            remedy,
            applied_value: 1,
            previous_value: 0,
            can_undo,
        }
    }

    fn snapshot(
        problems: &[HostProblem],
        eligible_remedies: Vec<EligibleRemedy>,
        active_trials: Vec<ActiveTrial>,
    ) -> DoctorSnapshot {
        DoctorSnapshot {
            schema_version: 1,
            session_active: true,
            caller_is_owner: true,
            window_seconds: 30,
            encoder: None,
            host_stages: None,
            active_trials,
            eligible_remedies,
            problems: problems.to_vec(),
        }
    }

    const fn press(remedy: RemedyId, undo: bool) -> Option<Press> {
        Some(Press { remedy, undo })
    }

    #[test]
    fn an_unlabelled_hdr10_picture_is_read_as_one_and_back() {
        let id = RemedyId::Hdr10Picture;
        let offered = snapshot(
            &[HdrPictureUnlabelled],
            vec![remedy(id, true, None)],
            vec![],
        );
        assert_eq!(colour(&offered), [Colour::LooksLikeHdr10]);
        assert_eq!(Colour::LooksLikeHdr10.press(), press(id, false));
        // Read as HDR10 the problem is gone, or still named for a moment: Undo stays either way.
        let gone: &[HostProblem] = &[];
        for problems in [gone, &[HdrPictureUnlabelled]] {
            let trying = snapshot(problems, vec![], vec![trial(id, true)]);
            assert_eq!(colour(&trying), [Colour::ReadAsHdr10]);
        }
        assert_eq!(Colour::ReadAsHdr10.press(), press(id, true));
        // Something else changed it since: nothing to undo, and the problem counts again.
        let replaced = snapshot(&[HdrPictureUnlabelled], vec![], vec![trial(id, false)]);
        assert_eq!(colour(&replaced), [Colour::Plain(HdrPictureUnlabelled)]);
    }

    #[test]
    fn a_game_that_wants_a_real_display_gets_the_pcs_by_name() {
        let id = RemedyId::HdrDisplay;
        let tv = || "Living room TV".to_owned();
        let with = |eligible| colour(&snapshot(&[HdrNeedsRealDisplay], eligible, vec![]));
        let offered = Colour::CanPlayOn(tv());
        assert_eq!(offered.press(), press(id, false));
        assert_eq!(offered.display(), Some("Living room TV"));
        assert_eq!(with(vec![remedy(id, true, None)]), [offered]);
        let locked = Colour::PlayOnNeedsHostControl(tv());
        assert_eq!(locked.press(), None);
        assert_eq!(
            with(vec![remedy(id, false, Some("host_control_required"))]),
            [locked]
        );
        assert_eq!(with(vec![]), [Colour::Plain(HdrNeedsRealDisplay)]);
        assert_eq!(
            with(vec![EligibleRemedy {
                display: Some(" ".into()),
                ..remedy(id, true, None)
            }]),
            [Colour::Plain(HdrNeedsRealDisplay)],
            "a display without a name is not offered"
        );
        let saved = snapshot(&[HdrNeedsRealDisplay], vec![], vec![trial(id, true)]);
        assert_eq!(colour(&saved), [Colour::PlaysOnHdrDisplay]);
        assert_eq!(Colour::PlaysOnHdrDisplay.press(), press(id, true));
    }

    #[test]
    fn a_controller_games_cannot_see_gets_a_type_they_see_and_back() {
        let id = RemedyId::XinputPad;
        let lines = |snapshot: &DoctorSnapshot, uses| page(snapshot, uses).colour;
        let offered = snapshot(
            &[XboxControllerUnseen, HdrPictureUnlabelled],
            vec![remedy(id, true, None)],
            vec![],
        );
        assert_eq!(
            page(&offered, PLAYER),
            Page {
                problems: vec![],
                colour: vec![Colour::PadUnseen, Colour::Plain(HdrPictureUnlabelled)],
                reconnect: false,
            }
        );
        assert_eq!(Colour::PadUnseen.press(), press(id, false));
        assert_eq!(
            colour(&offered).len(),
            1,
            "the doctor's card is about the picture"
        );
        let keyboard_only = Uses {
            controller: false,
            ..PLAYER
        };
        assert_eq!(lines(&offered, keyboard_only).len(), 1);
        let trying = snapshot(&[], vec![], vec![trial(id, true)]);
        assert_eq!(lines(&trying, PLAYER), [Colour::PadInstead]);
        assert_eq!(Colour::PadInstead.press(), press(id, true));
        // A guest, or a PC whose player may not change it.
        let locked = snapshot(
            &[XboxControllerUnseen],
            vec![remedy(id, false, Some("not_owner"))],
            vec![],
        );
        assert_eq!(
            lines(&locked, PLAYER),
            [Colour::Plain(XboxControllerUnseen)]
        );
        // What the PC can't do now has no button, and its own way out.
        let refused = |reason, trials| {
            let remedies = vec![remedy(id, false, Some(reason))];
            snapshot(&[XboxControllerUnseen], remedies, trials)
        };
        let full = refused("xbox_controllers_full", vec![]);
        assert_eq!(lines(&full, PLAYER), [Colour::PadsFull]);
        let some = refused("xbox_controllers_full", vec![trial(id, true)]);
        assert_eq!(lines(&some, PLAYER), [Colour::PadInstead, Colour::PadsFull]);
        let older = refused("gamepad_driver_outdated", vec![]);
        assert_eq!(lines(&older, PLAYER), [Colour::PadNeedsSetup]);
        assert!(Colour::PadsFull.press().is_none() && Colour::PadNeedsSetup.press().is_none());
    }

    #[test]
    fn a_guest_reads_the_problem_without_a_button() {
        let guest = |problem, eligible, trials| DoctorSnapshot {
            caller_is_owner: false,
            ..snapshot(&[problem], eligible, trials)
        };
        let picture = remedy(RemedyId::Hdr10Picture, true, None);
        let display = remedy(RemedyId::HdrDisplay, false, Some("not_owner"));
        for (snapshot, line) in [
            (
                guest(HdrPictureUnlabelled, vec![picture], vec![]),
                Colour::Plain(HdrPictureUnlabelled),
            ),
            (
                guest(HdrNeedsRealDisplay, vec![display], vec![]),
                Colour::PlayOnIsTheOwners("Living room TV".into()),
            ),
        ] {
            assert_eq!(line.press(), None);
            assert_eq!(colour(&snapshot), [line]);
        }
        let trying = guest(
            HdrPictureUnlabelled,
            vec![],
            vec![trial(RemedyId::Hdr10Picture, true)],
        );
        assert!(colour(&trying).is_empty(), "the owner's to undo");
    }

    #[test]
    fn the_page_ends_with_the_colours_and_offers_no_reconnect_for_them() {
        let both = snapshot(
            &[HdrPictureUnlabelled, SoundStopped],
            vec![remedy(RemedyId::Hdr10Picture, true, None)],
            vec![],
        );
        assert_eq!(
            page(&both, PLAYER),
            Page {
                problems: vec![SoundStopped],
                colour: vec![Colour::LooksLikeHdr10],
                reconnect: true,
            }
        );
        let muted = Uses {
            sound: false,
            ..PLAYER
        };
        assert!(!page(&both, muted).reconnect);
        let no_picture = Uses {
            picture: false,
            ..PLAYER
        };
        assert!(page(&both, no_picture).colour.is_empty());
        assert_eq!(
            page(&snapshot(&[], vec![], vec![]), PLAYER),
            Page::default()
        );
    }

    #[test]
    fn the_keys_are_the_wire_names() {
        assert_eq!(
            serde_json::from_str::<HostProblem>(r#""controller_driver""#).unwrap(),
            ControllerDriver
        );
        for problem in [
            PictureStopped,
            DisplayLost,
            WindowLost,
            SoundStopped,
            SoundUnavailable,
            AppSoundMissing,
            SoundNotConnected,
            ControllerDriver,
            ControllerAdmin,
            ControllerRepair,
            ControllerUnseen,
            XboxControllerUnseen,
            XboxStandIn,
            InputNotReady,
            InputBlocked,
            InputNotAllowed,
            GamesOnMonitor,
            XboxControllersFull,
            HdrPictureUnlabelled,
            HdrNeedsRealDisplay,
            Unknown,
        ] {
            assert_eq!(serde_json::to_value(problem).unwrap(), key(problem));
        }
    }
}
