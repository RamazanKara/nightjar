//! Discovery on first run: what the search is doing, the scan beside it, and each PC as it is found.
//! Adding a PC by its address and the instructions stay in reach the whole time.

mod radar;

use super::frame::{self, Form};
use super::pcs::{card, pc_line_of};
use super::stage;
use super::*;
use radar::{Place, Scan};
use std::sync::Arc;

/// Past this many PCs found it is a list, whatever their state.
const MOST_FOUND: usize = 3;
/// The widest the words run.
const WORDS_MOST: f32 = 560.0;
/// A sentence instead of a heading (macOS and iOS explain a permission) is set smaller.
const SENTENCE_CHARS: usize = 60;
/// Under the heading, over the actions, and between two actions, which each keep a ring of their own.
const HEAD_TO_HINT: f32 = 8.0;
const WORDS_TO_ACTIONS: f32 = 24.0;
const ACTIONS_GAP: f32 = 12.0;
/// Between the actions and the PCs found, and between their heading and the cards.
const TO_FOUND: f32 = space::XXL;
const FOUND_HEAD: f32 = 36.0;
/// How far a found card rises in.
const RISE: f32 = 28.0;
const RISE_TUNE: spring::Tune = spring::Tune {
    stiffness: design_tokens::MOTION_SHEET_STIFFNESS,
    ratio: design_tokens::MOTION_SHEET_RATIO,
};
/// How long a search with nothing found is given before it counts as settled: while the
/// browse runs `discovering` stands, so elapsed time is the only settle signal there is.
const SEARCH_SETTLED_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether a still-running search has settled with no results: `discovering` true, the
/// list empty, and the search elapsed past [`SEARCH_SETTLED_AFTER`]. On macOS this is
/// what lets the Local Network guidance show while the browse is still standing (a
/// denied TCC grant searches forever); while the search is fresh it still only says it
/// is searching, and once anything is found it is not settled-without-results at all.
fn settled_without_results(discovering: bool, empty: bool, elapsed: std::time::Duration) -> bool {
    discovering && empty && elapsed >= SEARCH_SETTLED_AFTER
}

/// Reveal the next step even when reduced motion keeps the scan pulse still.
fn settle_repaint_delay(
    no_identity_error: bool,
    discovering: bool,
    empty: bool,
    elapsed: std::time::Duration,
) -> Option<std::time::Duration> {
    (no_identity_error && discovering && empty && elapsed < SEARCH_SETTLED_AFTER)
        .then(|| SEARCH_SETTLED_AFTER - elapsed)
}

/// The button to the page [`help::LOCAL_NETWORK_IOS`] describes.
pub(super) const OPEN_APP_SETTINGS: &str = en("Open system settings");

/// Where the page's parts go in this window, before anything is scrolled.
struct Plan {
    scan: Place,
    /// Where the words start, and the widest they get.
    left: f32,
    width: f32,
    /// The room for the actions beside each other, which may run past the words up to the scan's bird.
    across: f32,
    /// The words end here with their actions, unless they need more room under `top`.
    foot: f32,
    top: f32,
}

impl Plan {
    /// `card`: Moonlight's PCs are offered under the words, which takes the scan's place in a small window.
    fn new(ui: &Ui, card: bool) -> Self {
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        let page = ui.max_rect();
        let top = screen.top() + frame::page_top(ctx);
        let (width, height) = (screen.width(), screen.height());
        if stage::is_upright(ctx) {
            // Over the words, in the middle. A window too low for that has the words alone, and the
            // scan behind them at the end.
            let step = (height * 0.083).min(width * 0.18).clamp(36.0, 96.0);
            let low = height < if card { 760.0 } else { 560.0 };
            let center = if low {
                pos2(page.right() - step, top + step)
            } else {
                pos2(page.center().x, top + 0.6 * step + 1.4 * step)
            };
            let foot = if low { top } else { center.y + 1.3 * step };
            return Self {
                scan: Place { center, step },
                left: page.left(),
                width: page.width().min(WORDS_MOST),
                across: page.width(),
                foot,
                top: foot,
            };
        }
        let form = Form::of(ctx);
        let (share, along) = if frame::is_narrow(ctx) {
            (0.58, 0.8)
        } else {
            (0.44, 0.73)
        };
        // The stage's own line: the actions stand where Play stands on Home.
        let foot = if form.is_low() {
            height * 0.5 - 12.0
        } else {
            super::stage::desktop_end(height) - 24.0
        };
        let scan = Place {
            center: pos2(screen.left() + width * along, screen.top() + height * 0.34),
            step: (height * 0.096).clamp(40.0, 104.0),
        };
        let words = (page.width() * share).min(WORDS_MOST);
        let bird = scan.center.x - scan.step - space::M;
        Self {
            scan,
            left: page.left(),
            width: words,
            across: words.max(bird - page.left()),
            foot: screen.top() + foot,
            top,
        }
    }
}

/// Keep painted progress and instructions available to screen readers.
pub(super) fn message(
    ui: &Ui,
    key: &str,
    role: egui::Role,
    at: Pos2,
    text: Arc<egui::Galley>,
    ink: Color32,
) {
    let rect = Rect::from_min_size(at, text.size());
    ui.interact(rect, Id::unique(key), Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(role, ui.is_enabled(), text.text()));
    ui.painter().galley(at, text, ink);
}

/// One of the page's actions: how it looks, and how the page knows it.
pub(super) struct Action {
    pub icon: Option<Icon>,
    pub count: Option<usize>,
    pub words: &'static str,
    pub tone: Tone,
    pub size: Size,
    pub id: Id,
    pub key: &'static str,
}

impl Action {
    pub(super) fn face(&self) -> Face<'static> {
        Face::new(self.icon, self.words, self.tone, self.size).count(self.count)
    }
}

/// The actions of the page: each one's place from the start of the first row, wrapped at `room`. On a
/// phone those that do not fit beside each other take the page's width, one under the other.
pub(super) fn rows(ui: &Ui, actions: &[Action], room: f32) -> Vec<Rect> {
    let mut at = Pos2::ZERO;
    let gaps = ACTIONS_GAP * actions.len().saturating_sub(1) as f32;
    let asked: f32 = actions.iter().map(|a| a.face().width(ui)).sum();
    if Form::of(ui.ctx()) == Form::Phone && asked + gaps > room {
        return actions
            .iter()
            .map(|action| {
                let rect = Rect::from_min_size(at, vec2(room, action.size.height));
                at.y = rect.bottom() + ACTIONS_GAP;
                rect
            })
            .collect();
    }
    actions
        .iter()
        .map(|action| {
            let size = vec2(action.face().width(ui).min(room), action.size.height);
            if at.x > 0.0 && at.x + size.x > room {
                at = pos2(0.0, at.y + action.size.height + ACTIONS_GAP);
            }
            let rect = Rect::from_min_size(at, size);
            at.x = rect.right() + ACTIONS_GAP;
            rect
        })
        .collect()
}

/// Add by address, search again once the search has ended, open the system's settings page of this
/// app where a permission is missing, or open instructions in Nightjar. Add PC steps down once there is a
/// PC to pair with.
fn first_run_actions(found: bool, retry: bool, permission: bool) -> Vec<Action> {
    let (id, tone, size) = if found {
        ("first-run-add-small", Tone::Quiet, Size::STAGE)
    } else {
        ("first-run-add", Tone::Primary, Size::PLAY)
    };
    let add = Action {
        count: None,
        icon: Some(Icon::Plus),
        words: tr("Add PC"),
        tone,
        size,
        id: Id::unique(id),
        key: "first-run-add",
    };
    let again = retry.then(|| Action {
        count: None,
        icon: Some(Icon::Refresh),
        words: tr("Search again"),
        tone: Tone::Quiet,
        size: Size::STAGE,
        id: Id::unique("first-run-search-again"),
        key: "first-run-search-again",
    });
    let settings = permission.then(|| Action {
        count: None,
        icon: Some(Icon::Gear),
        words: tr(OPEN_APP_SETTINGS),
        tone: Tone::Quiet,
        size: Size::STAGE,
        id: Id::unique("first-run-app-settings"),
        key: "first-run-app-settings",
    });
    let help = Action {
        count: None,
        icon: None,
        words: tr("How to connect"),
        tone: Tone::Bare,
        size: Size::STAGE,
        id: Id::unique("first-run-help"),
        key: "how-to-connect",
    };
    [Some(add), again, settings, Some(help)]
        .into_iter()
        .flatten()
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FirstRun {
    Searching,
    Found,
}

/// Which first run this list of PCs is in, if any: none yet, or a few found with none of them paired.
/// A PC still being checked or gone away stays in the list with its recovery actions.
pub(super) fn first_run_of(hosts: &Hosts) -> Option<FirstRun> {
    if hosts.list.is_empty() {
        return Some(FirstRun::Searching);
    }
    let found = hosts.list.len() <= MOST_FOUND
        && hosts
            .list
            .iter()
            .all(|h| !h.paired() && h.reach == Reach::Online);
    found.then_some(FirstRun::Found)
}

/// From 1 to 0 as a card arrives. Reduced motion: it is simply there.
fn arrive(ctx: &egui::Context, id: Id) -> f32 {
    if !spring::motion(ctx) {
        return 0.0;
    }
    let seen = id.with("seen");
    if !ctx.data(|d| d.get_temp::<bool>(seen)).unwrap_or(false) {
        ctx.data_mut(|d| d.insert_temp(seen, true));
        spring::animate(ctx, id, 1.0, RISE_TUNE);
    }
    spring::animate(ctx, id, 0.0, RISE_TUNE)
}

impl Launcher {
    pub(super) fn first_run(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        state: FirstRun,
        commands: &mut Vec<Command>,
    ) {
        // A PC has just been found: its Pair takes the focus from Add PC.
        let found = state == FirstRun::Found;
        if found {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<Option<std::time::Instant>>(Id::unique("first-run-search-since"))
            });
        }
        if found && !self.found_shown {
            self.focus_screen = true;
        }
        self.found_shown = found;
        let ctx = ui.ctx().clone();
        let elapsed = self.search_elapsed(&ctx, view);
        if let Some(delay) = settle_repaint_delay(
            self.identity_error.is_none(),
            view.hosts.discovering,
            view.hosts.list.is_empty(),
            elapsed,
        ) {
            ctx.request_repaint_after(delay);
        }
        let card = from_moonlight::Card::of(ui, self);
        let plan = Plan::new(ui, card.is_some());
        let scroll = vec2(0.0, -self.page_scrolled);
        let (words, searching) = self.search_words(view, elapsed);
        let words = words.to_owned();
        let mut out = Vec::new();
        let visible = self.visible_devices(view.hosts);
        let scan = if searching && !found {
            Scan::Running
        } else {
            Scan::Still {
                found: visible.len(),
            }
        };
        let place = Place {
            center: plan.scan.center + scroll,
            ..plan.scan
        };
        radar::paint(&ctx, &mut out, place, scan);
        // The rings run to the window's edge, under the bar and the button hints.
        ui.painter().with_clip_rect(ctx.content_rect()).extend(out);
        let mut y = self.first_run_words(ui, view, &plan, &words, searching, commands);
        // Over the PCs found: it can save them the PIN.
        if let Some(card) = card {
            let at = pos2(plan.left, y + TO_FOUND);
            y = self.moonlight_card(ui, card, at, commands);
        }
        let foot = if found {
            self.first_run_found(ui, &visible, y + TO_FOUND, &words, searching, commands)
        } else {
            y
        };
        let page = ui.max_rect();
        ui.advance_cursor_after_rect(Rect::from_min_max(
            ui.cursor().min,
            pos2(page.right(), foot + space::XL),
        ));
    }

    /// How long the current empty-list search has been running, tracked in egui temp
    /// data from the first frame it stands empty while discovering. A found PC or a
    /// stopped search resets it, so the settle clock always measures this search.
    fn search_elapsed(&self, ctx: &egui::Context, view: &View<'_>) -> std::time::Duration {
        let id = Id::unique("first-run-search-since");
        if !view.hosts.discovering || !view.hosts.list.is_empty() {
            ctx.data_mut(|d| d.remove_temp::<Option<std::time::Instant>>(id));
            return std::time::Duration::ZERO;
        }
        let now = std::time::Instant::now();
        let since = ctx
            .data(|d| d.get_temp::<Option<std::time::Instant>>(id))
            .flatten()
            .unwrap_or(now);
        ctx.data_mut(|d| d.insert_temp(id, Some(since)));
        now.saturating_duration_since(since)
    }

    /// What is happening, in as few words as say so, and whether the search runs. A search that
    /// could not start is said in the page's own ink: Add PC is the way on, and Search again the fix.
    fn search_words(&self, view: &View<'_>, search_elapsed: std::time::Duration) -> (&str, bool) {
        if let Some(reason) = &self.identity_error {
            // A key that cannot be read never arrives: say why instead of waiting for it.
            (reason, false)
        } else if !self.identity_ready {
            (tr("Creating this device’s pairing key…"), true)
        } else if cfg!(target_os = "macos")
            && (!view.hosts.discovering
                || settled_without_results(
                    view.hosts.discovering,
                    view.hosts.list.is_empty(),
                    search_elapsed,
                ))
        {
            // macOS Local Network TCC: a denied grant searches forever without finding PCs;
            // name the pane instead of a dead end. Add PC is the way on by hand meanwhile.
            // `discovering` stands while the browse runs, so a settled empty search
            // (elapsed past SEARCH_SETTLED_AFTER) shows the guidance too, not only a
            // search that never started.
            (
                tr(
                    "Can’t search this network for PCs. On macOS, allow Nightjar in System Settings › Privacy & Security › Local Network, then search again — or use Add PC.",
                ),
                false,
            )
        } else if settled_without_results(
            view.hosts.discovering,
            view.hosts.list.is_empty(),
            search_elapsed,
        ) {
            // iOS doesn't say that Local Network was refused either: the search only stays empty.
            // Adding a PC by its address needs the same permission.
            if cfg!(target_os = "ios") {
                (tr(help::LOCAL_NETWORK_IOS), false)
            } else {
                (tr("Connect to your PC"), false)
            }
        } else if view.hosts.discovering {
            (tr("Searching for PCs…"), true)
        } else {
            (tr("Can’t search this network for PCs"), false)
        }
    }

    /// What to do next, under what the search does.
    fn search_hint(&self, view: &View<'_>, searching: bool) -> Option<&'static str> {
        if self.found_shown {
            return Some(tr(PAIRING_STEPS[1].1));
        }
        if !self.identity_ready || self.identity_error.is_some() {
            return None;
        }
        // On a Mac, iPhone or iPad the heading of an empty search asks for the permission. What the PC
        // needs stays under it: the permission may be there and the PC's streaming app not.
        let asks_permission = cfg!(any(target_os = "macos", target_os = "ios"));
        Some(
            if searching || (view.hosts.discovering && asks_permission) {
                tr(PAIRING_STEPS[0].1)
            } else if view.hosts.discovering {
                tr(
                    "No PC found yet. The PC needs a free streaming app, such as Apollo, Rubylight, Sunshine or Vibepollo. Check that it is running and that both devices are on the same network.",
                )
            } else {
                tr(
                    "Not seen on this network? Check both devices are on the same network, or add the PC by address.",
                )
            },
        )
    }

    /// The heading, the next step and the actions; where they end.
    fn first_run_words(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        plan: &Plan,
        words: &str,
        searching: bool,
        commands: &mut Vec<Command>,
    ) -> f32 {
        let (key, heading) = if self.found_shown {
            ("first-run-title", tr("Connect to your PC"))
        } else {
            ("first-run-progress", words)
        };
        let head = if heading.chars().count() > SENTENCE_CHARS {
            let font = bold(text::TITLE);
            ui.painter()
                .layout(heading.to_owned(), font, *ON_SURFACE, plan.width)
        } else {
            stage::title(ui, heading, plan.width)
        };
        let hint = self.search_hint(view, searching).map(|hint| {
            let font = regular(text::BODY);
            ui.painter()
                .layout(hint.to_owned(), font, *ON_SURFACE_VARIANT, plan.width)
        });
        // A search that could not start (no network yet, or its port held) or found nothing can start
        // over: after allowing Nightjar on the network, as the words above ask on Apple's systems, or
        // after starting the PC's streaming app.
        let retry = !searching && self.identity_ready && self.identity_error.is_none();
        // Where the words ask for a permission, the system's page for it is one press away.
        let permission = crate::device::HAS_APP_SETTINGS
            && !self.found_shown
            && words == tr(help::LOCAL_NETWORK_IOS);
        let mut actions = first_run_actions(self.found_shown, retry, permission);
        let hidden = self.hidden_count(view.hosts);
        if hidden > 0 {
            let (icon, words) = self.visibility_toggle();
            actions.push(Action {
                icon: Some(icon),
                count: Some(hidden),
                words,
                tone: Tone::Quiet,
                size: Size::STAGE,
                id: Id::unique("show-hidden-devices"),
                key: "show-hidden-devices",
            });
        }
        let places = rows(ui, &actions, plan.across);
        let actions_h = places.iter().map(|r| r.bottom()).fold(0.0, f32::max);
        let hint_h = hint
            .as_ref()
            .map_or(0.0, |hint| HEAD_TO_HINT + hint.size().y);
        let height = head.size().y + hint_h + WORDS_TO_ACTIONS + actions_h;
        let mut y = (plan.foot - height).max(plan.top) - self.page_scrolled;
        let head_h = head.size().y;
        let at = pos2(plan.left, y);
        message(ui, key, egui::Role::Heading, at, head, *ON_SURFACE);
        y += head_h;
        if let Some(hint) = hint {
            let at = pos2(plan.left, y + HEAD_TO_HINT);
            let ink = *ON_SURFACE_VARIANT;
            message(ui, "first-run-hint", egui::Role::Label, at, hint, ink);
        }
        y += hint_h + WORDS_TO_ACTIONS;
        for (action, place) in actions.iter().zip(places) {
            let rect = place.translate(vec2(plan.left, y));
            let response = button_in(ui, rect, action.id, action.face(), true);
            let first = (action.key == "first-run-add" && !self.found_shown)
                || (action.key == "show-hidden-devices" && hidden == view.hosts.list.len());
            self.focus_item(&response, action.key, first);
            if response.clicked() {
                self.focused_key = Some(action.key.to_owned());
                match action.key {
                    "first-run-add" => self.add_host_dialog(),
                    "show-hidden-devices" => self.show_hidden_devices = !self.show_hidden_devices,
                    "first-run-search-again" => {
                        // The page searches again too, from its first second.
                        ui.data_mut(|d| {
                            d.remove_temp::<Option<std::time::Instant>>(Id::unique(
                                "first-run-search-since",
                            ))
                        });
                        // This button goes while it searches: the focus moves to the page's first.
                        self.focused_key = None;
                        self.focus_screen = true;
                        commands.push(Command::SearchAgain);
                    }
                    "first-run-app-settings" => commands.push(Command::OpenAppSettings),
                    _ => self.ask(Dialog::PairingHelp),
                }
            }
        }
        y + actions_h
    }

    /// The PCs found so far, under a heading that says whether the search goes on.
    fn first_run_found(
        &mut self,
        ui: &mut Ui,
        visible: &[&Host],
        mut y: f32,
        words: &str,
        searching: bool,
        commands: &mut Vec<Command>,
    ) -> f32 {
        let page = ui.max_rect();
        let head =
            ui.painter()
                .layout_no_wrap(tr("PCs").to_owned(), bold(text::SECTION), *ON_SURFACE);
        let head_size = head.size();
        ui.painter().galley(pos2(page.left(), y), head, *ON_SURFACE);
        // Only say discovery is running while the host list reports it. A stopped one says so where the
        // instructions explain how to restart it.
        if searching || cfg!(target_os = "macos") {
            let left = page.left() + head_size.x + space::M;
            let mut job = egui::text::LayoutJob::simple_singleline(
                words.to_owned(),
                regular(text::BODY),
                *ON_SURFACE_VARIANT,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(page.right() - left);
            let line = ui.painter().layout_job(job);
            let at = pos2(left, y + (head_size.y - line.size().y) / 2.0 + 1.0);
            let ink = *ON_SURFACE_VARIANT;
            message(ui, "first-run-progress", egui::Role::Label, at, line, ink);
        }
        y += FOUND_HEAD;
        let (columns, width) = card::grid(page.width());
        let mut first = true;
        for chunk in visible.chunks(columns) {
            let heads: Vec<card::Head> = chunk
                .iter()
                .map(|host| {
                    let line = pc_line_of(host);
                    let status = self.device_status(host, line.words());
                    let place = host.connect_address();
                    card::Head::new(ui, host, line, &status, Some(place), width)
                })
                .collect();
            let size = vec2(width, card::height(&heads));
            // iPhone Duo held sideways: a card at each side of the fold, none across it.
            let halves = (columns == 2)
                .then(|| super::safe_area::duo_columns(ui.ctx(), page.left(), page.right()))
                .flatten();
            for (n, (host, head)) in chunk.iter().zip(&heads).enumerate() {
                let slot = match halves {
                    Some(halves) => Rect::from_x_y_ranges(halves[n], y..=y + size.y),
                    None => {
                        let x = page.left() + n as f32 * (width + CARD_GAP);
                        Rect::from_min_size(pos2(x, y), size)
                    }
                };
                self.found_card(ui, host, head, slot, first, commands);
                first = false;
            }
            y += size.y + CARD_GAP;
        }
        y - CARD_GAP
    }

    /// Only the first card has a solid ruby action.
    fn found_card(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        head: &card::Head,
        slot: Rect,
        first: bool,
        commands: &mut Vec<Command>,
    ) {
        let ctx = ui.ctx().clone();
        let id = Id::unique(("found-card", host.id));
        let card = ui.interact(slot, id, Sense::CLICK);
        let name = host.display_name();
        let line = pc_line_of(host);
        let status = self.device_status(host, line.words());
        let said = format!("{name}, {status}, {}", host.connect_address());
        card.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, said.clone()));
        let rising = arrive(&ctx, id.with("arrive"));
        let rect = slot.translate(vec2(0.0, RISE * rising));
        let foot = card::Foot::of(rect);
        let action = self.pc_action(host);
        let words = action.words();
        let options = tr("Options");
        let (pair, more) = ui
            .scope(|ui| {
                ui.multiply_opacity((1.0 - rising).clamp(0.0, 1.0));
                let lift = (card.contains_pointer(), card.is_pointer_button_down_on());
                card::paint(ui, rect, host, head, lift);
                let width = pcs::action_width(ui, action, foot.room());
                let pair = card::action_button_as(
                    ui,
                    Rect::from_min_size(foot.start, vec2(width, foot.more.height())),
                    id.with("pair"),
                    action,
                    if first { Tone::Primary } else { Tone::Quiet },
                    &format!("{words}, {name}"),
                    false,
                );
                let dots = Icon::Dots;
                let more = quiet_icon(ui, foot.more, id.with("options"), dots, options, true);
                (pair, more)
            })
            .inner;
        more.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{options}, {name}"))
        });
        if action == pcs::PcAction::Pair {
            pair.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    ui.is_enabled(),
                    trf("Pair with {}", &[&name]),
                )
            });
        }
        // The same PC can change between this layout and the regular cards
        // while its menu is open. Back still belongs to that PC.
        let key = format!("host:{}", host.id);
        // Focus on either control brings the whole card into view.
        let whole = |control: &Response| {
            let mut whole = control.clone();
            whole.rect = slot;
            whole
        };
        self.focus_item(&whole(&pair), &key, first);
        self.focus_item(&whole(&more), &format!("options:{}", host.id), false);
        let pressed = clicked_for(&pair, (action, host.id, &host.record.unique_id));
        let open = pc_card_clicked(&card, host, self.settings.quick_resume);
        if pressed || open {
            // A pointer press on the whole card must come back to this PC too.
            self.focused_key = Some(key.clone());
        }
        if pressed {
            commands.push(action.command(host.id));
        } else if open {
            host_clicked(host, self.settings.quick_resume, commands);
        }
        // Pair holds the focus for its card: its keys, its word, and the options by the card.
        let keys = menu_request_going(ui, &pair, None, words).map(|_| Anchor::Beside(card.rect));
        let asked = menu_request(ui, &card, Some(&more)).or(keys);
        if let Some(anchor) = asked {
            self.open_menu(Dialog::HostOptions { host: host.id }, anchor, key);
        }
        if head.cut() {
            let _ = card.on_hover_text(said);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_still_discovering_with_no_results_settles_into_guidance() {
        use std::time::Duration;
        // Discovering with nothing found settles once the search has run long
        // enough: that is the state in which the macOS Local Network guidance
        // must show even though `discovering` is still true.
        assert!(settled_without_results(true, true, SEARCH_SETTLED_AFTER));
        assert!(settled_without_results(
            true,
            true,
            SEARCH_SETTLED_AFTER + Duration::from_secs(1)
        ));
        // A fresh search is still just searching, however empty.
        assert!(!settled_without_results(true, true, Duration::ZERO));
        assert!(!settled_without_results(
            true,
            true,
            SEARCH_SETTLED_AFTER - Duration::from_secs(1)
        ));
        // Results found, or a search that has stopped, are not this state.
        assert!(!settled_without_results(
            true,
            false,
            SEARCH_SETTLED_AFTER * 2
        ));
        assert!(!settled_without_results(
            false,
            true,
            SEARCH_SETTLED_AFTER * 2
        ));
    }

    #[test]
    fn settle_schedules_repaint_while_searching_empty_even_without_pulse_motion() {
        use std::time::Duration;
        assert_eq!(
            settle_repaint_delay(true, true, true, Duration::from_secs(3)),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            settle_repaint_delay(true, true, true, SEARCH_SETTLED_AFTER),
            None
        );
        assert_eq!(
            settle_repaint_delay(false, true, true, Duration::from_secs(3)),
            None
        );
        assert_eq!(
            settle_repaint_delay(true, false, true, Duration::from_secs(3)),
            None
        );
        assert_eq!(
            settle_repaint_delay(true, true, false, Duration::from_secs(3)),
            None
        );
    }

    /// The button to the system's settings joins the others without covering them, in a phone's width as in
    /// a window's.
    #[test]
    fn the_settings_button_stands_clear_of_the_other_actions() {
        for (width, height) in [(320.0, 700.0), (390.0, 844.0), (1024.0, 700.0)] {
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let settings = |permission| {
                    let actions = first_run_actions(false, true, permission);
                    actions
                        .iter()
                        .position(|a| a.key == "first-run-app-settings")
                };
                assert_eq!(settings(false), None);
                assert!(settings(true).is_some(), "the permission's button");
                let room = ui.max_rect().width();
                let places = rows(ui, &first_run_actions(false, true, true), room);
                for (n, place) in places.iter().enumerate() {
                    assert!(
                        place.left() >= 0.0 && place.right() <= room + 0.5,
                        "{places:?}"
                    );
                    let clear = places[..n]
                        .iter()
                        .all(|other| !other.expand(ACTIONS_GAP - 0.5).intersects(*place));
                    assert!(clear, "{width}: {places:?}");
                }
            });
            output.textures_delta.clear();
        }
    }
}
