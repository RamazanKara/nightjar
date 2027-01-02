//! Starting or recovering a stream. The launcher shows the same game and PC through the
//! attempt and its failure, with only the actions that still apply. The in-stream launch
//! curtain (`launch_curtain.rs`) sets the same words over the same art.

use super::design_tokens as t;
use super::dialogs::error_details;
use super::frame::{self, Form};
use super::stage::{self, Picture, Stage};
use super::*;
use crate::conn_test;
use crate::input_source::InputSource;

pub(super) mod front;
mod words;
pub(super) use words::{Lead, Line, Placed, Under, Words, column as words_column};

/// A dropped connection puts the scene in front of a player who goes on pressing, and what the
/// reconnect ends on too: OK and Back count once no button came for this many seconds, as in
/// Android's `ConnectingScreen`.
const QUIET_BEFORE_PRESS: f64 = 1.0;
/// While it reconnects the scene draws at least this often, without motion too. After four times
/// as long without a frame it was away, and this is another drop.
const RECONNECT_FRAME: std::time::Duration = std::time::Duration::from_millis(500);

/// A row of the failure page: the room at its sides, its least height, and its chevron.
const ROW_PAD: f32 = 18.0;
const ROW_LEAST: f32 = t::SIZE_ROW_HEIGHT;
const ROW_END: f32 = 18.0;
/// Over and under the word of the way back.
const WAY_AIR: f32 = 10.0;
/// How far the line on the Control Center runs past the words' column.
const HINT_MORE: f32 = 96.0;

/// The failure page's network test.
pub enum CardTest {
    Offered,
    Running(std::sync::mpsc::Receiver<conn_test::Outcome>),
    Done(conn_test::Outcome),
}

/// What the network test found, in words.
pub(crate) fn test_words(outcome: conn_test::Outcome) -> &'static str {
    match outcome {
        conn_test::Outcome::Clear => tr(
            "This network lets streams out. If the stream still fails, check the firewall on the PC.",
        ),
        conn_test::Outcome::Blocked => {
            tr("Internet streaming may be blocked.\nFor local streaming, check the PC firewall.")
        }
        conn_test::Outcome::Unknown => tr("The test could not finish."),
    }
}

/// What the page reports: it names the title and the button that tries again.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// A start that ended before its first picture.
    Start,
    /// A start with HDR refused because the screen shows none: the card also offers this one
    /// stream in SDR.
    NoHdr,
    /// A launch rejected because the game is gone from this PC's library.
    AppMissing,
    /// A dropped stream that automatic reconnecting did not bring back.
    Reconnect,
    /// A running stream that ended with an error.
    Stream,
}

fn failure_title(failure: Failure) -> &'static str {
    match failure {
        Failure::Start | Failure::NoHdr | Failure::AppMissing => tr("The stream could not start"),
        Failure::Reconnect => tr("Connection interrupted"),
        Failure::Stream => tr("The stream ended"),
    }
}

/// The stream's size, rate and bitrate in a line, for the card's Stream settings row.
pub fn settings_line((width, height, fps, bitrate_kbps): (u32, u32, u32, u32)) -> String {
    let mbps = f64::from(bitrate_kbps) / 1000.0;
    let rate = if bitrate_kbps % 1000 == 0 {
        format!("{mbps:.0} Mbps")
    } else {
        format!("{mbps:.1} Mbps")
    };
    format!(
        "{}, {rate}",
        trf("{} × {} at {} fps", &[&width, &height, &fps])
    )
}

/// A launch curtain line (`nightjar_policy::launch_curtain`) in the user's language, `{}` left for
/// the launcher's name. Each English text is written out so the translation tests find it in every
/// table; the stream's notices look theirs up by the same English.
pub(super) fn curtain_words(words: nightjar_policy::launch_curtain::Words) -> &'static str {
    match words.key {
        "preparing" => tr("Preparing PC"),
        "starting" => tr("Starting game"),
        "opening" => tr("Opening window"),
        "focusing" => tr("Focusing game"),
        "updating" => tr("{} is updating"),
        "updating_any" => tr("A launcher is updating"),
        "steam_updating" => tr("Steam is updating this game first"),
        "steam_waiting" => tr("Steam update queued"),
        "steam_paused" => tr("Steam update paused"),
        "downloaded" => tr("{} of {} done"),
        "sign_in" => tr("{} wants you to sign in"),
        "sign_in_any" => tr("A launcher wants you to sign in"),
        "waiting" => tr("{} is waiting for you"),
        "waiting_any" => tr("A window on the PC is waiting for you"),
        "uac" => tr("Windows needs administrator approval on this PC"),
        "hint" => tr("Show the PC screen to answer it from this device, or cancel the launch."),
        "show_screen" => tr("Show PC screen"),
        "still_starting" => tr("Showing PC screen. The game is still starting."),
        "failed" => tr("The game didn’t start on the PC."),
        _ => tr(words.en),
    }
}

/// The OK and Back presses since a dropped connection brought the scene up, or a dialog after it.
#[derive(Clone, Copy)]
struct Presses {
    /// When the last frame was, and the last press, or the scene or dialog came up.
    drawn: f64,
    last: f64,
    /// A dialog took the scene's place.
    dialog: bool,
    /// The last frame's press was still meant for the game.
    for_the_game: bool,
}

impl ConnectingView {
    /// What the cover's tile and the card name: the game, else the PC.
    fn title(&self) -> &str {
        if self.app.is_empty() {
            &self.host
        } else {
            &self.app
        }
    }
}

impl Launcher {
    /// The owner can renew this pairing. Retrying the stream cannot renew it.
    pub fn access_ended(&mut self) {
        use nightjar_desktop_config::failure_text::{ACCESS_ENDED, ACCESS_ENDED_TITLE};
        self.message(tr(ACCESS_ENDED_TITLE), tr(ACCESS_ENDED));
    }

    /// A start failed before its first frame: the scene stays, with the card.
    pub fn start_failed(
        &mut self,
        launch: ConnectingView,
        body: impl Into<String>,
        settings: Option<String>,
    ) {
        self.connection_failed(launch, body.into(), settings, Failure::Start);
    }

    /// Remember the kind of attempt independently of the active worker, which is gone now.
    pub fn connection_failed(
        &mut self,
        launch: ConnectingView,
        body: String,
        settings: Option<String>,
        failure: Failure,
    ) {
        if body == tr(nightjar_desktop_config::failure_text::ACCESS_ENDED) {
            self.access_ended();
            return;
        }
        self.ask(Dialog::ConnectFailed {
            launch,
            failure,
            body,
            settings,
            test: CardTest::Offered,
        });
    }

    /// The message shown, as `title: body`, a failed start's card included: what an unattended
    /// start (`--host`, `--autostream`) reports and ends on.
    pub fn message_shown(&self) -> Option<String> {
        match &self.dialog {
            Dialog::Message { title, body } | Dialog::WakeFailed { title, body, .. } => {
                Some(format!("{title}: {body}"))
            }
            Dialog::ConnectFailed { body, failure, .. } => {
                Some(format!("{}: {body}", failure_title(*failure)))
            }
            _ => None,
        }
    }

    /// Runs the card's network test; `waker` wakes the app once it is done.
    pub fn test_connection(&mut self, waker: crate::hosts::Waker) {
        if let Dialog::ConnectFailed { test, .. } = &mut self.dialog
            && !matches!(test, CardTest::Running(_))
        {
            *test = CardTest::Running(conn_test::start(waker));
        }
    }

    /// Whether the launch scene covers the launcher: a start under way, or the card of one that failed.
    pub(super) fn scene_up(&self, view: &View<'_>) -> bool {
        view.connecting.is_some() || matches!(self.dialog, Dialog::ConnectFailed { .. })
    }

    /// Takes this frame's OK and Back away while they are still meant for the game that dropped:
    /// in the scene that reconnects, and in the dialog or card that takes its place. A pointer or
    /// a screen reader presses no key, so it always counts. So does a remote's Back, which is no
    /// button of a game.
    pub(super) fn drop_presses_for_the_game(&mut self, ctx: &egui::Context, view: &View<'_>) {
        let id = Id::unique("reconnect-presses");
        let button = std::mem::take(&mut self.pad_pressed);
        let meant = |key: Key| matches!(key, Key::Enter | Key::Space | Key::Escape);
        let now = ctx.input(|i| i.time);
        let away = 4.0 * RECONNECT_FRAME.as_secs_f64();
        let before = ctx
            .data(|d| d.get_temp::<Presses>(id))
            .filter(|p| now - p.drawn < away);
        let scene = view.connecting.is_some() && self.reconnecting;
        let dialog = view.connecting.is_none() && !matches!(self.dialog, Dialog::None);
        if !scene && !(dialog && before.is_some()) {
            ctx.data_mut(|d| d.remove::<Presses>(id));
            return;
        }
        if scene {
            ctx.request_repaint_after(RECONNECT_FRAME);
        }
        let mut presses = before.filter(|p| p.dialog == dialog).unwrap_or(Presses {
            drawn: f64::NEG_INFINITY,
            last: now,
            dialog,
            for_the_game: false,
        });
        if dialog && presses.drawn != now && now - presses.last >= QUIET_BEFORE_PRESS {
            // The player let go: all that comes is an answer, however fast one press follows another.
            ctx.data_mut(|d| d.remove::<Presses>(id));
            return;
        }
        // egui draws a frame twice when its layout changed: the second time it means the same.
        if presses.drawn != now {
            // A repeat is a key still held from the game, never an answer.
            let fresh = |wanted: &dyn Fn(Key) -> bool| {
                ctx.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Key { key, pressed: true, repeat: false, .. } if wanted(*key)
                        )
                    })
                })
            };
            let escape = fresh(&|key| key == Key::Escape);
            let pressed = fresh(&meant);
            // A controller tells of its buttons itself: its keys here may come from a drifting
            // stick or a half-held trigger. A remote has no button of a game.
            let any = pressed
                || matches!(self.input_source, InputSource::Keyboard | InputSource::None)
                    && fresh(&|_| true);
            let leaves = escape && self.input_source == InputSource::Remote;
            presses.for_the_game = pressed && !leaves && now - presses.last < QUIET_BEFORE_PRESS;
            // egui drops the focus on Escape.
            if escape && dialog {
                self.focus_dialog = true;
            }
            if any || button {
                presses.last = now;
            }
            presses.drawn = now;
        }
        ctx.data_mut(|d| d.insert_temp(id, presses));
        let for_the_game = presses.for_the_game;
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key { key, pressed: true, repeat, .. }
                        if meant(*key) && (for_the_game || *repeat)
                )
            })
        });
    }

    /// The scene, over the whole window. Escape (B) cancels the start, or closes the failure page.
    pub(super) fn launch_scene(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        escape: bool,
        commands: &mut Vec<Command>,
    ) {
        let ctx = ui.ctx().clone();
        let canvas = frame::canvas(&ctx);
        ui.painter().rect_filled(ctx.content_rect(), 0.0, canvas);
        // A start under way takes precedence over a previous failure. Keep the PC and
        // game of the request, irrespective of changes to the library under the scene.
        if let Some(launch) = &view.connecting {
            let picture = self.launch_picture(ui, view, launch, commands);
            let look = self.plugins.look.as_deref();
            let cancelled = match look.filter(|look| front::keeps_stage(Some(look))) {
                Some(look) => self.starting(ui, look, launch, picture),
                None => Self::connecting_words(ui, launch, picture, self.reconnecting),
            };
            if cancelled || escape {
                commands.push(Command::CancelConnect);
            }
            return;
        }
        let mut dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        let mut chosen = None;
        if let Dialog::ConnectFailed {
            launch,
            failure,
            body,
            settings,
            test,
        } = &mut dialog
        {
            if let CardTest::Running(answer) = test {
                match answer.try_recv() {
                    Ok(outcome) => *test = CardTest::Done(outcome),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        *test = CardTest::Done(conn_test::Outcome::Unknown)
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
            let (advice, primary) = remedy(view.hosts.get(launch.host_id), body, *failure);
            // If the PC changed, keep the old reason under the current obstacle.
            let ended = (*failure == Failure::Stream && advice != tr(body)).then(|| tr(body));
            let page = FailurePage {
                launch,
                failure: *failure,
                ended,
                advice,
                primary,
                settings: settings.as_deref(),
                test,
            };
            let picture = self.launch_picture(ui, view, launch, commands);
            let first = std::mem::take(&mut self.focus_dialog);
            let look = self.plugins.look.clone();
            let look = look
                .as_deref()
                .filter(|look| front::keeps_stage(Some(look)));
            let kept = look
                .map(|look| {
                    (
                        look,
                        front::Before::of(
                            &ctx,
                            self.before_start.as_ref(),
                            launch.host_id,
                            launch.app_id as u32,
                        ),
                    )
                })
                .filter(|(_, before)| !before.strip);
            let action = page.draw(ui, picture, first, kept.as_ref());
            // A simultaneous Enter or pointer release must not retry a page dismissed with B.
            let action = if escape { Some(Remedy::Back) } else { action };
            chosen = action.map(|action| (action, launch.host_id, launch.app_id));
        }
        self.dialog = dialog;
        let Some((action, host, app)) = chosen else {
            return;
        };
        if action != Remedy::Test {
            self.close_dialog();
        }
        match action {
            Remedy::Retry => commands.push(Command::RetryLaunch),
            Remedy::Sdr => commands.push(Command::RetryLaunchInSdr),
            Remedy::RefreshApps => {
                commands.push(Command::ReadAppsAgain(host));
                commands.push(Command::OpenApps(host));
            }
            Remedy::Apps => commands.push(Command::OpenApps(host)),
            Remedy::Pair => commands.push(Command::Pair(host)),
            Remedy::Settings => self.open_stream_settings(view.hosts.get(host), app, commands),
            Remedy::Test => commands.push(Command::TestConnection),
            Remedy::Back => {}
        }
    }

    /// A start under way as [`front`] shows it. Whether it was cancelled on the screen.
    fn starting(
        &self,
        ui: &mut Ui,
        look: &nightjar_policy::plugin::Look,
        launch: &ConnectingView,
        picture: Picture,
    ) -> bool {
        let ctx = ui.ctx().clone();
        let new = front::begin(&ctx, Id::unique(("start", launch.host_id, launch.app_id)));
        let again = self.reconnecting;
        let step = if again && launch.stage == en("Starting the app on the PC") {
            tr("Reconnecting…")
        } else {
            tr(&launch.stage)
        };
        let word = if again {
            tr("Connection interrupted")
        } else if launch.app.is_empty() {
            tr("Connecting")
        } else {
            tr("Starting game")
        };
        let notice = launch.notice.as_deref().filter(|s| !s.is_empty());
        let hint = launch
            .hint
            .as_deref()
            .filter(|s| !s.is_empty() && !again)
            .map(|words| trf("In the game: {}", &[&tr(words)]));
        let quiet = *ON_SURFACE_VARIANT;
        let line = |words, ink, rows| front::Under {
            words,
            ink,
            rows,
            spare: false,
        };
        let lines = [
            Some(line(step, quiet, 1)),
            notice.map(|words| line(words, *WARN, 3)),
            hint.as_deref().map(|words| front::Under {
                spare: true,
                ..line(words, quiet, 2)
            }),
        ];
        let cancel = Id::unique("launch-cancel");
        let swap = self.settings.swap_face_buttons;
        let mut pieces = self.input_source.back(swap);
        if self.tv && pieces.is_empty() {
            pieces = InputSource::Remote.back(swap);
        }
        let said = [
            launch.title(),
            if launch.app.is_empty() {
                ""
            } else {
                &launch.host
            },
            if again { word } else { "" },
            step,
            notice.unwrap_or(""),
            hint.as_deref().unwrap_or(""),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        ui.interact(
            ctx.content_rect(),
            Id::unique("launch-words"),
            Sense::hover(),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
        let begun = words::begun(&launch.stage) as f32 / words::STEPS as f32;
        let pressed = front::Start {
            look,
            before: self.before_start.as_ref(),
            host: launch.host_id,
            app: launch.app_id as u32,
            picture,
            status: stage::Line::new(launch.host.as_str(), Color32::WHITE).dot(if again {
                *WARN
            } else {
                *OK
            }),
            title: launch.title(),
            word,
            lines: lines.into_iter().flatten().collect(),
            ring: front::Ring::Turning((!again).then_some(begun)),
            keys: &[front::KeyHint {
                id: cancel,
                pieces: &pieces,
                does: if again {
                    tr("Stop reconnecting")
                } else {
                    tr("Cancel")
                },
            }],
        }
        .show(ui);
        if new {
            ctx.memory_mut(|m| m.request_focus(cancel));
        }
        pressed.is_some()
    }

    /// The art of what starts, as its page and Home show it. Art given up for room is loaded again
    /// here, from the disk: no other page asks for it while the scene is up. Nothing else is asked
    /// of the PC while the stream starts.
    fn launch_picture(
        &self,
        ui: &Ui,
        view: &View<'_>,
        launch: &ConnectingView,
        commands: &mut Vec<Command>,
    ) -> Picture {
        let Some(host) = view.hosts.get(launch.host_id) else {
            return Picture::Plain;
        };
        let app = launch.app_id as u32;
        let game = host
            .library()
            .and_then(|l| l.games.iter().find(|g| g.app_id == app));
        let mut asked = Vec::new();
        let picture = self.stage_picture(ui, view, host, app, launch.title(), game, &mut asked);
        commands.extend(asked.into_iter().filter(|command| match command {
            Command::RequestArt { app, .. } => host.art_dropped(*app),
            Command::RequestHeroArt { app, .. } => {
                matches!(host.hero_art.get(app), Some(Art::Dropped))
            }
            _ => false,
        }));
        picture
    }

    /// The settings this start used, where they can be changed: the game's own, else its PC's, else
    /// the profile's in use, else the main ones.
    fn open_stream_settings(&mut self, host: Option<&Host>, app: i32, commands: &mut Vec<Command>) {
        if let Some(host) = host {
            let game = match &host.apps {
                Apps::Loaded(apps) => apps.iter().find(|a| a.id == app),
                _ => None,
            };
            let own = |o: Option<&crate::config::Overrides>| o.is_some_and(|o| !o.is_empty());
            let remapped = |maps: Option<&crate::controller_layers::ScopeMaps>| {
                maps.is_some_and(crate::controller_layers::remaps)
            };
            if let Some(game) = game.filter(|game| {
                own(host.record.app_settings(&game.uuid, game.id))
                    || remapped(host.record.game_maps(&game.uuid, game.id))
            }) {
                return self.open_app_settings(host.id, host, game.clone());
            }
            if own(host.record.settings.as_ref()) || remapped(host.record.pc_maps()) {
                return self.open_host_settings(host.id, host);
            }
            if let Some(profile) = self
                .profiles
                .game_choice(game.and_then(|g| host.record.app_profile(&g.uuid, g.id, &g.name)))
            {
                commands.push(Command::ProfileSettings(profile.id));
                return;
            }
        }
        match self.active_profile().map(|profile| profile.id) {
            Some(profile) => commands.push(Command::ProfileSettings(profile)),
            None => self.open_settings_section(en("Video")),
        }
    }

    /// Over the art while connecting: the PC, the game, the stage with how far it has come, and Cancel.
    fn connecting_words(
        ui: &mut Ui,
        launch: &ConnectingView,
        picture: Picture,
        reconnecting: bool,
    ) -> bool {
        // The worker starts with a generic launch stage while the previous stream tears
        // down. Recovery is a resume, and the worker supplies the actual attempt count.
        let stage_words = if reconnecting && launch.stage == en("Starting the app on the PC") {
            tr("Reconnecting…")
        } else {
            tr(&launch.stage)
        };
        let interrupted = tr("Connection interrupted");
        let (quiet, warn) = (*ON_SURFACE_VARIANT, *WARN);
        let notice = launch.notice.as_deref().filter(|s| !s.is_empty());
        let hint = launch
            .hint
            .as_deref()
            .filter(|s| !s.is_empty() && !reconnecting)
            // Here the same press cancels the start: the line says where it is for.
            .map(|words| trf("In the game: {}", &[&tr(words)]));
        let line = |words, ink, rows| Line { words, ink, rows };
        let lines = [
            reconnecting.then(|| line(interrupted, *ON_SURFACE, 2)),
            Some(line(stage_words, quiet, 2)),
            notice.map(|words| line(words, warn, 4)),
        ];
        let words = Words {
            lead: Lead::Turning,
            status: if launch.app.is_empty() {
                tr("Connecting")
            } else {
                &launch.host
            },
            title: launch.title(),
            lines: lines.into_iter().flatten().collect(),
            done: (!reconnecting).then(|| words::begun(&launch.stage)),
        };
        let under = Under {
            id: Id::unique("launch-stage"),
            game: Id::unique(("stage", launch.host_id, launch.app_id as u32)),
            picture,
        };
        let placed = words.show(ui, under, Size::STAGE.height);
        let label = if reconnecting {
            tr("Stop reconnecting")
        } else {
            tr("Cancel")
        };
        // As wide as its words on a phone too: the line on the Control Center comes beside it later.
        let face = Face::new(None, label, Tone::Quiet, Size::STAGE).on_art(placed.over_art);
        let width = face.width(ui).min(placed.actions.width());
        let rect = placed.actions.with_max_x(placed.actions.left() + width);
        // A wide screen has a little more room beside the button than the words take over it.
        let more = if stage::is_upright(ui.ctx()) {
            0.0
        } else {
            HINT_MORE
        };
        let room = placed
            .actions
            .with_min_x(rect.right() + crate::theme::plugin_metrics::gap(space::L))
            .with_max_x(placed.actions.right() + more);
        let hint = hint
            .as_deref()
            .filter(|_| !placed.tight)
            .and_then(|hint| words::beside(ui, hint, room));
        // A screen reader hears the words as one line.
        let said = [
            launch.title(),
            if launch.app.is_empty() {
                ""
            } else {
                &launch.host
            },
            if reconnecting { interrupted } else { "" },
            stage_words,
            notice.unwrap_or(""),
            hint.as_ref().map_or("", |hint| hint.text()),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        ui.interact(placed.words, Id::unique("launch-words"), Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
        let fade = ui.ctx().animate_bool_with_time(
            Id::unique("launch-hint"),
            hint.is_some(),
            if spring::motion(ui.ctx()) { 0.25 } else { 0.0 },
        );
        if let Some(hint) = hint {
            let at = pos2(room.left(), room.center().y - hint.size().y / 2.0);
            let mut painter = ui.painter().clone();
            painter.multiply_opacity(fade);
            painter.galley(at, hint, *ON_SURFACE_VARIANT);
        }
        let cancel = button_in(ui, rect, Id::unique("launch-cancel"), face, true);
        // The one thing to press: it keeps the focus, so A or Enter cancels at once.
        cancel.request_focus();
        cancel.clicked()
    }
}

/// Where a stage's first button goes in `room`: as wide as it asks, or all of an upright one.
pub(super) fn stage_button(ui: &Ui, room: Rect, face: &Face<'_>) -> Rect {
    let width = if Form::of(ui.ctx()) == Form::Phone {
        room.width()
    } else {
        face.width(ui).min(room.width())
    };
    Rect::from_min_size(room.min, vec2(width, room.height()))
}

struct FailurePage<'a> {
    launch: &'a ConnectingView,
    failure: Failure,
    /// Why a running stream ended, when something else now prevents a reconnect.
    ended: Option<&'a str>,
    advice: &'a str,
    primary: Remedy,
    settings: Option<&'a str>,
    test: &'a CardTest,
}

impl FailurePage<'_> {
    /// Keep a failure and the available remedies together. A long reply from the PC or
    /// translated diagnostic can scroll without pushing the focused action off the screen.
    fn draw(
        &self,
        ui: &mut Ui,
        picture: Picture,
        first: bool,
        kept: Option<&(&nightjar_policy::plugin::Look, front::Before)>,
    ) -> Option<Remedy> {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let (left, right) = frame::margins(&ctx);
        let area = ("launch-actions", self.launch.host_id, self.launch.app_id);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(area)
            .auto_shrink([false, false]);
        if first {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        ui.scope_builder(UiBuilder::new().max_rect(screen), |ui| {
            scroll
                .show(ui, |ui| {
                    crate::gui::follow_focus_under(ui, area, 0.0);
                    let room = ui.available_rect_before_wrap();
                    let page = room
                        .with_min_x(screen.left() + left)
                        .with_max_x(screen.right() - right);
                    ui.scope_builder(UiBuilder::new().max_rect(page), |ui| match kept {
                        Some((look, before)) => self.show_kept(ui, picture, first, look, before),
                        None => self.show(ui, picture, first),
                    })
                    .inner
                })
                .inner
        })
        .inner
    }

    /// The game and its PC.
    fn what(&self) -> String {
        [self.launch.app.as_str(), self.launch.host.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// The main button's word, icon and id.
    fn answer(&self) -> (&'static str, Option<Icon>, &'static str) {
        match self.primary {
            Remedy::Retry if matches!(self.failure, Failure::Start | Failure::NoHdr) => {
                (tr("Try again"), Some(Icon::Refresh), "launch-retry")
            }
            Remedy::Retry => (tr("Reconnect"), Some(Icon::Refresh), "launch-retry"),
            Remedy::Pair => (tr("Pair"), None, "launch-pair"),
            Remedy::Apps | Remedy::RefreshApps => {
                (tr("Choose an app"), Some(Icon::Grid), "launch-choose")
            }
            Remedy::Settings => (
                tr("Stream settings"),
                Some(Icon::Sliders),
                "launch-settings",
            ),
            Remedy::Sdr => (tr("Play in SDR"), None, "launch-sdr"),
            Remedy::Back => (tr("Back"), None, "launch-back"),
            Remedy::Test => (tr("Test the network"), Some(Icon::Network), "launch-test"),
        }
    }

    /// The main button has the focus from the start, and again where what had it is gone.
    fn focus_main(&self, ui: &Ui, main: &Response, rect: Rect, first: bool) {
        // The PC state can change while the failure card is up (unpaired, app exited, wake from
        // sleep), swapping out the primary button id; recover focus to the new primary control.
        let focused = ui.memory(|m| m.focused());
        let dead_focus = focused.is_some_and(|id| {
            id != main.id
                && id != Id::unique("launch-sdr")
                && id != Id::unique("launch-details")
                && id != Id::unique("launch-settings")
                && id != Id::unique("launch-test")
                && id != Id::unique("launch-back")
        });
        let orphaned =
            (self.primary == Remedy::Pair || safe_area::is_tv(ui.ctx())) && focused.is_none();
        let newly_back =
            self.primary == Remedy::Back && focused != Some(Id::unique("launch-details"));
        if first || dead_focus || orphaned || newly_back {
            main.request_focus();
        }
        if first || dead_focus || orphaned {
            // Under a long reason in a low window it starts below the edge.
            let still = egui::style::ScrollAnimation::none();
            ui.scroll_to_rect_animation(
                rect.expand(crate::theme::plugin_metrics::gap(space::S)),
                None,
                still,
            );
        }
        // The card comes without a press, with the focus on its button: a screen reader hears
        // there what happened and why.
        ui.ctx().accesskit_node_builder(main.id, |node| {
            let title = failure_title(self.failure);
            let (lead, _) = error_details::split(self.advice);
            node.set_description(format!("{title}. {lead}"));
        });
    }

    /// What Details opens: the whole report, then what else can be done.
    fn more(&self, ui: &mut Ui, detail: &str) -> Option<Remedy> {
        for words in self
            .ended
            .into_iter()
            .chain([detail])
            .filter(|s| !s.is_empty())
        {
            ui.add(egui::Label::new(RichText::new(words).color(ON_SURFACE_VARIANT)).wrap());
        }
        if self.primary == Remedy::Retry {
            return self.details(ui);
        }
        None
    }

    fn back_face(ctx: &egui::Context) -> Face<'static> {
        let back = if Form::of(ctx) == Form::Phone {
            Face::new(Some(Icon::Back), "", Tone::Quiet, Size::CONTROL)
        } else {
            Face::new(Some(Icon::Back), tr("Back"), Tone::Plain, Size::CONTROL)
        };
        back.said(tr("Back"))
    }

    fn back_rect(ui: &Ui, page: Rect, back: &Face<'_>) -> Rect {
        // The way back stands where every page has it.
        let top = page.top() + frame::bar_band(ui.ctx()).min;
        // Its icon lines up with the words, not its fill.
        let out = if Form::of(ui.ctx()) == Form::Phone {
            0.0
        } else {
            Size::CONTROL.pad - 3.0
        };
        let size = vec2(back.width(ui), Size::CONTROL.height);
        Rect::from_min_size(pos2(page.left() - out, top), size)
    }

    fn way_back(&self, ui: &mut Ui, page: Rect) -> Option<Remedy> {
        // It comes last for the keys.
        let back = Self::back_face(ui.ctx());
        let rect = Self::back_rect(ui, page, &back);
        let back = button_in(ui, rect, Id::unique("launch-back"), back, true);
        back.clicked().then_some(Remedy::Back)
    }

    /// The page on the stage the start was pressed on: the way on is round and in Play's place, the rest under its word.
    fn show_kept(
        &self,
        ui: &mut Ui,
        picture: Picture,
        first: bool,
        look: &nightjar_policy::plugin::Look,
        before: &front::Before,
    ) -> Option<Remedy> {
        ui.spacing_mut().item_spacing.y = 0.0;
        let ctx = ui.ctx().clone();
        let page = ui.max_rect();
        let (lead, detail) = error_details::split(self.advice);
        let what = self.what();
        let quiet = Color32::from_gray(230);
        let stage = Stage {
            id: before.stage_id(),
            game: Id::unique(("stage", self.launch.host_id, self.launch.app_id as u32)),
            picture,
            status: (!what.is_empty()).then(|| stage::Line::new(what, quiet).dot(*ERROR)),
            title: failure_title(self.failure),
            lines: lead
                .lines()
                .map(|said| stage::Line::new(said, quiet).rows(usize::MAX))
                .collect(),
            over: before.over,
        };
        let down = page.top() - ctx.content_rect().top();
        let room = before.room.translate(vec2(0.0, down));
        // Home has no way back, which stands in its bar's place here. The air over and under its word is no trouble.
        let way = Self::back_rect(ui, page, &Self::back_face(&ctx));
        let clear = (self.primary != Remedy::Back).then(|| way.shrink2(vec2(0.0, WAY_AIR)));
        let mut inside = ui.new_child(UiBuilder::new().max_rect(room));
        let placed = before.place(&mut inside, look, stage, room, clear);

        let (rect, _) = placed.buttons(&stage::Fit::default());
        let (label, icon, id) = self.answer();
        let icon = icon.unwrap_or(match self.primary {
            Remedy::Pair => Icon::Link,
            Remedy::Sdr => Icon::Play,
            _ => Icon::Back,
        });
        let size = Size {
            height: rect.height(),
            ..Size::PLAY
        };
        let face = Face::new(Some(icon), "", Tone::Primary, size).said(label);
        let main = button_in(ui, rect, Id::unique(id), face, true);
        let end = placed.say_anyway(ui, rect, label, 2);
        self.focus_main(ui, &main, rect.with_max_y(end), first);
        let mut pressed = main.clicked().then_some(self.primary);

        let gap = crate::theme::plugin_metrics::gap(space::M);
        ui.advance_cursor_after_rect(Rect::from_x_y_ranges(page.x_range(), page.top()..=end));
        if self.failure == Failure::NoHdr && self.primary == Remedy::Retry {
            ui.add_space(gap);
            let face = Face::new(None, tr("Play in SDR"), Tone::Quiet, Size::STAGE);
            let (row, _) = ui.allocate_exact_size(
                vec2(ui.available_width(), Size::STAGE.height),
                Sense::hover(),
            );
            let width = face.width(ui).min(row.width());
            let rect = Rect::from_center_size(row.center(), vec2(width, row.height()));
            if button_in(ui, rect, Id::unique("launch-sdr"), face, true).clicked() {
                pressed = Some(Remedy::Sdr);
            }
        }
        if self.primary == Remedy::Retry || !detail.is_empty() || self.ended.is_some() {
            ui.add_space(gap);
            let id = Id::unique("launch-details");
            let open = ui
                .vertical_centered(|ui| error_details::expanded(ui, id, first))
                .inner;
            if open {
                ui.add_space(gap);
                let width = t::LAYOUT_SETTINGS_MAX_WIDTH.min(page.width());
                let top = pos2(page.center().x - width / 2.0, ui.cursor().top());
                let room = Rect::from_min_size(top, vec2(width, 0.0));
                let more = UiBuilder::new().max_rect(room);
                let more = ui.scope_builder(more, |ui| self.more(ui, detail));
                pressed = more.inner.or(pressed);
            }
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::XXL) + frame::foot(&ctx));
        if self.primary == Remedy::Back {
            return pressed;
        }
        self.way_back(ui, page).or(pressed)
    }

    fn show(&self, ui: &mut Ui, picture: Picture, first: bool) -> Option<Remedy> {
        let ctx = ui.ctx().clone();
        let page = ui.max_rect();
        let what = self.what();
        let (lead, detail) = error_details::split(self.advice);
        let stage = Stage {
            id: Id::unique("launch-stage"),
            game: Id::unique(("stage", self.launch.host_id, self.launch.app_id as u32)),
            picture,
            status: (!what.is_empty()).then(|| stage::Line::new(what, *ON_SURFACE).dot(*ERROR)),
            title: failure_title(self.failure),
            // A line for each sentence of the text, so none ends in a word on a row of its own.
            lines: lead
                .lines()
                .map(|said| stage::Line::new(said, *ON_SURFACE_VARIANT).rows(usize::MAX))
                .collect(),
            // No bar here: the way back stands in its place.
            over: 0.0,
        };
        let placed = stage.show(ui);
        let (label, icon, id) = self.answer();
        let face = Face::new(icon, label, Tone::Primary, Size::PLAY);
        let rect = stage_button(ui, placed.actions, &face);
        let main = button_in(ui, rect, Id::unique(id), face, true);
        self.focus_main(ui, &main, rect, first);
        let mut pressed = main.clicked().then_some(self.primary);
        // The last button on the first one's row.
        let mut last = rect;
        if self.failure == Failure::NoHdr && self.primary == Remedy::Retry {
            let face = Face::new(None, tr("Play in SDR"), Tone::Quiet, Size::STAGE);
            let gap = crate::theme::plugin_metrics::gap(space::S);
            let room = placed.actions.with_min_x(rect.right() + gap);
            // Beside the first where its words fit, else under it.
            let rect = if face.width(ui) <= room.width() {
                last = Rect::from_center_size(
                    pos2(room.left() + face.width(ui) / 2.0, rect.center().y),
                    vec2(face.width(ui), Size::STAGE.height),
                );
                last
            } else {
                ui.add_space(gap);
                let (row, _) = ui.allocate_exact_size(
                    vec2(ui.available_width(), Size::STAGE.height),
                    Sense::hover(),
                );
                stage_button(ui, row.with_max_x(placed.actions.right()), &face)
            };
            if button_in(ui, rect, Id::unique("launch-sdr"), face, true).clicked() {
                pressed = Some(Remedy::Sdr);
            }
        }
        if self.primary == Remedy::Retry || !detail.is_empty() || self.ended.is_some() {
            let id = Id::unique("launch-details");
            let open = if Form::of(&ctx).is_low() {
                // Beside the buttons: under them, it would start below the window's edge.
                let beside = rect
                    .with_min_x(last.right() + crate::theme::plugin_metrics::gap(space::M))
                    .with_max_x(page.right());
                let row = Layout::left_to_right(Align::Center);
                let row = UiBuilder::new().max_rect(beside).layout(row);
                ui.scope_builder(row, |ui| error_details::expanded(ui, id, first))
                    .inner
            } else {
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                error_details::expanded(ui, id, first)
            };
            if open {
                pressed = self.more(ui, detail).or(pressed);
            }
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::XXL) + frame::foot(&ctx));
        if self.primary == Remedy::Back {
            return pressed;
        }
        self.way_back(ui, page).or(pressed)
    }

    /// Where the settings are that this start used, and the network test.
    fn details(&self, ui: &mut Ui) -> Option<Remedy> {
        let (running, result) = match self.test {
            CardTest::Offered => (false, None),
            CardTest::Running(_) => (true, Some(tr("Testing…"))),
            CardTest::Done(outcome) => (false, Some(test_words(*outcome))),
        };
        let settings = self.settings.map(|line| {
            let id = Id::unique("launch-settings");
            (id, tr("Stream settings"), Some(line), false)
        });
        let test = (
            Id::unique("launch-test"),
            tr("Test the network"),
            result,
            running,
        );
        let rows: Vec<_> = settings.into_iter().chain([test]).collect();
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        let mut pressed = None;
        column(ui, t::LAYOUT_SETTINGS_MAX_WIDTH, |ui| {
            pressed = detail_rows(ui, &rows);
        });
        match pressed? {
            id if id == Id::unique("launch-settings") => Some(Remedy::Settings),
            _ if running => None,
            _ => Some(Remedy::Test),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Remedy {
    Retry,
    /// The same start without HDR, this once.
    Sdr,
    Pair,
    Apps,
    RefreshApps,
    Settings,
    Test,
    Back,
}

/// Mark the shared text for the translation inventory, which reads literal keys.
const APP_GONE: &str =
    en("The original app is no longer running on the PC. Choose an app to start a new stream.");

/// The worker sends both English keys and localized messages. Only match complete, known
/// messages here. A host's own reason remains intact and never initiates an action by itself.
fn remedy<'a>(pc: Option<&Host>, body: &'a str, failure: Failure) -> (&'a str, Remedy) {
    let Some(pc) = pc else {
        return (tr("This PC is no longer in your list."), Remedy::Back);
    };
    let body = tr(body);
    if body == tr(crate::hosts::ANOTHER_PC_ANSWERS) {
        return (body, Remedy::Back);
    }
    if !pc.paired() || body == tr("This PC is not paired.") {
        return (tr("Pair with this PC first"), Remedy::Pair);
    }
    if failure == Failure::AppMissing {
        return (body, Remedy::RefreshApps);
    }
    if body == tr(APP_GONE) || body == tr("The PC’s app list has no entry for this game.") {
        return (body, Remedy::Apps);
    }
    if body == tr("This device can’t play this video.") {
        return (body, Remedy::Back);
    }
    (body, Remedy::Retry)
}

/// A group of rows, each a label with an optional line under it and a chevron, or a spinner while
/// it works. The pointer moving onto a row takes the focus there, as in a menu. The row pressed.
fn detail_rows(ui: &mut Ui, rows: &[(Id, &str, Option<&str>, bool)]) -> Option<Id> {
    let ctx = ui.ctx().clone();
    let width = ui.available_width();
    let words_w = width - ROW_PAD * 3.0 - ROW_END;
    let laid: Vec<_> = rows
        .iter()
        .map(|(_, label, detail, _)| {
            let label = ui.painter().layout(
                label.to_string(),
                semibold(text::BODY),
                *ON_SURFACE,
                words_w,
            );
            let detail = detail.map(|d| {
                ui.painter().layout(
                    d.to_owned(),
                    regular(text::LABEL),
                    *ON_SURFACE_VARIANT,
                    words_w,
                )
            });
            let height =
                (label.size().y + detail.as_ref().map_or(0.0, |d| 2.0 + d.size().y) + 2.0 * 14.0)
                    .max(ROW_LEAST);
            (label, detail, height)
        })
        .collect();
    let total: f32 = laid.iter().map(|l| l.2).sum();
    let (group, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
    let mut shapes = Vec::new();
    glass::group(
        &mut shapes,
        &ctx,
        group,
        crate::theme::plugin_metrics::surface(t::RADIUS_GROUP),
        group_fill(),
    );
    ui.painter().extend(shapes);
    let mut pressed = None;
    let mut top = group.top();
    for (n, ((id, label, detail, busy), (label_g, detail_g, height))) in
        rows.iter().zip(laid).enumerate()
    {
        let rect = Rect::from_min_size(pos2(group.left(), top), vec2(width, height));
        top += height;
        if n > 0 {
            ui.painter().hline(
                rect.left() + ROW_PAD..=rect.right(),
                rect.top(),
                Stroke::new(1.0, shade::TINT_SEPARATOR.get()),
            );
        }
        let response = ui.interact(rect, *id, Sense::click());
        let said = match detail {
            Some(detail) => format!("{label}, {}", detail.replace('\n', " ")),
            None => (*label).to_owned(),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !*busy, &said));
        let (lit, down) = hover_takes_focus(ui, &response);
        let mut lift = Vec::new();
        lift_shapes(
            &mut lift,
            &ctx,
            rect,
            crate::theme::plugin_metrics::surface(t::RADIUS_GROUP),
            lit,
            down,
        );
        ui.painter().extend(lift);
        let words_h = label_g.size().y + detail_g.as_ref().map_or(0.0, |d| 2.0 + d.size().y);
        let y = rect.center().y - words_h / 2.0;
        let label_h = label_g.size().y;
        ui.painter()
            .galley(pos2(rect.left() + ROW_PAD, y), label_g, *ON_SURFACE);
        if let Some(detail_g) = detail_g {
            ui.painter().galley(
                pos2(rect.left() + ROW_PAD, y + label_h + 2.0),
                detail_g,
                *ON_SURFACE_VARIANT,
            );
        }
        let end = pos2(rect.right() - ROW_PAD - ROW_END / 2.0, rect.center().y);
        if *busy {
            let mut ring = Vec::new();
            dialogs::ring_shapes(&mut ring, &ctx, end, ROW_END / 2.0);
            ui.painter().extend(ring);
        } else {
            let at = Rect::from_center_size(end, Vec2::splat(ROW_END));
            icons::paint(ui.painter(), Icon::Right, at, *ON_SURFACE_VARIANT);
        }
        focus_ring(
            ui,
            rect,
            &response,
            crate::theme::plugin_metrics::surface_u8(radius::PANEL),
        );
        if response.clicked() {
            pressed = Some(*id);
        }
    }
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gone_session_uses_the_shared_policy_words() {
        assert_eq!(APP_GONE, nightjar_policy::continue_here::APP_GONE);
    }

    #[test]
    fn the_settings_line_says_size_rate_and_bitrate() {
        assert_eq!(
            settings_line((1920, 1080, 60, 20_000)),
            "1920 × 1080 at 60 fps, 20 Mbps"
        );
        assert_eq!(
            settings_line((2560, 1440, 120, 12_500)),
            "2560 × 1440 at 120 fps, 12.5 Mbps"
        );
    }

    #[test]
    fn the_curtain_says_what_android_says_in_every_line() {
        use crate::strings::{Lang, with_lang};
        for words in nightjar_policy::launch_curtain::ALL {
            assert_eq!(
                with_lang(Lang::En, || curtain_words(words)),
                words.en,
                "{}",
                words.key
            );
            assert_ne!(
                with_lang(Lang::De, || curtain_words(words)),
                words.en,
                "{} has no German",
                words.key
            );
        }
    }

    #[test]
    fn each_test_outcome_has_its_own_words() {
        let words: Vec<_> = [
            conn_test::Outcome::Clear,
            conn_test::Outcome::Blocked,
            conn_test::Outcome::Unknown,
        ]
        .map(test_words)
        .into();
        assert_eq!(words.len(), 3);
        assert!(words.iter().all(|w| !w.is_empty()));
        assert!(words[0] != words[1] && words[1] != words[2] && words[0] != words[2]);
    }
}
