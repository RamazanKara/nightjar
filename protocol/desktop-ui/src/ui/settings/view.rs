//! Settings page view state, search matching, and Recommended simple-profile mapping.

use super::*;

/// The settings page's own state between frames.
#[derive(Default)]
pub(in crate::ui) struct SettingsView {
    /// Consecutive frames can request focus again after a dialog or a controller action.
    pub(super) last_main_frame: Option<u64>,
    /// The menu of who the settings are for is open, and what was chosen in it on which page:
    /// that page saves first (`enter_scope`).
    pub(super) scope_open: bool,
    /// Escape closed the menu: its control takes the focus back.
    pub(super) scope_refocus: bool,
    pub(super) scope_next: Option<(Screen, scope::Scope)>,
    /// The "…" button whose menu is open (`row_menu`), and one whose menu Escape closed.
    pub(super) row_menu: Option<Id>,
    pub(super) row_menu_left: Option<Id>,
    /// The edited profile, and the main settings search and "Customized only" that led to Profiles.
    pub(super) profile_editor: Option<(u64, String, bool)>,
    /// The section shown while not searching; empty for the first.
    pub(in crate::ui) section: &'static str,
    /// The Quick settings control that opened a detail section, until Back or a rail selection.
    pub(super) return_quick_row: Option<&'static str>,
    /// The search, as typed.
    pub(in crate::ui) query: String,
    /// "Customized only" is on: the rows are the settings changed from their defaults (on a PC's,
    /// game's or profile's page, those set there), from every section. It lasts as a search does.
    pub(in crate::ui) customized_only: bool,
    /// The rows that list has shown since it was turned on. One set back to its default stays until
    /// then, so it does not go from under the pointer or the focus.
    pub(super) customized_kept: Vec<&'static str>,
    /// The search the rows showed last frame: another one starts its results at the top.
    pub(super) shown_query: String,
    /// The rows the search found last frame, per section.
    pub(in crate::ui) found: [usize; SECTION_COUNT],
    /// Each section's fold is open (its "More … settings" chosen), persisted in
    /// `settings.json` (`settings_more_sections`, `nightjar#422`) just like Android remembers each
    /// section's fold across visits.
    pub(in crate::ui) more: [bool; SECTION_COUNT],
    /// The list's own fold is open ("More settings" chosen): Profiles and the sections of detail
    /// show under the simple ones. Only the user's own choice sets it, and it is kept in
    /// settings.json (`settings_more_open`) for the next start; a link or a search that shows a
    /// section behind the fold opens it for that visit alone (`rail_open`).
    pub(in crate::ui) rail_more: bool,
    /// The section the main settings last showed ("" before their first visit), and whether a
    /// PC's, game's or profile's settings showed since.
    pub(super) main_section: &'static str,
    pub(in crate::ui) from_layered: bool,
    /// Another section was opened: its rows start at the top.
    pub(in crate::ui) to_top: bool,
    /// Reset all (or Clear all on a PC's, game's or profile's settings) waits for its confirmation.
    pub(in crate::ui) confirm_reset: bool,
    /// Escape dismissed the inline confirmation. Return focus to the button that asked.
    pub(super) focus_reset: bool,
    /// A row changed the profile in use, which is not written yet (`profile_values`).
    pub(super) profile_changed: bool,
    /// Adding or removing an override can move the focused control on the next layout.
    pub(super) reveal_after_edit: Option<Id>,
    /// The search field had focus last frame, so Escape leaves it before it leaves the page.
    pub(super) search_focused: bool,
    /// The first row drawn takes focus next frame (the search field was left); with none drawn,
    /// the open section's entry does.
    pub(super) focus_rows: bool,
    /// Left was pressed last frame on this control in the rows, laid out there.
    pub(super) left_from: Option<(Id, Rect)>,
    /// The window has no room for the list beside the rows, as of the last frame, and there a
    /// section's page is open in place of the list.
    pub(in crate::ui) stacked: bool,
    pub(in crate::ui) page_open: bool,
    /// A game's page linked to the open section: Back returns there, not to the list.
    pub(in crate::ui) page_linked: bool,
    /// The rows the last frame drew, by id (a setting's first key, an action's name), each with
    /// whether it sits behind its section's fold.
    pub(in crate::ui) drawn: Vec<(&'static str, bool)>,
    /// The Reset and Keep buttons of those rows, each with its row's control, and the control that Up or
    /// Down just left (`keep_to_values`).
    pub(in crate::ui) actions: Vec<(Id, Id)>,
    pub(super) vertical_from: Option<Id>,
    /// The PC chosen for the main settings' Connection test and PyroWave frame pace, until
    /// Nightjar closes.
    pub(in crate::ui) test_pc: Option<u64>,
    /// The display's HDR state was read for this visit to Quick settings.
    pub(in crate::ui) hdr_probed: bool,
    /// Previewable rows whose visual details diagram is currently expanded.
    pub(in crate::ui) open_previews: Vec<&'static str>,
    /// The preset looked at and the way back from the one just applied.
    pub(in crate::ui) presets: preset_cards::PresetCards,
    /// The part chosen on the controller's picture, until Nightjar closes.
    pub(in crate::ui) studio: controller_studio::Chosen,
}

/// Fold state is stored by its original section name. Renaming a page keeps old clients and
/// synced settings in agreement without rewriting the saved section list.
fn saved_section(name: &str) -> &str {
    match name {
        QUICK_SETTINGS => en("Recommended"),
        "Expert" => en("Advanced"),
        _ => name,
    }
}

impl SettingsView {
    /// The page's state at start: the rail and per-section folds as the user last left them.
    pub(in crate::ui) fn remembered(rail_more: bool, more_sections: &[String]) -> Self {
        let mut more = [false; SECTION_COUNT];
        for name in more_sections {
            if let Some(idx) = SETTINGS_SECTIONS
                .iter()
                .position(|s| saved_section(s) == name.as_str())
            {
                more[idx] = true;
            }
        }
        Self {
            rail_more,
            more,
            ..Self::default()
        }
    }

    /// Names of sections whose "More … settings" fold is currently open, for persistence in
    /// `settings.json` (`settings_more_sections`).
    pub(super) fn remembered_sections(&self) -> Vec<String> {
        SETTINGS_SECTIONS
            .iter()
            .enumerate()
            .filter(|&(idx, _)| self.more[idx])
            .map(|(_, &name)| saved_section(name).to_owned())
            .collect()
    }

    pub(super) fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Whether the rows come from every section (a search or "Customized only"), not the open one.
    pub(super) fn listing(&self) -> bool {
        self.searching() || self.customized_only
    }

    pub(in crate::ui) fn set_customized_only(&mut self, on: bool) {
        self.customized_only = on;
        self.customized_kept.clear();
        self.to_top = true;
        self.confirm_reset = false;
    }

    pub(super) fn open(&mut self, section: &'static str) {
        if self.section != section || self.listing() {
            self.to_top = true;
            self.open_previews.clear();
        }
        if section == QUICK_SETTINGS {
            self.hdr_probed = false;
        }
        self.return_quick_row = None;
        self.section = section;
        self.page_open = true;
        self.page_linked = false;
        self.query.clear();
        if self.customized_only {
            self.set_customized_only(false);
        }
        self.confirm_reset = false;
    }

    /// Opens `section` with the rows behind its fold, for a link to one of them.
    pub(in crate::ui) fn open_whole(&mut self, section: &'static str) {
        self.open(section);
        if let Some(at) = SETTINGS_SECTIONS.iter().position(|s| *s == section) {
            self.more[at] = true;
        }
    }
}

pub(super) fn search_id() -> Id {
    Id::unique("settings-search")
}

impl SettingsView {
    /// Whether the main settings' list shows what is behind "More settings": it was chosen, a
    /// search or "Customized only" looks everywhere, or the open section is one of them (a link or a result led there).
    pub(in crate::ui) fn rail_open(&self) -> bool {
        self.rail_more || self.listing() || rail_folded(self.section)
    }

    /// "More settings" was chosen. Closing it while a section behind it is open goes back to the
    /// first section, so the list never hides what the rows show.
    pub(super) fn toggle_rail(&mut self) {
        if self.rail_open() {
            self.rail_more = false;
            if rail_folded(self.section) {
                // A narrow window that shows the list goes on showing it.
                let page_open = self.page_open;
                self.open(QUICK_SETTINGS);
                self.page_open = page_open;
            }
        } else {
            self.rail_more = true;
        }
    }
}

pub(super) fn section_index(name: &str) -> usize {
    SETTINGS_SECTIONS
        .iter()
        .position(|s| *s == name)
        .unwrap_or(0)
}

pub(in crate::ui) fn simple_smoothness_name(value: simple::Smoothness) -> &'static str {
    match value {
        simple::Smoothness::Auto => en("Auto (recommended)"),
        simple::Smoothness::Smoothest => en("Smoothest"),
        simple::Smoothness::Balanced => en("Balanced"),
        simple::Smoothness::LowestDelay => en("Low delay"),
    }
}

pub(super) fn simple_picture_name(value: simple::Picture) -> &'static str {
    match value {
        simple::Picture::Auto => en("Auto (recommended)"),
        simple::Picture::Best => en("Best"),
        simple::Picture::SaveData => en("Save data"),
    }
}

pub(in crate::ui) fn simple_hdr_name(value: simple::Hdr) -> &'static str {
    match value {
        simple::Hdr::Auto => en("Auto (recommended)"),
        simple::Hdr::Off => en("Off"),
    }
}

/// What the simple layer measured about this computer and screen (SimpleProfile).
pub(crate) fn simple_caps(display: &Display, hdr_display: bool, vrr: bool) -> simple::Capabilities {
    simple::Capabilities {
        display: simple::Display {
            width: display.width,
            height: display.height,
            refresh_hz: display.refresh_hz.round().max(0.0) as u32,
            hdr: hdr_display,
            vrr,
        },
        // The stream negotiates its codec and HDR with the PC, and its rate is the screen's own.
        decoder: simple::Decoder {
            h264: true,
            hevc: true,
            av1: true,
            hdr: true,
        },
        host: simple::Host::default(),
        standard_pacing: match FramePacing::STANDARD {
            FramePacing::Balanced => simple::Pacing::Balanced,
            _ => simple::Pacing::Latency,
        },
    }
}

/// The stream's current settings, as the simple layer compares them. `vrr_offered` gates a saved VRR
/// on a machine whose swap chain cannot tear, as the Variable refresh rate row does.
pub(crate) fn simple_current(
    s: &Settings,
    display: &Display,
    _caps: &simple::Capabilities,
    vrr_offered: bool,
) -> simple::Current {
    let default_kbps = stream_mode_default_bitrate(s, *display);
    let fps = if s.fps == 0 || s.fps == display.refresh_hz.round() as u32 {
        None
    } else {
        Some(s.fps)
    };
    let pacing = match s.frame_pacing {
        FramePacing::Latency => Some(simple::Pacing::Latency),
        FramePacing::Balanced => Some(simple::Pacing::Balanced),
        FramePacing::Smoothness => Some(simple::Pacing::Smoothest),
        FramePacing::Ultra | FramePacing::CapFps => None,
    };
    let bitrate_milli = match (s.bitrate_kbps, default_kbps) {
        (0, _) => None,
        (chosen, 0) => Some(chosen),
        (chosen, default) => Some((f64::from(chosen) * 1000.0 / f64::from(default)).round() as u32),
    };
    let codec = match s.codec {
        CodecPreference::Auto => simple::Codec::Auto,
        CodecPreference::H264 => simple::Codec::H264,
        CodecPreference::Hevc => simple::Codec::Hevc,
        CodecPreference::Av1 => simple::Codec::Av1,
        // PyroWave is no codec the simple layer offers, so these settings read as Custom.
        CodecPreference::PyroWave | CodecPreference::PyroWave444 => simple::Codec::H264,
    };
    // The HDR row shows what the stream does. A fresh install stores Auto, but the HDR switch it
    // never set leaves the stream SDR, so the row reads Off through the mapping (simple_hdr's
    // Auto is only a choice once HDR is actually asked for).
    simple::Current {
        native_resolution: s.width == 0
            && s.height == 0
            && crate::stream_types::normalize_native_scale(s.native_scale) == 100,
        fps,
        pacing,
        vrr: s.vrr && vrr_offered,
        vsync: Some(s.vsync),
        fractional_vsync: Some(s.fractional_vsync),
        latency_switches: true,
        drop_late_frames: true,
        host_frame_times: false,
        real_vrr: s.vrr && (!vrr_tear_free_applies() || s.vrr_tear_free),
        reduce_refresh: false,
        content_rate: false,
        bitrate_milli,
        codec,
        hdr: s.hdr,
        adaptive_bitrate: s.lower_bitrate.busy_controller(),
        adaptive_quality: match s.adaptive_quality {
            crate::config::QualityMode::Off => Some(simple::AdaptiveQuality::Off),
            crate::config::QualityMode::Battery => Some(simple::AdaptiveQuality::SavePower),
            crate::config::QualityMode::Motion | crate::config::QualityMode::Detail => None,
        },
        stored_smoothness: Some(s.simple_smoothness),
        stored_picture: Some(s.simple_picture),
        stored_hdr: Some(s.simple_hdr),
    }
}

/// Which row on the Quick settings page the user changed, so a single row never wipes unrelated
/// advanced choices (such as a manual bitrate, resolution, or frame rate; Rubylight #184).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SimpleRow {
    Smoothness,
    Picture,
    Hdr,
}

/// Applies one Recommended row's settings without clobbering unrelated advanced overrides.
pub(crate) fn simple_apply_row(
    s: &mut Settings,
    display: &Display,
    caps: &simple::Capabilities,
    choices: simple::Choices,
    row: SimpleRow,
) {
    apply_row_values(s, display, choices, simple::values(choices, caps), row);
}

fn apply_row_values(
    s: &mut Settings,
    display: &Display,
    choices: simple::Choices,
    values: simple::Values,
    row: SimpleRow,
) {
    match row {
        SimpleRow::Smoothness => {
            s.simple_smoothness = choices.smoothness;
            s.frame_pacing = match values.pacing {
                simple::Pacing::Latency => FramePacing::Latency,
                simple::Pacing::Balanced => FramePacing::Balanced,
                simple::Pacing::Smoothest => FramePacing::Smoothness,
            };
            if values.vrr {
                set_vrr_choice(s, VrrChoice::On);
            } else {
                s.vrr = false;
            }
            s.vsync = values.vsync;
            s.fractional_vsync = values.fractional_vsync;
        }
        SimpleRow::Picture => {
            s.simple_picture = choices.picture;
            // Set the codec first: PyroWave's own bitrate is not the conventional codec's, and
            // "Best" would otherwise store hundreds of Mbps before switching to Auto.
            s.codec = match values.codec {
                simple::Codec::Auto => CodecPreference::Auto,
                simple::Codec::H264 => CodecPreference::H264,
                simple::Codec::Hevc => CodecPreference::Hevc,
                simple::Codec::Av1 => CodecPreference::Av1,
            };
            let default_kbps = stream_mode_default_bitrate(s, *display);
            s.bitrate_kbps = match values.bitrate {
                simple::Bitrate::Default => 0,
                simple::Bitrate::Factor(milli) => {
                    (u64::from(default_kbps) * u64::from(milli) / 1000) as u32
                }
            };
            // Leaving Save data takes back its own lowering, keeping other manual choices.
            if values.adaptive_bitrate {
                s.lower_bitrate = LowerBitrate::WhenFramesLost;
            } else if s.lower_bitrate == LowerBitrate::WhenFramesLost {
                s.lower_bitrate = LowerBitrate::Off;
            }
            s.adaptive_quality = match values.adaptive_quality {
                simple::AdaptiveQuality::Off => crate::config::QualityMode::Off,
                simple::AdaptiveQuality::SavePower => crate::config::QualityMode::Battery,
            };
        }
        SimpleRow::Hdr => {
            s.simple_hdr = choices.hdr;
            // Auto keeps the HDR switch as it was if this chain cannot use HDR.
            if values.hdr || choices.hdr == simple::Hdr::Off {
                s.hdr = values.hdr;
            }
        }
    }
}

/// Writes a simple profile's values into this computer's settings.
pub(crate) fn simple_apply(
    s: &mut Settings,
    display: &Display,
    caps: &simple::Capabilities,
    choices: simple::Choices,
) {
    let values = simple::values(choices, caps);
    // A full reset also restores native mode before the picture row computes its bitrate.
    (s.width, s.height, s.native_scale) = (0, 0, 100);
    s.fps = values.fps.unwrap_or(0);
    for row in [SimpleRow::Smoothness, SimpleRow::Picture, SimpleRow::Hdr] {
        apply_row_values(s, display, choices, values, row);
    }
}

/// The HDR choice the stream is using, for a pick in another Recommended row: Auto while the HDR
/// switch is on (the stream asks for HDR), Off while it is off. A pick in one row carries this so it
/// never turns HDR back on after the player turned it off under Video.
pub(crate) fn simple_effective_hdr(s: &Settings) -> simple::Hdr {
    if s.hdr {
        simple::Hdr::Auto
    } else {
        simple::Hdr::Off
    }
}

/// The simple layer's choices from the current settings, or the stored ones while they are Custom.
/// A Custom HDR choice still reads the stream's own switch, so picking another row keeps HDR as it is.
pub(crate) fn simple_state(
    s: &Settings,
    display: &Display,
    caps: &simple::Capabilities,
    vrr_offered: bool,
) -> (simple::Choices, bool) {
    let stored = simple::Choices {
        smoothness: s.simple_smoothness,
        picture: s.simple_picture,
        hdr: s.simple_hdr,
    };
    match simple::chosen(&simple_current(s, display, caps, vrr_offered), caps) {
        Some(choices) => (choices, false),
        None => (
            simple::Choices {
                hdr: simple_effective_hdr(s),
                ..stored
            },
            true,
        ),
    }
}

/// Whether one Recommended row's own concrete settings differ from its stored simple choice.
///
/// Unrelated advanced overrides (e.g., manual bitrate, custom resolution, or FPS) only affect
/// the row that owns them, matching [`simple_apply_row`]. `SimpleRow::Hdr` reflects
/// [`simple_effective_hdr`] and never shows `"Custom"`.
pub(crate) fn simple_row_custom(
    s: &Settings,
    display: &Display,
    caps: &simple::Capabilities,
    vrr_offered: bool,
    row: SimpleRow,
) -> bool {
    let current = simple_current(s, display, caps, vrr_offered);
    let stored = simple::Choices {
        smoothness: s.simple_smoothness,
        picture: s.simple_picture,
        hdr: simple_effective_hdr(s),
    };
    let wanted = simple::values_beside(stored, caps, current.pacing);
    match row {
        SimpleRow::Smoothness => {
            current.pacing != Some(wanted.pacing)
                || current.vrr != wanted.vrr
                || current.vsync != Some(wanted.vsync)
                || current.fractional_vsync != Some(wanted.fractional_vsync)
                || current.latency_switches != wanted.latency_switches
                || current.drop_late_frames != wanted.drop_late_frames
                || current.host_frame_times != wanted.host_frame_times
                || wanted.real_vrr.is_some_and(|r| current.real_vrr != r)
        }
        SimpleRow::Picture => {
            let bitrate = match current.bitrate_milli {
                None => simple::Bitrate::Default,
                Some(milli) => simple::Bitrate::Factor(milli),
            };
            bitrate != wanted.bitrate
                || current.codec != wanted.codec
                || current.adaptive_bitrate != wanted.adaptive_bitrate
                || current.adaptive_quality != Some(wanted.adaptive_quality)
        }
        SimpleRow::Hdr => false,
    }
}
