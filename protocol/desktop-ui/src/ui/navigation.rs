//! Launcher navigation, focus/scroll tracking, dialog queueing, toast, and header helpers.

use super::*;

/// The rows of a game's page that open its settings, by key.
const SETTINGS_ROWS: [&str; 2] = ["settings", "controller-editor"];

/// Where Back leads from a PC's, game's or profile's settings: the page they opened from, and the row of a
/// game's page that did. Play has the focus there otherwise, and one more press would start the game.
#[derive(Clone, Copy)]
pub(super) struct SettingsReturn {
    pub(super) screen: Screen,
    pub(super) row: Option<&'static str>,
}

/// Whether the focus stays on `response` when it is given. A button that is off for now senses no clicks,
/// yet reads as enabled: egui would drop the focus, and the one turn to hand it out would be spent.
pub(super) fn takes_focus(response: &Response) -> bool {
    response.enabled() && response.sense.is_focusable()
}

impl Launcher {
    /// Brings egui's style, the zoom and the language in line with the settings. Cheap when
    /// nothing changed: the style is rebuilt only for a new palette or motion setting.
    pub(super) fn sync_look(&mut self, ui: &Ui, hosts: &Hosts) {
        let ctx = ui.ctx();
        let s = &self.settings;
        let still = match s.reduce_motion {
            ReduceMotion::Reduce => true,
            ReduceMotion::Full => false,
            ReduceMotion::System => crate::theme::system_reduces_motion(),
        };
        // The Theme setting's look, high contrast over it; a change shows on the next frame.
        let look = crate::theme::Look::of(s.theme, self.system_light, s.high_contrast);
        let lang = crate::strings::resolve(s.language, &self.system_languages);
        crate::strings::set(lang);
        let (look, still) = self.sync_plugin(ui, look, still, lang);
        if self.look != Some((look, still)) {
            crate::theme::set_theme_look(ctx, look, still);
            if !still {
                // egui's modal and menu areas use this duration for their opening fade.
                ctx.global_style_mut(|style| style.animation_time = spring::GLIDE_SECONDS);
            }
            self.look = Some((look, still));
        }
        // The stream's overlay runs without the launcher and resolves Auto itself (`Gui::follow_auto_zoom`).
        ctx.data_mut(|d| {
            d.insert_temp(
                egui::Id::NULL,
                crate::gui::AutoZoom(self.settings.ui_zoom == 0),
            )
        });
        let zoom = self.zoom_now(ctx) as f32 / 100.0;
        if (ctx.zoom_factor() - zoom).abs() > f32::EPSILON {
            ctx.set_zoom_factor(zoom);
        }
        let sig = hosts_script_sig(hosts);
        if sig != self.title_scripts.0 || sig == 0 {
            self.title_scripts = (sig, collect_title_scripts(hosts));
        }
        crate::theme::fonts_for_scripts(ctx, lang, self.title_scripts.1);
    }

    /// The zoom in percent in this window: the setting's as far as it fits, or Auto's.
    fn zoom_now(&self, ctx: &egui::Context) -> u32 {
        let stored = self.settings.ui_zoom;
        if let (0, Some(auto)) = (stored, self.auto_zoom) {
            return auto;
        }
        let (height, os_scale) = monitor_height(ctx);
        let zoom = viewport_scale::zoom_percent(stored, height, os_scale);
        viewport_scale::fitted(zoom, || window_size(ctx))
    }

    /// Ctrl+= and Ctrl+- step the zoom from Auto's current size, Ctrl+0 returns to Auto. Returns
    /// whether it changed.
    pub(super) fn zoom_keys(&mut self, ctx: &egui::Context) -> bool {
        // In a text field the keys belong to the field.
        if ctx.text_edit_focused() {
            return false;
        }
        let step = ctx.input(|i| {
            if !i.modifiers.command {
                None
            } else if i.key_pressed(Key::Equals) || i.key_pressed(Key::Plus) {
                Some(1)
            } else if i.key_pressed(Key::Minus) {
                Some(-1)
            } else if i.key_pressed(Key::Num0) {
                Some(0)
            } else {
                None
            }
        });
        let Some(step) = step else { return false };
        let stored = self.settings.ui_zoom;
        let zoom = if step == 0 {
            0
        } else {
            let next = step_zoom(self.zoom_now(ctx), step);
            if step > 0 && !viewport_scale::offers(next, window_size(ctx)) {
                return false;
            }
            next
        };
        let changed = zoom != stored;
        self.settings.ui_zoom = zoom;
        changed
    }

    pub fn go(&mut self, screen: Screen) {
        if matches!(self.screen, Screen::Plugins | Screen::Plugin(_))
            && !matches!(screen, Screen::Plugins | Screen::Plugin(_))
        {
            self.plugins.catalog = Default::default();
        }
        if screen != self.screen
            && let Screen::Game { host, .. } = self.screen
        {
            self.dvr_clips.forget_share(host);
        }
        if screen != self.screen && screen != Screen::Controllers {
            self.controller_test.finish();
            self.controller_editor.cancel();
        }
        if screen != self.screen && self.screen == Screen::ButtonCombos {
            self.button_combos_editor.reset();
        }
        if matches!(
            screen,
            Screen::HostSettings(_) | Screen::AppSettings(_) | Screen::ProfileSettings(_)
        ) {
            let row = match self.screen {
                Screen::Game { .. } => SETTINGS_ROWS
                    .into_iter()
                    .find(|row| self.focused_key.as_deref() == Some(row)),
                _ => None,
            };
            self.settings_return = SettingsReturn {
                screen: self.screen,
                row,
            };
        }
        if self.screen == Screen::Settings && screen != Screen::Settings && self.settings_dirty {
            self.settings_dirty = false;
        }
        // The search lives on All games and the game pages it opens.
        if !matches!(screen, Screen::AllGames | Screen::Game { .. }) {
            self.search_open = false;
            self.search_pushed = false;
            self.library_query.clear();
        }
        // Only a start straight from Home or a game's page keeps that stage's placement.
        if !matches!(screen, Screen::Home | Screen::Game { .. }) {
            self.before_start = None;
        }
        if screen != Screen::Home {
            self.pressed.from = None;
        }
        // A TV's stage goes back to the game to continue, unless the player only looked at one.
        if !matches!(
            screen,
            Screen::Home | Screen::AllGames | Screen::Game { .. }
        ) {
            self.follow = Default::default();
        }
        self.screen = screen;
        self.focus_screen = true;
        self.focused_key = None;
        self.restore_key = None;
    }

    /// Whether a controller test keeps the controllers from the menus: what they send is only shown.
    /// Mouse, touch, keyboard and a remote go on as ever.
    pub fn controllers_captured(&self) -> bool {
        self.controller_test.captures() || self.button_combos_capturing()
    }

    /// Ends the controller test when the app goes behind another. What is held moves nothing yet.
    pub fn end_controller_test(&mut self) {
        self.controller_test.finish();
        self.button_combos_editor.cancel();
    }

    /// A stream begins: it has the controllers from here on, with what is held on them.
    pub fn stream_takes_controllers(&mut self) {
        self.controller_test.cancel();
        self.button_combos_editor.cancel();
    }

    pub(super) fn follow_controller_test(&mut self, ctx: &egui::Context, view: &View<'_>) {
        let covered = !matches!(self.dialog, Dialog::None)
            || view.connecting.is_some()
            || view.waking.is_some()
            || numpad::is_open(ctx);
        let was_running = self.controller_test.running();
        let swap = self.settings.swap_face_buttons;
        let held_back = self.controller_test.step(ctx, view.pads, swap, covered);
        let ended_on_page = was_running && !self.controller_test.running() && !covered;
        if (held_back || ended_on_page) && self.screen == Screen::Controllers {
            self.focus_screen = true;
        }
    }

    /// Start button and the Settings link: Settings from anywhere, once.
    pub fn open_settings(&mut self) {
        match self.screen {
            Screen::Settings => {}
            // Its way back leads to the PC's or game's settings.
            Screen::Controllers if self.scoped_controllers() => {
                self.trail.pop();
                self.go(Screen::Settings);
            }
            Screen::Profiles
            | Screen::Controllers
            | Screen::Shortcuts
            | Screen::StreamHotkeys
            | Screen::WheelPlaces
            | Screen::ButtonCombos
            | Screen::Plugins
            | Screen::Plugin(_)
            | Screen::About
            | Screen::LatencyBenchmark
            | Screen::HdrCalibration => self.leave_subpage(),
            Screen::HostSettings(_) | Screen::AppSettings(_) | Screen::ProfileSettings(_) => {
                self.go(Screen::Settings)
            }
            // A library or game page is not a destination: Settings opens over it, and Back
            // returns to the page with its item focused.
            Screen::Apps(_)
            | Screen::Game { .. }
            | Screen::AllGames
            | Screen::HostDetails(_)
            | Screen::Files(_)
            | Screen::UsbDevices(_) => self.open(Screen::Settings),
            _ => self.switch(Screen::Settings),
        }
    }

    /// Moves to another top-level destination (Home, PCs, Settings). They replace each other, so
    /// they never stack: Back from a destination that is not the root goes to the root.
    pub fn switch(&mut self, destination: Screen) {
        if destination == self.screen {
            return;
        }
        let root = self.root();
        if destination == root {
            // Back to the root this came from (with its item focused), else a fresh one.
            match self.trail.iter().rposition(|(screen, _)| *screen == root) {
                Some(at) => {
                    self.trail.truncate(at + 1);
                    self.pop(root);
                }
                None => {
                    self.trail.clear();
                    self.go(root);
                }
            }
            return;
        }
        let remembered = if self.screen == root {
            Some((root, self.focused_key.take()))
        } else {
            self.trail
                .iter()
                .find(|(screen, _)| *screen == root)
                .cloned()
        };
        self.trail.clear();
        self.trail.extend(remembered);
        self.go(destination);
    }

    /// Back from a Settings page (Profiles, Controllers, Shortcuts) to the Settings row that
    /// opened it, in the main settings or a PC's or game's.
    pub fn leave_subpage(&mut self) {
        if self.scoped_controllers()
            && let Some(&(screen, _)) = self.trail.last()
        {
            // Opening the settings again would make this page their way back.
            let back = self.settings_return;
            self.pop(screen);
            self.settings_return = back;
        } else if self
            .trail
            .last()
            .is_some_and(|(screen, _)| *screen == Screen::Settings)
        {
            self.pop(Screen::Settings);
        } else {
            self.go(Screen::Settings);
        }
    }

    /// Moves forward, so Back returns here with the same item focused.
    pub fn open(&mut self, screen: Screen) {
        if screen == self.screen {
            return;
        }
        if self.trail.len() >= 16 {
            self.trail.remove(0);
        }
        let left = self.pressed_key.take().or(self.focused_key.take());
        self.trail.push((self.screen, left));
        self.go(screen);
    }

    /// Back to where the user came from, else `fallback`.
    pub(super) fn pop(&mut self, fallback: Screen) {
        match self.trail.pop() {
            Some((screen, key)) => {
                self.go(screen);
                self.restore_key = key;
            }
            None => self.go(fallback),
        }
    }

    /// Where the app starts and where Back ends: Home when it is on and has a native library's games.
    pub fn root(&self) -> Screen {
        if self.settings.console_home && self.home_ready && self.home_root {
            Screen::Home
        } else {
            Screen::Hosts
        }
    }

    /// [`Self::focus_item`] for a card of a game, noted for the focus to move on when Hide takes it.
    pub(super) fn focus_card(&mut self, response: &Response, key: &str, game: &str, first: bool) {
        self.cards.push((key.to_owned(), game.to_owned()));
        self.focus_item(response, key, first);
    }

    /// Gives an item focus: the first one on a new screen, or the one that had it before the
    /// user went forward. Records which item has focus so `open` can remember it.
    pub(super) fn focus_item(&mut self, response: &Response, key: &str, first: bool) {
        // Arrow keys and the D-pad move the focus at the end of a pass, where egui never reports
        // `gained_focus`: the move shows here as a new focused key, and the item scrolls into view
        // on that too (Tab moves report both; scrolling twice is one scroll).
        if response.has_focus() {
            self.walk.sent = None;
        }
        if response.has_focus() && self.focused_key.as_deref() != Some(key) {
            // Initial and restored focus belong to the page change. Only moving
            // between controls on the page gets a separate tick.
            if self.focused_key.is_some()
                && !self.focus_screen
                && self.restore_key.is_none()
                && !response.clicked()
                && !response.is_pointer_button_down_on()
            {
                super::feedback_hook::report(
                    &response.ctx,
                    nightjar_policy::ui_feedback_contract::Event::FocusTick,
                );
            }
            self.focused_key = Some(key.to_owned());
            self.reveal(response);
        }
        if response.gained_focus() {
            self.reveal(response);
        }
        if response.clicked() {
            self.pressed_key = Some(key.to_owned());
        }
        if !takes_focus(response) {
            return;
        }
        if self.restore_key.as_deref() == Some(key) {
            self.restore_key = None;
            self.focus_screen = false;
            self.walk.sent = Some(key.to_owned());
            response.request_focus();
            self.reveal(response);
        } else if first && self.focus_screen && self.restore_key.is_none() {
            self.focus_screen = false;
            response.request_focus();
        }
    }

    /// [`Self::focus_item`] for a button that stands in for ones that go away: a section's "Browse"
    /// gives way to its browser, whose rows change with each folder. With the focus gone and last on
    /// `from`, it comes here, rather than to the page's first item with the next press.
    pub(super) fn focus_instead(&mut self, response: &Response, key: &str, from: &[&str]) {
        if !matches!(self.input_source, crate::input_source::InputSource::None)
            && matches!(self.dialog, Dialog::None)
            && response.enabled()
            && response.ctx.memory(|m| m.focused().is_none())
            && self
                .focused_key
                .as_deref()
                .is_some_and(|last| from.contains(&last))
        {
            self.restore_key = Some(key.to_owned());
        }
        self.focus_item(response, key, false);
    }

    /// Scrolls an item into view, clear of the chrome content passes beneath.
    pub(super) fn reveal(&self, response: &Response) {
        let mut clear = response.clone();
        // Clear of the window's own bottom too (a TV's overscan), as `gui::follow_focus`. What is fixed
        // at the foot is outside the page.
        let safe = super::safe_area::safe_area(&response.ctx).bottom;
        let below = if safe > 0.0 && frame::foot(&response.ctx) == 0.0 {
            safe + 16.0
        } else {
            frame::focus_foot(&response.ctx)
        };
        clear.rect = clear
            .rect
            .with_min_y(clear.rect.top() - self.scroll_inset)
            .with_max_y(clear.rect.bottom() + below);
        clear.scroll_to_me(None);
    }

    /// Gives the screen's first item focus again (after a stream or a dialog).
    pub fn refocus(&mut self) {
        self.focus_screen = true;
    }

    /// Recovers living-room focus after returning from sleep or background (tvOS / TV layout).
    /// Keeps an open dialog focused, or returns to the item the player was last on (falling back
    /// to the screen's first item if that item disappeared while asleep).
    pub fn resume_from_foreground(&mut self) {
        if !(self.tv || self.apple_tv) || self.screen == Screen::HdrCalibration {
            return;
        }
        if !matches!(self.dialog, Dialog::None) {
            self.focus_dialog = true;
            return;
        }
        if self.searching() {
            self.search_focus = true;
            return;
        }
        self.focus_screen = true;
        if let Some(key) = self.focused_key.clone() {
            self.restore_key = Some(key);
        }
    }

    /// The events a controller's D-pad, stick or A (as `key`) gives egui. With nothing focused (the
    /// window just opened, a click on blank space, B, which drops egui's focus), egui moves nowhere
    /// and the press was lost: it puts focus on the open dialog's or the page's first item instead,
    /// with Tab for a page that names none (egui then focuses its first widget).
    pub fn controller_key(&mut self, ctx: &egui::Context, key: Key) -> Vec<egui::Event> {
        if key == Key::Escape {
            self.pad_back = true;
        }
        let lost = matches!(
            key,
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Enter
        ) && ctx.memory(|m| m.focused().is_none())
            && !egui::Popup::is_any_open(ctx)
            // Its keys act on the measurement itself, with nothing focused.
            && self.screen != Screen::HdrCalibration;
        if !lost {
            return crate::gui::tap(key).to_vec();
        }
        if matches!(self.dialog, Dialog::None) {
            self.focus_screen = true;
        } else {
            self.focus_dialog = true;
        }
        ctx.request_repaint();
        crate::gui::tap(Key::Tab).to_vec()
    }

    /// Opens `dialog` with focus on its first control.
    pub fn ask(&mut self, dialog: Dialog) {
        self.dialog = dialog;
        self.focus_dialog = true;
    }

    /// "Paste link" found no link: says so, over the address typed before if there was one.
    pub fn no_link_pasted(&mut self, title: &str, reason: &str) {
        let text = std::mem::take(&mut self.typed_address);
        if text.trim().is_empty() {
            self.message(title, reason);
        } else {
            self.ask(Dialog::AddHost {
                text,
                error: Some(reason.to_owned()),
            });
        }
    }

    /// The camera read no code Add PC can use: says why there, or in a message once it was closed.
    pub fn no_code_scanned(&mut self, why: &str) {
        match &mut self.dialog {
            Dialog::AddHost { error, .. } => *error = Some(why.to_owned()),
            _ => self.message(tr("Could not pair"), why),
        }
    }

    /// Opens `dialog` once the open one is closed: for an answer that arrives by itself, which must
    /// not take away what the player is reading or answering.
    pub fn ask_after(&mut self, dialog: Dialog) {
        if matches!(self.dialog, Dialog::None) {
            self.ask(dialog);
        } else {
            self.queued.push_back(dialog);
        }
    }

    /// Asks once whether to move to Balanced where nothing says that Low latency was chosen
    /// (`Settings::balanced_pacing_notice`) and the answer changes something, once no other dialog
    /// is open or waits. The flag stays until an answer, so a question that another dialog replaced
    /// or a quit left open comes back. Returns whether it opened.
    pub fn ask_balanced_pacing(&mut self) -> bool {
        use crate::config::FramePacing;
        // VRR is on by default and replaces the pacing where the display has it, which only a
        // stream finds out.
        let applies = self.settings.vsync
            && (!self.settings.vrr || !self.tearing_supported || self.lowest_latency_paced);
        let ask = self.settings.balanced_pacing_notice
            && self.settings.frame_pacing == FramePacing::Latency
            && applies
            && !self.tv
            && matches!(self.dialog, Dialog::None)
            && self.queued.is_empty()
            && matches!(self.screen, Screen::Home | Screen::Hosts);
        if ask {
            self.ask(Dialog::BalancedPacing);
        }
        ask
    }

    /// Either answer ends the question for good.
    pub(super) fn answer_balanced_pacing(&mut self, balanced: bool, commands: &mut Vec<Command>) {
        if balanced {
            self.settings.frame_pacing = crate::config::FramePacing::Balanced;
        }
        self.settings.balanced_pacing_notice = false;
        commands.push(Command::SaveSettings);
    }

    /// The "Now playing on ..." that is open or waits, if any.
    pub fn moved_prompt(&self) -> Option<(u64, i32)> {
        std::iter::once(&self.dialog)
            .chain(&self.queued)
            .find_map(|dialog| match dialog {
                Dialog::NowPlaying { host, app, .. } => Some((*host, *app)),
                _ => None,
            })
    }

    /// The PC gave the game back: what said it moved now says that, and offers to resume it.
    pub fn game_came_back(&mut self, host: u64, app: i32) {
        self.correct_moved(host, app, || Dialog::GameCameBack { host, app });
    }

    /// The press failed and the game is another device's: what said it moved now says that, and
    /// offers to stream beside it.
    pub fn move_failed(&mut self, host: u64, app: i32) {
        self.correct_moved(host, app, || Dialog::MoveFailed { host, app });
    }

    fn correct_moved(&mut self, host: u64, app: i32, correction: impl Fn() -> Dialog) {
        let said = |dialog: &Dialog| matches!(dialog, Dialog::NowPlaying { host: h, app: a, .. } if (*h, *a) == (host, app));
        if said(&self.dialog) {
            self.ask(correction());
        }
        for dialog in self.queued.iter_mut().filter(|dialog| said(dialog)) {
            *dialog = correction();
        }
    }

    /// Opens the next waiting dialog, if one waits.
    pub(crate) fn next_queued(&mut self) -> bool {
        let next = self.queued.pop_front();
        let any = next.is_some();
        if let Some(dialog) = next {
            self.ask(dialog);
        }
        any
    }

    /// The profile a stream on the current network uses, None for the main settings.
    pub fn active_profile(&self) -> Option<&crate::config::Profile> {
        self.profiles
            .profile(self.network.kind(&self.profiles.home_wifi))
    }

    /// Whether the controller page is open over a PC's or game's settings.
    fn scoped_controllers(&self) -> bool {
        self.screen == Screen::Controllers
            && self.controller_scope != ControllerScope::Main
            && matches!(
                self.trail.last(),
                Some((Screen::HostSettings(_) | Screen::AppSettings(_), _))
            )
    }

    /// Opens the controller page for `scope`, on the controller chosen there last, else the first
    /// one connected.
    pub fn open_controllers(&mut self, scope: ControllerScope, pads: &crate::pads_view::PadsView) {
        self.controller_scope = scope;
        self.controller_held.clear();
        self.controller_find = None;
        self.open(Screen::Controllers);
        let chosen = if self.controller_key.is_empty() {
            pads.pads.first().map(|p| (p.key.clone(), p.name.clone()))
        } else {
            Some((
                self.controller_key.clone(),
                self.controller_mapping.name.clone(),
            ))
        };
        if let Some((key, name)) = chosen {
            let main = pads.mappings.get(&key).cloned();
            self.edit_controller(key, name, main);
        }
    }

    /// Puts a controller model on the controller page. `main` is its main mapping, if it has one.
    pub fn edit_controller(
        &mut self,
        key: String,
        name: String,
        main: Option<crate::gamepad_types::Mapping>,
    ) {
        self.controller_editor.cancel();
        self.controller_mapping = main.unwrap_or_default();
        self.controller_mapping.name = name;
        self.controller_key = key;
    }

    /// The remaps of the open PC or game over the main ones, on its settings page and the
    /// controller page opened from there.
    pub(super) fn edit_layers(&self) -> crate::controller_layers::MappingLayers {
        let (pc, game) = match (self.screen, self.controller_scope) {
            (Screen::AppSettings(_), _) | (Screen::Controllers, ControllerScope::Game(_)) => {
                (&self.inherited_maps, Some(&self.edit_maps))
            }
            (Screen::HostSettings(_), _) | (Screen::Controllers, ControllerScope::Pc(_)) => {
                (&self.edit_maps, None)
            }
            _ => return Default::default(),
        };
        crate::controller_layers::MappingLayers {
            pc: pc.clone(),
            game: game.cloned().unwrap_or_default(),
        }
    }

    /// Takes the controller remaps of the PC or game whose settings open now. A controller page of
    /// the ones before has nothing to save any more.
    fn open_maps(
        &mut self,
        own: Option<&crate::controller_layers::ScopeMaps>,
        pc: Option<&crate::controller_layers::ScopeMaps>,
    ) {
        self.edit_maps = own.cloned().unwrap_or_default();
        self.inherited_maps = pc.cloned().unwrap_or_default();
        self.controller_scope = ControllerScope::Main;
    }

    /// A PC's own settings, over the profile in use and the main settings.
    pub fn open_host_settings(&mut self, id: u64, host: &Host) {
        self.open_maps(host.record.pc_maps(), None);
        self.inherited_settings = self
            .profiles
            .settings(&self.settings, self.network.kind(&self.profiles.home_wifi));
        self.edit_overrides = host.record.settings.clone().unwrap_or_default();
        self.edit_settings = self.edit_overrides.apply(&self.inherited_settings);
        self.inherited_from = inherited_from(None, self.active_profile());
        self.edit_name = trf("{} settings", &[&host.display_name()]);
        self.go(Screen::HostSettings(id));
    }

    /// A game's own settings, over its PC's, the profile in use and the main settings.
    pub fn open_app_settings(&mut self, id: u64, host: &Host, app: nightjar_policy::http::App) {
        let own = host.record.game_maps(&app.uuid, app.id);
        self.open_maps(own, host.record.pc_maps());
        let profile = self.profiles.for_game(
            host.record.app_profile(&app.uuid, app.id, &app.name),
            None,
            self.network.kind(&self.profiles.home_wifi),
        );
        let base = profile.map(|p| p.apply(&self.settings));
        self.inherited_settings = host
            .record
            .settings(base.as_ref().unwrap_or(&self.settings));
        self.edit_overrides = host
            .record
            .app_settings(&app.uuid, app.id)
            .cloned()
            .unwrap_or_default();
        self.edit_settings = self.edit_overrides.apply(&self.inherited_settings);
        self.inherited_from = inherited_from(host.record.settings.as_ref(), profile);
        self.edit_name = trf("{} settings", &[&app.name]);
        self.editing_app = Some(app);
        self.go(Screen::AppSettings(id));
    }

    pub fn message(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.dialog = Dialog::Message {
            title: title.into(),
            body: body.into(),
        };
        self.focus_dialog = true;
    }

    /// A message that arrives by itself, from a worker or a timer: shown at once over nothing, a
    /// running network test or a failed start's card, else (the card of a stream that ended says
    /// why only once) when the dialog the player is reading
    /// or answering is closed (a PIN, a typed name, the replace prompt).
    pub fn notify(&mut self, title: impl Into<String>, body: impl Into<String>) {
        match self.dialog {
            Dialog::None
            | Dialog::NetworkTest { .. }
            | Dialog::ConnectFailed {
                failure: Failure::Start,
                ..
            } => self.message(title, body),
            _ => self.queued.push_back(Dialog::Message {
                title: title.into(),
                body: body.into(),
            }),
        }
    }

    /// Whether a link from the system can be shown now, in front of nothing the user is doing.
    pub fn can_open_link(&self) -> bool {
        matches!(self.dialog, Dialog::None) && !self.locked()
    }

    /// Whether the PIN screen stands in front of the whole app.
    pub fn locked(&self) -> bool {
        self.pin
            .as_ref()
            .is_some_and(crate::pin_ui::PinLock::app_locked)
    }

    /// Asks about a link from the system, or refuses it. The link is not shown back: it holds a
    /// PIN and passphrase.
    pub fn open_link(&mut self, text: &str) {
        if rubylight_protocol::invite_uri::ParsedInvite::is_link(text) {
            match crate::hosts::parse_invite(text) {
                Ok(link) => self.ask(Dialog::ConfirmInvite { link, shown: None }),
                Err(why) => self.message(tr("Could not join over the internet"), tr(why)),
            }
            return;
        }
        match crate::hosts::parse_link(text) {
            Ok(link) => self.ask(Dialog::ConfirmLink { link, shown: None }),
            Err(why) => self.message(tr("Could not pair"), tr(why)),
        }
    }

    /// Whether a pressed Play waits for its PC or for its PC's app list.
    pub fn play_waits(&self) -> bool {
        self.pending_play.is_some()
    }

    /// Shows `text` over the launcher for a few seconds, like Android's toasts.
    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), std::time::Instant::now()));
    }

    pub(super) fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some((notice, at)) = &self.toast else {
            return;
        };
        let shown = crate::strings::notice_shown(tr(notice));
        let Some(left) = shown.checked_sub(at.elapsed()) else {
            self.toast = None;
            ctx.request_repaint();
            return;
        };
        // It fades in with its area, and out over the last moment of its time.
        let fade = std::time::Duration::from_millis(design_tokens::MOTION_TOAST_MS.into());
        let alpha = if spring::motion(ctx) {
            (left.as_secs_f32() / fade.as_secs_f32()).min(1.0)
        } else {
            1.0
        };
        Self::paint_toast(ctx, notice, alpha);
        if alpha < 1.0 {
            ctx.request_repaint();
        } else if !spring::motion(ctx) {
            ctx.request_repaint_after(left);
        } else {
            ctx.request_repaint_after(
                left.saturating_sub(fade)
                    .max(std::time::Duration::from_millis(1)),
            );
        }
    }

    pub(super) fn paint_toast(ctx: &egui::Context, notice: &str, alpha: f32) {
        egui::Area::new(Id::unique("launcher-toast"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -40.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(alpha);
                ui.set_max_width((ctx.content_rect().width() - 24.0).max(64.0));
                let place = ui.painter().add(egui::Shape::Noop);
                let shown = Frame::new()
                    .inner_margin(Margin::symmetric(18, 10))
                    .show(ui, |ui| {
                        let line = ui.add(
                            egui::Label::new(
                                RichText::new(tr(notice))
                                    .font(regular(text::LABEL))
                                    .color(ON_SURFACE),
                            )
                            .wrap(),
                        );
                        ctx.accesskit_node_builder(line.id, |node| {
                            node.set_live(egui::accesskit::Live::Polite)
                        });
                    });
                let rect = shown.response.rect;
                let mut shapes = Vec::new();
                // The stream menu's recipe, not the thin chip: with no blur, the words of a page under
                // a chip read through a toast's own.
                glass::without_backdrop(
                    &mut shapes,
                    ctx,
                    rect,
                    (rect.height() / 2.0).min(24.0),
                    glass::Material::Menu,
                );
                // The shadow falls past the area's clip.
                let mut painter = ui.painter().clone();
                painter.set_clip_rect(ctx.content_rect());
                painter.set(place, egui::Shape::Vec(shapes));
            });
    }

    /// A new renderer (Linux's switch to the GPU renderer): every texture the launcher made went with
    /// the old one; each is made again where it is next drawn.
    pub fn renderer_changed(&mut self, ctx: &egui::Context) {
        self.logo = None;
        self.plugins.renderer_changed();
        #[cfg(any(test, feature = "demo-library"))]
        {
            self.demo_video = None;
        }
        crate::ambient::clear_covers(ctx);
        glass::forget_soft(ctx);
    }

    pub(super) fn logo(&mut self, ctx: &egui::Context) -> egui::TextureId {
        self.logo
            .get_or_insert_with(|| {
                ctx.load_texture("logo", logo_image(128), egui::TextureOptions::LINEAR)
            })
            .id()
    }

    /// Back: Escape, the Back button or the controller's B button (`_pad`).
    pub(super) fn back(&mut self, commands: &mut Vec<Command>, _pad: bool) {
        if matches!(self.dialog, Dialog::None) && (self.back_to_front() || self.back_to_top()) {
            return;
        }
        match &self.dialog {
            Dialog::None => match self.screen {
                // The end of the line: Escape or B asks to close Nightjar.
                Screen::Home => self.ask(Dialog::ConfirmExit),
                Screen::Hosts => {
                    if !self.trail.is_empty() || self.root() == Screen::Home {
                        let root = self.root();
                        self.pop(root);
                    } else {
                        self.ask(Dialog::ConfirmExit);
                    }
                }
                Screen::Apps(_)
                | Screen::Game { .. }
                | Screen::AllGames
                | Screen::HostDetails(_)
                | Screen::Files(_)
                | Screen::UsbDevices(_)
                | Screen::SplitScreen
                | Screen::Help => {
                    let root = self.root();
                    self.pop(root);
                }
                Screen::Settings => {
                    commands.push(Command::SaveSettings);
                    let root = self.root();
                    self.pop(root);
                }
                Screen::HostSettings(_) | Screen::AppSettings(_) | Screen::ProfileSettings(_) => {
                    commands.extend(self.screen.save_command());
                    let back = self.settings_return;
                    self.go(back.screen);
                    self.restore_key = back.row.map(str::to_owned);
                }
                // A network or screen rule sends the game's profile row here. Back returns to
                // that row, even if a pointer opened it while Play still had keyboard focus.
                Screen::Plugins | Screen::Plugin(_) => self.pop(Screen::Settings),
                Screen::Profiles if matches!(self.trail.last(), Some((Screen::Home, _))) => {
                    self.pop(Screen::Home);
                    self.restore_key = Some("hero-play".into());
                }
                Screen::Profiles if matches!(self.trail.last(), Some((Screen::Game { .. }, _))) => {
                    self.pop(Screen::Settings);
                    self.restore_key = Some("profile".into());
                }
                Screen::Profiles
                | Screen::Shortcuts
                | Screen::StreamHotkeys
                | Screen::WheelPlaces
                | Screen::About
                | Screen::LatencyBenchmark
                | Screen::HdrCalibration => self.leave_subpage(),
                Screen::ButtonCombos => {
                    if self.button_combos_editor.cancel() {
                        return;
                    }
                    self.button_combos_editor.reset();
                    self.leave_subpage();
                }
                Screen::Controllers => {
                    if self.controller_editor.cancel() {
                        return;
                    }
                    commands.push(Command::SaveControllerMapping);
                    self.leave_subpage();
                }
            },
            Dialog::NetworkTest { .. } => {
                commands.push(Command::CancelNetworkTest);
                self.close_dialog();
            }
            Dialog::Pairing { .. } => {
                commands.push(Command::CancelPair);
                self.close_dialog();
            }
            // Escape or B keeps what was set, as the button does.
            Dialog::BalancedPacing => {
                self.answer_balanced_pacing(false, commands);
                self.close_dialog();
            }
            _ => self.close_dialog(),
        }
    }

    /// Whether Back has nowhere left to go in Nightjar.
    pub(super) fn on_first_page(&self) -> bool {
        let first = match self.screen {
            Screen::Home => true,
            Screen::Hosts => self.trail.is_empty() && self.root() != Screen::Home,
            _ => false,
        };
        first && !(self.lets_bar_slide() && self.page_scrolled >= 1.0) && !self.has_press()
    }

    /// On a TV, Back on games that have scrolled brings them back to their top, with the focus on Games in
    /// the bar. The next press leaves the page. True when it took the key.
    fn back_to_top(&mut self) -> bool {
        if self.back_from_press() {
            return true;
        }
        if !self.lets_bar_slide() || self.page_scrolled < 1.0 {
            return false;
        }
        // The next Back must leave even when it arrives on the very next frame.
        self.restore_key = Some(chrome::Place::Games.focus_key());
        self.page_scrolled = 0.0;
        self.page_to_top = ToTop::Now;
        true
    }

    /// Whether the page leads back: anything below the top level. Help is one of the bar's own pages, but a
    /// phone's bar has no place for it.
    pub(super) fn has_back(&self, ctx: &egui::Context) -> bool {
        match self.screen {
            Screen::Home | Screen::Hosts | Screen::Settings => false,
            Screen::Help => frame::Form::of(ctx) == frame::Form::Phone,
            _ => true,
        }
    }

    /// L1 and R1: to the destination left or right of the current one, round from the last to the
    /// first. Not over a dialog or while a text field takes the keys.
    pub fn step_destination(
        &mut self,
        ctx: &egui::Context,
        forward: bool,
        commands: &mut Vec<Command>,
    ) {
        use chrome::Place;
        if !matches!(self.dialog, Dialog::None) || ctx.text_edit_focused() {
            return;
        }
        let mut places = self.places();
        // With no PC at all Home is the PCs' first run, so the shoulders step past it.
        if self.no_pcs {
            places.retain(|place| *place != Place::Games);
        }
        let last = places.len() - 1;
        // Help belongs to no destination: the first is after it, the last before it.
        let at = self
            .place()
            .and_then(|p| places.iter().position(|q| *q == p));
        let to = places[match (at, forward) {
            (Some(at), true) if at < last => at + 1,
            (Some(at), false) if at > 0 => at - 1,
            (_, true) => 0,
            (_, false) => last,
        }];
        super::feedback_hook::report(ctx, nightjar_policy::ui_feedback_contract::Event::FocusTick);
        let work = match to {
            Place::Pcs => return self.go_destination(Screen::Hosts, commands),
            Place::Settings => return self.go_destination(Screen::Settings, commands),
            Place::Games => false,
            Place::Work => true,
        };
        if matches!(self.screen, Screen::Home | Screen::Apps(_))
            && let Some(host) = self.work_offer
        {
            // The app checks the offer again before it keeps the choice. The next frame reads it and drops
            // the other side's private panel state.
            self.pending_play = None;
            self.page_to_top = ToTop::Glide;
            commands.push(Command::RememberHome { host, work });
            ctx.request_repaint();
        } else {
            self.ask_side(work);
            self.go_destination(Screen::Home, commands);
        }
    }

    /// Opens destination `screen` as its top-bar button does.
    pub(super) fn go_destination(&mut self, screen: Screen, commands: &mut Vec<Command>) {
        match screen {
            // As Start does: over a library, game or PC page, so Back returns to it and the
            // page keeps its check or transfers.
            Screen::Settings => {
                if let Some(save) = self.screen.save_command() {
                    commands.push(save);
                }
                self.open_settings();
            }
            // Home and PCs drop the trail, and with it a PC page and its shared folders' transfer.
            // A Files page's transfers go on.
            _ if self.transferring() => {
                self.dialog = Dialog::ConfirmLeave { to: screen };
                self.focus_dialog = true;
            }
            _ => self.leave_for(screen, commands),
        }
    }

    /// Moves to destination `to`, saving the page it leaves.
    pub(super) fn leave_for(&mut self, to: Screen, commands: &mut Vec<Command>) {
        if let Some(save) = self.screen.save_command() {
            commands.push(save);
        }
        self.switch(to);
    }

    /// Whether a shared folders' transfer runs on a PC page, which leaving it cancels.
    pub(super) fn transferring(&self) -> bool {
        self.folders.transferring()
    }

    /// Whether a transfer needs the screen on: an iPhone or iPad that locks itself suspends
    /// Nightjar, and the transfer fails. Elsewhere it goes on with the screen off.
    pub fn transfer_needs_screen(&self) -> bool {
        self.ios
            && (self.files.transferring()
                || self.folders.transferring()
                || self.dvr_clips.downloading())
    }

    /// The page's actions at the right edge of its row, registered left to right so Tab reaches
    /// them in reading order. What the row's title leaves them is said to it next frame.
    pub(super) fn actions(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let mut used = 0.0;
        match self.screen {
            Screen::Apps(id) if self.work_host != Some(id) => {
                if let Some(host) = view.hosts.get(id) {
                    used = self.apps_head(ui, host, commands);
                }
            }
            Screen::AllGames => {
                used = self.all_games_head(ui, view);
            }
            Screen::Hosts => used = self.hosts_head(ui),
            _ => {}
        }
        if (used - self.header_width).abs() > 0.5 {
            self.header_width = used;
            ui.ctx().request_repaint();
        }
    }
}

impl Launcher {
    /// Add PC at the end of the PCs page's title. Returns the width it takes from the title.
    fn hosts_head(&mut self, ui: &mut Ui) -> f32 {
        let face = Face::new(Some(Icon::Plus), tr("Add PC"), Tone::Quiet, Size::CONTROL);
        let size = vec2(face.width(ui), Size::CONTROL.height);
        let row = ui.min_rect();
        let end = ui.available_rect_before_wrap().right();
        let rect = Rect::from_min_size(pos2(end - size.x, row.center().y - size.y / 2.0), size);
        let add = button_in(ui, rect, Id::unique("add-pc"), face, true);
        self.focus_item(&add, "add-pc", false);
        if add.clicked() {
            self.add_host_dialog();
        }
        size.x
    }
}

/// Which scroll area a page keeps its place in. Each game has its own.
pub(super) fn page_area(screen: Screen) -> Id {
    match screen {
        Screen::Game { host, app } => Id::unique(("game", host, app)),
        Screen::Home => Id::unique("home"),
        Screen::AllGames => Id::unique("all-games"),
        Screen::Hosts => Id::unique("hosts"),
        Screen::Apps(_) => Id::unique("apps"),
        Screen::HostDetails(_) => Id::unique("host-details"),
        Screen::Files(_) => Id::unique("files"),
        Screen::UsbDevices(_) => Id::unique("usb-devices"),
        Screen::Profiles => Id::unique("profiles"),
        Screen::Controllers => Id::unique("controller-mapping"),
        Screen::Shortcuts => Id::unique("shortcuts"),
        Screen::StreamHotkeys => Id::unique("stream-hotkeys"),
        Screen::WheelPlaces => Id::unique("wheel-places"),
        Screen::ButtonCombos => Id::unique("button-combos"),
        Screen::Help => Id::unique("help"),
        Screen::About => Id::unique("about"),
        Screen::Plugins | Screen::Plugin(_) => Id::unique(screen),
        Screen::LatencyBenchmark => Id::unique("latency-benchmark"),
        Screen::HdrCalibration => Id::unique("hdr-calibration"),
        Screen::SplitScreen => Id::unique("split-screen"),
        Screen::Settings
        | Screen::HostSettings(_)
        | Screen::AppSettings(_)
        | Screen::ProfileSettings(_) => Id::unique("settings"),
    }
}

fn mix_u64(hash: &mut u64, value: u64) {
    for byte in value.to_le_bytes() {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn mix_bytes(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn hosts_script_sig(hosts: &Hosts) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    mix_u64(&mut hash, hosts.list.len() as u64);
    for host in &hosts.list {
        mix_u64(&mut hash, host.id);
        mix_bytes(&mut hash, host.display_name().as_bytes());
        match &host.apps {
            Apps::Loaded(apps) => mix_u64(&mut hash, apps.len() as u64 + 1),
            Apps::Failed(msg) => mix_bytes(&mut hash, msg.as_bytes()),
            _ => mix_u64(&mut hash, 0),
        }
        if let Some(lib) = &host.native.library {
            mix_bytes(&mut hash, lib.revision.as_bytes());
            mix_u64(&mut hash, lib.games.len() as u64);
        }
        if let Some(lib) = &host.classic {
            mix_bytes(&mut hash, lib.revision.as_bytes());
            mix_u64(&mut hash, lib.games.len() as u64);
        }
    }
    hash.max(1)
}

fn collect_title_scripts(hosts: &Hosts) -> crate::theme::ScriptSet {
    let mut set = crate::theme::ScriptSet::default();
    for host in &hosts.list {
        set.merge(crate::theme::scripts_for_text(host.display_name()));
        if let Apps::Loaded(apps) = &host.apps {
            for app in apps.iter() {
                set.merge(crate::theme::scripts_for_text(&app.name));
            }
        }
        if let Some(lib) = &host.native.library {
            for game in &lib.games {
                set.merge(crate::theme::scripts_for_text(&game.title));
                for name in &game.collections {
                    set.merge(crate::theme::scripts_for_text(name));
                }
            }
        }
        if let Some(lib) = &host.classic {
            for game in &lib.games {
                set.merge(crate::theme::scripts_for_text(&game.title));
                for name in &game.collections {
                    set.merge(crate::theme::scripts_for_text(name));
                }
            }
        }
    }
    set
}
