//! Settings that show as one choice but are saved as two switches, so earlier versions and every
//! saved layer (a PC's, a game's, a profile's) keep reading them, as "Controllers" is
//! (`controllers`). Each choice reads a saved pair the way the stream used it before the two rows
//! became one, so nothing a user saved changes behaviour. Both clients list the choices in the
//! order of `ALL`; Android mirrors each in a `*Choice` class of its own.

/// "Back button": what a controller's or handheld's Back does. Saved as "Back opens the stream
/// menu" (desktop `back_opens_menu`, Android `checkbox_back_opens_menu`) and "Back button as
/// Guide" (`back_as_guide`, `checkbox_back_as_guide`). With both on the menu won, on both clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackButton {
    /// Back goes to the PC as Back.
    Back,
    /// Back opens the stream menu and never reaches the PC.
    StreamMenu,
    /// Back goes to the PC as Guide.
    Guide,
}

impl BackButton {
    pub const ALL: [Self; 3] = [Self::Back, Self::StreamMenu, Self::Guide];

    pub fn from_saved(opens_menu: bool, as_guide: bool) -> Self {
        if opens_menu {
            Self::StreamMenu
        } else if as_guide {
            Self::Guide
        } else {
            Self::Back
        }
    }

    /// The two switches to save: opens the menu, as Guide.
    pub fn to_saved(self) -> (bool, bool) {
        (self == Self::StreamMenu, self == Self::Guide)
    }
}

/// "Send system keys": whether Alt+Tab, the Windows key and similar go to the PC. Saved as "Send
/// system keys" (desktop `capture_system_keys`, Android `checkbox_capture_system_keys`) and
/// "System keys only in full screen" (`system_keys_fullscreen_only`), which only counted while the
/// first was on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemKeys {
    /// They stay with this device.
    Off,
    /// They go to the PC.
    Always,
    /// They go to the PC in full screen and stay with this device in a window.
    FullScreen,
}

impl SystemKeys {
    pub const ALL: [Self; 3] = [Self::Off, Self::Always, Self::FullScreen];

    pub fn from_saved(send: bool, full_screen_only: bool) -> Self {
        match (send, full_screen_only) {
            (false, _) => Self::Off,
            (true, false) => Self::Always,
            (true, true) => Self::FullScreen,
        }
    }

    /// The two switches to save: send, only in full screen.
    pub fn to_saved(self) -> (bool, bool) {
        (self != Self::Off, self == Self::FullScreen)
    }
}

/// "Keep streaming when the network changes": whether a running stream follows this device to a
/// new network, and onto a metered one (mobile data, a hotspot). Saved as client roaming (desktop
/// `client_roaming`, Android `checkbox_client_roaming`) and "Continue on mobile data"
/// (`roaming_metered`), which only counted while roaming was on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Roaming {
    /// The stream waits for its old network.
    Off,
    /// The stream moves to a new network unless it is metered.
    NotMetered,
    /// The stream moves to any network, metered ones too.
    AnyNetwork,
}

impl Roaming {
    pub const ALL: [Self; 3] = [Self::Off, Self::NotMetered, Self::AnyNetwork];

    pub fn from_saved(roaming: bool, metered: bool) -> Self {
        match (roaming, metered) {
            (false, _) => Self::Off,
            (true, false) => Self::NotMetered,
            (true, true) => Self::AnyNetwork,
        }
    }

    /// The two switches to save: roaming, onto metered networks.
    pub fn to_saved(self) -> (bool, bool) {
        (self != Self::Off, self == Self::AnyNetwork)
    }
}

/// "Where the sound plays": whether game sound plays on this device, on both this device and the
/// PC, or only on the PC. Saved as "Keep PC audio playing" (desktop `play_audio_on_host`, Android
/// `checkbox_host_audio`) and "Mute audio" (`mute_audio`, `checkbox_mute_audio`), so earlier
/// versions and every saved layer (a PC's, a game's, a profile's) keep reading both switches.
/// Saved silence (`(false, true)`) is preserved as [`Self::Muted`] until the player chooses one of
/// the three destinations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundDestination {
    /// Sound plays on this device only: `(false, false)`.
    ThisDevice,
    /// Sound plays on both this device and the PC: `(true, false)`.
    Both,
    /// Sound plays on the PC only (muted on this device): `(true, true)`.
    Pc,
    /// Earlier versions' saved silence (`(false, true)`), kept until changed.
    Muted,
}

impl SoundDestination {
    /// The three choices offered in the row, in display order.
    pub const ALL: [Self; 3] = [Self::ThisDevice, Self::Both, Self::Pc];
    /// The two choices offered on a TV without local mute (`webOS`).
    pub const TV: [Self; 2] = [Self::ThisDevice, Self::Both];

    /// Reads the saved pair `(play_audio_on_host, mute_audio)`.
    pub fn from_saved(play_on_pc: bool, mute_device: bool) -> Self {
        match (play_on_pc, mute_device) {
            (false, false) => Self::ThisDevice,
            (true, false) => Self::Both,
            (true, true) => Self::Pc,
            (false, true) => Self::Muted,
        }
    }

    /// The two switches to save: `(play_audio_on_host, mute_audio)`.
    pub fn to_saved(self) -> (bool, bool) {
        match self {
            Self::ThisDevice => (false, false),
            Self::Both => (true, false),
            Self::Pc => (true, true),
            Self::Muted => (false, true),
        }
    }

    /// Index in [`Self::ALL`], or `None` for preserved [`Self::Muted`].
    pub fn segment_index(self) -> Option<usize> {
        match self {
            Self::ThisDevice => Some(0),
            Self::Both => Some(1),
            Self::Pc => Some(2),
            Self::Muted => None,
        }
    }

    /// Where sound actually plays when the PC forces PC audio (`play_audio_on_pc = true`).
    pub fn with_host_requirement(self, host_forces_pc_audio: bool) -> Self {
        if !host_forces_pc_audio {
            return self;
        }
        match self {
            Self::ThisDevice | Self::Both => Self::Both,
            Self::Pc | Self::Muted => Self::Pc,
        }
    }

    /// Resolves the saved pair after layering a profile's optional overrides over the main
    /// settings, matching desktop and Android override semantics (`Some` wins, `None` inherits).
    pub fn from_layers(
        main: (bool, bool),
        profile: (Option<bool>, Option<bool>),
    ) -> Self {
        Self::from_saved(profile.0.unwrap_or(main.0), profile.1.unwrap_or(main.1))
    }
}

/// "Lower bitrate", the one adaptive bitrate setting: whether this stream's bitrate drops while
/// the connection struggles, and from what. Saved as `lower_bitrate` (`pc`, `sooner`, `keep`) on
/// both apps. Earlier versions saved it as three switches: "Lower bitrate when the network is busy"
/// (desktop `adaptive_bitrate`, Android `adaptive_bitrate`), "Lower bitrate when frames are lost"
/// (`client_hint_bitrate`, Android `checkbox_rate_change_bitrate`) and "Never: keep my bitrate"
/// (`keep_bitrate` on both); [`LowerBitrate::from_saved`] reads them once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LowerBitrate {
    /// The PC lowers it when frames are lost that it cannot repair, and raises it again after.
    #[default]
    #[serde(rename = "pc")]
    Off,
    /// This device lowers it as soon as frames go missing, on a PC that takes its rate changes;
    /// elsewhere this device lowers it while the connection falls behind.
    #[serde(rename = "sooner")]
    WhenFramesLost,
    /// This stream keeps the bitrate it was set to: the device sends it to the PC, which stops
    /// lowering it, and this device's own lowering is off.
    #[serde(rename = "keep")]
    Keep,
}

impl LowerBitrate {
    /// The row's order.
    pub const ALL: [Self; 3] = [Self::Off, Self::WhenFramesLost, Self::Keep];

    /// The choice the three switches of earlier versions made: Never won; either of the others on
    /// lowered the bitrate before the PC did ("When the network is busy" alone, an earlier choice,
    /// is "Lower it sooner" now); otherwise the PC decided.
    pub fn from_saved(when_busy: bool, when_lost: bool, keep: bool) -> Self {
        match (keep, when_busy || when_lost) {
            (true, _) => Self::Keep,
            (false, true) => Self::WhenFramesLost,
            (false, false) => Self::Off,
        }
    }

    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "pc",
            Self::WhenFramesLost => "sooner",
            Self::Keep => "keep",
        }
    }

    /// Whether this device's busy-network controller runs, on a PC that takes no rate changes.
    pub fn busy_controller(self) -> bool {
        self == Self::WhenFramesLost
    }

    /// Whether this device steers the bitrate from its own loss over rate changes.
    pub fn client_hints(self) -> bool {
        self == Self::WhenFramesLost
    }

    /// Whether the stream keeps its bitrate ("Never: keep my bitrate").
    pub fn keeps(self) -> bool {
        self == Self::Keep
    }
}

/// The Bitrate row reads the target and the adjustment policy together. The saved
/// pair remains authoritative, including combinations made by earlier versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitrateMode {
    Auto,
    Sooner,
    Manual,
    /// A valid existing combination outside the three choices. Viewing it changes nothing.
    Custom,
}

impl BitrateMode {
    /// Zero is a computed target that follows the stream's resolution, rate and codec.
    pub fn from_saved(target_kbps: u32, lower: LowerBitrate) -> Self {
        match (target_kbps, lower) {
            (0, LowerBitrate::Off) => Self::Auto,
            (0, LowerBitrate::WhenFramesLost) => Self::Sooner,
            (1.., LowerBitrate::Keep) => Self::Manual,
            _ => Self::Custom,
        }
    }

    /// The Android picker uses these names to display the same choices as desktop.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "AUTO",
            Self::Sooner => "SOONER",
            Self::Manual => "MANUAL",
            Self::Custom => "CUSTOM",
        }
    }

    /// Only a deliberate selection produces a new pair. Manual needs an actual rate.
    pub fn settings(self, manual_kbps: u32) -> Option<(u32, LowerBitrate)> {
        match self {
            Self::Auto => Some((0, LowerBitrate::Off)),
            Self::Sooner => Some((0, LowerBitrate::WhenFramesLost)),
            Self::Manual if manual_kbps > 0 => Some((manual_kbps, LowerBitrate::Keep)),
            Self::Manual | Self::Custom => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_modes_keep_all_six_pairs_distinct_from_a_new_selection() {
        use BitrateMode::{Auto, Custom, Manual, Sooner};
        use LowerBitrate::{Keep, Off, WhenFramesLost};
        for (rate, policy, mode, name) in [
            (0, Off, Auto, "AUTO"),
            (0, WhenFramesLost, Sooner, "SOONER"),
            (0, Keep, Custom, "CUSTOM"),
            (23_456, Off, Custom, "CUSTOM"),
            (23_456, WhenFramesLost, Custom, "CUSTOM"),
            (23_456, Keep, Manual, "MANUAL"),
        ] {
            let shown = BitrateMode::from_saved(rate, policy);
            assert_eq!(shown, mode);
            assert_eq!(shown.as_str(), name);
            assert_eq!(
                shown.settings(23_456),
                (mode != Custom).then_some((rate, policy))
            );
        }
        assert_eq!(Manual.settings(0), None);
        assert_eq!(Manual.settings(7_500_001), Some((7_500_001, Keep)));
    }

    #[test]
    fn lower_bitrate_reads_every_saved_switch_combination() {
        for busy in [false, true] {
            for lost in [false, true] {
                for keep in [false, true] {
                    let expected = if keep {
                        LowerBitrate::Keep
                    } else if busy || lost {
                        LowerBitrate::WhenFramesLost
                    } else {
                        LowerBitrate::Off
                    };
                    assert_eq!(
                        LowerBitrate::from_saved(busy, lost, keep),
                        expected,
                        "{busy} {lost} {keep}"
                    );
                }
            }
        }
        assert_eq!(LowerBitrate::default(), LowerBitrate::Off);
    }

    #[test]
    fn lower_bitrate_drives_what_the_three_switches_did() {
        assert!(
            !LowerBitrate::Off.busy_controller()
                && !LowerBitrate::Off.client_hints()
                && !LowerBitrate::Off.keeps()
        );
        let sooner = LowerBitrate::WhenFramesLost;
        assert!(sooner.busy_controller() && sooner.client_hints() && !sooner.keeps());
        let keep = LowerBitrate::Keep;
        assert!(!keep.busy_controller() && !keep.client_hints() && keep.keeps());
        for choice in LowerBitrate::ALL {
            let json = serde_json::to_value(choice).unwrap();
            assert_eq!(json, serde_json::Value::from(choice.as_str()));
            assert_eq!(
                serde_json::from_value::<LowerBitrate>(json).unwrap(),
                choice
            );
        }
    }

    #[test]
    fn back_reads_as_the_stream_used_it() {
        assert_eq!(
            BackButton::from_saved(false, false),
            BackButton::Back,
            "both defaults"
        );
        assert_eq!(BackButton::from_saved(true, false), BackButton::StreamMenu);
        assert_eq!(BackButton::from_saved(false, true), BackButton::Guide);
        // The menu won over Guide (gamepad.rs, GameKeyboardInput.handlePhysicalBackMenuKey).
        assert_eq!(BackButton::from_saved(true, true), BackButton::StreamMenu);
    }

    #[test]
    fn system_keys_read_as_the_stream_used_them() {
        assert_eq!(
            SystemKeys::from_saved(true, false),
            SystemKeys::Always,
            "both defaults"
        );
        assert_eq!(SystemKeys::from_saved(true, true), SystemKeys::FullScreen);
        // Full screen only did nothing while the keys were not sent.
        assert_eq!(SystemKeys::from_saved(false, true), SystemKeys::Off);
        assert_eq!(SystemKeys::from_saved(false, false), SystemKeys::Off);
    }

    #[test]
    fn roaming_reads_as_the_stream_used_it() {
        assert_eq!(
            Roaming::from_saved(true, false),
            Roaming::NotMetered,
            "both defaults"
        );
        assert_eq!(Roaming::from_saved(true, true), Roaming::AnyNetwork);
        // Mobile data did nothing while roaming was off (roaming_config).
        assert_eq!(Roaming::from_saved(false, true), Roaming::Off);
        assert_eq!(Roaming::from_saved(false, false), Roaming::Off);
    }

    #[test]
    fn each_choice_saves_what_reads_back_as_it() {
        for choice in BackButton::ALL {
            let (a, b) = choice.to_saved();
            assert_eq!(BackButton::from_saved(a, b), choice);
        }
        for choice in SystemKeys::ALL {
            let (a, b) = choice.to_saved();
            assert_eq!(SystemKeys::from_saved(a, b), choice);
        }
        for choice in Roaming::ALL {
            let (a, b) = choice.to_saved();
            assert_eq!(Roaming::from_saved(a, b), choice);
        }
    }

    #[test]
    fn sound_destination_reads_all_four_saved_pairs_and_round_trips() {
        assert_eq!(
            SoundDestination::from_saved(false, false),
            SoundDestination::ThisDevice
        );
        assert_eq!(
            SoundDestination::from_saved(true, false),
            SoundDestination::Both
        );
        assert_eq!(
            SoundDestination::from_saved(true, true),
            SoundDestination::Pc
        );
        assert_eq!(
            SoundDestination::from_saved(false, true),
            SoundDestination::Muted
        );
        for choice in [
            SoundDestination::ThisDevice,
            SoundDestination::Both,
            SoundDestination::Pc,
            SoundDestination::Muted,
        ] {
            let (pc, muted) = choice.to_saved();
            assert_eq!(SoundDestination::from_saved(pc, muted), choice);
        }
        assert_eq!(SoundDestination::ThisDevice.segment_index(), Some(0));
        assert_eq!(SoundDestination::Both.segment_index(), Some(1));
        assert_eq!(SoundDestination::Pc.segment_index(), Some(2));
        assert_eq!(SoundDestination::Muted.segment_index(), None);
    }

    #[test]
    fn sound_destination_applies_profile_over_main_and_host_requirement() {
        // Profile overrides only the field(s) it sets; main supplies the rest.
        assert_eq!(
            SoundDestination::from_layers((false, false), (Some(true), None)),
            SoundDestination::Both
        );
        assert_eq!(
            SoundDestination::from_layers((false, false), (None, Some(true))),
            SoundDestination::Muted
        );
        assert_eq!(
            SoundDestination::from_layers((true, true), (Some(false), None)),
            SoundDestination::Muted
        );
        assert_eq!(
            SoundDestination::from_layers((true, false), (Some(true), Some(true))),
            SoundDestination::Pc
        );
        assert_eq!(
            SoundDestination::from_layers((true, true), (None, None)),
            SoundDestination::Pc
        );

        // When the PC forces PC audio, every choice includes the PC.
        assert_eq!(
            SoundDestination::ThisDevice.with_host_requirement(true),
            SoundDestination::Both
        );
        assert_eq!(
            SoundDestination::Both.with_host_requirement(true),
            SoundDestination::Both
        );
        assert_eq!(
            SoundDestination::Pc.with_host_requirement(true),
            SoundDestination::Pc
        );
        assert_eq!(
            SoundDestination::Muted.with_host_requirement(true),
            SoundDestination::Pc
        );
        assert_eq!(
            SoundDestination::ThisDevice.with_host_requirement(false),
            SoundDestination::ThisDevice
        );
    }
}
