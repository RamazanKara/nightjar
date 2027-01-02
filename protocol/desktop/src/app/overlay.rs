//! What egui draws over the picture: the launch curtain while the game starts (`ui::launch_curtain`),
//! the stream's HUD (the statistics capsule, the toasts and the prompts of a stream without a
//! picture, `ui::stream_hud`), the Session and graphics page, the sheet of shortcuts, and the
//! Control Center (`control_center.rs` hosts it).

use super::*;
use nightjar_policy::launch::Leaving;

pub(super) const NATIVE_NOTE: &str = crate::strings::en(
    "Your graphics chip now decodes the video directly. If the picture looks wrong, open the Control Center and turn this off.",
);

pub(crate) type AudioDeviceEntry = (SDL_AudioDeviceID, String);

/// Cycles the host physical monitor privacy curtain through the modes the host offers:
/// `Off -> Blank -> Poster -> Off` on Windows/Linux and older hosts, `Off -> Blank -> Off`
/// on a Mac host that only offers `Blank`.
pub(crate) fn next_privacy_curtain_mode(
    status: &nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainStatus,
    offered: &[nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode],
) -> nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode {
    nightjar_policy::privacy_curtain::next_mode(status, offered)
}

/// Localized short label for a privacy curtain mode.
pub(crate) fn privacy_curtain_mode_label(
    mode: nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode,
) -> &'static str {
    use nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode;
    match mode {
        PrivacyCurtainMode::Off => tr("Off"),
        PrivacyCurtainMode::Blank => tr(strings::en("Blank")),
        PrivacyCurtainMode::Poster => tr(strings::en("Poster")),
        PrivacyCurtainMode::Unknown => tr("Unknown"),
    }
}

pub(crate) fn curtain_count(
    status: &nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainStatus,
) -> Option<String> {
    use nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode;
    if status.mode == PrivacyCurtainMode::Off {
        return None;
    }
    let total = status.monitors_total?;
    if total == 0
        || (status.monitors_covered >= total
            && !nightjar_policy::privacy_curtain::confirmed(status, status.mode))
    {
        return Some(tr(strings::en("Coverage unconfirmed")).to_owned());
    }
    Some(trf(
        strings::en("Monitors covered {}/{}"),
        &[&status.monitors_covered, &total],
    ))
}

enum PrivacyCurtainReply {
    Status(
        u64,
        Result<nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainStatus, String>,
    ),
    Set(
        u64,
        nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode,
        Result<nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainStatus, String>,
    ),
}

/// Async in-stream state for live Privacy Curtain control (`Feature::PrivacyCurtain`).
#[derive(Default)]
pub(crate) struct PrivacyCurtainControl {
    pub(crate) status:
        Option<nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainStatus>,
    pub(crate) loading: bool,
    pub(crate) toggling: bool,
    pub(crate) error: Option<String>,
    generation: u64,
    rx: Option<std::sync::mpsc::Receiver<PrivacyCurtainReply>>,
    tx: Option<std::sync::mpsc::Sender<PrivacyCurtainReply>>,
}

impl PrivacyCurtainControl {
    fn channel(&mut self) -> std::sync::mpsc::Sender<PrivacyCurtainReply> {
        if let Some(tx) = &self.tx {
            return tx.clone();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.tx = Some(tx.clone());
        self.rx = Some(rx);
        tx
    }

    pub(crate) fn reset(&mut self) {
        self.status = None;
        self.loading = false;
        self.toggling = false;
        self.error = None;
        self.generation = self.generation.wrapping_add(1);
        self.rx = None;
        self.tx = None;
    }

    /// True only once a successful current status read has completed and the host allows toggling.
    pub(crate) fn can_write(&self) -> bool {
        !self.toggling && self.status.as_ref().is_some_and(|s| s.can_toggle)
    }

    pub(crate) fn refresh(
        &mut self,
        client: std::sync::Arc<nightjar_core::http::HostClient>,
        waker: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) {
        if self.loading || self.toggling {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        let tx = self.channel();
        if let Err(err) = std::thread::Builder::new()
            .name("privacy-curtain-read".into())
            .spawn(move || {
                let res = client.privacy_curtain().map_err(|e| e.to_string());
                let _ = tx.send(PrivacyCurtainReply::Status(generation, res));
                waker();
            })
        {
            self.loading = false;
            self.error = Some(err.to_string());
        }
    }

    pub(crate) fn cycle(
        &mut self,
        client: std::sync::Arc<nightjar_core::http::HostClient>,
        waker: std::sync::Arc<dyn Fn() + Send + Sync>,
        offered: &[nightjar_core::http::native_api::privacy_curtain::PrivacyCurtainMode],
    ) {
        // Require a successful current status read before issuing any write.
        if !self.can_write() {
            return;
        }
        let Some(status) = self.status.as_ref() else {
            return;
        };
        let next = next_privacy_curtain_mode(status, offered);
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        // Explicitly clear `loading` whenever a write supersedes an in-flight read so refresh can
        // never wedge after the older generation's Status reply is dropped.
        self.loading = false;
        self.toggling = true;
        self.error = None;
        let tx = self.channel();
        if let Err(err) = std::thread::Builder::new()
            .name("privacy-curtain-set".into())
            .spawn(move || {
                let res = client.set_privacy_curtain(next).map_err(|e| e.to_string());
                let _ = tx.send(PrivacyCurtainReply::Set(generation, next, res));
                waker();
            })
        {
            self.toggling = false;
            self.error = Some(err.to_string());
        }
    }

    /// Drains finished privacy curtain replies without blocking; returns an optional toast.
    pub(crate) fn poll(&mut self) -> Option<String> {
        let rx = self.rx.as_ref()?;
        let mut toast = None;
        while let Ok(reply) = rx.try_recv() {
            match reply {
                PrivacyCurtainReply::Status(generation, res) => {
                    if generation != self.generation {
                        continue;
                    }
                    self.loading = false;
                    match res {
                        Ok(status) => {
                            self.status = Some(status);
                            self.error = None;
                        }
                        Err(e) => {
                            self.error = Some(e);
                        }
                    }
                }
                PrivacyCurtainReply::Set(generation, requested, res) => {
                    if generation != self.generation {
                        continue;
                    }
                    self.loading = false;
                    self.toggling = false;
                    match res {
                        Ok(status) => {
                            let label = privacy_curtain_mode_label(requested);
                            let confirmed =
                                nightjar_policy::privacy_curtain::confirmed(&status, requested);
                            let count = curtain_count(&status);
                            self.error = (!confirmed).then(|| {
                                trf(
                                    strings::en("Could not set privacy curtain to {}: {}"),
                                    &[
                                        &label,
                                        &count.as_deref().unwrap_or_else(|| tr("Unavailable")),
                                    ],
                                )
                            });
                            toast = self.error.clone().or(count).or_else(|| {
                                Some(trf(strings::en("Privacy curtain: {}"), &[&label]))
                            });
                            self.status = Some(status);
                        }
                        Err(e) => {
                            let label = privacy_curtain_mode_label(requested);
                            self.error = Some(e.clone());
                            toast = Some(trf(
                                strings::en("Could not set privacy curtain to {}: {}"),
                                &[&label, &e],
                            ));
                        }
                    }
                }
            }
        }
        toast
    }
}

/// Formats one selectable host display label (`Friendly Name · 2560 × 1440`).
pub(crate) fn format_display_label(
    d: &nightjar_core::http::native_api::monitor_switch::StreamDisplayInfo,
) -> String {
    let base = d.friendly_name.trim();
    let title = if base.is_empty() {
        trf("Display {}", &[&d.index.max(1)])
    } else {
        base.to_owned()
    };
    if d.width > 0 && d.height > 0 {
        format!("{title} · {} × {}", d.width, d.height)
    } else {
        title
    }
}

enum MonitorSwitchReply {
    List(
        u64,
        Result<nightjar_core::http::native_api::monitor_switch::StreamDisplaysResponse, String>,
    ),
    Switched(
        u64,
        String,
        Result<nightjar_core::http::native_api::monitor_switch::StreamDisplaysResponse, String>,
    ),
}

/// Async in-stream state for live mid-stream monitor switching (`Feature::MonitorSwitch`).
#[derive(Default)]
pub(crate) struct MonitorSwitchControl {
    pub(crate) snapshot:
        Option<nightjar_core::http::native_api::monitor_switch::StreamDisplaysResponse>,
    pub(crate) loading: bool,
    pub(crate) switching_to: Option<String>,
    pub(crate) error: Option<String>,
    generation: u64,
    rx: Option<std::sync::mpsc::Receiver<MonitorSwitchReply>>,
    tx: Option<std::sync::mpsc::Sender<MonitorSwitchReply>>,
}

impl MonitorSwitchControl {
    fn channel(&mut self) -> std::sync::mpsc::Sender<MonitorSwitchReply> {
        if let Some(tx) = &self.tx {
            return tx.clone();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.tx = Some(tx.clone());
        self.rx = Some(rx);
        tx
    }

    pub(crate) fn reset(&mut self) {
        self.snapshot = None;
        self.loading = false;
        self.switching_to = None;
        self.error = None;
        self.generation = self.generation.wrapping_add(1);
        self.rx = None;
        self.tx = None;
    }

    /// True ONLY when the stream is eligible to switch AND at least two displays are active.
    pub(crate) fn can_show(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.eligible && s.displays.len() >= 2)
    }

    pub(crate) fn refresh(
        &mut self,
        client: std::sync::Arc<nightjar_core::http::HostClient>,
        waker: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) {
        if self.loading || self.switching_to.is_some() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        let tx = self.channel();
        if let Err(err) = std::thread::Builder::new()
            .name("monitor-switch-read".into())
            .spawn(move || {
                let res = client.session_displays().map_err(|e| e.to_string());
                let _ = tx.send(MonitorSwitchReply::List(generation, res));
                waker();
            })
        {
            self.loading = false;
            self.error = Some(err.to_string());
        }
    }

    pub(crate) fn switch(
        &mut self,
        display_name: String,
        friendly_label: String,
        client: std::sync::Arc<nightjar_core::http::HostClient>,
        waker: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) {
        // Require a successful eligible current snapshot before issuing a monitor switch write.
        if self.switching_to.is_some() || !self.can_show() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        // Explicitly clear `loading` whenever a write supersedes an in-flight read so refresh
        // cannot wedge forever when the older generation's List reply is dropped.
        self.loading = false;
        self.switching_to = Some(display_name.clone());
        self.error = None;
        let tx = self.channel();
        if let Err(err) = std::thread::Builder::new()
            .name("monitor-switch-set".into())
            .spawn(move || {
                let res = client
                    .switch_session_display(&display_name)
                    .map_err(|e| e.to_string());
                let _ = tx.send(MonitorSwitchReply::Switched(
                    generation,
                    friendly_label,
                    res,
                ));
                waker();
            })
        {
            self.switching_to = None;
            self.error = Some(err.to_string());
        }
    }

    /// Drains finished display-list or switch replies without blocking; returns an optional toast.
    pub(crate) fn poll(&mut self) -> Option<String> {
        let rx = self.rx.as_ref()?;
        let mut toast = None;
        while let Ok(reply) = rx.try_recv() {
            match reply {
                MonitorSwitchReply::List(generation, res) => {
                    if generation != self.generation {
                        continue;
                    }
                    self.loading = false;
                    match res {
                        Ok(snapshot) => {
                            self.snapshot = Some(snapshot);
                            self.error = None;
                        }
                        Err(e) => {
                            self.error = Some(e);
                        }
                    }
                }
                MonitorSwitchReply::Switched(generation, label, res) => {
                    if generation != self.generation {
                        continue;
                    }
                    self.loading = false;
                    self.switching_to = None;
                    match res {
                        Ok(snapshot) => {
                            self.snapshot = Some(snapshot);
                            self.error = None;
                            toast = Some(trf(strings::en("Switched monitor to {}"), &[&label]));
                        }
                        Err(e) => {
                            self.error = Some(e.clone());
                            toast = Some(trf(strings::en("Could not switch monitor: {}"), &[&e]));
                        }
                    }
                }
            }
        }
        toast
    }
}

/// Cached DualSense USB audio device lists for the Control Center fold so expanding it never
/// enumerates OS audio endpoints on every rendered video frame.
pub(crate) struct ControllerAudioCache {
    outputs: Vec<AudioDeviceEntry>,
    inputs: Vec<AudioDeviceEntry>,
    dirty: bool,
    open_last_frame: bool,
}

impl Default for ControllerAudioCache {
    fn default() -> Self {
        Self {
            outputs: Vec::new(),
            inputs: Vec::new(),
            dirty: true,
            open_last_frame: false,
        }
    }
}

impl ControllerAudioCache {
    /// Marks cached audio endpoints stale after an SDL audio hotplug event.
    pub(crate) fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Marks the fold closed so the next open refreshes the cached lists once.
    pub(crate) fn on_fold_closed(&mut self) {
        self.open_last_frame = false;
    }

    /// Returns cached `(outputs, inputs)`, refreshing only when the fold transitions from closed
    /// to open or after [`Self::invalidate`].
    pub(crate) fn devices(&mut self) -> (&[AudioDeviceEntry], &[AudioDeviceEntry]) {
        self.devices_with(controller_audio::outputs, controller_audio::inputs)
    }

    pub(crate) fn devices_with(
        &mut self,
        fetch_outputs: impl FnOnce() -> Vec<AudioDeviceEntry>,
        fetch_inputs: impl FnOnce() -> Vec<AudioDeviceEntry>,
    ) -> (&[AudioDeviceEntry], &[AudioDeviceEntry]) {
        if self.dirty || !self.open_last_frame {
            self.outputs = fetch_outputs();
            self.inputs = fetch_inputs();
            self.dirty = false;
        }
        self.open_last_frame = true;
        (&self.outputs, &self.inputs)
    }
}

/// Resets cached host covers and launcher textures (`hosts` covers/ambients and `launcher`
/// logo/backdrop) after the GUI released or changed renderers.
pub(crate) fn reset_launcher_textures(
    hosts: &mut Hosts,
    launcher: &mut Launcher,
    ctx: &egui::Context,
) {
    hosts.renderer_changed();
    launcher.renderer_changed(ctx);
    #[cfg(feature = "demo-library")]
    {
        let mut hosts_view = hosts.ui_view();
        ui::demo::covers(&mut hosts_view, ctx);
        hosts.apply_ui_demo(hosts_view);
    }
}

/// Switches `gui` textures between the main window `main_renderer` and a stream overlay plane
/// `renderer` (`kms_scanout`), returning whether textures were released and owners must reset.
pub(crate) fn switch_overlay_target(
    gui_overlay: &mut *mut SDL_Renderer,
    main_renderer: *mut SDL_Renderer,
    renderer: *mut SDL_Renderer,
    gui: &mut Gui,
    overlay: &mut StreamOverlay,
) -> bool {
    let target = if renderer == main_renderer {
        std::ptr::null_mut()
    } else {
        renderer
    };
    if target == *gui_overlay {
        return false;
    }
    gui.release_renderer();
    gui.renderer_changed();
    overlay.drop_curtain_art();
    *gui_overlay = target;
    true
}

/// Moves `gui`, `hosts` covers, and `launcher` textures off an overlay plane renderer back onto
/// the main window's renderer (`kms_scanout`).
pub(crate) fn overlay_back_to_main(
    gui_overlay: &mut *mut SDL_Renderer,
    gui: &mut Gui,
    hosts: &mut Hosts,
    launcher: &mut Launcher,
) -> bool {
    if gui_overlay.is_null() {
        return false;
    }
    gui.release_renderer();
    gui.renderer_changed();
    reset_launcher_textures(hosts, launcher, &gui.ctx);
    *gui_overlay = std::ptr::null_mut();
    true
}

/// What Compact shows beside a new install's values: the player's choice of values
/// (`Streaming::compact_metrics`), this device's battery and the local clock.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CompactExtras {
    metrics: u32,
    battery_pct: Option<u8>,
    clock: Option<[u8; 5]>,
}

/// Compact's line with [`CompactExtras`], made once per window and change.
struct CachedCompact {
    revision: u64,
    extras: CompactExtras,
    compact: stream::overlay::Compact,
}

#[derive(Default)]
struct HudTitle(Option<(String, String, std::sync::Arc<str>)>);

impl HudTitle {
    fn get(&mut self, app_name: &str, host_name: &str) -> &std::sync::Arc<str> {
        if self
            .0
            .as_ref()
            .is_none_or(|(app, host, _)| app != app_name || host != host_name)
        {
            self.0 = Some((
                app_name.to_owned(),
                host_name.to_owned(),
                format!("{app_name} · {host_name}").into(),
            ));
        }
        &self.0.as_ref().expect("populated above").2
    }
}

/// UI-owned in-stream menu/overlay state lifted off [`stream::Streaming`].
#[derive(Default)]
pub(crate) struct StreamOverlay {
    /// Split screen's selector over the stream, while it is up (`app::split`).
    pub(crate) split_selector: Option<ui::split_screen::SelectorView>,
    /// Its Done was clicked.
    pub(crate) split_selector_done: bool,
    /// The question about a USB device that was plugged in during the stream (`app::usb_plugged`).
    pub(crate) usb: super::usb_plugged::OverStream,
    /// What the starting side's PC asks first, and the half that asks it (`app::split`).
    pub(crate) split_question: Option<(SDL_FRect, ui::split_screen::QuestionView)>,
    /// Its answer, clicked.
    pub(crate) split_answer: Option<ui::split_screen::Answer>,
    /// The half whose side starts beside the one playing, and what it says (`app::split`).
    pub(crate) split_connecting: Option<(SDL_FRect, String)>,
    /// Split screen's row in the Control Center, while both sides play.
    pub(crate) split_card: Option<ui::split_screen::CardView>,
    /// Split screen: the controllers that drive the Control Center, where they are not the shown
    /// side's own (`split::menu_pads`).
    pub(crate) split_driver: Option<MenuHands>,
    /// The row's form for adding a second PC, on a stream that is not split.
    pub(crate) split_add: Option<ui::split_screen::AddView>,
    /// What that row asked for, for the app's next frame.
    pub(crate) split_action: Option<ui::split_screen::CardAction>,
    pub(crate) menu: control_center::Navigation,
    // The menu can close between two draws, including via its controller combo.
    pub(crate) editor_context: Option<egui::Context>,
    /// What was in the hand last while the Control Center was open: its hints name that device.
    pub(crate) input: input_source::InputSource,
    /// The last input was a finger on the screen.
    pub(crate) finger: bool,
    pub(crate) controller_audio: ControllerAudioCache,
    /// Row to restore when returning from a PC command confirmation.
    pub(crate) command_focus: Option<egui::Id>,
    pub(crate) session_page: Option<session_page::Page>,
    pub(crate) session_link: String,
    pub(crate) session_page_requested: bool,
    pub(crate) pending_exit: Option<page_hosts::PendingExit>,
    pub(crate) session_snapshot: page_hosts::SessionSnapshot,
    /// What Leave leaves: the PC's desktop, or a game that the launch option (the CLI's and the secondary
    /// display's policy included) quits too.
    pub(crate) leaving: Leaving,
    /// The held buttons while the menu is open, for its show/hide combo (`menu_combo::Gate`).
    pub(crate) menu_gate: nightjar_policy::controller::menu_combo::Gate,
    /// Guide held while the menu is open, which closes it.
    pub(crate) menu_hold: super::session::MenuHold,
    /// The game's cover from the launcher's PC, while the launch curtain is down.
    pub(crate) curtain_art: Option<nightjar_desktop_ui::hosts::Art>,
    /// Its wide art, and the launcher's stage where the start kept it.
    pub(crate) curtain_wide: Option<nightjar_desktop_ui::hosts::Art>,
    pub(crate) curtain_kept: Option<ui::KeptStart>,
    /// The wide art stayed in a small memory for the curtain, and goes as it lifts.
    pub(crate) curtain_holds_wide: bool,
    /// Whether the previous overlay pass had the Control Center open, so closing it flushes
    /// egui's platform cursor reset once instead of leaving `PointingHand` stuck.
    pub(crate) menu_was_visible: bool,
    /// Offered host update version for the streaming PC when it advertises `Feature::HostUpdate`.
    pub(crate) host_update_version: Option<String>,
    /// Set when the player confirms an in-stream host update from the Control Center; consumed on stream end.
    pub(crate) install_host_update: bool,
    /// Launcher UI zoom and Control Center scale in percent (0 = Auto), synced from launcher settings.
    pub(crate) ui_zoom: u32,
    pub(crate) control_center_scale: u32,
    /// Main settings' saved sound destination, refreshed by `save_stream_settings`.
    pub(crate) saved_sound_destination: Option<nightjar_policy::choices::SoundDestination>,
    /// Destination picked in Control Center → Audio for the next stream (does not alter this stream).
    pub(crate) next_sound_destination: Option<nightjar_policy::choices::SoundDestination>,
    /// Optional draggable translucent orb that opens the Control Center on click.
    pub(crate) floating_orb: ui::stream_hud::FloatingOrbState,
    /// The magnifier's lens. It stays from stream to stream: a reconnect finds it open.
    pub(crate) magnifier: magnifier::StreamMagnifier,
    /// Touch finger currently owning a floating orb press/drag so secondary fingers do not steal it.
    pub(crate) floating_orb_finger: Option<SDL_FingerID>,
    /// Per-frame cached iOS display metrics populated in `App::stream_frame`.
    pub(crate) cached_ios_info: Option<ios_bridge::DisplayInfo>,
    /// Cached display mode for the stream window, populated in `begin_stream` and invalidated on
    /// SDL window/display/mode events so `stream_frame` avoids querying SDL every frame.
    pub(crate) cached_display: Option<Display>,
    /// Monotonic revision bumped whenever `Streaming::update_overlay()` refreshes stats (~1 Hz),
    /// hashed in `overlay_digest` instead of re-hashing every stats string at 240 Hz.
    pub(crate) overlay_revision: u64,
    /// Cached compact overlay line with battery & local clock appended, rebuilt only when
    /// `(overlay_revision, battery_percent, clock_bytes)` changes.
    cached_compact: Option<CachedCompact>,
    /// Interactive in-stream On-Screen Controls Layout Editor state.
    pub(crate) osc_editor: ui::onscreen_pad::EditorState,
    shortcut_editor: Option<ui::ShortcutEditor>,
    /// Translucent On-Screen PC Keyboard overlay state.
    pub(crate) pc_keyboard: ui::pc_keyboard::PcKeyboardState,
    /// The fingers that landed beside the open PC keyboard, which are the PC's until they lift.
    pub(crate) fingers_beside_keyboard: Vec<(SDL_TouchID, SDL_FingerID)>,
    /// Opens the system soft keyboard right after Control Center closes.
    pub(crate) open_soft_keyboard: bool,
    /// How to get to the menu and out, still to be said over the first game's picture.
    pub(crate) menu_hint: Option<String>,
    /// Set when the player edits or resets the on-screen virtual gamepad layout.
    pub(crate) osc_layout_dirty: bool,
    /// Debounced async disk writer for problem reports, stream settings, and OSC layouts.
    pub(crate) disk_io: super::session::StreamDiskIo,
    /// Cached formatted `"app · host"` title so visible HUD frames avoid allocating every frame.
    cached_title: HudTitle,
    other_title: HudTitle,
    /// Snapshot before menu actions can replace the stream's toast.
    cached_toast: Option<std::sync::Arc<str>>,
    /// Cached UTF-8 script scan for `(app_name, host_name)` so `ensure_overlay_fonts` avoids
    /// rescanning session titles on every frame.
    title_scripts: Option<(String, String, theme::ScriptSet)>,
    /// Interface language whose overlay fallback fonts are already settled in `egui::Context`.
    fonts_settled: Option<(strings::Lang, theme::ScriptSet)>,
    /// Whether a finger opened the Control Center that is open. It keeps the size it opened with,
    /// whatever is used in it.
    center_by_touch: Option<bool>,
    /// The opening it is from ([`stream::MenuTurn::opening`]).
    center_opening: u32,
    /// Cached `(center_by_touch, ui_zoom, control_center_scale)` for `follow_overlay_zoom`.
    zoom_key: Option<(Option<bool>, u32, u32, strings::Lang)>,
    /// Set when an SDL window/display/scale event invalidates the cached overlay zoom.
    pub(crate) zoom_dirty: bool,
    /// Cached zoom factor from the last `follow_overlay_zoom` evaluation.
    cached_zoom_factor: Option<f32>,
    /// What the performance overlay's size follows on this screen, worked out with the zoom.
    pub(crate) stats_on: Option<nightjar_policy::overlay::SizeOn>,
    /// Last `MobileContext` stored in `egui::Context`, avoiding redundant non-iOS write locks.
    mobile_context_set: Option<ui::safe_area::MobileContext>,
    /// Latest agent safety HUD snapshot published by `McpBridge` (None when disabled).
    pub(crate) stream_consent: ui::stream_hud::StreamConsent,
    pub(crate) measurement_grant:
        Option<nightjar_core::http::native_api::mcp_ipc::assist::AssistGrant>,
    pub(crate) measurement_activity:
        Vec<nightjar_core::http::native_api::mcp_ipc::assist::AssistActivity>,
    pub(crate) end_measurements: bool,
    pub(crate) agent_hud: Option<nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
    /// Whether the AI agent banner's last-5 actions mini-feed is currently expanded.
    pub(crate) agent_feed_open: bool,
    /// Exact rendered screen-space rect of the interactive MCP agent banner (excluding the
    /// non-interactable 2 px perimeter border), retained for local pointer hit-testing.
    pub(crate) agent_banner_rect: Option<egui::Rect>,
    /// True while a mouse button press sequence initiated inside `agent_banner_rect` is active,
    /// consuming the full press-to-release sequence locally without reaching the remote stream.
    pub(crate) agent_banner_pointer_active: bool,
    /// Mouse buttons with a locally captured press.
    agent_banner_pointer_buttons: Vec<u8>,
    /// True while egui last observed pointer hover inside `agent_banner_rect`.
    agent_banner_hovered: bool,
    /// Active direct-touch finger IDs whose `SDL_EVENT_FINGER_DOWN` started inside
    /// `agent_banner_rect`; every subsequent event for these fingers is consumed locally.
    agent_banner_fingers: Vec<u64>,
    /// Primary banner-owned touch finger currently driving egui primary pointer press/release.
    agent_banner_primary_finger: Option<u64>,
    /// True while a synthetic SDL touch-mouse press (`SDL_TOUCH_MOUSEID`) initiated on the banner
    /// is held, so duplicate mouse events are swallowed without reaching egui or the remote PC.
    agent_banner_synth_touch_mouse: bool,
    /// Active native SDL3 stylus/pen IDs whose `SDL_EVENT_PEN_DOWN` started inside
    /// `agent_banner_rect`; the entire stroke is consumed locally and never reaches the remote PC.
    agent_banner_pens: Vec<u32>,
    /// Primary banner-owned pen ID currently driving egui primary pointer press/release.
    agent_banner_primary_pen: Option<u32>,
    /// Active `(pen_id, button)` barrel buttons pressed inside `agent_banner_rect` or mid-stroke.
    agent_banner_pen_buttons: Vec<(u32, u8)>,
    /// True while a native stylus hover last landed inside `agent_banner_rect`.
    agent_banner_pen_hovered: bool,
    /// True while a synthetic SDL pen-mouse press (`SDL_PEN_MOUSEID`) initiated on the banner
    /// is held, so duplicate mouse events are swallowed without reaching egui or the remote PC.
    agent_banner_synth_pen_mouse: bool,
    /// Pending action clicked on the AI agent HUD banner, consumed by `poll_mcp_bridge_streaming`.
    pub(crate) pending_agent_action: Option<ui::stream_hud::AgentBannerAction>,
    /// Async in-stream live Privacy Curtain state (`Feature::PrivacyCurtain`).
    pub(crate) privacy_curtain: PrivacyCurtainControl,
    /// Async in-stream live Monitor Switcher state (`Feature::MonitorSwitch`).
    pub(crate) monitor_switch: MonitorSwitchControl,
    /// Generated frames of the running game (`Feature::FrameGeneration`).
    pub(crate) frame_generation: nightjar_desktop_ui::ui::frame_generation::Control,
    /// Armed when Screenshot is requested from Control Center or Radial Quick Wheel so capture
    /// runs on the next clean video frame after the overlay closes.
    pub(crate) screenshot_after_menu: bool,
    /// Hold-Start 8-sector Radial Quick Wheel state machine (`nightjar_policy::radial_wheel`).
    pub(crate) radial_wheel: nightjar_policy::radial_wheel::RadialWheelState,
    /// What sits in the wheel's places, read as Start goes down: a change in the settings never
    /// moves something under a thumb that is already choosing.
    pub(crate) wheel: nightjar_policy::wheel_slots::Wheel,
    /// Monotonic clock origin for converting `Instant::now()` to millisecond timestamps for the wheel.
    pub(crate) radial_wheel_origin: Option<Instant>,
    /// Controller brand style of the pad currently holding Start on the radial wheel.
    pub(crate) radial_wheel_pad_style: Option<nightjar_policy::input_glyphs::Style>,
    /// Pointer interaction from `ui::radial_wheel::draw`, consumed right after `present()`.
    pub(crate) pending_radial_action: Option<ui::radial_wheel::Action>,
    /// Only this stream's guidance can enable the action, even after its toast expires.
    native_note_offered: bool,
    turn_off_native: bool,
    /// Deferred synthetic button release after a short tap when the radial wheel is enabled.
    pub(crate) pending_radial_start_tap: Option<(SDL_JoystickID, SDL_GamepadButton, Instant)>,
}

/// Classification of a stream-window mouse event for [`StreamOverlay::route_agent_banner_mouse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentBannerMouseEvent {
    Motion { pos: egui::Pos2, buttons_down: bool },
    ButtonDown { pos: egui::Pos2, button: u8 },
    ButtonUp { pos: egui::Pos2, button: u8 },
    Wheel { pos: egui::Pos2 },
}

/// Classification of a direct-touch finger event for [`StreamOverlay::route_agent_banner_touch`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AgentBannerTouchEvent {
    Down { finger_id: u64, pos: egui::Pos2 },
    Motion { finger_id: u64, pos: egui::Pos2 },
    Up { finger_id: u64, pos: egui::Pos2 },
    Canceled { finger_id: u64 },
}

/// Classification of a native SDL3 stylus/pen event for [`StreamOverlay::route_agent_banner_pen`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AgentBannerPenEvent {
    ProximityIn {
        pen_id: u32,
    },
    ProximityOut {
        pen_id: u32,
    },
    Motion {
        pen_id: u32,
        pos: egui::Pos2,
        tip_down: bool,
    },
    Down {
        pen_id: u32,
        pos: egui::Pos2,
    },
    Up {
        pen_id: u32,
        pos: egui::Pos2,
    },
    Axis {
        pen_id: u32,
        pos: egui::Pos2,
        tip_down: bool,
    },
    ButtonDown {
        pen_id: u32,
        pos: egui::Pos2,
        button: u8,
    },
    ButtonUp {
        pen_id: u32,
        pos: egui::Pos2,
        button: u8,
    },
}

/// Local egui pointer side effect emitted when the MCP agent banner consumes a touch/pen event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AgentBannerLocalPointer {
    /// Swallow event locally without synthesizing an egui pointer change.
    SwallowOnly,
    /// Move egui pointer to `pos`.
    Move(egui::Pos2),
    /// Move egui pointer to `pos` and press the primary button.
    Press(egui::Pos2),
    /// Move egui pointer to `pos`, release the primary button, and optionally clear hover.
    Release { pos: egui::Pos2, pointer_gone: bool },
    /// Clear egui pointer hover/press state.
    PointerGone,
}

/// How the stream event loop routes a touch or pen event while the MCP agent banner is visible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AgentBannerContactRouting {
    PassToStream,
    PassToStreamAndClearHover,
    ConsumeLocally(AgentBannerLocalPointer),
}

/// How the stream event loop routes a pointer event while the MCP agent banner is visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentBannerPointerRouting {
    /// Forward the event straight to the floating orb, curtain, and remote stream.
    PassToStream,
    /// Inject `egui::Event::PointerGone` + redraw to clear banner hover, then forward.
    PassToStreamAndClearHover,
    /// Route the event locally to egui and consume it (never reach orb/curtain/remote stream).
    ConsumeLocally,
}

impl StreamOverlay {
    /// The first game's line on the menu and the way out, once: when `ready`, its picture there and
    /// nothing else being said. Whoever finds the menu before needs no line.
    pub(crate) fn say_menu_hint(
        &mut self,
        main: &mut config::Settings,
        menu: bool,
        ready: bool,
    ) -> Option<String> {
        if menu {
            self.menu_hint = None;
        }
        let hint = self.menu_hint.take_if(|_| ready)?;
        main.menu_hint_shown = true;
        Some(hint)
    }

    /// The first native stream under Automatic offers a way back to FFmpeg.
    pub(crate) fn offer_native_note(
        &mut self,
        main: &mut config::Settings,
        live: &config::Settings,
        split_active: bool,
        ready: impl FnOnce() -> bool,
    ) -> bool {
        // The app enters split screen before the first frame assigns the two views.
        if !main.native_decoders_note
            || split_active
            || main.native_decoding != config::NativeDecoding::Automatic
            || live.native_decoding != config::NativeDecoding::Automatic
            || !ready()
        {
            return false;
        }
        main.native_decoders_note = false;
        self.native_note_offered = true;
        true
    }

    pub(crate) fn take_turn_off_native(&mut self) -> bool {
        std::mem::take(&mut self.turn_off_native) && std::mem::take(&mut self.native_note_offered)
    }

    fn native_note_action(&self, live: &config::Settings, toast: Option<&str>) -> bool {
        self.native_note_offered
            && live.native_decoding == config::NativeDecoding::Automatic
            && toast.is_none_or(|text| text == tr(NATIVE_NOTE))
    }

    /// Another PC's stream is shown, or none: what the PC before said about its displays, its
    /// curtain and its game's frames is not this one's. Each is asked again with the next frame of the open
    /// menu, or as it opens.
    pub(crate) fn forget_pc(&mut self) {
        self.menu.another_pc();
        self.privacy_curtain.reset();
        self.monitor_switch.reset();
        self.frame_generation.reset();
    }

    /// Before each frame: a closed menu that does not fade out is gone with it, and each opening measures
    /// anew, also when nothing was drawn since the last one.
    fn follow_menu(&mut self, turn: &mut stream::MenuTurn, open: bool, leaving: bool) {
        if !leaving {
            turn.is_gone();
        }
        let opening = turn.opening();
        if std::mem::replace(&mut self.center_opening, opening) != opening || !open && !leaving {
            self.center_by_touch = None;
        }
    }

    /// Whether a finger opened the Control Center, None while it is closed (`open` false).
    fn center_opened_by(&mut self, open: bool) -> Option<bool> {
        self.center_by_touch = open.then(|| self.center_by_touch.unwrap_or(self.finger));
        self.center_by_touch
    }

    /// Whether split screen has a panel up that takes the keys, the controllers and the pointer:
    /// the selector, or a starting side's question.
    pub(crate) fn split_panel_shown(&self) -> bool {
        self.split_selector.is_some() || self.split_question.is_some()
    }

    /// Whether the floating Control Center button shows: where it is on, and while a finger plays
    /// where the system keeps the tap that opens the Control Center. A finger also needs it while a
    /// game has the mouse; `curtain` is the launch curtain.
    pub(crate) fn floating_button_visible(&self, s: &Streaming, curtain: bool) -> bool {
        !self.osc_editor.active
            && ui::stream_hud::floating_button_visible_for(
                cfg!(target_os = "ios") || self.finger,
                // On a monitor's touchpad it is the way to the Control Center: nothing else shows.
                s.floating_button_enabled()
                    || s.on_monitor()
                    || (self.finger && s.floating_button_stands_in()),
                s.is_captured_relative(),
                s.is_focused(),
                s.menu_visible,
                curtain,
                s.audio_only(),
            )
    }

    /// Whether this finger is the PC's while the PC keyboard is open: it landed `at` a place beside
    /// the keyboard, or did so before.
    pub(crate) fn takes_finger_beside_keyboard(
        &mut self,
        finger: (SDL_TouchID, SDL_FingerID),
        kind: SDL_EventType,
        at: egui::Pos2,
    ) -> bool {
        let had = self.fingers_beside_keyboard.contains(&finger);
        if kind == SDL_EVENT_FINGER_DOWN {
            let covered = |rect: Option<egui::Rect>| rect.is_some_and(|r| r.contains(at));
            // Before its first frame nobody knows where the keyboard is.
            let beside = self.pc_keyboard.last_rect.is_some()
                && !covered(self.pc_keyboard.last_rect)
                && !covered(self.agent_banner_rect);
            self.fingers_beside_keyboard.retain(|&f| f != finger);
            if beside {
                self.fingers_beside_keyboard.push(finger);
            }
            return beside;
        }
        if kind != SDL_EVENT_FINGER_MOTION {
            self.fingers_beside_keyboard.retain(|&f| f != finger);
        }
        had
    }

    /// Monotonic millisecond timestamp for [`nightjar_policy::radial_wheel::RadialWheelState`].
    pub(crate) fn radial_now_ms(&mut self) -> u64 {
        let origin = *self.radial_wheel_origin.get_or_insert_with(Instant::now);
        origin.elapsed().as_millis().min(u64::MAX as u128) as u64
    }

    /// Overlay opacity and Overlay size as `s` has them, in a pass of `ctx`.
    fn stats_look(&self, ctx: &egui::Context, s: &Streaming) -> ui::stream_hud::StatsLook {
        let on = self
            .stats_on
            .unwrap_or_else(|| ui::viewport_scale::overlay_size_here(ctx, false));
        ui::stream_hud::StatsLook::sized(s.overlay_opacity, s.overlay_size, on, ctx)
    }

    fn cache_toast(&mut self, text: Option<&str>) {
        if self.cached_toast.as_deref() != text {
            self.cached_toast = text.map(std::sync::Arc::from);
        }
    }

    fn compact_cached(
        &mut self,
        extras: CompactExtras,
        base: impl FnOnce() -> stream::overlay::Compact,
    ) -> &stream::overlay::Compact {
        let revision = self.overlay_revision;
        let cached = self.cached_compact.as_ref();
        if cached.is_none_or(|c| (c.revision, c.extras) != (revision, extras)) {
            let clock = extras.clock.as_ref();
            let clock = clock.and_then(|bytes| std::str::from_utf8(bytes).ok());
            self.cached_compact = Some(CachedCompact {
                revision,
                extras,
                compact: base().with_device_info(extras.battery_pct, clock),
            });
        }
        &self
            .cached_compact
            .as_ref()
            .expect("populated above")
            .compact
    }

    /// Ensures overlay fallback fonts for `lang` and the session's `app_name`/`host_name` without
    /// rescanning immutable title strings or locking `ctx` once fonts have settled. Runs ahead of
    /// the overlay's pass.
    pub(crate) fn ensure_fonts(
        &mut self,
        ctx: &egui::Context,
        lang: strings::Lang,
        app_name: &str,
        host_name: &str,
    ) {
        let title_scripts = match &self.title_scripts {
            Some((app, host, scripts)) if app == app_name && host == host_name => *scripts,
            _ => {
                let mut scripts = theme::ScriptSet::from_text(app_name);
                scripts.merge(theme::ScriptSet::from_text(host_name));
                self.title_scripts = Some((app_name.to_owned(), host_name.to_owned(), scripts));
                self.fonts_settled = None;
                scripts
            }
        };
        if self
            .fonts_settled
            .is_some_and(|(settled_lang, _)| settled_lang == lang)
        {
            return;
        }
        self.fonts_settled = None;
        let mut scripts = theme::ScriptSet::current(ctx);
        scripts.merge(title_scripts);
        theme::fonts_before_pass(ctx, lang, scripts);
        let wanted = scripts.without_primary(lang);
        let settled = ctx.data(|d| d.get_temp::<strings::Lang>(theme::fonts_key()) == Some(lang))
            && theme::ScriptSet::current(ctx) == wanted;
        if settled {
            self.fonts_settled = Some((lang, wanted));
        }
    }

    pub(crate) fn close_session_page(&mut self, streaming: &mut Streaming) {
        if self
            .session_page
            .as_ref()
            .is_some_and(session_page::Page::busy)
        {
            return;
        }
        self.session_page = None;
        streaming.session_page_open = false;
        streaming.session_page_busy = false;
        streaming.needs_redraw = true;
    }

    fn prepare_menu_input(&mut self, ctx: &egui::Context) {
        ui::numpad::set_pad_active(ctx, matches!(self.input, input_source::InputSource::Pad(_)));
        if matches!(self.menu.page, stream_menu::Page::Editor(_)) {
            self.editor_context.get_or_insert_with(|| ctx.clone());
        } else {
            self.clear_editor_keypad();
        }
    }

    /// Lets go of the pictures the launch curtain shows.
    pub(super) fn drop_curtain_art(&mut self) {
        self.curtain_art = None;
        self.curtain_wide = None;
    }

    pub(super) fn clear_editor_keypad(&mut self) {
        if let Some(ctx) = self.editor_context.take() {
            ui::numpad::clear(&ctx);
        }
    }

    pub(super) fn back_from_page(&mut self, ctx: &egui::Context, pending: &mut Option<usize>) {
        if !ui::numpad::dismiss(ctx) {
            self.menu.back_from_page(ctx, pending);
        }
    }

    pub(crate) fn sync_to_stream(&mut self, streaming: &mut Streaming) {
        if !streaming.menu_visible {
            self.session_page = None;
            self.pending_exit = None;
            self.session_page_requested = false;
            self.menu_gate = Default::default();
            self.menu_hold = Default::default();
            streaming.pending_command = None;
            self.command_focus = None;
            self.controller_audio.on_fold_closed();
            // Closed: the next frame the Control Center draws is an opening, back where it was left.
            self.clear_editor_keypad();
            self.menu.closed();
        }
        streaming.session_page_open = self.session_page.is_some();
        streaming.session_page_busy = self
            .session_page
            .as_ref()
            .is_some_and(session_page::Page::busy);
    }

    /// Whether the MCP AI agent safety/approval/killed banner is visible on this frame.
    pub(crate) fn agent_banner_visible(&self) -> bool {
        self.measurement_grant.is_some()
            || self.agent_hud.as_ref().is_some_and(|hud| {
                hud.active
                    || hud.paused
                    || matches!(
                        hud.state,
                        nightjar_core::http::native_api::mcp_ipc::AgentState::AwaitingApproval
                            | nightjar_core::http::native_api::mcp_ipc::AgentState::Killed
                    )
            })
    }

    /// Whether the MCP agent banner currently requires direct local pointer interaction
    /// (`AwaitingApproval`, where Approve/Deny are pointer-only decisions).
    pub(crate) fn agent_banner_requires_local_pointer(&self) -> bool {
        self.agent_hud.as_ref().is_some_and(|hud| {
            hud.state == nightjar_core::http::native_api::mcp_ipc::AgentState::AwaitingApproval
        })
    }

    /// Whether any mouse, touch, or pen sequence started inside `agent_banner_rect` is still active.
    pub(crate) fn agent_banner_any_pointer_active(&self) -> bool {
        self.agent_banner_pointer_active
            || !self.agent_banner_fingers.is_empty()
            || !self.agent_banner_pens.is_empty()
            || !self.agent_banner_pen_buttons.is_empty()
            || self.agent_banner_synth_touch_mouse
            || self.agent_banner_synth_pen_mouse
    }

    /// Resets transient mouse pointer-capture / hover state for the MCP agent banner.
    /// Returns `true` if egui should receive `PointerGone` to clear hover/press state.
    pub(crate) fn reset_agent_banner_pointer(&mut self) -> bool {
        let had = self.agent_banner_pointer_active
            || !self.agent_banner_pointer_buttons.is_empty()
            || self.agent_banner_hovered;
        self.agent_banner_pointer_active = false;
        self.agent_banner_pointer_buttons.clear();
        self.agent_banner_hovered = false;
        had
    }

    /// Clears transient banner hover state when the banner hides while preserving any in-flight
    /// held mouse/touch/pen contacts so their trailing release events are still swallowed locally.
    pub(crate) fn clear_agent_banner_hover(&mut self) -> bool {
        let had = self.agent_banner_hovered || self.agent_banner_pen_hovered;
        self.agent_banner_hovered = false;
        self.agent_banner_pen_hovered = false;
        had && !self.agent_banner_any_pointer_active()
    }

    /// Resets all mouse, touch, and pen banner tracking (e.g. on focus loss or stream end).
    /// Returns `true` if egui should receive `PointerGone` to clear hover/press state.
    pub(crate) fn reset_agent_banner_all(&mut self) -> bool {
        let had = self.reset_agent_banner_pointer()
            || !self.agent_banner_fingers.is_empty()
            || self.agent_banner_primary_finger.is_some()
            || self.agent_banner_synth_touch_mouse
            || !self.agent_banner_pens.is_empty()
            || self.agent_banner_primary_pen.is_some()
            || !self.agent_banner_pen_buttons.is_empty()
            || self.agent_banner_pen_hovered
            || self.agent_banner_synth_pen_mouse;
        self.agent_banner_fingers.clear();
        self.agent_banner_primary_finger = None;
        self.agent_banner_synth_touch_mouse = false;
        self.agent_banner_pens.clear();
        self.agent_banner_primary_pen = None;
        self.agent_banner_pen_buttons.clear();
        self.agent_banner_pen_hovered = false;
        self.agent_banner_synth_pen_mouse = false;
        had
    }

    /// Swallows SDL3's synthesized touch-mouse (`SDL_TOUCH_MOUSEID`) or pen-mouse
    /// (`SDL_PEN_MOUSEID`) events targeting `agent_banner_rect` or belonging to an active
    /// banner-owned touch/pen sequence so native touch/pen handlers drive egui cleanly once
    /// without double-clicks or leaking synthetic clicks to the remote stream.
    pub(crate) fn route_agent_banner_synthetic_mouse(
        &mut self,
        is_pen: bool,
        event: AgentBannerMouseEvent,
    ) -> bool {
        let rect = self.agent_banner_rect;
        let has_native_active = if is_pen {
            !self.agent_banner_pens.is_empty()
                || !self.agent_banner_pen_buttons.is_empty()
                || self.agent_banner_pen_hovered
        } else {
            !self.agent_banner_fingers.is_empty()
        };
        let synth_active = if is_pen {
            &mut self.agent_banner_synth_pen_mouse
        } else {
            &mut self.agent_banner_synth_touch_mouse
        };
        match event {
            AgentBannerMouseEvent::ButtonDown { pos, .. } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if inside || *synth_active || has_native_active {
                    *synth_active = true;
                    true
                } else {
                    false
                }
            }
            AgentBannerMouseEvent::ButtonUp { .. } => {
                if *synth_active || has_native_active {
                    *synth_active = false;
                    true
                } else {
                    false
                }
            }
            AgentBannerMouseEvent::Motion { pos, buttons_down } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if *synth_active {
                    if !buttons_down {
                        *synth_active = false;
                    }
                    true
                } else if has_native_active {
                    true
                } else {
                    !buttons_down && inside
                }
            }
            AgentBannerMouseEvent::Wheel { pos } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                inside || *synth_active || has_native_active
            }
        }
    }

    /// Pure touch-routing decision for direct-touch `SDL_EVENT_FINGER_*` events. Any touch
    /// sequence starting inside `agent_banner_rect` is tracked by finger ID and consumed locally
    /// through lift/cancel so it never reaches `input.rs` or the remote PC, while touches starting
    /// outside the banner pass straight to the stream.
    pub(crate) fn route_agent_banner_touch(
        &mut self,
        event: AgentBannerTouchEvent,
    ) -> AgentBannerContactRouting {
        let rect = self.agent_banner_rect;
        match event {
            AgentBannerTouchEvent::Down { finger_id, pos } => {
                if rect.is_some_and(|r| r.contains(pos)) {
                    if !self.agent_banner_fingers.contains(&finger_id) {
                        self.agent_banner_fingers.push(finger_id);
                    }
                    if self.agent_banner_primary_finger.is_none() {
                        self.agent_banner_primary_finger = Some(finger_id);
                        AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::Press(
                            pos,
                        ))
                    } else {
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::SwallowOnly,
                        )
                    }
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerTouchEvent::Motion { finger_id, pos } => {
                if self.agent_banner_fingers.contains(&finger_id) {
                    if self.agent_banner_primary_finger == Some(finger_id) {
                        AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::Move(
                            pos,
                        ))
                    } else {
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::SwallowOnly,
                        )
                    }
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerTouchEvent::Up { finger_id, pos } => {
                if let Some(idx) = self
                    .agent_banner_fingers
                    .iter()
                    .position(|&id| id == finger_id)
                {
                    self.agent_banner_fingers.swap_remove(idx);
                    if self.agent_banner_primary_finger == Some(finger_id) {
                        self.agent_banner_primary_finger = None;
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::Release {
                                pos,
                                pointer_gone: true,
                            },
                        )
                    } else {
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::SwallowOnly,
                        )
                    }
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerTouchEvent::Canceled { finger_id } => {
                if let Some(idx) = self
                    .agent_banner_fingers
                    .iter()
                    .position(|&id| id == finger_id)
                {
                    self.agent_banner_fingers.swap_remove(idx);
                    if self.agent_banner_primary_finger == Some(finger_id) {
                        self.agent_banner_primary_finger = None;
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::PointerGone,
                        )
                    } else {
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::SwallowOnly,
                        )
                    }
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
        }
    }

    fn has_banner_pen_button(&self, pen_id: u32) -> bool {
        self.agent_banner_pen_buttons
            .iter()
            .any(|&(id, _)| id == pen_id)
    }

    /// Bitmask of `SDL_PenInputFlags` owned locally by the MCP agent banner for `pen_id`
    /// (locally held barrel buttons and any locally owned tip press).
    pub(crate) fn agent_banner_pen_local_mask(&self, pen_id: u32) -> u32 {
        let mut mask = 0u32;
        if self.agent_banner_pens.contains(&pen_id) {
            mask |= SDL_PEN_INPUT_DOWN.0;
        }
        for &(id, button) in &self.agent_banner_pen_buttons {
            if id == pen_id && (1..=29).contains(&button) {
                mask |= 1u32 << button;
            }
        }
        mask
    }

    /// Returns `event` with any banner-owned pen button/tip flags masked out of `pen_state`
    /// before forwarding to `streaming.handle` / `touch.rs`, so mixed remote+local pen sequences
    /// never leak locally owned barrel buttons to the remote PC.
    pub(crate) fn mask_forwarded_pen_event(&self, event: &SDL_Event) -> SDL_Event {
        // SAFETY: `event.r#type` is the common leading field of `SDL_Event`.
        let kind = SDL_EventType(unsafe { event.r#type });
        if !matches!(
            kind,
            SDL_EVENT_PEN_MOTION
                | SDL_EVENT_PEN_DOWN
                | SDL_EVENT_PEN_UP
                | SDL_EVENT_PEN_AXIS
                | SDL_EVENT_PEN_BUTTON_DOWN
                | SDL_EVENT_PEN_BUTTON_UP
        ) {
            return *event;
        }
        let mut masked = *event;
        // SAFETY: each branch accesses only the union member matching `kind`.
        unsafe {
            match kind {
                SDL_EVENT_PEN_MOTION => {
                    let mask = self.agent_banner_pen_local_mask(masked.pmotion.which.0);
                    masked.pmotion.pen_state =
                        SDL_PenInputFlags(masked.pmotion.pen_state.0 & !mask);
                }
                SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                    let mask = self.agent_banner_pen_local_mask(masked.ptouch.which.0);
                    masked.ptouch.pen_state = SDL_PenInputFlags(masked.ptouch.pen_state.0 & !mask);
                }
                SDL_EVENT_PEN_AXIS => {
                    let mask = self.agent_banner_pen_local_mask(masked.paxis.which.0);
                    masked.paxis.pen_state = SDL_PenInputFlags(masked.paxis.pen_state.0 & !mask);
                }
                SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                    let mask = self.agent_banner_pen_local_mask(masked.pbutton.which.0);
                    masked.pbutton.pen_state =
                        SDL_PenInputFlags(masked.pbutton.pen_state.0 & !mask);
                }
                _ => {}
            }
        }
        masked
    }

    /// Pure stylus-routing decision for native SDL3 pen events (`SDL_EVENT_PEN_*`). Tracks
    /// banner-owned pen strokes and barrel buttons starting inside `agent_banner_rect` and
    /// consumes hover/press/motion/axis/button/release locally so stylus input on the banner
    /// never reaches `input.rs` or the remote PC, while preserving remote proximity-out cleanup.
    pub(crate) fn route_agent_banner_pen(
        &mut self,
        event: AgentBannerPenEvent,
    ) -> AgentBannerContactRouting {
        let rect = self.agent_banner_rect;
        match event {
            AgentBannerPenEvent::ProximityIn { .. } => AgentBannerContactRouting::PassToStream,
            AgentBannerPenEvent::ProximityOut { pen_id } => {
                let mut cleared_local = false;
                if let Some(idx) = self.agent_banner_pens.iter().position(|&id| id == pen_id) {
                    self.agent_banner_pens.swap_remove(idx);
                    cleared_local = true;
                }
                let before_btns = self.agent_banner_pen_buttons.len();
                self.agent_banner_pen_buttons
                    .retain(|&(id, _)| id != pen_id);
                if self.agent_banner_pen_buttons.len() != before_btns {
                    cleared_local = true;
                }
                if self.agent_banner_primary_pen == Some(pen_id) {
                    self.agent_banner_primary_pen = None;
                    cleared_local = true;
                }
                // Always forward `ProximityOut` after clearing local banner tracking: `touch.rs`
                // ignores proximity-out for purely banner-only pens it never saw, while any pen
                // with remote hover, tip, or barrel-button state cleanly cancels remote proximity.
                if self.agent_banner_primary_pen.is_none()
                    && (std::mem::take(&mut self.agent_banner_pen_hovered) || cleared_local)
                {
                    AgentBannerContactRouting::PassToStreamAndClearHover
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerPenEvent::Down { pen_id, pos } => {
                if rect.is_some_and(|r| r.contains(pos)) {
                    if !self.agent_banner_pens.contains(&pen_id) {
                        self.agent_banner_pens.push(pen_id);
                    }
                    self.agent_banner_pen_hovered = true;
                    if self.agent_banner_primary_pen.is_none() {
                        self.agent_banner_primary_pen = Some(pen_id);
                        AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::Press(
                            pos,
                        ))
                    } else {
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::SwallowOnly,
                        )
                    }
                } else if self.has_banner_pen_button(pen_id) {
                    if !self.agent_banner_pens.contains(&pen_id) {
                        self.agent_banner_pens.push(pen_id);
                    }
                    AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::SwallowOnly)
                } else if std::mem::take(&mut self.agent_banner_pen_hovered) {
                    AgentBannerContactRouting::PassToStreamAndClearHover
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerPenEvent::Up { pen_id, pos } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if let Some(idx) = self.agent_banner_pens.iter().position(|&id| id == pen_id) {
                    self.agent_banner_pens.swap_remove(idx);
                    self.agent_banner_pen_hovered = inside;
                    if self.agent_banner_primary_pen == Some(pen_id) {
                        self.agent_banner_primary_pen = None;
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::Release {
                                pos,
                                pointer_gone: !inside,
                            },
                        )
                    } else {
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::SwallowOnly,
                        )
                    }
                } else if std::mem::take(&mut self.agent_banner_pen_hovered) {
                    AgentBannerContactRouting::PassToStreamAndClearHover
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerPenEvent::Motion {
                pen_id,
                pos,
                tip_down,
            } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if self.agent_banner_pens.contains(&pen_id) {
                    self.agent_banner_pen_hovered = inside;
                    if self.agent_banner_primary_pen == Some(pen_id) {
                        AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::Move(
                            pos,
                        ))
                    } else {
                        AgentBannerContactRouting::ConsumeLocally(
                            AgentBannerLocalPointer::SwallowOnly,
                        )
                    }
                } else if tip_down {
                    // External remote stroke started outside the banner: never steal mid-stroke
                    // even if a barrel button was pressed on the banner (local button bits are
                    // masked out on the forwarded event).
                    if std::mem::take(&mut self.agent_banner_pen_hovered) {
                        AgentBannerContactRouting::PassToStreamAndClearHover
                    } else {
                        AgentBannerContactRouting::PassToStream
                    }
                } else if self.has_banner_pen_button(pen_id) {
                    self.agent_banner_pen_hovered = inside;
                    AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::SwallowOnly)
                } else if inside {
                    self.agent_banner_pen_hovered = true;
                    AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::Move(pos))
                } else if std::mem::take(&mut self.agent_banner_pen_hovered) {
                    AgentBannerContactRouting::PassToStreamAndClearHover
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerPenEvent::Axis {
                pen_id,
                pos,
                tip_down,
            } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if self.agent_banner_pens.contains(&pen_id) {
                    AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::SwallowOnly)
                } else if tip_down {
                    AgentBannerContactRouting::PassToStream
                } else if self.has_banner_pen_button(pen_id) || inside {
                    AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::SwallowOnly)
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerPenEvent::ButtonDown {
                pen_id,
                pos,
                button,
            } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if inside
                    || self.agent_banner_pens.contains(&pen_id)
                    || self.has_banner_pen_button(pen_id)
                {
                    if !self.agent_banner_pen_buttons.contains(&(pen_id, button)) {
                        self.agent_banner_pen_buttons.push((pen_id, button));
                    }
                    AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::SwallowOnly)
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
            AgentBannerPenEvent::ButtonUp { pen_id, button, .. } => {
                if let Some(idx) = self
                    .agent_banner_pen_buttons
                    .iter()
                    .position(|&b| b == (pen_id, button))
                {
                    self.agent_banner_pen_buttons.swap_remove(idx);
                    AgentBannerContactRouting::ConsumeLocally(AgentBannerLocalPointer::SwallowOnly)
                } else {
                    AgentBannerContactRouting::PassToStream
                }
            }
        }
    }

    /// Pure pointer-routing decision for stream mouse events while the MCP agent banner is
    /// visible. Consumes hover, wheel, and the entire press-to-release sequence initiated inside
    /// `agent_banner_rect` locally without leaking clicks to the floating orb, curtain, or stream.
    pub(crate) fn route_agent_banner_mouse(
        &mut self,
        event: AgentBannerMouseEvent,
    ) -> AgentBannerPointerRouting {
        let rect = self.agent_banner_rect;
        match event {
            AgentBannerMouseEvent::ButtonDown { pos, button } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if inside || self.agent_banner_pointer_active {
                    if !self.agent_banner_pointer_buttons.contains(&button) {
                        self.agent_banner_pointer_buttons.push(button);
                    }
                    self.agent_banner_pointer_active = true;
                    self.agent_banner_hovered = inside;
                    AgentBannerPointerRouting::ConsumeLocally
                } else if std::mem::take(&mut self.agent_banner_hovered) {
                    AgentBannerPointerRouting::PassToStreamAndClearHover
                } else {
                    AgentBannerPointerRouting::PassToStream
                }
            }
            AgentBannerMouseEvent::ButtonUp { pos, button } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if let Some(idx) = self
                    .agent_banner_pointer_buttons
                    .iter()
                    .position(|&held| held == button)
                {
                    self.agent_banner_pointer_buttons.swap_remove(idx);
                    self.agent_banner_pointer_active =
                        !self.agent_banner_pointer_buttons.is_empty();
                    self.agent_banner_hovered = inside;
                    AgentBannerPointerRouting::ConsumeLocally
                } else if !self.agent_banner_pointer_active
                    && std::mem::take(&mut self.agent_banner_hovered)
                {
                    AgentBannerPointerRouting::PassToStreamAndClearHover
                } else {
                    // A different local button must not steal a remote release.
                    AgentBannerPointerRouting::PassToStream
                }
            }
            AgentBannerMouseEvent::Motion { pos, buttons_down } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if self.agent_banner_pointer_active {
                    if !buttons_down {
                        self.agent_banner_pointer_buttons.clear();
                        self.agent_banner_pointer_active = false;
                        if inside {
                            self.agent_banner_hovered = true;
                            AgentBannerPointerRouting::ConsumeLocally
                        } else {
                            self.agent_banner_hovered = false;
                            AgentBannerPointerRouting::PassToStreamAndClearHover
                        }
                    } else {
                        self.agent_banner_hovered = inside;
                        AgentBannerPointerRouting::ConsumeLocally
                    }
                } else if buttons_down {
                    // External drag started on the remote stream crossing over the banner:
                    // never steal it mid-drag so the remote game never gets stuck buttons.
                    if std::mem::take(&mut self.agent_banner_hovered) {
                        AgentBannerPointerRouting::PassToStreamAndClearHover
                    } else {
                        AgentBannerPointerRouting::PassToStream
                    }
                } else if inside {
                    self.agent_banner_hovered = true;
                    AgentBannerPointerRouting::ConsumeLocally
                } else if std::mem::take(&mut self.agent_banner_hovered) {
                    AgentBannerPointerRouting::PassToStreamAndClearHover
                } else {
                    AgentBannerPointerRouting::PassToStream
                }
            }
            AgentBannerMouseEvent::Wheel { pos } => {
                let inside = rect.is_some_and(|r| r.contains(pos));
                if inside || self.agent_banner_pointer_active {
                    self.agent_banner_hovered = inside;
                    AgentBannerPointerRouting::ConsumeLocally
                } else if std::mem::take(&mut self.agent_banner_hovered) {
                    AgentBannerPointerRouting::PassToStreamAndClearHover
                } else {
                    AgentBannerPointerRouting::PassToStream
                }
            }
        }
    }
}

/// Whether a stream with `settings` goes on video planes, drawing straight to the display
/// (`kms_scanout::planned`).
#[cfg(target_os = "linux")]
pub(crate) fn kms_planned(settings: &config::Settings, renderer: *mut SDL_Renderer) -> bool {
    stream::kms_scanout::planned(settings, &sdl::renderer_name(renderer)).is_ok()
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn kms_planned(_settings: &config::Settings, _renderer: *mut SDL_Renderer) -> bool {
    false
}

/// What in `settings` keeps a stream off video planes, by its row's name
/// (`kms_scanout::renderer_work`).
#[cfg(target_os = "linux")]
pub(crate) fn kms_renderer_work(settings: &config::Settings) -> Option<&'static str> {
    stream::kms_scanout::renderer_work(settings)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn kms_renderer_work(_settings: &config::Settings) -> Option<&'static str> {
    None
}

/// Whether the display Nightjar draws straight to takes HDR10 (`kms_scanout::display_hdr`).
#[cfg(target_os = "linux")]
pub(crate) fn kms_display_hdr(window: *mut SDL_Window) -> bool {
    match stream::kms_scanout::display_hdr(window) {
        Ok(()) => true,
        Err(why) => {
            eprintln!("nightjar: kms: no HDR on video planes: {why}");
            false
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn kms_display_hdr(_window: *mut SDL_Window) -> bool {
    false
}

/// Loads stream-overlay fonts while preserving every non-Latin fallback script already active in
/// `ctx` (from the launcher) and unioning any scripts present in `app_name` / `host_name` so
/// entering or leaving a stream never wipes fallback fonts or rebuilds the font atlas.
#[cfg(test)]
pub(crate) fn ensure_overlay_fonts(
    ctx: &egui::Context,
    lang: strings::Lang,
    app_name: &str,
    host_name: &str,
) {
    let mut scripts = theme::ScriptSet::current(ctx);
    scripts.merge(theme::ScriptSet::from_text(app_name));
    scripts.merge(theme::ScriptSet::from_text(host_name));
    theme::fonts_for_scripts(ctx, lang, scripts);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_overlay(
    gui: &mut Gui,
    window: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
    s: &mut Streaming,
    overlay: &mut StreamOverlay,
    pads: &mut Gamepads,
    shortcuts: &mut shortcuts::Shortcuts,
    split_other: Option<&Streaming>,
) -> bool {
    // Split screen: the other side's statistics and toast, in its half.
    let other_hud = split_other.filter(|o| o.overlay_visible || o.toast.is_some());
    // Glass holds nothing while a stream plays, and draws no live blur over its video.
    gui.set_over_video(true);
    let mut shortcuts_changed = false;
    // Reuse the Control Center's input ownership and suspension of PC input.
    if !s.menu_visible {
        overlay.shortcut_editor = None;
        if let Some(panel) = &mut s.mobile.shortcuts
            && let Some(index) = panel.state.edit.take()
        {
            overlay.shortcut_editor =
                Some(ui::ShortcutEditor::new(panel.state.panel.clone(), index));
            s.toggle_menu(window, pads);
        }
    }
    // The closed Control Center fades out over the game, which has its input back already.
    let leaving = ui::transition::leaving(&gui.ctx, s.menu_leaves());
    overlay.follow_menu(&mut s.menu_turn, s.menu_visible, leaving);
    // While the game is paused on the PC, its line shows where a toast does.
    overlay.cache_toast(
        s.toast
            .as_ref()
            .map(|(t, _)| t.as_str())
            .or_else(|| s.quick_suspend.banner()),
    );
    let input_only = s.facts.role == nightjar_core::http::AppRole::InputOnly;
    let small_stream = s.small_stream_input_only();
    let audio_only = s.audio_only();
    if !s.menu_visible && overlay.menu_was_visible {
        s.settle_bitrate_slider(
            nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(&gui.ctx),
        );
    }
    if s.menu_visible || !s.is_focused() {
        let mut released = Vec::new();
        overlay.pc_keyboard.release_modifiers(&mut released);
        if !released.is_empty() {
            let keys: Vec<(u16, bool, u8, u8)> = released
                .iter()
                .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
                .collect();
            s.send_pc_keys(&keys);
        }
    }
    let curtain = s.curtain_view();
    let shortcut_visible = cfg!(target_os = "ios")
        && s.mobile
            .shortcuts
            .as_ref()
            .is_some_and(|p| p.state.visible())
        && s.is_captured()
        && s.is_focused()
        && !s.menu_visible
        && curtain.is_none()
        && !audio_only
        && !overlay.osc_editor.active
        && !overlay.pc_keyboard.visible;
    let osc_visible = cfg!(target_os = "ios")
        && s.onscreen_pad_shown(pads)
        && !s.menu_visible
        && curtain.is_none()
        && !audio_only
        && !overlay.osc_editor.active
        && !overlay.pc_keyboard.visible;
    if s.mobile.osc_was_active && !osc_visible {
        s.release_virtual_pad(pads);
    }
    s.mobile.osc_was_active = osc_visible;
    let floating_orb_shown =
        !overlay.pc_keyboard.visible && overlay.floating_button_visible(s, curtain.is_some());
    if !floating_orb_shown {
        overlay.floating_orb.dragging = false;
        overlay.floating_orb.last_rect = None;
        overlay.floating_orb_finger = None;
    }
    let agent_banner_shown = overlay.agent_banner_visible();
    if !agent_banner_shown {
        overlay.agent_banner_rect = None;
        if overlay.clear_agent_banner_hover() {
            gui.pointer_gone();
        }
    }
    let radial_visible =
        overlay.radial_wheel.is_overlay_visible() && !s.menu_visible && curtain.is_none();
    let audio_muted_badge = !s.menu_visible && s.local_audio_available() && s.stream_muted();
    s.set_interactive_hud_visible(
        overlay.pc_keyboard.visible
            || radial_visible
            || overlay.split_panel_shown()
            || overlay.usb.asks(),
        agent_banner_shown,
    );
    // The picture is on a connected monitor: this screen says what it is for.
    let touchpad_text = s.on_monitor()
        && !s.menu_visible
        && curtain.is_none()
        && !osc_visible
        && !shortcut_visible
        && !overlay.osc_editor.active
        && !overlay.pc_keyboard.visible
        && !audio_only
        && !input_only;
    let software_badge = s.software_badge().is_some();
    if !s.overlay_visible
        && overlay.cached_toast.is_none()
        && !software_badge
        && !input_only
        && !s.menu_visible
        && !leaving
        && curtain.is_none()
        && !audio_only
        && !floating_orb_shown
        && !shortcut_visible
        && !osc_visible
        && !overlay.osc_editor.active
        && !overlay.pc_keyboard.visible
        && !agent_banner_shown
        && !radial_visible
        && !audio_muted_badge
        && !overlay.split_panel_shown()
        && !overlay.usb.asks()
        && other_hud.is_none()
        && overlay.split_connecting.is_none()
        && !touchpad_text
        && !overlay.magnifier.is_shown()
    {
        if std::mem::take(&mut overlay.menu_was_visible) {
            gui.platform(window, &egui::PlatformOutput::default());
        }
        if std::mem::take(&mut overlay.open_soft_keyboard) {
            s.open_screen_keyboard(window);
        }
        #[cfg(target_os = "windows")]
        gui.overlay_hidden();
        s.kms_overlay_hidden();
        return false;
    }
    if s.menu_visible {
        overlay.prepare_menu_input(&gui.ctx);
        // The Control Center's rows name their keys only with a keyboard in hand, as the launcher's.
        nightjar_desktop_ui::menu_style::set_keys_named(&gui.ctx, overlay.input.names_keys());
        // The tiles' buttons as the controllers in hand label them, none without one.
        nightjar_desktop_ui::stream_menu::set_pad_style(
            &gui.ctx,
            overlay
                .split_driver
                .unwrap_or_else(|| MenuHands::of(pads))
                .style,
        );
    }
    // A stream started from the command line never drew the launcher, which loads these too.
    overlay.ensure_fonts(
        &gui.ctx,
        strings::current(),
        &s.facts.app_name,
        &s.facts.host_name,
    );
    let zoom_key = (
        // It leaves at the size it had.
        overlay.center_opened_by(s.menu_visible || leaving),
        overlay.ui_zoom,
        overlay.control_center_scale,
        strings::current(),
    );
    if std::mem::take(&mut overlay.zoom_dirty) || overlay.zoom_key != Some(zoom_key) {
        let on = gui.overlay_size_on(window, overlay.ui_zoom);
        let scale = config::nearest_control_center_scale(zoom_key.2);
        let center = zoom_key
            .0
            .map(|touch| nightjar_policy::overlay::Center::on(&on, scale, touch));
        ui::control_center::set_close(&gui.ctx, center.is_some_and(|center| center.close));
        let zoom = gui.follow_overlay_zoom(window, overlay.ui_zoom, center.map(|c| c.zoom));
        // The round button stays as large as it is over the stream, and where it is.
        overlay.floating_orb.scale = match center {
            Some(_) => crate::gui::Gui::overlay_zoom(window, overlay.ui_zoom) / zoom.max(0.1),
            None => 1.0,
        };
        overlay.stats_on = Some(on);
        overlay.zoom_key = Some(zoom_key);
        overlay.cached_zoom_factor = Some(zoom);
        s.mobile.ui_zoom_factor = zoom.max(0.1);
    } else if let Some(zoom) = overlay.cached_zoom_factor {
        s.mobile.ui_zoom_factor = zoom.max(0.1);
    }
    let mobile_ctx = if cfg!(any(target_os = "ios", target_os = "tvos")) {
        let zoom = overlay
            .cached_zoom_factor
            .unwrap_or_else(|| gui.ctx.zoom_factor());
        startup::mobile_context_with_info(window, zoom, overlay.cached_ios_info, None)
    } else {
        ui::safe_area::MobileContext::default()
    };
    // iPhone Duo: folding changes the screen's insets a moment after its size, and takes the focus
    // for a moment, which hides the orb and forgets its place. Neither shows in the digest: without
    // a pass of its own the orb was painted again from before, and its taps went to the PC.
    let duo_moved = mobile_ctx.duo.is_some()
        && (overlay.mobile_context_set != Some(mobile_ctx)
            || overlay.floating_orb.lost_its_place(floating_orb_shown));
    if overlay.mobile_context_set != Some(mobile_ctx) {
        ui::safe_area::set_mobile_context(&gui.ctx, mobile_ctx);
        overlay.mobile_context_set = Some(mobile_ctx);
    }
    let mode = s.overlay_mode;
    // iPhone Duo's outer screen has its camera in a corner; other devices keep the overlay's place.
    let clear_of = if ios_bridge::known_foldable() {
        mobile_ctx.safe
    } else {
        ui::safe_area::SafeAreaInsets::ZERO
    };
    let visible = s.overlay_visible;

    // Screen readers get the menu, PC keyboard, Radial Wheel, and Remote Input screen, not every stats frame.
    gui.set_readable(
        s.menu_visible
            || input_only
            || overlay.pc_keyboard.visible
            || radial_visible
            || overlay.usb.asks(),
    );
    // The menu and the screens that take input always run egui. The overlay repaints the shapes it
    // drew while what it shows is unchanged: its lines change once a second, not every present.
    let live = s.menu_visible
        || leaving
        || overlay.split_panel_shown()
        || overlay.usb.asks()
        || overlay.split_connecting.is_some()
        || audio_only
        || input_only
        || curtain.is_some()
        || overlay.floating_orb.dragging
        || overlay.osc_editor.active
        || overlay.pc_keyboard.visible
        || agent_banner_shown
        || radial_visible;
    let device_info = s.compact_overlay_device_info();
    let compact_extras = (s.overlay_visible
        && mode == config::OverlayMode::Compact
        && (device_info || s.compact_metrics != nightjar_policy::overlay::COMPACT_METRICS)
        && !s.overlay.compact.text.is_empty())
    .then(|| CompactExtras {
        metrics: s.compact_metrics,
        battery_pct: s.battery_percent().filter(|_| device_info),
        clock: crate::startup::local_clock_hh_mm()
            .filter(|_| device_info)
            .map(|(_, bytes)| bytes),
    });
    let title = overlay
        .cached_title
        .get(&s.facts.app_name, &s.facts.host_name);
    let digest = overlay_digest(
        s,
        mode,
        live,
        overlay.overlay_revision,
        title,
        overlay.cached_toast.as_deref(),
        gui.surface(window, renderer),
        compact_extras,
        floating_orb_shown,
        (overlay.floating_orb.norm_x, overlay.floating_orb.norm_y),
        osc_visible,
        overlay.agent_hud.as_ref(),
        overlay.agent_feed_open,
        audio_muted_badge,
        touchpad_text,
        overlay.magnifier.drawn_at().filter(|_| !s.capture_wanted),
        other_hud.map(OtherHudDigest::from_stream),
    );
    if !gui::overlay_must_run(
        gui.overlay_shown(),
        digest,
        live || duo_moved,
        gui.input_pending(),
        gui.animating(),
    ) {
        if std::mem::take(&mut overlay.menu_was_visible) {
            gui.platform(window, &egui::PlatformOutput::default());
        }
        if !s.kms_overlay_keeps_frame() {
            s.kms_clear_overlay_canvas();
            gui.overlay_repaint(renderer);
            s.kms_overlay_drawn(gui.overlay_bounds());
        }
        return false;
    }
    let title = title.clone();
    let toast = overlay.cached_toast.clone();
    let output = gui.run(window, renderer, |ui| {
        let ctx = ui.ctx().clone();
        // Split screen: this side's statistics and toasts stay in its half.
        let half = s.split_view().map(|v| split_half_points(&ctx, v.area));
        // Keep statistics and transient messages on the picture, clear of the player's thumbs.
        let hud_area = half.or_else(|| s.mobile.above_pad.map(|(r, _)| {
            let zoom = s.mobile.ui_zoom_factor;
            egui::Rect::from_min_size(egui::pos2(r.x / zoom, r.y / zoom), egui::vec2(r.w / zoom, r.h / zoom))
        }));
        // Split screen's selector, over the whole window: who plays where.
        if let Some(view) = &overlay.split_selector
            && ui::split_screen::selector(&ctx, view)
        {
            overlay.split_selector_done = true;
        }
        if let Some((area, view)) = &overlay.split_question {
            let area = split_half_points(&ctx, *area);
            if let Some(answer) = ui::split_screen::question(&ctx, area, view) {
                overlay.split_answer = Some(answer);
            }
        }
        overlay.usb.draw(&ctx);
        // A screenshot leaves the lens out, as the picture does (`render::lens`).
        if !s.capture_wanted {
            overlay.magnifier.draw(&ctx);
        }
        // The curtain in the root layer, opaque over the picture; the menu and the toasts draw over it.
        if let Some(view) = &curtain {
            let go_hint = overlay.input.go(pads.swap_face_buttons);
            let cancel_hint = overlay.input.back(pads.swap_face_buttons);
            let scene = ui::launch_curtain::Scene {
                game: &s.facts.app_name,
                pc: &s.facts.host_name,
                host_id: s.host_id,
                app_id: s.app().id,
                art: overlay.curtain_art.as_ref(),
                kept: overlay.curtain_kept.as_ref(),
                wide: overlay.curtain_wide.as_ref(),
                view,
                go_hint: &go_hint,
                cancel_hint: &cancel_hint,
            };
            match ui::launch_curtain::show(ui, &scene) {
                Some(ui::launch_curtain::Pressed::ShowScreen) => s.curtain_show_screen(pads),
                Some(ui::launch_curtain::Pressed::Cancel) => s.curtain_cancel(),
                None => {}
            }
        }
        // The prompts of a stream without a picture stand on the HUD's surface, as the statistics do.
        if s.plan.speakers_only() {
            ui::stream_hud::prompt(&ctx, "speakers-only", |ui| {
                ui::stream_hud::heading(ui, tr("Speakers only"));
                ui::stream_hud::line(ui, &s.facts.host_name);
                if ui.button(tr("Stop")).clicked() {
                    s.exit = Some(Exit::User);
                }
            });
        } else if audio_only {
            ui::stream_hud::prompt(&ctx, "mic-only", |ui| {
                ui::stream_hud::heading(
                    ui,
                    tr(mic_only_title(
                        s.microphone_muted,
                        s.microphone_unavailable,
                        s.microphone_busy(),
                    )),
                );
                ui::stream_hud::line(ui, &s.facts.host_name);
                ui.horizontal(|ui| {
                    // Unmuting also tries an unavailable microphone again.
                    let mute = if s.microphone_muted {
                        tr("Unmute")
                    } else {
                        tr("Mute")
                    };
                    if ui.button(mute).clicked() {
                        let muted = !s.microphone_muted;
                        s.mute_microphone(muted, pads);
                        s.needs_redraw = true;
                    }
                    if ui.button(tr("Stop")).clicked() {
                        s.exit = Some(Exit::User);
                    }
                });
            });
        } else if input_only {
            ui::stream_hud::prompt(&ctx, "input-only", |ui| {
                ui::stream_hud::heading(ui, tr("Remote Input connected"));
                ui::stream_hud::line(ui, &title);
                ui::stream_hud::line(ui, tr("Keyboard, mouse and controllers control the PC."));
                if let Some(keys) = shortcuts::chord_for(Scope::Stream, Action::Disconnect) {
                    ui::stream_hud::line(ui, &trf("{} leaves the stream", &[&keys.text()]));
                }
                if small_stream {
                    let mbps = format!(
                        "{:.1}",
                        f64::from(nightjar_policy::launch::estimated_kbps()) / 1000.0
                    );
                    ui::stream_hud::line(
                        ui,
                        &trf(
                            "The PC sends a hidden video stream at about {} Mbps.",
                            &[&mbps],
                        ),
                    );
                }
            });
        }
        if touchpad_text {
            ui::stream_hud::prompt(&ctx, "on-monitor", |ui| {
                ui::stream_hud::line(
                    ui,
                    tr(
                        "Video is on your external display. Use this screen as a touchpad. Keyboard, game buttons and the Control Center remain available here.",
                    ),
                );
            });
        }
        // The window may have changed its size since the round button opened the Control Center.
        if s.menu_visible && overlay.menu.center.dropped() {
            let button = ui::stream_hud::orb_place(&ctx, &mut overlay.floating_orb);
            overlay.menu.center.drop_from(button);
        }
        if s.menu_visible && overlay.session_page.is_some() {
            // The page stands in the Control Center's frame, as a page a card opened does.
            let lines = page_hosts::connection_lines(s, &overlay.session_link);
            let hints = overlay.session_snapshot.hints(s.host_id);
            let target = s.quit_target();
            let leaving = overlay.leaving;
            let mut outcome = session_ui::Outcome::Stay;
            if let Some(mut page) = overlay.session_page.take() {
                control_center::show_page(
                    &ctx,
                    s,
                    overlay,
                    pads,
                    shortcuts.data.len(),
                    tr("Session and graphics"),
                    &title,
                    |ui| {
                        outcome =
                            session_ui::show(ui, &mut page, &lines, hints, &target, leaving);
                    },
                );
                overlay.session_page = Some(page);
            }
            match outcome {
                session_ui::Outcome::Stay => {}
                session_ui::Outcome::Resume => s.toggle_menu(window, pads),
                session_ui::Outcome::HostMenu => page_hosts::open_host_menu(s, window, pads),
                session_ui::Outcome::Back => {
                    overlay.close_session_page(s);
                    // Back on the module's page, the card that opened this one has the focus again.
                    overlay.menu.center.restore_focus(&ctx);
                }
                session_ui::Outcome::Disconnect => s.exit = Some(Exit::User),
                // The PC already carried out End or Quit. A saved quit-on-leave must not run a second action.
                session_ui::Outcome::Leave => s.exit = Some(Exit::Ended(None)),
            }
        }
        if s.menu_visible && let Some(editor) = &mut overlay.shortcut_editor {
            let close = editor.show(&ctx, &shortcuts.data, None);
            if let Some(changed) = editor.changed() && let Some(panel) = &mut s.mobile.shortcuts {
                panel.state.edited(changed);
                ios_bridge::track_shortcut_contacts(panel.state.panel.enabled());
            }
            if close {
                overlay.shortcut_editor = None;
                s.toggle_menu(window,pads);
            }
        } else if s.menu_visible && overlay.session_page.is_none() && s.shortcut_sheet.is_some() {
            let from_menu = s.shortcut_sheet == Some(stream::Sheet::FromMenu);
            let style = glyphs::Style::of_brands(pads.pads.iter().map(gamepad::Pad::brand));
            let offered = s.controller_mouse_offered(pads);
            let (quit, menu, back_opens) =
                (pads.quit_combo(), pads.menu_combo(), pads.back_opens_menu());
            let mut back = false;
            control_center::show_page(
                &ctx,
                s,
                overlay,
                pads,
                shortcuts.data.len(),
                tr("Help"),
                &title,
                |ui| {
                    back = menu_style::sheet(ui, style, quit, menu, back_opens, offered, from_menu);
                },
            );
            if back {
                s.close_shortcut_sheet(window, pads);
                if from_menu {
                    overlay.menu.center.restore_focus(&ctx);
                }
            }
        } else if s.menu_visible && overlay.session_page.is_none() {
            let renderer_name = sdl::renderer_name(renderer);
            shortcuts_changed |= control_center::show(
                &ctx,
                window,
                &renderer_name,
                s,
                overlay,
                pads,
                shortcuts,
                &title,
            );
        } else if overlay.menu_was_visible {
            s.settle_bitrate_slider(
                nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(&ctx),
            );
        }
        if leaving {
            ui::transition::leave(&ctx);
        }
        // The HUD: shapes on `SURFACE_HUD_*`, no blur and no shadow, under the Control Center.
        let mut stats_rect = egui::Rect::NOTHING;
        if visible {
            let look = overlay.stats_look(&ctx, s);
            let compact = match compact_extras {
                Some(extras) => overlay.compact_cached(extras, || {
                    s.compact_choice().unwrap_or_else(|| s.overlay.compact.clone())
                }),
                None => &s.overlay.compact,
            };
            let stats = hud_stats(s, mode, &title, compact);
            let (anchor, offset) = overlay_anchor(s.overlay_corner, clear_of, look);
            // iPhone Duo standing half open: off the picture too, in the middle under the menu button.
            let pane = ui::safe_area::duo(&ctx).and_then(|duo| duo.lower_pane(ctx.content_rect()));
            let (anchor, offset) = pane.filter(|_| s.mobile.above_pad.is_none()).map_or((anchor, offset), |pane| {
                (
                    egui::Align2::CENTER_TOP,
                    egui::vec2(0.0, pane.top() + ui::stream_hud::LOWER_PANE_STATS),
                )
            });
            stats_rect = match hud_area {
                Some(area) => ui::stream_hud::stats_in(&ctx, (area, 0), anchor, offset, stats, look),
                None => ui::stream_hud::stats(&ctx, anchor, offset, stats, look),
            };
        }
        // A playing game owns the pointer. The Control Center has local input and keeps
        // the first stream's one-click action available even after its toast expires.
        if hud_area.is_none()
            && s.menu_visible
            && overlay.native_note_action(&s.settings, toast.as_deref())
            && s.decodes_natively()
        {
            overlay.turn_off_native |= ui::stream_hud::toast_with_action(
                &ctx, tr(NATIVE_NOTE), tr("Turn off"),
            );
        } else if let Some(text) = &toast {
            match hud_area {
                area if s.toast_is_drop && s.toast.is_some() => ui::stream_hud::drop_notice(&ctx, area.unwrap_or_else(|| ctx.content_rect()), 0, stats_rect, text),
                Some(area) => ui::stream_hud::toast_in(&ctx, area, 0, text),
                None => ui::stream_hud::toast(&ctx, text),
            };
        }
        if let Some((area, text)) = &overlay.split_connecting {
            let area = split_half_points(&ctx, *area);
            ui::stream_hud::toast_in(&ctx, area, 1, text);
        }
        if let Some(o) = other_hud
            && let Some(area) = o.split_view().map(|v| split_half_points(&ctx, v.area))
        {
            let mut stats_rect = egui::Rect::NOTHING;
            if o.overlay_visible {
                let look = overlay.stats_look(&ctx, o);
                let (anchor, offset) = overlay_anchor(o.overlay_corner, clear_of, look);
                let title = overlay.other_title.get(&o.facts.app_name, &o.facts.host_name);
                let chosen = o.compact_choice();
                let compact = chosen.as_ref().unwrap_or(&o.overlay.compact);
                let stats = hud_stats(o, o.overlay_mode, title, compact);
                stats_rect = ui::stream_hud::stats_in(&ctx, (area, 1), anchor, offset, stats, look);
            }
            if let Some((text, _)) = &o.toast {
                if o.toast_is_drop {
                    ui::stream_hud::drop_notice(&ctx, area, 1, stats_rect, text);
                } else {
                    ui::stream_hud::toast_in(&ctx, area, 1, text);
                }
            }
        }
        if !s.menu_visible
            && let Some(notice) = s.software_badge()
        {
            ui::stream_hud::sw_decode_badge(&ctx, notice);
        }
        if audio_muted_badge {
            stream_muted_badge(&ctx, if software_badge { -54.0 } else { -16.0 });
        }
        if let Some(grant) = &overlay.measurement_grant {
            let ((_,end),rect) = ui::stream_hud::measurement_notice(&ctx,Some(grant),Some(&overlay.measurement_activity),12.0);
            overlay.agent_banner_rect=Some(rect);
            overlay.end_measurements |= end;
        } else if let Some(hud) = &overlay.agent_hud {
            let (action, rect) = ui::stream_hud::supervised_banner(
                &ctx,
                hud,
                &mut overlay.agent_feed_open,
                12.0,
                Some(egui::Id::unique(("stream consent",overlay.stream_consent.request))),
                Some(&overlay.stream_consent),
            );
            overlay.agent_banner_rect = rect;
            if let Some(action) = action {
                overlay.pending_agent_action = Some(action);
            }
        } else {
            overlay.agent_banner_rect = None;
        }
        if shortcut_visible && let Some(panel) = &mut s.mobile.shortcuts {
            ui::shortcut_panel::draw(&ctx,&panel.state,&mut panel.grid,1.);
        }
        if osc_visible || overlay.osc_editor.active {
            let screen = ctx.content_rect();
            let safe = ui::safe_area::safe_area(&ctx);
            // iPhone Duo standing half open: below the fold, off the picture, where touches look
            // for them too (`MobileRuntime::controls_pane`).
            let pane = ui::safe_area::duo(&ctx).and_then(|duo| duo.lower_pane(screen));
            let zoom = s.mobile.ui_zoom_factor;
            let below = s.mobile.above_pad.is_some();
            let pane = if below {
                s.mobile.controls_pane.map(|p| egui::Rect::from_min_max(
                    egui::pos2(p.left / zoom, p.top / zoom),
                    egui::pos2(screen.right() - p.right / zoom, screen.bottom() - p.bottom / zoom),
                ))
            } else {
                pane
            };
            let usable = safe.inset_rect(screen);
            let usable = pane.map_or(usable, |pane| usable.intersect(pane));
            let bounds = nightjar_policy::onscreen_pad::PadBounds {
                below_mm: s.mobile.above_pad.map_or(0., |(_, mm)| mm / zoom),
                x: usable.left(),
                y: usable.top(),
                w: usable.width().max(1.0),
                h: usable.height().max(1.0),
            };
            let portrait = screen.height() > screen.width() && (pane.is_none() || below);
            let global_scale = nightjar_policy::onscreen_pad::pad_scale(s.settings.osc_scale);
            let face_style = match s.settings.emulated_controller.as_str() {
                "ps4" | "ps5" | "playstation" => ui::onscreen_pad::FaceGlyphStyle::PlayStation,
                "nintendo" | "switch" => ui::onscreen_pad::FaceGlyphStyle::Nintendo,
                _ => ui::onscreen_pad::FaceGlyphStyle::Xbox,
            };
            if overlay.osc_editor.active {
                overlay.osc_editor.preset = s.mobile.game_pads.as_ref().filter(|_| !below).map(|pads| pads.selected());
                let layout = s.mobile.active_layout_mut(portrait);
                match ui::onscreen_pad::draw_editor(
                    &ctx,
                    bounds,
                    layout,
                    global_scale,
                    if below { 100 } else { s.settings.osc_opacity },
                    face_style,
                    s.settings.swap_face_buttons,
                    &mut overlay.osc_editor,
                ) {
                    ui::onscreen_pad::EditorAction::Changed => {
                        overlay.osc_layout_dirty = true;
                    }
                    ui::onscreen_pad::EditorAction::Reset => {
                        *layout = if below {
                            nightjar_policy::onscreen_pad::PadLayout::default_below()
                        } else {
                            overlay.osc_editor.preset.unwrap_or_default().layout(portrait)
                        };
                        overlay.osc_layout_dirty = true;
                    }
                    ui::onscreen_pad::EditorAction::Switch(next) => {
                        let mobile = &mut s.mobile;
                        if let Some(pads) = &mut mobile.game_pads {
                            pads.switch(next, &mut mobile.pad_layout_landscape, &mut mobile.pad_layout_portrait);
                            overlay.osc_layout_dirty = true;
                            s.needs_redraw = true;
                        }
                    }
                    ui::onscreen_pad::EditorAction::Done => {
                        overlay.osc_layout_dirty = true;
                        s.needs_redraw = true;
                    }
                    ui::onscreen_pad::EditorAction::None => {}
                }
            } else {
                let layout = s.mobile.active_layout(portrait);
                if let Some(pane) = pane {
                    if below {
                        ctx.layer_painter(egui::LayerId::background()).rect_filled(pane, 0., egui::Color32::BLACK);
                    } else {
                        ui::onscreen_pad::draw_deck(&ctx, pane);
                    }
                }
                ui::onscreen_pad::draw_overlay(
                    &ctx,
                    bounds,
                    layout,
                    &s.mobile.pad_runtime,
                    if below { 100 } else { s.settings.osc_opacity },
                    global_scale,
                    s.settings.osc_only_l3_r3,
                    face_style,
                    s.settings.swap_face_buttons,
                );
            }
        }
        if overlay.pc_keyboard.visible && !s.menu_visible && curtain.is_none() {
            overlay.pc_keyboard.pad_style = match overlay.input {
                input_source::InputSource::Pad(style) => Some(style),
                _ => None,
            };
            overlay.pc_keyboard.swap_face_buttons = pads.swap_face_buttons;
            if overlay.pc_keyboard.last_rect.is_none() {
                // It opens now. An iPhone's keyboard has its own sizes.
                let finger = overlay.finger && !cfg!(target_os = "ios");
                overlay.pc_keyboard.opened_by_finger(finger);
            }
            let events = ui::pc_keyboard::draw(&ctx, &mut overlay.pc_keyboard);
            if !events.is_empty() {
                let keys: Vec<(u16, bool, u8, u8)> = events
                    .iter()
                    .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
                    .collect();
                s.send_pc_keys(&keys);
            }
        }
        if radial_visible {
            let now_ms = overlay.radial_now_ms();
            let toggles = ui::radial_wheel::WheelToggles {
                controller_mouse_active: pads.mouse_active(),
                controller_mouse_available: s.controller_mouse_offered(pads),
                screenshot_available: control_center::screenshot_available(s),
                leaving: overlay.leaving,
                virtual_keyboard_visible: overlay.pc_keyboard.visible,
                stats_overlay_visible: s.overlay_visible,
                dvr_available: s.dvr_menu().is_some_and(|entries| entries[0].enabled),
                mic_available: s.microphone_available(),
                mic_muted: s.microphone_muted,
            };
            let offers = control_center::wheel_offers(s, overlay, pads);
            let view = ui::radial_wheel::View {
                state: overlay.radial_wheel,
                now_ms,
                places: nightjar_policy::radial_wheel::Place::ALL.map(|place| {
                    let seat = overlay
                        .wheel
                        .seat(place, &shortcuts.data, s.facts.host_platform);
                    ui::radial_wheel::shown(seat, toggles, |id| {
                        control_center::wheel_tile(&offers, id).is_some()
                    })
                }),
                input: overlay.input,
                pad_style: overlay.radial_wheel_pad_style,
                hold_button: s.settings.gamepad_radial_wheel_button,
                swap_face_buttons: pads.swap_face_buttons,
            };
            let radial_action = ui::radial_wheel::draw(&ctx, &view);
            if radial_action != ui::radial_wheel::Action::None {
                overlay.pending_radial_action = Some(radial_action);
            }
        }
        if floating_orb_shown
            && ui::stream_hud::floating_orb(&ctx, &mut overlay.floating_orb)
                == ui::stream_hud::FloatingButtonAction::OpenControlCenter
        {
            overlay.floating_orb.reset_interaction();
            s.toggle_menu(window, pads);
            if s.menu_visible {
                let button = ui::stream_hud::orb_place(&ctx, &mut overlay.floating_orb);
                overlay.menu.center.drop_from(button);
            }
        }
    });
    if (!floating_orb_shown && overlay.floating_orb.reset_interaction())
        || std::mem::take(&mut overlay.floating_orb.clear_hover_after_snap)
    {
        gui.pointer_gone();
        s.needs_redraw = true;
    }
    if s.menu_visible
        || overlay.menu_was_visible
        || overlay.pc_keyboard.visible
        || radial_visible
        || overlay.usb.asks()
    {
        gui.platform(window, &output.platform_output);
    }
    if std::mem::take(&mut overlay.open_soft_keyboard) {
        s.open_screen_keyboard(window);
    }
    overlay.menu_was_visible = s.menu_visible;
    if s.kms_overlay_engaged() {
        // egui ran (input, layout and the pointer stay live), but the software canvas repaints
        // only when the shapes changed: an open, untouched menu keeps the plane's buffer.
        let keeps = s.kms_overlay_keeps_frame();
        if gui.overlay_paint_unchanged(renderer, output, digest, keeps, || {
            s.kms_clear_overlay_canvas()
        }) {
            s.kms_overlay_drawn(gui.overlay_bounds());
        }
    } else {
        s.kms_clear_overlay_canvas();
        gui.overlay_paint(renderer, output, digest);
        s.kms_overlay_drawn(gui.overlay_bounds());
    }
    shortcuts_changed
}

/// Display fields of the second split-screen side's non-interactive HUD hashed into
/// `overlay_digest` so split-screen stats stay cached between 1 Hz updates instead of running
/// egui on every presented video frame.
#[derive(Clone, Copy)]
struct OtherHudDigest<'a> {
    area: Option<[u32; 4]>,
    overlay_visible: bool,
    overlay_mode: config::OverlayMode,
    overlay_corner: config::OverlayCorner,
    overlay_opacity: u32,
    overlay_size: u32,
    app_name: &'a str,
    host_name: &'a str,
    overlay: &'a stream::Overlay,
    /// Its own choice of Compact's values, and what a new install's line does not show of them.
    compact: (u32, [Option<u32>; 2], Option<i64>),
    toast: Option<&'a str>,
}

impl<'a> OtherHudDigest<'a> {
    fn from_stream(o: &'a Streaming) -> Self {
        Self {
            area: o.split_view().map(|v| {
                [
                    v.area.x.to_bits(),
                    v.area.y.to_bits(),
                    v.area.w.to_bits(),
                    v.area.h.to_bits(),
                ]
            }),
            overlay_visible: o.overlay_visible,
            overlay_mode: o.overlay_mode,
            overlay_corner: o.overlay_corner,
            overlay_opacity: o.overlay_opacity,
            overlay_size: o.overlay_size,
            app_name: &o.facts.app_name,
            host_name: &o.facts.host_name,
            overlay: &o.overlay,
            compact: (
                o.compact_metrics,
                [o.last_measures.decode_ms, o.last_measures.video_mbps]
                    .map(|value| value.map(f32::to_bits)),
                o.hardware_sampled_at(),
            ),
            toast: o.toast.as_ref().map(|(t, _)| t.as_str()),
        }
    }

    fn hash_into<H: std::hash::Hasher>(&self, hasher: &mut H) {
        use std::hash::Hash;
        self.area.hash(hasher);
        self.overlay_visible.hash(hasher);
        if self.overlay_visible {
            std::mem::discriminant(&self.overlay_mode).hash(hasher);
            std::mem::discriminant(&self.overlay_corner).hash(hasher);
            (self.overlay_opacity, self.overlay_size).hash(hasher);
            self.app_name.hash(hasher);
            self.host_name.hash(hasher);
            match self.overlay_mode {
                config::OverlayMode::Micro => {
                    std::mem::discriminant(&self.overlay.micro.health).hash(hasher);
                    self.overlay.micro.text.hash(hasher);
                    self.overlay.notice.hash(hasher);
                }
                config::OverlayMode::Compact => {
                    std::mem::discriminant(&self.overlay.compact.health).hash(hasher);
                    self.overlay.compact.text.hash(hasher);
                    self.compact.hash(hasher);
                    self.overlay.notice.hash(hasher);
                }
                config::OverlayMode::Debug => {
                    self.overlay.lines.len().hash(hasher);
                    for reading in &self.overlay.lines {
                        reading.shown().hash(hasher);
                    }
                }
                config::OverlayMode::Statistics => {
                    self.overlay.statistics.hash(hasher);
                }
            }
        }
        self.toast.hash(hasher);
    }
}

/// Digests what the overlay pass draws: the stream's monotonic overlay revision, the title and
/// toast, the language, the size and scale it draws at (`surface`) and whether a live screen is
/// up. Equal digests draw the same shapes, so `gui::overlay_must_run` can repaint them without
/// re-hashing every stats string on every frame.
#[allow(clippy::too_many_arguments)]
fn overlay_digest(
    s: &Streaming,
    mode: config::OverlayMode,
    live: bool,
    overlay_revision: u64,
    title: &str,
    toast: Option<&str>,
    surface: ((i32, i32), f32),
    compact_extras: Option<CompactExtras>,
    floating_orb_shown: bool,
    floating_orb_pos: (f32, f32),
    osc_visible: bool,
    agent_hud: Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
    agent_feed_open: bool,
    audio_muted_badge: bool,
    touchpad_text: bool,
    lens: Option<[u32; 4]>,
    other_hud: Option<OtherHudDigest<'_>>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    live.hash(&mut hasher);
    audio_muted_badge.hash(&mut hasher);
    touchpad_text.hash(&mut hasher);
    lens.hash(&mut hasher);
    s.split_view()
        .map(|v| {
            [
                v.area.x.to_bits(),
                v.area.y.to_bits(),
                v.area.w.to_bits(),
                v.area.h.to_bits(),
            ]
        })
        .hash(&mut hasher);
    other_hud.is_some().hash(&mut hasher);
    if let Some(other) = other_hud {
        other.hash_into(&mut hasher);
    }
    s.mobile.controls_pane.is_some().hash(&mut hasher);
    s.mobile
        .above_pad
        .map(|(r, _)| (r.y.to_bits(), r.h.to_bits()))
        .hash(&mut hasher);
    if let Some(panel) = &s.mobile.shortcuts {
        panel.state.revision.hash(&mut hasher);
        s.is_captured().hash(&mut hasher);
        s.is_focused().hash(&mut hasher);
    }
    osc_visible.hash(&mut hasher);
    if osc_visible {
        let st = s.mobile.pad_runtime.state;
        st.buttons.hash(&mut hasher);
        st.left_trigger.hash(&mut hasher);
        st.right_trigger.hash(&mut hasher);
        st.left_stick_x.hash(&mut hasher);
        st.left_stick_y.hash(&mut hasher);
        st.right_stick_x.hash(&mut hasher);
        st.right_stick_y.hash(&mut hasher);
        s.settings.osc_opacity.hash(&mut hasher);
        s.settings.osc_scale.hash(&mut hasher);
        s.settings.osc_only_l3_r3.hash(&mut hasher);
    }
    floating_orb_shown.hash(&mut hasher);
    if floating_orb_shown {
        floating_orb_pos.0.to_bits().hash(&mut hasher);
        floating_orb_pos.1.to_bits().hash(&mut hasher);
    }
    std::mem::discriminant(&mode).hash(&mut hasher);
    std::mem::discriminant(&s.overlay_corner).hash(&mut hasher);
    s.overlay_visible.hash(&mut hasher);
    strings::current().hash(&mut hasher);
    surface.0.hash(&mut hasher);
    surface.1.to_bits().hash(&mut hasher);
    title.hash(&mut hasher);
    toast.hash(&mut hasher);
    overlay_revision.hash(&mut hasher);
    compact_extras.hash(&mut hasher);
    (s.overlay_opacity, s.overlay_size).hash(&mut hasher);
    s.software_badge().hash(&mut hasher);
    agent_feed_open.hash(&mut hasher);
    if let Some(hud) = agent_hud {
        hud.active.hash(&mut hasher);
        hud.paused.hash(&mut hasher);
        std::mem::discriminant(&hud.state).hash(&mut hasher);
        hud.takeover_hotkey.hash(&mut hasher);
        (hud.cooldown_remaining_ms / 100).hash(&mut hasher);
        hud.recent_actions.len().hash(&mut hasher);
        if let Some(last) = hud.recent_actions.last() {
            last.timestamp_ms.hash(&mut hasher);
            std::mem::discriminant(&last.outcome).hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Where the overlay sits: its corner, 16 points in from both edges and clear of a notch or a
/// corner camera (`safe`).
/// A split screen side's half, from the window's pixels into egui's points.
pub(crate) fn split_half_points(ctx: &egui::Context, area: SDL_FRect) -> egui::Rect {
    let ppp = ctx.pixels_per_point().max(0.1);
    egui::Rect::from_min_size(
        egui::pos2(area.x / ppp, area.y / ppp),
        egui::vec2(area.w / ppp, area.h / ppp),
    )
}

/// What the Control Center needs to know of the controllers that drive it.
#[derive(Clone, Copy)]
pub(crate) struct MenuHands {
    /// How they label their buttons; None without one.
    pub style: Option<glyphs::Style>,
    pub swap_face_buttons: bool,
}

impl MenuHands {
    pub(crate) fn of(pads: &Gamepads) -> Self {
        Self {
            style: (pads.connected_count() > 0)
                .then(|| glyphs::Style::of_brands(pads.pads.iter().map(gamepad::Pad::brand))),
            swap_face_buttons: pads.swap_face_buttons,
        }
    }
}

/// The statistics capsule's contents for a stream in this mode.
fn hud_stats<'a>(
    s: &'a Streaming,
    mode: config::OverlayMode,
    title: &'a str,
    compact: &'a stream::overlay::Compact,
) -> ui::stream_hud::Stats<'a> {
    if mode == config::OverlayMode::Micro {
        let line = &s.overlay.micro;
        ui::stream_hud::Stats::Micro {
            mark: line.health.glyph(),
            health: stream::overlay::health_rgb(line.health),
            text: &line.text,
            notice: s.overlay.notice.as_deref(),
        }
    } else if mode == config::OverlayMode::Compact {
        ui::stream_hud::Stats::Compact {
            mark: compact.health.glyph(),
            health: stream::overlay::health_rgb(compact.health),
            text: &compact.text,
            notice: s.overlay.notice.as_deref(),
        }
    } else {
        // The stream's own line heads the panel: the game and the PC are no news to who plays it.
        if mode == config::OverlayMode::Debug {
            use nightjar_desktop_config::performance::Readings;
            let (title, lines) = Readings::panel(&s.overlay.lines).unwrap_or((title, &[]));
            return ui::stream_hud::Stats::Debug { title, lines };
        }
        match s.overlay.statistics.split_first() {
            Some(((_, stream), lines)) => ui::stream_hud::Stats::Lines {
                title: stream,
                lines,
            },
            None => ui::stream_hud::Stats::Lines { title, lines: &[] },
        }
    }
}

/// The overlay's corner and its distance to it, in points of the pass `look` was made in, as `safe` is.
pub(crate) fn overlay_anchor(
    corner: config::OverlayCorner,
    safe: ui::safe_area::SafeAreaInsets,
    look: ui::stream_hud::StatsLook,
) -> (egui::Align2, egui::Vec2) {
    use config::OverlayCorner;
    let gap = look.corner_gap();
    let (left, right) = (gap + safe.left, -gap - safe.right);
    let (top, bottom) = (gap + safe.top, -gap - safe.bottom);
    match corner {
        OverlayCorner::TopLeft => (egui::Align2::LEFT_TOP, egui::vec2(left, top)),
        OverlayCorner::TopRight => (egui::Align2::RIGHT_TOP, egui::vec2(right, top)),
        OverlayCorner::BottomLeft => (egui::Align2::LEFT_BOTTOM, egui::vec2(left, bottom)),
        OverlayCorner::BottomRight => (egui::Align2::RIGHT_BOTTOM, egui::vec2(right, bottom)),
    }
}

/// What a key or button does while the stream menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuStep {
    /// Not the menu's: egui or the controller navigation gets it.
    Pass,
    /// A held key's repeat of a toggle: holding it doesn't flip the menu open and shut.
    Swallow,
    ToggleSheet,
    CloseSessionPage,
    CloseSheet,
    /// Back from a page a tile opened to the grid.
    ClosePage,
    CloseMenu,
}

/// Escape, the pad's Back button, or the face button assigned to Back.
pub(super) fn menu_back(event: &SDL_Event, swap: bool) -> bool {
    // SAFETY: union members read by event type.
    unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_KEY_DOWN => event.key.scancode == SDL_SCANCODE_ESCAPE,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN => {
                let back = if swap {
                    SDL_GAMEPAD_BUTTON_SOUTH
                } else {
                    SDL_GAMEPAD_BUTTON_EAST
                };
                let button = SDL_GamepadButton(i32::from(event.gbutton.button));
                button == back || button == SDL_GAMEPAD_BUTTON_BACK
            }
            _ => false,
        }
    }
}

/// The step for a stream chord (`action`), Escape or B (`back`), with the menu's pages. Back acts
/// on what is drawn: the Session page first (the sheet never draws over it), then the sheet, then
/// a page a tile opened (`page`).
pub(crate) fn menu_step(
    action: Option<Action>,
    back: bool,
    repeat: bool,
    sheet: bool,
    session_page: bool,
    page: bool,
) -> MenuStep {
    let controls = action == Some(Action::StreamControls);
    if action != Some(Action::StreamShortcuts) && !back && !controls {
        return MenuStep::Pass;
    }
    if repeat {
        return MenuStep::Swallow;
    }
    if action == Some(Action::StreamShortcuts) {
        MenuStep::ToggleSheet
    } else if session_page {
        MenuStep::CloseSessionPage
    } else if back && sheet {
        MenuStep::CloseSheet
    } else if back && page {
        MenuStep::ClosePage
    } else {
        MenuStep::CloseMenu
    }
}

/// Subtle zero-blur HUD badge shown while local stream audio is quick-muted and Control Center is
/// closed so silence is never confusing.
fn stream_muted_badge(ctx: &egui::Context, bottom_offset_y: f32) {
    use theme::obsidian_ruby as ob;
    let hc = theme::high_contrast();
    let (fill, rim, ink, accent, stroke_w) = if hc {
        (
            egui::Color32::BLACK,
            egui::Color32::WHITE,
            egui::Color32::WHITE,
            ob::HC_RUBY_TEXT,
            2.0,
        )
    } else {
        (
            ob::SURFACE_HUD_FILL,
            ob::SURFACE_HUD_RIM,
            ob::SURFACE_HUD_LABEL,
            ob::RUBY_TEXT,
            1.0,
        )
    };
    egui::Area::new(egui::Id::unique("stream-audio-muted-badge"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .fade_in(false)
        .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(16.0, bottom_offset_y))
        .show(ctx, |ui| {
            let place = ui.painter().add(egui::Shape::Noop);
            let frame = egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(11, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        let (icon_rect, _) =
                            ui.allocate_exact_size(egui::vec2(15.0, 15.0), egui::Sense::hover());
                        glyphs::icon(ui.painter(), icon_rect, glyphs::Icon::Speaker, accent);
                        ui.label(
                            egui::RichText::new(tr(strings::en("Stream audio muted")))
                                .font(theme::semibold(theme::text::CAPTION))
                                .color(ink),
                        );
                    });
                });
            ui.painter().set(
                place,
                egui::Shape::Vec(vec![
                    egui::Shape::rect_filled(frame.response.rect, 10, fill),
                    egui::Shape::rect_stroke(
                        frame.response.rect,
                        10,
                        egui::Stroke::new(stroke_w, rim),
                        egui::StrokeKind::Inside,
                    ),
                ]),
            );
        });
}

#[cfg(test)]
mod native_note_tests {
    use super::*;

    #[test]
    fn native_note_never_offers_to_change_global_on_for_an_automatic_game() {
        use config::NativeDecoding::{Automatic, On};
        let mut main = config::Settings {
            native_decoding: On,
            native_decoders_note: true,
            ..Default::default()
        };
        let mut game = config::Overrides::default();
        game.capture(
            &config::Settings {
                native_decoding: Automatic,
                ..main.clone()
            },
            &["native_decoding"],
        );
        let mut pc = config::HostRecord::default();
        pc.save_app_settings("game", 7, game);

        let launches = [(); 2].map(|()| {
            let live = pc.app_settings("game", 7).unwrap().apply(&main);
            assert_eq!(live.native_decoding, Automatic);
            let mut overlay = StreamOverlay::default();
            let toast = overlay.offer_native_note(&mut main, &live, false, || true);
            let action = overlay.native_note_action(&live, None);
            // Even a stale click cannot opt this player out.
            overlay.turn_off_native = true;
            if overlay.take_turn_off_native() {
                let _ = config::turn_off_native(("game", 7), Some(&mut pc), None, &mut main);
            }
            (toast, action)
        });
        assert_eq!(launches, [(false, false); 2]);
        assert_eq!(main.native_decoding, On);
        assert!(main.native_decoders_note);
    }

    #[test]
    fn the_first_game_says_once_how_to_get_to_the_menu_and_out() {
        let mut main = config::Settings::default();
        let first = || StreamOverlay {
            menu_hint: Some("Press Start+Back for the menu or to leave".into()),
            ..Default::default()
        };
        // Not before the picture is there, nor over what else the start says.
        let mut overlay = first();
        assert_eq!(overlay.say_menu_hint(&mut main, false, false), None);
        assert!(!main.menu_hint_shown && overlay.menu_hint.is_some());
        assert!(overlay.say_menu_hint(&mut main, false, true).is_some());
        assert!(main.menu_hint_shown);
        assert_eq!(overlay.say_menu_hint(&mut main, false, true), None, "once");
        // Whoever opened the menu already knows the way.
        let mut main = config::Settings::default();
        let mut overlay = first();
        assert_eq!(overlay.say_menu_hint(&mut main, true, true), None);
        assert_eq!(overlay.say_menu_hint(&mut main, false, true), None);
        assert!(!main.menu_hint_shown);
    }

    #[test]
    fn a_split_start_without_a_view_yet_keeps_the_native_note_for_full_screen() {
        let mut main = config::Settings {
            native_decoding: config::NativeDecoding::Automatic,
            native_decoders_note: true,
            ..Default::default()
        };
        let live = main.clone();
        let mut split = StreamOverlay::default();
        // Native decoding, no warnings or other toast, before the first split_views call.
        assert!(!split.offer_native_note(&mut main, &live, true, || true));
        assert!(main.native_decoders_note);
        assert!(!split.native_note_action(&live, None));

        let mut whole = StreamOverlay::default();
        assert!(whole.offer_native_note(&mut main, &live, false, || true));
        assert!(whole.native_note_action(&live, None));
        assert!(!main.native_decoders_note);
    }

    #[test]
    fn native_note_action_outlives_the_toast_only_on_the_announced_stream() {
        let mut main = config::Settings {
            native_decoding: config::NativeDecoding::Automatic,
            native_decoders_note: true,
            ..Default::default()
        };
        let live = main.clone();
        let mut first = StreamOverlay::default();
        assert!(!first.offer_native_note(&mut main, &live, false, || false));
        assert!(main.native_decoders_note);
        assert!(!first.native_note_action(&live, None));
        assert!(first.offer_native_note(&mut main, &live, false, || true));
        assert!(!main.native_decoders_note);
        assert!(first.native_note_action(&live, Some(tr(NATIVE_NOTE))));
        assert!(!first.native_note_action(&live, Some("another message")));
        assert!(!first.offer_native_note(&mut main, &live, false, || true));
        assert!(!first.take_turn_off_native());
        assert!(first.native_note_action(&live, None));

        let mut next = StreamOverlay::default();
        let next_live = main.clone();
        assert!(!next.offer_native_note(&mut main, &next_live, false, || true));
        assert!(!next.native_note_action(&next_live, None));

        first.turn_off_native = true;
        assert!(first.take_turn_off_native());
        assert!(!first.take_turn_off_native());
        assert!(!first.native_note_action(&live, None));
    }
}

#[cfg(test)]
mod pc_tests {
    use super::*;

    /// Split screen shows either side's PC in the one Control Center: the switch of the PC shown
    /// before is gone, and its late answer changes nothing.
    #[test]
    fn what_one_pc_said_is_not_shown_for_another() {
        let answer = |_| {
            serde_json::from_str(include_str!(
                "../../../native-api/tests/fixtures/frame_generation.json"
            ))
            .map_err(|error| error.to_string())
        };
        let mut overlay = StreamOverlay::default();
        let ask = |overlay: &mut StreamOverlay| {
            let (told, heard) = std::sync::mpsc::channel();
            overlay.frame_generation.refresh(
                Box::new(answer),
                std::sync::Arc::new(move || {
                    let _ = told.send(());
                }),
            );
            heard
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("the PC answers");
        };
        ask(&mut overlay);
        assert!(overlay.frame_generation.poll().is_some() && overlay.frame_generation.shown());
        overlay.forget_pc();
        assert!(!overlay.frame_generation.shown());
        ask(&mut overlay);
        overlay.forget_pc();
        assert!(overlay.frame_generation.poll().is_none());
        assert!(!overlay.frame_generation.shown());
    }
}

#[cfg(test)]
mod banner_tests {
    use super::*;

    #[test]
    fn stream_editor_back_dismisses_the_numpad_before_leaving_the_draft() {
        use nightjar_desktop_ui::glyphs::Style;
        use nightjar_desktop_ui::stream_menu::{Draft, Page};
        use ui::numpad;

        let ctx = egui::Context::default();
        let owner = egui::Id::unique("hold");
        let draft = Draft {
            name: "Paste".into(),
            keys: vec!["CTRL".into(), "V".into()],
            ..Default::default()
        };
        let mut overlay = StreamOverlay::default();
        overlay.menu.page = Page::Editor(draft.clone());
        overlay.prepare_menu_input(&ctx);
        assert!(!numpad::pad_active(&ctx));
        overlay.input = input_source::InputSource::Pad(Style::Xbox);
        overlay.prepare_menu_input(&ctx);
        assert!(numpad::pad_active(&ctx));
        numpad::open(&ctx, owner, 100., 10., 5000., 1., false);
        overlay.back_from_page(&ctx, &mut None);
        assert_eq!(overlay.menu.page, Page::Editor(draft.clone()));
        assert!(!numpad::is_open(&ctx));
        assert_eq!(numpad::take_committed(&ctx, owner), None);
        assert_eq!(ctx.memory(|m| m.focused()), Some(owner));
        overlay.back_from_page(&ctx, &mut None);
        assert_eq!(overlay.menu.page, Page::Shortcuts);

        // A controller combo can close the entire menu without another draw.
        overlay.menu.page = Page::Editor(draft);
        overlay.prepare_menu_input(&ctx);
        numpad::open(&ctx, owner, 100., 10., 5000., 1., false);
        overlay.clear_editor_keypad();
        assert!(!numpad::is_open(&ctx));
        overlay.input = input_source::InputSource::Keyboard;
        overlay.prepare_menu_input(&ctx);
        assert!(!numpad::pad_active(&ctx));
    }

    /// What opened the Control Center decides its size until it closes: taking the controller, the
    /// mouse or a finger to it does not make it jump.
    #[test]
    fn the_control_center_keeps_the_size_it_opened_with() {
        let mut overlay = StreamOverlay::default();
        assert_eq!(overlay.center_opened_by(false), None);
        assert_eq!(overlay.center_opened_by(true), Some(false), "a controller");
        overlay.finger = true;
        assert_eq!(overlay.center_opened_by(true), Some(false), "it stays");
        assert_eq!(overlay.center_opened_by(false), None);
        assert_eq!(overlay.center_opened_by(true), Some(true), "the next time");
        overlay.finger = false;
        assert_eq!(overlay.center_opened_by(true), Some(true));
    }

    /// On display planes no frame may come between closing and opening again, and a fade ends with the
    /// frame that shows nothing of it.
    #[test]
    fn each_opening_measures_anew_and_a_finished_fade_is_gone() {
        let now = Instant::now();
        let mut turn = stream::MenuTurn::default();
        let mut overlay = StreamOverlay::default();
        turn.turned(true, true, now);
        overlay.follow_menu(&mut turn, true, false);
        assert_eq!(overlay.center_opened_by(true), Some(false), "a controller");
        turn.turned(false, true, now);
        turn.turned(true, true, now);
        overlay.finger = true;
        overlay.follow_menu(&mut turn, true, false);
        assert_eq!(overlay.center_opened_by(true), Some(true), "a finger");

        turn.turned(false, false, now);
        overlay.finger = false;
        overlay.follow_menu(&mut turn, false, true);
        assert_eq!(overlay.center_opened_by(true), Some(true), "as it fades");
        assert!(turn.going());
        overlay.follow_menu(&mut turn, false, false);
        assert!(!turn.going() && overlay.center_by_touch.is_none());
    }

    #[test]
    fn mixed_mouse_releases_follow_each_press_even_when_hidden() {
        use AgentBannerMouseEvent::{ButtonDown, ButtonUp};
        use AgentBannerPointerRouting::{ConsumeLocally, PassToStream};
        for hide in [false, true] {
            let mut overlay = StreamOverlay::default();
            let rect = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(80., 30.));
            overlay.agent_banner_rect = Some(rect);
            let pos = rect.center();
            assert_eq!(
                overlay.route_agent_banner_mouse(ButtonDown {
                    pos: egui::Pos2::ZERO,
                    button: 1
                }),
                PassToStream
            );
            assert_eq!(
                overlay.route_agent_banner_mouse(ButtonDown { pos, button: 2 }),
                ConsumeLocally
            );
            if hide {
                overlay.agent_banner_rect = None;
            }
            assert_eq!(
                overlay.route_agent_banner_mouse(ButtonUp { pos, button: 1 }),
                PassToStream
            );
            assert!(overlay.agent_banner_pointer_active);
            assert_eq!(
                overlay.route_agent_banner_mouse(ButtonUp { pos, button: 2 }),
                ConsumeLocally
            );
            assert!(!overlay.agent_banner_pointer_active);
        }
    }

    #[test]
    fn mixed_pen_tip_and_barrel_releases_follow_each_press() {
        use AgentBannerContactRouting::{ConsumeLocally, PassToStream};
        use AgentBannerPenEvent::{ButtonDown, ButtonUp, Down, Up};
        let mut overlay = StreamOverlay::default();
        let rect = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(80., 30.));
        overlay.agent_banner_rect = Some(rect);
        let pos = rect.center();
        let outside = egui::Pos2::ZERO;
        let pen_id = 7;
        assert_eq!(
            overlay.route_agent_banner_pen(Down {
                pen_id,
                pos: outside
            }),
            PassToStream
        );
        assert_eq!(
            overlay.route_agent_banner_pen(ButtonDown {
                pen_id,
                pos: outside,
                button: 1
            }),
            PassToStream
        );
        assert!(matches!(
            overlay.route_agent_banner_pen(ButtonDown {
                pen_id,
                pos,
                button: 2
            }),
            ConsumeLocally(_)
        ));
        assert_eq!(
            overlay.route_agent_banner_pen(Up { pen_id, pos }),
            PassToStream
        );
        assert!(matches!(
            overlay.route_agent_banner_pen(Down { pen_id, pos }),
            ConsumeLocally(_)
        ));
        assert_eq!(
            overlay.route_agent_banner_pen(ButtonUp {
                pen_id,
                pos,
                button: 1
            }),
            PassToStream
        );
        assert!(matches!(
            overlay.route_agent_banner_pen(ButtonUp {
                pen_id,
                pos,
                button: 2
            }),
            ConsumeLocally(_)
        ));
        assert!(matches!(
            overlay.route_agent_banner_pen(Up { pen_id, pos }),
            ConsumeLocally(AgentBannerLocalPointer::Release { .. })
        ));
        assert!(!overlay.agent_banner_any_pointer_active());
    }

    #[test]
    fn mixed_pen_local_mask_and_proximity_out_preserve_remote_cleanup() {
        use AgentBannerContactRouting::{ConsumeLocally, PassToStream, PassToStreamAndClearHover};
        use AgentBannerPenEvent::{Axis, ButtonDown, ButtonUp, Down, Motion, ProximityOut};

        let mut overlay = StreamOverlay::default();
        let rect = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(80., 30.));
        overlay.agent_banner_rect = Some(rect);
        let inside = rect.center();
        let outside = egui::Pos2::ZERO;
        let pen_id = 7;

        // Remote tip + remote barrel button 1 outside, then local barrel button 2 on banner.
        assert_eq!(
            overlay.route_agent_banner_pen(Down {
                pen_id,
                pos: outside,
            }),
            PassToStream
        );
        assert_eq!(
            overlay.route_agent_banner_pen(ButtonDown {
                pen_id,
                pos: outside,
                button: 1,
            }),
            PassToStream
        );
        assert!(matches!(
            overlay.route_agent_banner_pen(ButtonDown {
                pen_id,
                pos: inside,
                button: 2,
            }),
            ConsumeLocally(_)
        ));
        assert_eq!(
            overlay.agent_banner_pen_local_mask(pen_id),
            SDL_PEN_INPUT_BUTTON_2.0
        );

        // Remote drag motion & pressure axis still pass to stream while local button 2 is masked.
        assert_eq!(
            overlay.route_agent_banner_pen(Motion {
                pen_id,
                pos: inside,
                tip_down: true,
            }),
            PassToStream
        );
        assert_eq!(
            overlay.route_agent_banner_pen(Axis {
                pen_id,
                pos: inside,
                tip_down: true,
            }),
            PassToStream
        );
        assert_eq!(
            overlay.route_agent_banner_pen(ButtonUp {
                pen_id,
                pos: inside,
                button: 1,
            }),
            PassToStream
        );

        // ProximityOut clears local banner tracking AND forwards to cancel remote proximity.
        assert_eq!(
            overlay.route_agent_banner_pen(ProximityOut { pen_id }),
            PassToStreamAndClearHover
        );
        assert!(!overlay.agent_banner_any_pointer_active());
        assert_eq!(overlay.agent_banner_pen_local_mask(pen_id), 0);
    }
}

#[cfg(test)]
mod overlay_font_tests {
    use super::*;

    fn wait_for_scripts(ctx: &egui::Context, expected: theme::ScriptSet, mut poll: impl FnMut()) {
        // Real OS font loading (`fc-match` + CJK/Cyrillic TTF reads) can run if another test
        // thread registered platform hooks concurrently; allow enough headroom beyond 2 s.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            poll();
            if theme::ScriptSet::current(ctx) == expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for scripts {expected:?}, got {:?}",
                theme::ScriptSet::current(ctx)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn ensure_overlay_fonts_preserves_loaded_scripts_and_unions_stream_title() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let initial = theme::ScriptSet::from_text("ゼルダの伝説");
        wait_for_scripts(&ctx, initial, || {
            theme::fonts_for_scripts(&ctx, strings::Lang::En, initial);
        });
        assert_eq!(theme::ScriptSet::current(&ctx), initial);

        // Entering an ASCII stream must synchronously keep the launcher's already-loaded
        // Japanese fallback scripts without resetting the font atlas.
        ensure_overlay_fonts(&ctx, strings::Lang::En, "Desktop", "Gaming PC");
        assert_eq!(
            theme::ScriptSet::current(&ctx),
            initial,
            "entering an ASCII stream must not wipe previously loaded non-Latin fallback scripts"
        );

        // Entering a stream whose title introduces another script unions it without dropping prior scripts.
        let mut expected = initial;
        expected.merge(theme::ScriptSet::from_text("Ведьмак"));
        let mut overlay = StreamOverlay::default();
        wait_for_scripts(&ctx, expected, || {
            overlay.ensure_fonts(&ctx, strings::Lang::En, "Ведьмак", "PC");
        });
        assert_eq!(theme::ScriptSet::current(&ctx), expected);

        // Once settled, repeat steady frames hit `fonts_settled` without touching `ctx`, while a
        // language switch invalidates `fonts_settled`.
        assert_eq!(overlay.fonts_settled, Some((strings::Lang::En, expected)));
        ctx.data_mut(|d| d.remove::<strings::Lang>(theme::fonts_key()));
        overlay.ensure_fonts(&ctx, strings::Lang::En, "Ведьмак", "PC");
        assert_eq!(
            ctx.data(|d| d.get_temp::<strings::Lang>(theme::fonts_key())),
            None,
            "settled cache hit must skip ctx font lookup/writes"
        );
        // Switching language invalidates the prior `(En, expected)` cache entry (entering the slow
        // path, updating `ctx` once loaded or leaving `fonts_settled` at `None` while pending).
        overlay.ensure_fonts(&ctx, strings::Lang::De, "Ведьмак", "PC");
        assert_ne!(
            overlay.fonts_settled,
            Some((strings::Lang::En, expected)),
            "switching language must invalidate previous settled-font cache"
        );
    }

    #[test]
    fn toast_snapshot_is_shared_until_replaced_or_hidden() {
        let mut overlay = StreamOverlay::default();
        overlay.cache_toast(Some("Paused"));
        let shown = overlay.cached_toast.clone().unwrap();
        overlay.cache_toast(Some("Paused"));
        assert!(std::sync::Arc::ptr_eq(
            &shown,
            overlay.cached_toast.as_ref().unwrap()
        ));
        overlay.cache_toast(Some("Resumed"));
        assert_eq!(overlay.cached_toast.as_deref(), Some("Resumed"));
        assert_eq!(&*shown, "Paused");
        overlay.cache_toast(None);
        assert!(overlay.cached_toast.is_none());
    }

    #[test]
    fn stream_overlay_caches_formatted_title() {
        let mut title = HudTitle::default();
        let first = title.get("Doom", "DeskPC").clone();
        assert_eq!(&*first, "Doom · DeskPC");
        assert!(std::sync::Arc::ptr_eq(&first, title.get("Doom", "DeskPC")));
        assert_eq!(title.get("Hades", "DeskPC").as_ref(), "Hades · DeskPC");
        assert_eq!(title.get("Hades", "CouchPC").as_ref(), "Hades · CouchPC");
    }

    #[test]
    fn compacts_line_is_made_again_only_for_a_new_window_choice_battery_or_minute() {
        let mut overlay = StreamOverlay::default();
        let line = |text: &str| {
            let text = text.to_owned();
            move || stream::overlay::Compact {
                health: nightjar_policy::overlay::Health::Good,
                text,
            }
        };
        let mut extras = CompactExtras {
            metrics: nightjar_policy::overlay::COMPACT_METRICS,
            battery_pct: Some(88),
            clock: Some(*b"12:34"),
        };
        let first = "120.0 fps · 5 ms RTT · 88% · 12:34";
        let shown = overlay.compact_cached(extras, line("120.0 fps · 5 ms RTT"));
        assert_eq!(shown.text, first);
        let unread = || -> stream::overlay::Compact { panic!("the same window and choice") };
        assert_eq!(overlay.compact_cached(extras, unread).text, first);

        overlay.overlay_revision += 1;
        let shown = overlay.compact_cached(extras, line("99.0 fps"));
        assert_eq!(shown.text, "99.0 fps · 88% · 12:34");
        (extras.battery_pct, extras.clock) = (Some(87), Some(*b"12:35"));
        let shown = overlay.compact_cached(extras, line("99.0 fps"));
        assert_eq!(shown.text, "99.0 fps · 87% · 12:35");
        extras = CompactExtras {
            metrics: nightjar_policy::overlay::METRIC_BITRATE,
            battery_pct: None,
            clock: None,
        };
        let shown = overlay.compact_cached(extras, line("45.0 Mbps"));
        assert_eq!(shown.text, "45.0 Mbps", "chosen while the stream runs");
    }

    #[test]
    fn privacy_curtain_distinguishes_legacy_unknown_and_partial_counts() {
        use nightjar_core::http::native_api::privacy_curtain::{
            PrivacyCurtainMode, PrivacyCurtainStatus,
        };
        let mut status = PrivacyCurtainStatus {
            mode: PrivacyCurtainMode::Blank,
            active: false,
            emergency_dismissed: false,
            can_toggle: true,
            monitors_covered: 0,
            monitors_total: None,
            coverage_complete: None,
        };
        assert_eq!(curtain_count(&status), None);
        status.monitors_total = Some(0);
        status.coverage_complete = Some(false);
        assert!(curtain_count(&status).is_some());
        status.monitors_covered = 1;
        status.monitors_total = Some(2);
        assert!(curtain_count(&status).unwrap().contains("1/2"));
        status.active = true;
        status.monitors_covered = 2;
        status.coverage_complete = Some(true);
        assert!(curtain_count(&status).unwrap().contains("2/2"));
        status.coverage_complete = Some(false);
        assert_eq!(
            curtain_count(&status).unwrap(),
            tr(strings::en("Coverage unconfirmed"))
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let mut ctl = PrivacyCurtainControl {
            rx: Some(rx),
            ..Default::default()
        };
        tx.send(PrivacyCurtainReply::Set(
            ctl.generation,
            status.mode,
            Ok(status),
        ))
        .unwrap();
        assert_eq!(ctl.poll(), ctl.error);
        assert!(ctl.error.is_some());
    }

    #[test]
    fn privacy_curtain_cycles_off_blank_poster_cleanly() {
        use nightjar_core::http::native_api::privacy_curtain::{
            PrivacyCurtainMode, PrivacyCurtainStatus,
        };
        let status = |mode, active, covered| PrivacyCurtainStatus {
            mode,
            active,
            emergency_dismissed: false,
            can_toggle: true,
            monitors_covered: covered,
            monitors_total: None,
            coverage_complete: None,
        };
        let both = [PrivacyCurtainMode::Blank, PrivacyCurtainMode::Poster];
        assert_eq!(
            next_privacy_curtain_mode(&status(PrivacyCurtainMode::Off, false, 0), &both),
            PrivacyCurtainMode::Blank
        );
        assert_eq!(
            next_privacy_curtain_mode(&status(PrivacyCurtainMode::Blank, true, 1), &both),
            PrivacyCurtainMode::Poster
        );
        assert_eq!(
            next_privacy_curtain_mode(&status(PrivacyCurtainMode::Poster, true, 1), &both),
            PrivacyCurtainMode::Off
        );
        assert_eq!(
            next_privacy_curtain_mode(&status(PrivacyCurtainMode::Unknown, false, 0), &both),
            PrivacyCurtainMode::Off
        );

        let blank_only = [PrivacyCurtainMode::Blank];
        assert_eq!(
            next_privacy_curtain_mode(&status(PrivacyCurtainMode::Off, false, 0), &blank_only),
            PrivacyCurtainMode::Blank
        );
        assert_eq!(
            next_privacy_curtain_mode(&status(PrivacyCurtainMode::Blank, true, 1), &blank_only),
            PrivacyCurtainMode::Off
        );
        assert_eq!(
            next_privacy_curtain_mode(&status(PrivacyCurtainMode::Poster, true, 1), &blank_only),
            PrivacyCurtainMode::Off
        );
    }

    #[test]
    fn monitor_switch_hides_on_ineligible_or_single_display_and_formats_labels() {
        use nightjar_core::http::native_api::monitor_switch::{
            StreamDisplayInfo, StreamDisplaysResponse,
        };
        let d1 = StreamDisplayInfo {
            index: 1,
            name: r"\\.\DISPLAY1".into(),
            friendly_name: "LG UltraGear".into(),
            width: 2560,
            height: 1440,
            x: 0,
            y: 0,
            primary: true,
            current: true,
        };
        let d2 = StreamDisplayInfo {
            index: 2,
            name: r"\\.\DISPLAY2".into(),
            friendly_name: String::new(),
            width: 3840,
            height: 2160,
            x: 2560,
            y: 0,
            primary: false,
            current: false,
        };
        assert_eq!(format_display_label(&d1), "LG UltraGear · 2560 × 1440");
        assert_eq!(format_display_label(&d2), "Display 2 · 3840 × 2160");

        let mut ctl = MonitorSwitchControl::default();
        assert!(!ctl.can_show(), "hidden before host answers");
        ctl.snapshot = Some(StreamDisplaysResponse {
            eligible: true,
            current_display: Some(d1.name.clone()),
            prepared_display: Some(d1.name.clone()),
            displays: vec![d1.clone()],
        });
        assert!(!ctl.can_show(), "auto-hidden on single monitor");
        ctl.snapshot = Some(StreamDisplaysResponse {
            eligible: false,
            current_display: Some(d1.name.clone()),
            prepared_display: Some(d1.name.clone()),
            displays: vec![d1.clone(), d2.clone()],
        });
        assert!(
            !ctl.can_show(),
            "auto-hidden when ineligible (virtual-exclusive)"
        );
        ctl.snapshot = Some(StreamDisplaysResponse {
            eligible: true,
            current_display: Some(d1.name.clone()),
            prepared_display: Some(d1.name.clone()),
            displays: vec![d1, d2],
        });
        assert!(ctl.can_show(), "shown when eligible and >= 2 displays");
    }

    #[test]
    fn privacy_curtain_requires_read_before_write_and_superseding_write_clears_loading() {
        use nightjar_core::http::native_api::privacy_curtain::{
            PrivacyCurtainMode, PrivacyCurtainStatus,
        };

        let mut ctl = PrivacyCurtainControl::default();
        assert!(
            !ctl.can_write(),
            "writes must stay disabled before an initial status read succeeds"
        );

        // Simulate a failed initial status read: records error, clears loading, keeps writes off.
        let tx = ctl.channel();
        ctl.generation = 1;
        ctl.loading = true;
        tx.send(PrivacyCurtainReply::Status(
            1,
            Err("host unreachable".into()),
        ))
        .unwrap();
        assert_eq!(ctl.poll(), None);
        assert!(!ctl.loading);
        assert_eq!(ctl.error.as_deref(), Some("host unreachable"));
        assert!(!ctl.can_write());

        // Successful retry read populates status and enables writes.
        ctl.generation = 2;
        ctl.loading = true;
        let ok_status = PrivacyCurtainStatus {
            mode: PrivacyCurtainMode::Off,
            active: false,
            emergency_dismissed: false,
            can_toggle: true,
            monitors_covered: 1,
            monitors_total: None,
            coverage_complete: None,
        };
        tx.send(PrivacyCurtainReply::Status(2, Ok(ok_status.clone())))
            .unwrap();
        assert_eq!(ctl.poll(), None);
        assert!(!ctl.loading);
        assert!(ctl.error.is_none());
        assert!(ctl.can_write());

        // Simulate a write superseding an in-flight refresh read (generation 3 -> 4):
        // clearing `loading` immediately prevents the dropped gen-3 Status reply from wedging refresh.
        ctl.generation = 3;
        ctl.loading = true;
        ctl.generation = 4;
        ctl.loading = false;
        ctl.toggling = true;
        // Stale gen-3 read reply arrives first and is ignored.
        tx.send(PrivacyCurtainReply::Status(3, Ok(ok_status)))
            .unwrap();
        // Current gen-4 write reply lands cleanly.
        tx.send(PrivacyCurtainReply::Set(
            4,
            PrivacyCurtainMode::Blank,
            Ok(PrivacyCurtainStatus {
                mode: PrivacyCurtainMode::Blank,
                active: true,
                emergency_dismissed: false,
                can_toggle: true,
                monitors_covered: 1,
                monitors_total: None,
                coverage_complete: None,
            }),
        ))
        .unwrap();
        assert!(ctl.poll().is_some());
        assert!(
            !ctl.loading,
            "loading must never wedge after superseded read"
        );
        assert!(!ctl.toggling);
        assert_eq!(ctl.status.as_ref().unwrap().mode, PrivacyCurtainMode::Blank);
    }

    #[test]
    fn monitor_switch_superseding_write_never_wedges_loading_and_records_read_error() {
        use nightjar_core::http::native_api::monitor_switch::{
            StreamDisplayInfo, StreamDisplaysResponse,
        };

        let mut ctl = MonitorSwitchControl::default();
        let tx = ctl.channel();

        // Failed initial read records retryable error and clears loading.
        ctl.generation = 1;
        ctl.loading = true;
        tx.send(MonitorSwitchReply::List(1, Err("timeout".into())))
            .unwrap();
        assert_eq!(ctl.poll(), None);
        assert!(!ctl.loading);
        assert_eq!(ctl.error.as_deref(), Some("timeout"));
        assert!(!ctl.can_show());

        let snapshot = StreamDisplaysResponse {
            eligible: true,
            current_display: Some("D1".into()),
            prepared_display: Some("D1".into()),
            displays: vec![
                StreamDisplayInfo {
                    index: 1,
                    name: "D1".into(),
                    friendly_name: "One".into(),
                    width: 1920,
                    height: 1080,
                    x: 0,
                    y: 0,
                    primary: true,
                    current: true,
                },
                StreamDisplayInfo {
                    index: 2,
                    name: "D2".into(),
                    friendly_name: "Two".into(),
                    width: 2560,
                    height: 1440,
                    x: 1920,
                    y: 0,
                    primary: false,
                    current: false,
                },
            ],
        };
        ctl.generation = 2;
        ctl.loading = true;
        tx.send(MonitorSwitchReply::List(2, Ok(snapshot.clone())))
            .unwrap();
        assert_eq!(ctl.poll(), None);
        assert!(!ctl.loading);
        assert!(ctl.can_show());

        // Supersede an in-flight gen-3 refresh with a gen-4 switch write.
        ctl.generation = 3;
        ctl.loading = true;
        ctl.generation = 4;
        ctl.loading = false;
        ctl.switching_to = Some("D2".into());
        tx.send(MonitorSwitchReply::List(3, Ok(snapshot.clone())))
            .unwrap();
        tx.send(MonitorSwitchReply::Switched(4, "Two".into(), Ok(snapshot)))
            .unwrap();
        assert!(ctl.poll().is_some());
        assert!(
            !ctl.loading,
            "loading must stay false after superseded List"
        );
        assert!(ctl.switching_to.is_none());
    }

    #[test]
    fn split_screen_other_hud_digest_stays_cached_when_unchanged_and_updates_on_change() {
        use std::hash::{Hash, Hasher};

        let digest_of = |other: Option<OtherHudDigest<'_>>| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            other.is_some().hash(&mut hasher);
            if let Some(hud) = other {
                hud.hash_into(&mut hasher);
            }
            hasher.finish()
        };

        let overlay = stream::Overlay {
            compact: stream::overlay::Compact {
                health: nightjar_policy::overlay::Health::Good,
                text: "120.0 fps · 4 ms RTT".to_owned(),
            },
            micro: stream::overlay::Compact {
                health: nightjar_policy::overlay::Health::Good,
                text: "120 · 4".to_owned(),
            },
            statistics: vec![
                ("Stream".to_owned(), "1920x1080 · 120 fps".to_owned()),
                ("Network".to_owned(), "4 ms".to_owned()),
            ],
            ..stream::Overlay::default()
        };

        let base = OtherHudDigest {
            area: Some([
                960.0f32.to_bits(),
                0.0f32.to_bits(),
                960.0f32.to_bits(),
                1080.0f32.to_bits(),
            ]),
            overlay_visible: true,
            overlay_mode: config::OverlayMode::Compact,
            overlay_corner: config::OverlayCorner::TopLeft,
            overlay_opacity: 80,
            overlay_size: 100,
            app_name: "Hades",
            host_name: "DeskPC",
            overlay: &overlay,
            compact: (nightjar_policy::overlay::COMPACT_METRICS, [None; 2], None),
            toast: None,
        };

        let d0 = digest_of(Some(base));
        // Unchanged second-side HUD keeps an identical digest so gui::overlay_must_run stays cached.
        assert_eq!(d0, digest_of(Some(base)));
        assert!(!gui::overlay_must_run(Some(d0), d0, false, false, false));
        assert_ne!(d0, digest_of(None));

        // Changing compact text, toast, corner, size, opacity, title, or area invalidates the cache.
        let mut updated_overlay = overlay.clone();
        updated_overlay.compact.text = "119.5 fps · 5 ms RTT".to_owned();
        let d_text = digest_of(Some(OtherHudDigest {
            overlay: &updated_overlay,
            ..base
        }));
        assert_ne!(d0, d_text);
        let d_choice = digest_of(Some(OtherHudDigest {
            compact: (nightjar_policy::overlay::METRIC_FPS, [None; 2], None),
            ..base
        }));
        assert_ne!(d0, d_choice, "the player chose other values for Compact");
        assert!(gui::overlay_must_run(Some(d0), d_text, false, false, false));

        let d_toast = digest_of(Some(OtherHudDigest {
            toast: Some("Reconnecting"),
            ..base
        }));
        assert_ne!(d0, d_toast);

        let d_corner = digest_of(Some(OtherHudDigest {
            overlay_corner: config::OverlayCorner::BottomRight,
            ..base
        }));
        assert_ne!(d0, d_corner);

        let d_area = digest_of(Some(OtherHudDigest {
            area: Some([
                0.0f32.to_bits(),
                540.0f32.to_bits(),
                1920.0f32.to_bits(),
                540.0f32.to_bits(),
            ]),
            ..base
        }));
        assert_ne!(d0, d_area);

        // Statistics mode reflects changes to statistics rows.
        let stats_base = OtherHudDigest {
            overlay_mode: config::OverlayMode::Statistics,
            ..base
        };
        let d_stats = digest_of(Some(stats_base));
        let mut stats_changed = overlay.clone();
        stats_changed.statistics[1].1 = "9 ms".to_owned();
        assert_ne!(
            d_stats,
            digest_of(Some(OtherHudDigest {
                overlay: &stats_changed,
                ..stats_base
            }))
        );
    }
}
