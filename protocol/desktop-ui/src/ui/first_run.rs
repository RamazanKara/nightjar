//! Discovery on first run: what a PC needs to show up here, the scan beside it, and each PC as it is
//! found. Adding a PC by its address or code and the instructions stay in reach the whole time.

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
/// A sentence instead of a heading (macOS explains a permission) is set smaller.
const SENTENCE_CHARS: usize = 60;
/// Under the heading: to one line of advice, or to the steps, which stand a gap apart.
const HEAD_TO_HINT: f32 = 8.0;
const HEAD_TO_STEPS: f32 = space::L;
const STEPS_GAP: f32 = space::M;
/// From a step's number to its words.
const NUMBER_TO_WORDS: f32 = space::M;
/// Under this height a wide window (a phone held sideways, a TV with large text) has no room for the words
/// beside the scan: it gets small, at the end of their heading, and they take the page's width.
const TIGHT: f32 = 460.0;
const TIGHT_STEP: f32 = 36.0;
/// Over the words: where the scan's middle is and where they start, in its steps.
const SCAN_DOWN: f32 = 2.0;
const SCAN_OVER: f32 = SCAN_DOWN + 1.3;
/// The smallest that scan gets where the words need its room.
const LEAST_STEP: f32 = 19.0;
/// Over the actions, and between two of them, which each keep a ring of their own.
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
/// How long a search with nothing found is given before it counts as settled (matching Android's
/// `FirstRunWords.SETTLED_MS`): while the browse runs `discovering` stands, so elapsed time is
/// the only settle signal there is.
const SEARCH_SETTLED_AFTER: std::time::Duration = std::time::Duration::from_secs(8);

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

/// The button to the system's page with the Local Network permission.
pub(super) const OPEN_APP_SETTINGS: &str = en("Open system settings");

/// Where the PC's app comes from: set off in the words, since it has to be typed on the PC.
const SITE: &str = "rubylight.de";

/// One paragraph under the page's heading, with its number where it is a step.
struct Line {
    number: Option<usize>,
    words: &'static str,
    ink: Color32,
}

impl Line {
    fn advice(words: &'static str) -> Self {
        Self {
            number: None,
            words,
            ink: *ON_SURFACE_VARIANT,
        }
    }

    /// In rows about as long as each other, so no last word stands on a row of its own.
    fn lay(&self, ui: &Ui, width: f32) -> Arc<egui::Galley> {
        let set = |rows, width| self.set(ui, rows, width);
        stage::balanced(ui, self.words, usize::MAX, width, set)
    }

    fn set(&self, ui: &Ui, rows: usize, width: f32) -> Arc<egui::Galley> {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = width;
        job.wrap.max_rows = rows;
        let mut push = |words: &str, font, color| {
            let format = egui::TextFormat {
                font_id: font,
                color,
                ..Default::default()
            };
            job.append(words, 0.0, format);
        };
        match self.words.split_once(SITE) {
            Some((before, after)) => {
                push(before, regular(text::BODY), self.ink);
                push(SITE, semibold(text::BODY), *ON_SURFACE);
                push(after, regular(text::BODY), self.ink);
            }
            None => push(self.words, regular(text::BODY), self.ink),
        }
        ui.painter().layout_job(job)
    }
}

/// A line where it stands: its number's circle and its words, from the top of the lines.
struct Laid {
    number: Option<(usize, Rect)>,
    at: Vec2,
    words: Arc<egui::Galley>,
    ink: Color32,
}

/// The lines under each other, and their height with the gap over them. A step's number stands beside
/// the middle of its first row.
fn lay_lines(ui: &Ui, lines: &[Line], plan: &Plan) -> (Vec<Laid>, f32) {
    let mut y = 0.0;
    let mut laid = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        y += match (n, line.number) {
            (0, None) => HEAD_TO_HINT,
            (0, Some(_)) => HEAD_TO_STEPS,
            _ => plan.steps_gap,
        };
        let left = line.number.map_or(0.0, |_| help::NUMBER + NUMBER_TO_WORDS);
        let words = line.lay(ui, plan.width - left);
        let row = words.rows.first().map_or(0.0, |row| row.height());
        let down = line
            .number
            .map_or(0.0, |_| ((help::NUMBER - row) / 2.0).max(0.0));
        let number = line.number.map(|number| {
            let top = y + ((row - help::NUMBER) / 2.0).max(0.0);
            (
                number,
                Rect::from_min_size(pos2(0.0, top), Vec2::splat(help::NUMBER)),
            )
        });
        let height = (down + words.size().y).max(number.map_or(0.0, |(_, rect)| rect.bottom() - y));
        laid.push(Laid {
            number,
            at: vec2(left, y + down),
            words,
            ink: line.ink,
        });
        y += height;
    }
    (laid, y)
}

/// Where the page's parts go in this window, before anything is scrolled.
struct Plan {
    scan: Place,
    /// Where the words start, and the widest they and their heading get.
    left: f32,
    width: f32,
    heading: f32,
    /// The room for the actions beside each other, which may run past the words up to the scan's bird.
    across: f32,
    /// Between two steps, and from the words to the actions.
    steps_gap: f32,
    to_actions: f32,
    /// The words end here with their actions, unless they need more room under `top`.
    foot: f32,
    top: f32,
    /// How far the words may move up where they need more room than that: the scan over them gives way.
    spare: f32,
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
                pos2(page.center().x, top + SCAN_DOWN * step)
            };
            let foot = if low { top } else { top + SCAN_OVER * step };
            return Self {
                scan: Place { center, step },
                left: page.left(),
                width: page.width().min(WORDS_MOST),
                heading: page.width().min(WORDS_MOST),
                across: page.width(),
                steps_gap: STEPS_GAP,
                to_actions: WORDS_TO_ACTIONS,
                foot,
                top: foot,
                spare: if low {
                    0.0
                } else {
                    SCAN_OVER * (step - LEAST_STEP)
                },
            };
        }
        if height < TIGHT {
            let step = TIGHT_STEP;
            let center = pos2(page.right() - step, top + 0.7 * step);
            return Self {
                scan: Place { center, step },
                left: page.left(),
                width: page.width(),
                heading: center.x - step - space::M - page.left(),
                across: page.width(),
                steps_gap: space::S,
                to_actions: space::L,
                foot: top,
                top,
                spare: 0.0,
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
        let across = words.max(bird - page.left());
        // Without height to give away the words run on up to the bird, so the actions stay in sight.
        let width = if form.is_low() {
            across.min(WORDS_MOST)
        } else {
            words
        };
        Self {
            scan,
            left: page.left(),
            width,
            heading: width,
            across,
            steps_gap: STEPS_GAP,
            to_actions: WORDS_TO_ACTIONS,
            foot: screen.top() + foot,
            top,
            spare: 0.0,
        }
    }

    /// The scan over the words gets smaller where words so high would not end over `end`.
    fn make_room(&mut self, words: f32, end: f32) {
        let up = (self.top + words - end).clamp(0.0, self.spare);
        let step = up / SCAN_OVER;
        self.scan.step -= step;
        self.scan.center.y -= SCAN_DOWN * step;
        self.top -= up;
        self.foot -= up;
        self.spare -= up;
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
/// phone those that do not all fit beside each other take the page's width: the solid one and those
/// with long words a row of their own, two others half a row each.
pub(super) fn rows(ui: &Ui, actions: &[Action], room: f32) -> Vec<Rect> {
    let mut at = Pos2::ZERO;
    let gaps = ACTIONS_GAP * actions.len().saturating_sub(1) as f32;
    let asked: f32 = actions.iter().map(|a| a.face().width(ui)).sum();
    if Form::of(ui.ctx()) == Form::Phone && asked + gaps > room {
        let half = ((room - ACTIONS_GAP) / 2.0).floor();
        let shares = |a: &Action| a.tone != Tone::Primary && a.face().width(ui) <= half;
        let mut places = Vec::new();
        let mut rest = actions;
        while let [first, more @ ..] = rest {
            let two = shares(first) && more.first().is_some_and(shares);
            let width = if two { half } else { room };
            places.push(Rect::from_min_size(at, vec2(width, first.size.height)));
            rest = more;
            if two {
                let beside = pos2(room - half, at.y);
                places.push(Rect::from_min_size(beside, vec2(half, more[0].size.height)));
                rest = &more[1..];
            }
            at.y += first.size.height + ACTIONS_GAP;
        }
        return places;
    }
    actions
        .iter()
        .map(|action| {
            let size = vec2(action.face().width(ui).min(room), action.size.height);
            if at.x > 0.0 && at.x + size.x > room {
                at = pos2(0.0, at.y + action.size.height + ACTIONS_GAP);
                // Without a fill it has its words on the edge the others start at.
                if action.tone == Tone::Bare {
                    at.x -= action.size.pad;
                }
            }
            let rect = Rect::from_min_size(at, size);
            at.x = rect.right() + ACTIONS_GAP;
            rect
        })
        .collect()
}

/// Scan the code the PC shows, where this device has a `camera`, or add the PC by its address; search
/// again once the search has ended, open the system's page with a missing permission, or open
/// instructions in Nightjar. The first steps down once there is a PC to pair with.
fn first_run_actions(found: bool, retry: bool, permission: bool, camera: bool) -> Vec<Action> {
    let scan = (camera && !found).then(|| Action {
        count: None,
        icon: Some(Icon::Camera),
        words: tr("Scan QR code"),
        tone: Tone::Primary,
        size: Size::PLAY,
        id: Id::unique(SCAN),
        key: SCAN,
    });
    let (id, tone, size) = if found || scan.is_some() {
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
    [scan, Some(add), again, settings, Some(help)]
        .into_iter()
        .flatten()
        .collect()
}

/// The page's first button on a device with a camera.
const SCAN: &str = "first-run-scan";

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
        let mut plan = Plan::new(ui, card.is_some());
        let (words, searching) = self.search_words(view, elapsed);
        let words = words.to_owned();
        let visible = self.visible_devices(view.hosts);
        let scan = if searching && !found {
            Scan::Running
        } else {
            Scan::Still {
                found: visible.len(),
            }
        };
        // The rings run to the window's edge, under the bar and the button hints, and behind the words, which
        // have their room first.
        let behind = ui.painter().with_clip_rect(ctx.content_rect());
        let rings = behind.add(egui::Shape::Noop);
        let mut y = self.first_run_words(ui, view, &mut plan, &words, searching, commands);
        let place = Place {
            center: plan.scan.center - vec2(0.0, self.page_scrolled),
            ..plan.scan
        };
        let mut out = Vec::new();
        radar::paint(&ctx, &mut out, place, scan);
        behind.set(rings, egui::Shape::Vec(out));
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
        } else if (self.network.offline && !self.found_shown)
            || settled_without_results(
                view.hosts.discovering,
                view.hosts.list.is_empty(),
                search_elapsed,
            )
        {
            (tr("No PC found yet"), false)
        } else if view.hosts.discovering {
            (tr("Searching for PCs…"), true)
        } else if cfg!(target_os = "macos") {
            // Without the Local Network permission the search may not start at all: name the pane
            // instead of a dead end. Add PC is the way on by hand meanwhile.
            (
                tr(
                    "Can’t search this network for PCs. On macOS, allow Nightjar in System Settings › Privacy & Security › Local Network, then search again — or use Add PC.",
                ),
                false,
            )
        } else {
            (tr("Can’t search this network for PCs"), false)
        }
    }

    /// Why no PC can show up while it stays like this, where the device knows it itself. Only a phone
    /// or tablet is asked for mobile data: a computer may have it beside its own network.
    fn network_trouble(&self) -> Option<&'static str> {
        if self.network.offline {
            Some(tr(
                "This device isn’t on a network. Connect it to the same router as the PC, by cable or Wi-Fi.",
            ))
        } else if self.ios && self.network.cellular {
            Some(tr(
                "This device is on mobile data only. Connect it to the Wi-Fi of the router your PC uses.",
            ))
        } else {
            None
        }
    }

    /// What to do next, under what the search does: the way to a first PC in three steps, from the
    /// first second on, so whoever has nothing on the PC yet does not wait for the search.
    fn first_run_lines(&self, view: &View<'_>, searching: bool) -> Vec<Line> {
        if self.found_shown {
            return vec![Line::advice(tr(
                "Select Pair. You then enter a PIN on the PC, just this once.",
            ))];
        }
        if !self.identity_ready || self.identity_error.is_some() {
            return Vec::new();
        }
        if !view.hosts.discovering && !self.network.offline {
            return vec![Line::advice(tr(
                "Not seen on this network? Check both devices are on the same network, or add the PC by address.",
            ))];
        }
        let router = match self.network_trouble() {
            Some(trouble) => (trouble, *WARN),
            None => (
                tr("Connect the PC and this device to the same router, by cable or Wi-Fi."),
                *ON_SURFACE_VARIANT,
            ),
        };
        let comes = if self.ios {
            tr("Your PC appears here by itself. Or scan the QR code it shows.")
        } else {
            tr("Your PC appears here by itself.")
        };
        let mut lines: Vec<Line> = [
            (tr(GET_THE_APP), *ON_SURFACE_VARIANT),
            router,
            (comes, *ON_SURFACE_VARIANT),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, (words, ink))| Line {
            number: Some(n + 1),
            words,
            ink,
        })
        .collect();
        // macOS and iOS never say that Local Network was refused: the search only stays empty, and an
        // address typed by hand needs the same permission.
        if !searching && self.network_trouble().is_none() && crate::device::HAS_APP_SETTINGS {
            lines.push(Line::advice(tr(
                "Still nothing? Allow Nightjar under Privacy & Security › Local Network in the system settings.",
            )));
        }
        lines
    }

    /// The heading, the next step and the actions; where they end.
    fn first_run_words(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        plan: &mut Plan,
        words: &str,
        searching: bool,
        commands: &mut Vec<Command>,
    ) -> f32 {
        let (key, heading) = if self.found_shown {
            ("first-run-title", tr("Choose your PC"))
        } else {
            ("first-run-progress", words)
        };
        let sentence = heading.chars().count() > SENTENCE_CHARS;
        let mut head = if sentence {
            let font = bold(text::TITLE);
            ui.painter()
                .layout(heading.to_owned(), font, *ON_SURFACE, plan.heading)
        } else {
            stage::title(ui, heading, plan.heading)
        };
        let lines = self.first_run_lines(view, searching);
        let (lines, lines_h) = lay_lines(ui, &lines, plan);
        // A search that could not start (its port held) or found nothing can start over: after allowing
        // Nightjar on the network, or after starting the PC's streaming app. Without a network it starts
        // by itself once there is one.
        let retry = !searching
            && !self.network.offline
            && self.identity_ready
            && self.identity_error.is_none();
        // Where the words ask for a permission, the system's page for it is one press away.
        let permission = crate::device::HAS_APP_SETTINGS
            && retry
            && !self.found_shown
            && self.network_trouble().is_none();
        let mut actions = first_run_actions(self.found_shown, retry, permission, self.ios);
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
        let rest = lines_h + plan.to_actions + actions_h;
        let end = frame::page_rect(ui.ctx()).bottom() - ACTIONS_GAP;
        // In a low window the heading gets smaller before a step or an action is out of sight.
        if !sentence && plan.top - plan.spare + head.size().y + rest > end {
            head = stage::small_title(ui, heading, plan.heading);
        }
        let height = head.size().y + rest;
        if !self.found_shown {
            plan.make_room(height, end);
        }
        let mut y = (plan.foot - height).max(plan.top) - self.page_scrolled;
        let head_h = head.size().y;
        let at = pos2(plan.left, y);
        message(ui, key, egui::Role::Heading, at, head, *ON_SURFACE);
        y += head_h;
        for (n, line) in lines.into_iter().enumerate() {
            let top = vec2(plan.left, y);
            if let Some((number, circle)) = line.number {
                help::number(ui, circle.translate(top), number);
            }
            let key = [
                "first-run-hint",
                "first-run-2",
                "first-run-3",
                "first-run-4",
            ][n];
            let at = (top + line.at).to_pos2();
            message(ui, key, egui::Role::Label, at, line.words, line.ink);
        }
        y += lines_h + plan.to_actions;
        let first_key = if actions[0].key == SCAN {
            SCAN
        } else {
            "first-run-add"
        };
        for (action, place) in actions.iter().zip(places) {
            let rect = place.translate(vec2(plan.left, y));
            let response = button_in(ui, rect, action.id, action.face(), true);
            let first = (action.key == first_key && !self.found_shown)
                || (action.key == "show-hidden-devices" && hidden == view.hosts.list.len());
            self.focus_item(&response, action.key, first);
            if response.clicked() {
                self.focused_key = Some(action.key.to_owned());
                match action.key {
                    SCAN => commands.push(Command::ScanQr),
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
            Some(Duration::from_secs(5))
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
                    let actions = first_run_actions(false, true, permission, true);
                    actions
                        .iter()
                        .position(|a| a.key == "first-run-app-settings")
                };
                assert_eq!(settings(false), None);
                assert!(settings(true).is_some(), "the permission's button");
                let room = ui.max_rect().width();
                let places = rows(ui, &first_run_actions(false, true, true, true), room);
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

    /// Whatever starts a row beside the scan stands on the words' edge: a button with its fill, and the
    /// help, which has none, with its words.
    #[test]
    fn every_row_of_actions_starts_at_one_edge() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024.0, 700.0))),
            ..Default::default()
        };
        let mut alone = 0;
        let mut output = ctx.run_ui(input, |ui| {
            for room in (300..900).step_by(20) {
                let actions = first_run_actions(false, true, true, true);
                let places = rows(ui, &actions, room as f32);
                let mut above = f32::NEG_INFINITY;
                for (action, place) in actions.iter().zip(&places) {
                    if place.top() > above {
                        let bare = action.tone == Tone::Bare;
                        let edge = if bare { action.size.pad } else { 0.0 };
                        assert_eq!(place.left() + edge, 0.0, "{room}: {places:?}");
                        alone += usize::from(bare);
                    }
                    above = place.top();
                }
            }
        });
        output.textures_delta.clear();
        assert!(alone > 0, "the help starts a row in some of these widths");
    }
}
