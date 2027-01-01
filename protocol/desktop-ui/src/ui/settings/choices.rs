//! Setting presets, display/VRR/frame-pacing choice mappings, and SDL fullscreen mode matching.

use super::*;

/// A preset's chip, as Android's `stream_preset_names` says it.
pub(in crate::ui) fn preset_label(preset: Preset) -> &'static str {
    match preset {
        Preset::Native => en("Native (recommended)"),
        Preset::DesktopText => en("Desktop text"),
        Preset::Enthusiast => en("Enthusiast"),
        Preset::SmoothTv => en("Smooth TV"),
        Preset::WifiAway => en("Wi-Fi / Away"),
        Preset::BatterySaver => en("Battery saver"),
    }
}

/// A preset as the row's one-line value says it: "Native (recommended)" reads as "Native", as on
/// Android (`PresetPreference`), where the chip keeps the tag.
pub(in crate::ui) fn preset_value(preset: Preset) -> String {
    let name = tr(preset_label(preset));
    match name.rfind(" (") {
        Some(at) if name.ends_with(')') => name[..at].to_owned(),
        _ => name.to_owned(),
    }
}

pub(in crate::ui) fn preset_key(preset: Preset) -> &'static str {
    match preset {
        Preset::Native => "preset-native",
        Preset::DesktopText => "preset-desktop-text",
        Preset::Enthusiast => "preset-enthusiast",
        Preset::SmoothTv => "preset-smooth-tv",
        Preset::WifiAway => "preset-wifi-away",
        Preset::BatterySaver => "preset-battery-saver",
    }
}

/// A preset's card: one every device has, or one of the Apple TV's ([`presets::TvPreset`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum PresetCard {
    Shared(Preset),
    Tv(TvPreset),
}

impl PresetCard {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Shared(preset) => preset_label(preset),
            Self::Tv(TvPreset::FullHd) => en("1080p at 120 fps"),
            Self::Tv(TvPreset::QuadHd) => en("1440p at 120 fps"),
        }
    }

    /// As the row's one-line value says it.
    pub(super) fn value(self) -> String {
        match self {
            Self::Shared(preset) => preset_value(preset),
            Self::Tv(_) => tr(self.label()).to_owned(),
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Shared(preset) => preset_key(preset),
            Self::Tv(TvPreset::FullHd) => "preset-1080p-120",
            Self::Tv(TvPreset::QuadHd) => "preset-1440p-120",
        }
    }

    pub(super) fn apply(self, s: &mut Settings, screen_hz: Option<f32>) {
        match self {
            Self::Shared(preset) => apply_preset(s, preset, screen_hz),
            Self::Tv(preset) => apply_tv_preset(s, preset),
        }
    }
}

/// None for Ultra low latency, which no preset sets.
fn preset_pacing(pacing: FramePacing) -> Option<presets::Pacing> {
    match pacing {
        FramePacing::Ultra => None,
        FramePacing::Latency => Some(presets::Pacing::Latency),
        FramePacing::CapFps => Some(presets::Pacing::CapFps),
        FramePacing::Balanced => Some(presets::Pacing::Balanced),
        FramePacing::Smoothness => Some(presets::Pacing::Smoothness),
    }
}

/// The settings a preset is compared with (`nightjar_policy::presets`). Bitrate, VRR and upscaling
/// read as the preset's at their defaults: Automatic, VRR where the display has it, bilinear; the
/// resolution as a Native step (100 % or Wi-Fi / Away's two thirds). The latency switches are the
/// three the desktop has of Android's. `screen_hz` is the rate the display reported, which caps
/// Desktop text's 60 fps; the desktop's Wi-Fi / Away, known by its smaller scale, is always 60.
pub(in crate::ui) fn preset_current(
    s: &Settings,
    vrr_offered: bool,
    screen_hz: Option<f32>,
) -> presets::Current {
    let defaults = Settings::default();
    let scale = crate::stream_types::normalize_native_scale(s.native_scale);
    presets::Current {
        resolution_scale: (s.width == 0 || s.height == 0)
            .then_some(scale)
            .filter(|scale| *scale == 100 || *scale == presets::WIFI_AWAY_SCALE),
        screen_fps: screen_hz
            .filter(|_| scale == 100)
            .map(presets::stream_frame_rate),
        fps_follows_screen: s.fps == 0,
        fps: s.fps,
        default_bitrate: s.bitrate_kbps == 0,
        vrr: vrr_offered.then_some(s.vrr),
        default_upscaling: s.upscaling == defaults.upscaling,
        pacing: preset_pacing(s.frame_pacing),
        standard_pacing: preset_pacing(FramePacing::STANDARD).unwrap_or(presets::Pacing::Latency),
        ultra_low_latency: !s.vsync,
        // `Preset::Native` enables tear-free VRR (`On`); selecting `Fastest` (`vrr_tear_free = false`)
        // makes presets read as Custom where tear-free VRR applies instead of falsely matching Native.
        latency_switches_on: !(vrr_offered && s.vrr && vrr_tear_free_applies() && !s.vrr_tear_free),
        power: None,
    }
}

/// The keys [`apply_preset`] sets.
pub(super) const PRESET_KEYS: [&str; 10] = [
    "width",
    "height",
    "native_scale",
    "fps",
    "bitrate_kbps",
    "vrr",
    "vrr_tear_free",
    "vsync",
    "upscaling",
    "frame_pacing",
];

/// Whether the cards stand on this section's page: Quick settings, and wherever a row they change is.
pub(in crate::ui) fn preset_section(section: &str) -> bool {
    if section == essentials::QUICK_SETTINGS {
        return true;
    }
    SETTINGS_SECTIONS
        .iter()
        .position(|&name| name == section)
        .is_some_and(|at| {
            SECTION_KEYS[at]
                .iter()
                .any(|row| row.iter().any(|key| PRESET_KEYS.contains(key)))
        })
}

/// The highest layer that sets anything of the Controller section, whose rows the page of a game's
/// settings shows. Controller remaps are kept apart from these.
pub(in crate::ui) fn controller_source(
    profile: Option<&crate::config::Profile>,
    pc: Option<&Overrides>,
    game: Option<&Overrides>,
) -> crate::config::Source {
    let keys = SECTION_KEYS[section_index(en("Controller"))].concat();
    crate::config::source(&keys, profile, pc, game)
}

/// What a preset sets, Android's `StreamPreset.apply` on the desktop's settings. The codec, HDR
/// and 4:4:4 choices stay as they are. `screen_hz` is as in [`preset_current`].
pub(in crate::ui) fn apply_preset(s: &mut Settings, preset: Preset, screen_hz: Option<f32>) {
    let defaults = Settings::default();
    (s.width, s.height, s.native_scale) = (0, 0, preset.resolution_scale());
    let screen_fps = screen_hz
        .filter(|_| preset == Preset::DesktopText)
        .map(presets::stream_frame_rate);
    s.fps = preset.fps(screen_fps).unwrap_or(0);
    s.bitrate_kbps = 0;
    s.vrr = preset.vrr();
    if preset.vrr() {
        s.vrr_tear_free = true;
    }
    s.vsync = !preset.ultra_low_latency();
    s.fractional_vsync = !preset.ultra_low_latency();
    s.upscaling = defaults.upscaling;
    s.frame_pacing = frame_pacing(preset.pacing());
}

fn frame_pacing(pacing: presets::Pacing) -> FramePacing {
    match pacing {
        presets::Pacing::Latency => FramePacing::Latency,
        presets::Pacing::CapFps => FramePacing::CapFps,
        presets::Pacing::Balanced => FramePacing::Balanced,
        presets::Pacing::Smoothness => FramePacing::Smoothness,
    }
}

/// The keys [`apply_tv_preset`] sets.
pub(super) const TV_PRESET_KEYS: [&str; 14] = [
    "width",
    "height",
    "native_scale",
    "fps",
    "bitrate_kbps",
    "codec",
    "hdr",
    "sdr_10bit",
    "prefer_yuv444",
    "vsync",
    "upscaling",
    "frame_pacing",
    "frame_generation",
    "frame_warp",
];

/// What one of the Apple TV's presets sets ([`presets::TvPreset`]). Not VRR, which it has no row for.
pub(in crate::ui) fn apply_tv_preset(s: &mut Settings, preset: TvPreset) {
    let defaults = Settings::default();
    (s.width, s.height) = preset.size();
    (s.native_scale, s.fps, s.bitrate_kbps) = (100, preset.fps(), 0);
    s.codec = crate::config::CodecPreference::Hevc;
    (s.hdr, s.sdr_10bit, s.prefer_yuv444) = (false, false, false);
    s.vsync = true;
    s.upscaling = defaults.upscaling;
    s.frame_pacing = frame_pacing(preset.pacing());
    s.frame_generation = crate::config::FrameGeneration::Off;
    s.frame_warp = false;
}

/// Every setting the page shows back at its default, but the language: Android's Reset all
/// settings keeps it too. Settings with no row (beam racing, early decode) stay as they are.
pub(in crate::ui) fn reset_to_defaults(settings: &Settings, webos: bool) -> Settings {
    let mut defaults = Overrides::default();
    for keys in SECTION_KEYS.iter().flat_map(|keys| keys.iter()) {
        if keys[0] != "language" {
            defaults.capture(super::default_settings(webos), keys);
        }
    }
    defaults.apply(settings)
}

/// Whether a search is about USB devices, by the words of the setting this device leaves out.
pub(super) fn looks_for_usb_devices(query: &settings_search::Query) -> bool {
    let words = settings_search::desktop_words("usb_ask", Some("checkbox_usb_ask"));
    let gear = tr("wheel, pedals, flight stick, drawing tablet");
    settings_search::rank(query, tr("USB devices"), &[gear], words).is_some()
}

/// Where a wheel or stick works, on a device whose system lends none.
pub(super) fn usb_devices_elsewhere(ui: &mut Ui) {
    ui.add_space(crate::theme::plugin_metrics::gap(space::M));
    ui.label(
        RichText::new(tr("Controllers work through the stream. For a wheel or stick, use Nightjar on a computer, Android or Android TV."))
            .font(regular(text::BODY))
            .color(ON_SURFACE_VARIANT),
    );
}

/// What the empty search page offers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NoResults {
    ConnectionTest,
    ControllerButtons,
    Help,
    Clear,
}

/// The search found nothing: say so, and offer the pages that answer most questions and the way
/// back. The one clicked.
pub(super) fn no_results(ui: &mut Ui, query: &str) -> Option<NoResults> {
    ui.add_space(crate::theme::plugin_metrics::gap(space::XXL));
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(trf("No settings match “{}”", &[&query]))
                .font(semibold(text::CARD_TITLE))
                .color(ON_SURFACE),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        ui.label(
            RichText::new(tr("Try another word, or pick a section."))
                .font(regular(text::LABEL))
                .color(ON_SURFACE_VARIANT),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::L));
        let mut chosen = None;
        for (page, name) in [
            (NoResults::ConnectionTest, en("Connection test")),
            (NoResults::ControllerButtons, en("Button remapping")),
            (NoResults::Help, en("Help")),
            (NoResults::Clear, en("Clear search")),
        ] {
            if quiet_button(ui, name).clicked() {
                chosen = Some(page);
            }
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        }
        chosen
    })
    .inner
}

/// What "Customized only" says with nothing to list. A PC's, game's or profile's page says above
/// that it uses the main settings.
pub(super) fn nothing_customized(ui: &mut Ui, layered: bool) {
    ui.add_space(crate::theme::plugin_metrics::gap(space::XXL));
    ui.vertical_centered(|ui| {
        if !layered {
            ui.label(
                RichText::new(tr("All settings are at their defaults"))
                    .font(semibold(text::CARD_TITLE))
                    .color(ON_SURFACE),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        }
        ui.label(
            RichText::new(if layered {
                tr("Settings you change here appear in this list.")
            } else {
                tr("Settings you change from their defaults appear here.")
            })
            .font(regular(text::LABEL))
            .color(ON_SURFACE_VARIANT),
        );
    });
}

/// Whether a PC's own settings offer PC display scaling, as Android's per-PC "dpi" row: not on a
/// host whose capabilities say it doesn't read `rlDisplayScale`. The main settings and a PC not
/// reached yet offer it; the launch sends it only to hosts with `Feature::DisplayScale`.
pub(in crate::ui) fn display_scale_gate(availability: nightjar_policy::http::Availability) -> bool {
    use nightjar_policy::http::Availability;
    matches!(
        availability,
        Availability::Supported | Availability::Unknown
    )
}

pub(in crate::ui) fn display_scale_name(percent: u32) -> String {
    if percent == 0 {
        tr("PC’s own").into()
    } else {
        format!("{percent}%")
    }
}

/// Display arrangement with the Virtual display switch folded in (Android's DisplayArrangementChoice):
/// the PC's own setting, a virtual display in the PC's own arrangement, then the arrangements. Each
/// tuple says whether the choice streams with a virtual display where the PC has display modes.
pub const DISPLAY_CHOICES: [(HostDisplay, bool); 8] = [
    (HostDisplay::HostDefault, false),
    (HostDisplay::HostDefault, true),
    (HostDisplay::Exclusive, true),
    (HostDisplay::ExtendedPrimary, true),
    (HostDisplay::Extended, true),
    (HostDisplay::ExtendedIsolated, true),
    (HostDisplay::ExtendedPrimaryIsolated, true),
    (HostDisplay::Physical, false),
];

/// The choice the two stored values make. An arrangement wins, as at launch, where it asks for a
/// virtual display by itself (`requests_virtual_display`); the PC's own setting shows the switch. A
/// PC without display modes reads the switch alone, as its launch does. A saved pair stays as it is
/// until a choice is made, so no stream changes by itself.
pub(in crate::ui) fn display_choice(s: &Settings, modes: bool) -> (HostDisplay, bool) {
    if modes && s.host_display != HostDisplay::HostDefault {
        (s.host_display, s.host_display != HostDisplay::Physical)
    } else {
        (HostDisplay::HostDefault, s.virtual_display)
    }
}

/// A pick saves its arrangement in host_display. The PC's own setting and Virtual display also set
/// virtual_display, which the arrangements leave as it is: Remote Monitor keeps the PC's arrangement
/// and follows virtual_display alone, so it asks for what it asked for before.
pub fn pick_display_choice(s: &mut Settings, (mode, virtual_display): (HostDisplay, bool)) {
    s.host_display = mode;
    if mode == HostDisplay::HostDefault {
        s.virtual_display = virtual_display;
    }
}

/// The keys a value chosen in a row saves into a PC, game or profile layer: all of the row's, but an
/// arrangement leaves the virtual display switch as the layer has it, as on Android, so Remote
/// Monitor there keeps following the settings below (pick_display_choice).
pub(super) fn picked_keys<'k>(keys: &'k [&'static str], s: &Settings) -> &'k [&'static str] {
    if keys == ["host_display", "virtual_display"] && s.host_display != HostDisplay::HostDefault {
        &keys[..1]
    } else {
        keys
    }
}

pub(in crate::ui) fn display_choice_name(choice: (HostDisplay, bool)) -> &'static str {
    match choice {
        (HostDisplay::HostDefault, true) => en("Virtual display"),
        (mode, _) => host_display_name(mode),
    }
}

pub(in crate::ui) fn host_display_name(mode: HostDisplay) -> &'static str {
    match mode {
        HostDisplay::HostDefault => en("Use PC setting"),
        HostDisplay::Exclusive => en("Virtual display only"),
        HostDisplay::ExtendedPrimary => en("Extend as primary"),
        HostDisplay::Extended => en("Extend"),
        HostDisplay::ExtendedIsolated => en("Extend, isolated"),
        HostDisplay::ExtendedPrimaryIsolated => en("Extend as primary, isolated"),
        HostDisplay::Physical => en("Physical display"),
    }
}

/// An Overlay size as the settings and the Control Center name it; 0 is Automatic.
pub(in crate::ui) fn overlay_size_name(size: u32) -> String {
    match nightjar_policy::overlay::nearest_size(size) {
        0 => tr("Automatic").to_owned(),
        percent => format!("{percent}%"),
    }
}

/// Overlay size's `list`: Automatic and the sizes that can be read where the overlay shows (`on`). A
/// stored size that cannot be read here stays chosen and is named, so opening the list loses nothing.
pub fn overlay_size_list(
    ui: &mut Ui,
    list: Combo,
    size: &mut u32,
    on: nightjar_policy::overlay::SizeOn,
) -> Response {
    let current = nightjar_policy::overlay::nearest_size(*size);
    list.selected_text(overlay_size_name(current))
        .show_ui(ui, |ui| {
            let steps = nightjar_policy::overlay::OVERLAY_SIZE_STEPS;
            for step in std::iter::once(0).chain(steps) {
                if (step == 0 || step == current || on.offers(step))
                    && ui
                        .selectable_label(current == step, overlay_size_name(step))
                        .clicked()
                {
                    *size = step;
                }
            }
        })
        .response
}

/// Android's names for the values a one-line overlay can show (`hud_metric_*`).
fn metric_name(metric: u32) -> &'static str {
    use nightjar_policy::overlay::{
        METRIC_BITRATE, METRIC_DECODE, METRIC_HOST_HW, METRIC_RTT_LOSS,
    };
    match metric {
        METRIC_DECODE => tr("Decode time (ms)"),
        METRIC_BITRATE => tr("Bitrate"),
        METRIC_RTT_LOSS => tr("RTT & frame loss"),
        METRIC_HOST_HW => tr("Host CPU & GPU"),
        // The same in every language.
        _ => "fps",
    }
}

/// The values Compact shows as the settings and the Control Center name them.
pub(in crate::ui) fn overlay_metrics_name(saved: u32) -> String {
    let shown = nightjar_policy::overlay::shown_metrics(saved);
    let names: Vec<&str> = nightjar_policy::overlay::METRICS
        .into_iter()
        .filter(|metric| shown & metric != 0)
        .map(metric_name)
        .collect();
    names.join(", ")
}

/// The `list` of the values Compact shows. It stays open, as more than one may be chosen; the last one
/// cannot be turned off. The button is `width` wide, or as wide as the settings' row has room for: all
/// names together may be longer, so they end in "…" there and stand in full over the button.
pub fn overlay_metrics_list(
    ui: &mut Ui,
    salt: &str,
    width: Option<f32>,
    saved: &mut u32,
) -> Response {
    let shown = nightjar_policy::overlay::shown_metrics(*saved);
    let names = overlay_metrics_name(shown);
    // Beside the words, else under them.
    let beside = ui.layout().prefer_right_to_left();
    let most = width.unwrap_or(if beside { 300.0 } else { f32::INFINITY });
    let mut list = Combo::from_id_salt(salt).truncate();
    if let Some(width) = width {
        list = list.width(width);
    }
    // The list has the width to itself, not what stands beside it.
    let button = ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(most));
        list.selected_text(&names)
            .show_many_ui(ui, |ui| {
                for metric in nightjar_policy::overlay::METRICS {
                    let on = shown & metric != 0;
                    let entry = crate::ui::widgets::many_option(ui, on, metric_name(metric));
                    if entry.clicked() && shown != metric {
                        *saved = shown ^ metric;
                    }
                }
            })
            .response
    });
    // Not `on_hover_text`, which would also give the list the values for its name.
    button.inner.on_hover_ui(|ui| {
        ui.set_max_width(ui.spacing().tooltip_width);
        ui.label(names);
    })
}

/// An image enhancement's choice: the PC's app setting, on or off.
pub(in crate::ui) fn enhancement_name(choice: Option<bool>) -> String {
    match choice {
        None => tr("PC’s setting"),
        Some(true) => tr("On"),
        Some(false) => tr("Off"),
    }
    .to_owned()
}

pub(super) fn enhancement_choice(ui: &mut Ui, salt: &str, choice: &mut Option<bool>) -> Response {
    Combo::from_id_salt(salt)
        .selected_text(enhancement_name(*choice))
        .show_ui(ui, |ui| {
            for value in [None, Some(true), Some(false)] {
                ui.selectable_value(choice, value, enhancement_name(value));
            }
        })
        .response
}

pub(in crate::ui) fn hdr_format_name(
    choice: nightjar_policy::video_codec::hdr::HdrFormatChoice,
) -> String {
    use nightjar_policy::video_codec::hdr::HdrFormatChoice;
    match choice {
        HdrFormatChoice::Auto => tr("Automatic").to_owned(),
        HdrFormatChoice::NoDolbyVision => tr("No Dolby Vision").to_owned(),
        HdrFormatChoice::Hdr10 => tr("HDR10 only").to_owned(),
    }
}

pub(in crate::ui) fn error_correction_name(mode: ErrorCorrection) -> String {
    match mode {
        ErrorCorrection::Host => tr("PC’s setting").to_owned(),
        ErrorCorrection::Auto => tr("Automatic").to_owned(),
        ErrorCorrection::Percent(percentage) => trf("{} %", &[&percentage]),
    }
}

pub(in crate::ui) fn codec_name(codec: CodecPreference) -> &'static str {
    match codec {
        CodecPreference::Auto => tr("Automatic"),
        CodecPreference::H264 => "H.264",
        CodecPreference::Hevc => "HEVC",
        CodecPreference::Av1 => "AV1",
        CodecPreference::PyroWave => "PyroWave 4:2:0",
        CodecPreference::PyroWave444 => "PyroWave 4:4:4",
    }
}

pub(super) fn decoder_name(decoder: DecoderPreference) -> &'static str {
    match decoder {
        DecoderPreference::Auto => tr("Automatic"),
        DecoderPreference::Software => tr("Software"),
    }
}

pub(super) fn window_name(mode: WindowMode) -> &'static str {
    match mode {
        WindowMode::Fullscreen => tr("Fullscreen"),
        WindowMode::Borderless => tr("Borderless"),
        WindowMode::Windowed => tr("Windowed"),
        WindowMode::Space => tr("Own Space"),
    }
}

/// Why a row does nothing with another setting's value, naming the value (client/AGENTS.md), as
/// Android's "Not used with" tags do.
pub(super) fn not_used_with(value: &str) -> String {
    trf("Not used with {}", &[&value])
}

pub(super) fn mouse_name(mode: MouseMode) -> &'static str {
    match mode {
        MouseMode::Capture => tr("Captured"),
        MouseMode::Absolute => tr("Desktop pointer"),
        MouseMode::Automatic => tr("Automatic"),
    }
}

pub(super) fn scrolling_name(stick: crate::config::AnalogScrolling) -> &'static str {
    use crate::config::AnalogScrolling;
    match stick {
        AnalogScrolling::Off => tr("Off"),
        AnalogScrolling::Left => tr("Left"),
        AnalogScrolling::Right => tr("Right"),
    }
}

/// "Controllers" as the list says each choice (English; the caller translates).
pub(super) fn controllers_name(choice: Controllers) -> &'static str {
    match choice {
        Controllers::Off => en("Off"),
        Controllers::OnePlayer => en("Single player"),
        Controllers::PlayerEach => en("Separate players"),
    }
}

/// Base emulated controller choices offered on every host (via `LI_CTYPE_*` fallback when
/// `Feature::GamepadOverride` is not advertised).
pub(super) const EMULATED_CONTROLLER_BASE: [(&str, &str); 5] = [
    ("auto", en("Automatic")),
    ("xbox", en("Xbox")),
    ("playstation", en("PlayStation")),
    ("nintendo", en("Nintendo")),
    ("steam", en("Steam Controller")),
];

/// Rubylight-specific emulated controller models offered on Main/Profile settings and on hosts
/// whose capabilities are unknown or advertise `Feature::GamepadOverride`.
pub(super) const EMULATED_CONTROLLER_EXTENDED: [(&str, &str); 6] = [
    ("vhf_xbox_one", en("Xbox One")),
    ("vigem_x360", en("Xbox 360 (ViGEmBus)")),
    ("vhf_ds4", en("DualShock 4")),
    ("usbip_ds5", en("DualSense (USB/IP)")),
    ("usbip_switch2", en("Switch 2 Pro (USB/IP)")),
    ("vigem_ds4", en("DualShock 4 (ViGEmBus)")),
];

/// Localized display label for a saved `emulated_controller` setting value.
pub(in crate::ui) fn emulated_controller_name(value: &str) -> &'static str {
    let key = match value.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => en("Automatic"),
        "xbox" | "vhf_xbox" => en("Xbox"),
        "playstation" | "vhf_ds5" => en("PlayStation"),
        "nintendo" | "vhf_switch" => en("Nintendo"),
        "steam" | "vhf_steam" => en("Steam Controller"),
        "vhf_xbox_one" => en("Xbox One"),
        "vigem_x360" => en("Xbox 360 (ViGEmBus)"),
        "vhf_ds4" => en("DualShock 4"),
        "usbip_ds5" => en("DualSense (USB/IP)"),
        "usbip_switch2" => en("Switch 2 Pro (USB/IP)"),
        "vigem_ds4" => en("DualShock 4 (ViGEmBus)"),
        _ => en("Automatic"),
    };
    tr(key)
}

/// Whether a saved `emulated_controller` value selects the given menu option token.
pub(super) fn emulated_controller_matches(saved: &str, option: &str) -> bool {
    let normalized = match saved.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => "auto",
        "xbox" | "vhf_xbox" => "xbox",
        "playstation" | "vhf_ds5" => "playstation",
        "nintendo" | "vhf_switch" => "nintendo",
        "steam" | "vhf_steam" => "steam",
        "vhf_xbox_one" => "vhf_xbox_one",
        "vigem_x360" => "vigem_x360",
        "vhf_ds4" => "vhf_ds4",
        "usbip_ds5" => "usbip_ds5",
        "usbip_switch2" => "usbip_switch2",
        "vigem_ds4" => "vigem_ds4",
        _ => "auto",
    };
    normalized == option
}

/// Whether Rubylight-specific emulated controller models should be listed in the picker:
/// shown on Main/Profile settings (no host scope) and on hosts whose capabilities are absent
/// or advertise `Feature::GamepadOverride`.
pub(super) fn offers_extended_emulated_controllers(screen: Screen, hosts: &Hosts) -> bool {
    match screen {
        Screen::HostSettings(id) | Screen::AppSettings(id) => hosts
            .get(id)
            .and_then(|h| h.info.as_ref())
            .is_none_or(|info| {
                info.capabilities
                    .has(nightjar_policy::http::Feature::GamepadOverride)
            }),
        _ => true,
    }
}

/// "Adaptive bitrate" as the list says each choice (English; the caller translates).
pub(super) fn lower_bitrate_name(choice: LowerBitrate) -> &'static str {
    match choice {
        LowerBitrate::Off => en("PC default"),
        LowerBitrate::WhenFramesLost => en("Aggressive"),
        LowerBitrate::Keep => en("Off (fixed bitrate)"),
    }
}

/// "Back button" as the list says each choice (English; the caller translates).
pub(super) fn back_button_name(choice: BackButton) -> &'static str {
    match choice {
        BackButton::Back => en("Back"),
        BackButton::StreamMenu => en("Control Center"),
        BackButton::Guide => en("Guide"),
    }
}

/// The two saved switches form one choice on a Mac. Older profiles have only the first.
pub(super) fn trackpad_name((native, exclusive): (bool, bool)) -> &'static str {
    match (native, exclusive) {
        (false, _) => en("Off"),
        (true, false) => en("On"),
        (true, true) => en("Exclusive"),
    }
}

/// "Send system keys" as the list says each choice (English; the caller translates).
pub(super) fn system_keys_name(choice: SystemKeys) -> &'static str {
    match choice {
        SystemKeys::Off => en("Off"),
        SystemKeys::Always => en("Always"),
        SystemKeys::FullScreen => en("In full screen"),
    }
}

/// "Seamless network roaming" as the list says each choice (English; the caller
/// translates).
pub(super) fn roaming_name(choice: Roaming) -> &'static str {
    match choice {
        Roaming::Off => en("Off"),
        Roaming::NotMetered => en("Except mobile data"),
        Roaming::AnyNetwork => en("Any network"),
    }
}

/// "Where the sound plays" as the choice says each destination (English; the caller translates).
pub fn sound_destination_name(choice: SoundDestination) -> &'static str {
    match choice {
        SoundDestination::ThisDevice => en("This device"),
        SoundDestination::Both => en("Both"),
        SoundDestination::Pc => en("The PC"),
        SoundDestination::Muted => en("Muted"),
    }
}

/// Draws the segmented control for "Where the sound plays" (`This device` / `Both` / `The PC`, or
/// `This device` / `Both` on a TV without local mute). Saved silence shows no active segment and
/// is kept until the player picks one.
pub fn sound_destination_segments(
    ui: &mut Ui,
    id: Id,
    current: SoundDestination,
    tv: bool,
    width: f32,
) -> (Option<SoundDestination>, Vec<Response>) {
    let options: &[SoundDestination] = if tv {
        &SoundDestination::TV
    } else {
        &SoundDestination::ALL
    };
    let labels: Vec<&str> = options
        .iter()
        .map(|choice| tr(sound_destination_name(*choice)))
        .collect();
    let selected = options.iter().position(|choice| *choice == current);
    let (picked, responses) =
        crate::ui::widgets::segments(ui, id, &labels, selected, Some(width));
    (picked.map(|index| options[index]), responses)
}

/// "4:4:4 full color" is On (`prefer_yuv444`).
pub(in crate::ui) fn sharp_color(s: &Settings) -> bool {
    s.prefer_yuv444
}

pub(super) fn sharp_color_name(on: bool) -> &'static str {
    if on { tr("On") } else { tr("Off") }
}

/// "Variable refresh rate" as one choice over its two keys, which settings.json keeps as they are:
/// `vrr` and `vrr_tear_free` (whole frames vs immediate/tearing on Windows and Linux).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum VrrChoice {
    Off,
    /// Whole frames under VRR (`vrr_tear_free = true`).
    On,
    /// Show each frame immediately; may tear (`vrr_tear_free = false`).
    Fastest,
}

impl VrrChoice {
    /// The choices the list offers on platforms where `vrr_tear_free` applies.
    pub(super) const OFFERED: [VrrChoice; 3] = [VrrChoice::Off, VrrChoice::On, VrrChoice::Fastest];
}

/// Whether `vrr_tear_free` has an effect on this platform: Windows waits out a scan under way and
/// Linux selects Mailbox/sync flip vs Immediate/async flip; macOS and iOS have no tearing toggle.
pub(in crate::ui) const fn vrr_tear_free_applies() -> bool {
    cfg!(any(windows, target_os = "linux"))
}

/// The choice the saved keys make on this platform.
pub(in crate::ui) fn vrr_choice(s: &Settings) -> VrrChoice {
    vrr_choice_where(s, vrr_tear_free_applies())
}

/// The choice the saved keys make where `vrr_tear_free` applies, or where it does not.
pub(in crate::ui) fn vrr_choice_where(s: &Settings, tear_free_applies: bool) -> VrrChoice {
    if !s.vrr {
        VrrChoice::Off
    } else if !tear_free_applies || s.vrr_tear_free {
        VrrChoice::On
    } else {
        VrrChoice::Fastest
    }
}

/// Saves a choice into `vrr` and `vrr_tear_free`. Off leaves `vrr_tear_free` intact so toggling
/// VRR off and back on from another surface preserves the user's preference when not overwritten.
pub(in crate::ui) fn set_vrr_choice(s: &mut Settings, choice: VrrChoice) {
    match choice {
        VrrChoice::Off => s.vrr = false,
        VrrChoice::On => (s.vrr, s.vrr_tear_free) = (true, true),
        VrrChoice::Fastest => (s.vrr, s.vrr_tear_free) = (true, false),
    }
}

pub(super) fn vrr_choice_name(choice: VrrChoice) -> &'static str {
    match choice {
        VrrChoice::Off => tr("Off"),
        VrrChoice::On => tr("On"),
        VrrChoice::Fastest => tr("Fastest"),
    }
}

/// Whether fractional V-Sync can hold pictures under SDL's video driver `video_driver`: Windows'
/// swap chain statistics, and on Linux Wayland's presentation feedback or KMS, not X11, which
/// tells no time a picture was shown; macOS presents without telling either.
pub(in crate::ui) fn fractional_vsync_applies(video_driver: &str) -> bool {
    cfg!(windows) || (cfg!(target_os = "linux") && video_driver != "x11")
}

/// One of a display's fullscreen modes, as `SDL_GetFullscreenDisplayModes` lists them (in its order:
/// largest first, then the deepest format, then the fastest refresh).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FullscreenMode {
    /// In SDL's units, as the stream's Fullscreen asks for its size in.
    pub w: i32,
    pub h: i32,
    pub refresh_hz: f32,
    /// `SDL_BYTESPERPIXEL` of the mode's format.
    pub bytes_per_pixel: u8,
}

/// The mode exclusive fullscreen takes for a stream of `w` x `h` at `refresh_hz` (0: the desktop's
/// `desktop_hz`), high-density modes included as the stream asks: SDL's
/// `SDL_GetClosestFullscreenDisplayMode` (SDL 3.4.20, `src/video/SDL_video.c`, zlib license, by
/// Sam Lantinga and the SDL contributors) over `modes` in SDL's order. The smallest size that holds
/// the stream with the closest aspect ratio, and at that size the closest refresh, the later (the
/// slower) one on a tie. None where no mode holds the stream: SDL then keeps the desktop's mode.
/// Translated to Rust and altered from SDL's loop, under SDL's notice:
///
/// Copyright (C) 1997-2026 Sam Lantinga <slouken@libsdl.org>
///
/// This software is provided 'as-is', without any express or implied
/// warranty.  In no event will the authors be held liable for any damages
/// arising from the use of this software.
///
/// Permission is granted to anyone to use this software for any purpose,
/// including commercial applications, and to alter it and redistribute it
/// freely, subject to the following restrictions:
///
/// 1. The origin of this software must not be misrepresented; you must not
///    claim that you wrote the original software. If you use this software
///    in a product, an acknowledgment in the product documentation would be
///    appreciated but is not required.
/// 2. Altered source versions must be plainly marked as such, and must not be
///    misrepresented as being the original software.
/// 3. This notice may not be removed or altered from any source distribution.
///
pub(crate) fn closest_fullscreen_mode(
    modes: &[FullscreenMode],
    w: i32,
    h: i32,
    refresh_hz: f32,
    desktop_hz: f32,
) -> Option<FullscreenMode> {
    let aspect = if h > 0 { w as f32 / h as f32 } else { 1.0 };
    let refresh_hz = if refresh_hz == 0.0 {
        desktop_hz
    } else {
        refresh_hz
    };
    let mut closest: Option<FullscreenMode> = None;
    for mode in modes {
        if w > mode.w {
            break;
        }
        if h > mode.h {
            continue;
        }
        if let Some(c) = closest {
            let (current_aspect, closest_aspect) =
                (mode.w as f32 / mode.h as f32, c.w as f32 / c.h as f32);
            if (aspect - closest_aspect).abs() < (aspect - current_aspect).abs() {
                continue;
            }
            if mode.w == c.w && mode.h == c.h {
                if (c.refresh_hz - refresh_hz).abs() < (mode.refresh_hz - refresh_hz).abs() {
                    continue;
                }
                if c.bytes_per_pixel > mode.bytes_per_pixel {
                    continue;
                }
            }
        }
        closest = Some(*mode);
    }
    closest
}

/// Why fractional V-Sync holds nothing at the display the settings screen is on, or None; VRR is off
/// here (the row says so before). The refresh has to be 2 to 4 times the frame rate
/// (`rate_multiple`). Fullscreen on Windows switches to the mode closest to the stream's size and
/// rate (`fullscreen_refresh_hz`, `closest_fullscreen_mode` over `fullscreen_modes`), so the note
/// names that mode's refresh; elsewhere the display keeps its own, and the display can change, so
/// the note names the refresh it is about. Wayland's Fullscreen is the compositor's and keeps the
/// refresh too. Under KMS (`kms`) the video planes switch to a mode of the connector's
/// (`kms::plan::pick_mode`), which the settings screen can't list (SDL's list says nothing of
/// interlaced modes), so there is no note. Nothing without a reported refresh.
pub(in crate::ui) fn fractional_vsync_display_reason(
    s: &Settings,
    display: &Display,
    fullscreen_modes: &[FullscreenMode],
    windows: bool,
    kms: bool,
) -> Option<String> {
    use nightjar_policy::vsync::rate_multiple;
    if kms || !display.refresh_reported || display.refresh_hz <= 0.0 {
        return None;
    }
    let (w, h, fps, _) = crate::stream_types::stream_mode(s, *display);
    let switched = (windows && s.window_mode == WindowMode::Fullscreen)
        .then(|| {
            closest_fullscreen_mode(
                fullscreen_modes,
                w as i32,
                h as i32,
                fps as f32,
                display.refresh_hz,
            )
        })
        .flatten()
        .map(|mode| mode.refresh_hz)
        .filter(|&hz| hz > 0.0 && (hz - display.refresh_hz).abs() > 0.01);
    let refresh_hz = switched.unwrap_or(display.refresh_hz);
    if let Some(2..) = rate_multiple(f64::from(refresh_hz), f64::from(fps)) {
        return None;
    }
    let shown = refresh_hz.round() as u32;
    Some(match switched {
        Some(_) => trf(
            "Not used at the {} Hz Fullscreen switches to: that isn’t 2 to 4 times the frame rate",
            &[&shown],
        ),
        None => trf(
            "Not used at this display’s {} Hz: that isn’t 2 to 4 times the frame rate",
            &[&shown],
        ),
    })
}

/// SDL's video driver, which only Linux asks for.
pub(in crate::ui) fn video_driver() -> String {
    #[cfg(target_os = "linux")]
    return (crate::platform_hooks::hooks().video_driver)();
    #[cfg(not(target_os = "linux"))]
    String::new()
}

/// Video position: the picture at the window's centre or its top (`align_video_top`).
pub(super) fn video_position_name(top: bool) -> &'static str {
    if top { tr("Top") } else { tr("Center") }
}

/// A Minimum resolution choice by its shorter side, as Android lists it: 720p.
pub(super) fn short_edge_name(edge: u32) -> String {
    format!("{edge}p")
}

/// The rows that show a preview card under their control (`settings_previews`): the settings whose
/// words nobody can picture. The setting, its keys and its values are the row's own; the card
/// only draws the value chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum Preview {
    FramePacing,
    Hdr,
    Upscaling,
    VideoSize,
}

const FRAME_PACING_LEGEND: &[(Mark, &str)] = &[
    (Mark::Bar, en("Frames shown")),
    (Mark::Dot, en("Frames arrive")),
    (Mark::Tick, en("Screen refresh")),
];
const HDR_LEGEND: &[(Mark, &str)] = &[
    (Mark::Line, en("What you see")),
    (Mark::Dashed, en("What the game draws")),
];
const UPSCALING_LEGEND: &[(Mark, &str)] = &[
    (Mark::Bar, en("What you see")),
    (Mark::Grid, en("Stream pixels")),
];
const VIDEO_SIZE_LEGEND: &[(Mark, &str)] =
    &[(Mark::Box, en("Video")), (Mark::Outline, en("Screen"))];

impl Preview {
    #[cfg(test)]
    pub(in crate::ui) const ALL: [Preview; 4] = [
        Preview::FramePacing,
        Preview::Hdr,
        Preview::Upscaling,
        Preview::VideoSize,
    ];

    /// The picture of the value `s` holds.
    pub(in crate::ui) fn picture(self, s: &Settings) -> Picture {
        match self {
            Preview::FramePacing => Picture::Pacing(s.frame_pacing, s.vsync),
            Preview::Hdr => Picture::Tone { hdr: s.hdr },
            Preview::Upscaling => Picture::Edge {
                upscaling: s.upscaling,
                sharpness: s.upscale_sharpness as f32 / 100.0,
            },
            Preview::VideoSize => Picture::Screen {
                scaling: s.video_scaling,
                top: s.align_video_top,
            },
        }
    }

    /// The name of the value `s` holds, as the row's control says it.
    pub(in crate::ui) fn caption(self, s: &Settings) -> &'static str {
        match self {
            Preview::FramePacing => tr(s.frame_pacing.label()),
            Preview::Hdr => {
                if s.hdr {
                    tr("On")
                } else {
                    tr("Off")
                }
            }
            Preview::Upscaling => tr(s.upscaling.label()),
            Preview::VideoSize => tr(s.video_scaling.label()),
        }
    }

    /// What the picture's marks mean, in English: amber, what the player gets, first.
    pub(in crate::ui) fn legend(self) -> &'static [(Mark, &'static str)] {
        match self {
            Preview::FramePacing => FRAME_PACING_LEGEND,
            Preview::Hdr => HDR_LEGEND,
            Preview::Upscaling => UPSCALING_LEGEND,
            Preview::VideoSize => VIDEO_SIZE_LEGEND,
        }
    }

    /// The card's words a search finds its row by: the legend, and the names of the values it can
    /// show that every device offers.
    pub(in crate::ui) fn search_words(self) -> Vec<&'static str> {
        use crate::config::{Upscaling, VideoScaling};
        let mut words: Vec<&'static str> = self
            .legend()
            .iter()
            .map(|(_, meaning)| tr(meaning))
            .collect();
        match self {
            Preview::FramePacing => {
                words.extend(FramePacing::ALL.iter().map(|mode| tr(mode.label())))
            }
            // On and Off name no setting.
            Preview::Hdr => {}
            Preview::Upscaling => words.extend(
                [Upscaling::Bilinear, Upscaling::Fsr1, Upscaling::Sgsr1]
                    .map(|mode| tr(mode.label())),
            ),
            Preview::VideoSize => words.extend(
                [
                    VideoScaling::Fit,
                    VideoScaling::Fill,
                    VideoScaling::Stretch,
                    VideoScaling::Native,
                ]
                .map(|mode| tr(mode.label())),
            ),
        }
        words
    }
}
