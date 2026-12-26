//! Frame generation on the desktop (`docs/designs/42-frame-generation.md`): the refreshes between
//! two pictures of the stream show the newest one moved on.
//!
//! [`FrameGen`] is the part every presenter shares: when ([`timing`]), whether the graphics chip
//! keeps up and which search is used ([`guard`]), and what the person is told. A platform's
//! renderer searches the motion of each picture after its present, and draws at [`FrameGen::draw`].
//! The render loop's calls and what a renderer has to bring are in [`platform`], what is kept from
//! one present to the next in [`presenting`]. With the setting off there is no [`FrameGen`] and
//! nothing here runs.

#[cfg(target_os = "linux")]
mod engine;
pub mod guard;
#[cfg(target_os = "linux")]
mod linux;
pub(super) mod platform;
pub mod presenting;
#[cfg(target_os = "linux")]
pub mod sdl_gpu;
pub mod setting;
pub mod timing;

use nightjar_core::frame_gen::{MAX_SEARCH_EDGE, Method, Search, Trial, repeats};

use super::overlay::Wording;
use crate::strings::{en, tr, trf};
use timing::{Schedule, Screen};

/// A stream has to be without free refreshes for this long before that is said.
const NO_ROOM_US: u64 = 5_000_000;

/// Why frame generation is off although the setting is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    /// The stream's renderer or its kind of picture cannot do it.
    Renderer,
    /// Search, check and draw take too much of a refresh.
    Slow,
    /// No search found the test motion, or all failed since.
    Search,
    /// The screen has no refreshes between the pictures.
    Refreshes,
    /// It rests with a lowest-delay pacing ([`FrameGen::rest`]).
    Pacing,
}

impl Off {
    const fn why(self) -> &'static str {
        match self {
            Self::Renderer => en("it needs the GPU renderer"),
            Self::Slow => en("the graphics chip takes too long for it"),
            Self::Search => en("no motion search works on this graphics chip"),
            Self::Refreshes => en("the screen has no spare refreshes between the stream’s frames"),
            Self::Pacing => en("it needs Balanced frame pacing"),
        }
    }

    /// The notice on the stream.
    pub fn notice(self) -> String {
        trf(
            "Frame generation is off for this stream: {}",
            &[&tr(self.why())],
        )
    }
}

/// What is said when another search than `method` stands in for it.
fn instead(method: Method) -> &'static str {
    if method == Method::Chip {
        en(
            "Frame generation uses Nightjar’s own search: the graphics chip’s own does not work here or takes too long",
        )
    } else {
        en(
            "Frame generation uses the graphics chip’s own search: Nightjar’s own does not work here or takes too long",
        )
    }
}

/// The search in use and the size it searches at.
fn searching(say: Wording, trial: Trial) -> String {
    let search = match trial.search {
        Search::Shader => say.word(en("Nightjar’s own")),
        chip => chip.name(),
    };
    format!("{search}, {}x{}", trial.size.0, trial.size.1)
}

/// A picture of the stream at its first present.
#[derive(Clone, Copy, Debug, Default)]
pub struct Arrival {
    pub number: u32,
    /// When it was made, by the PC's clock.
    pub host_us: u64,
    /// Its size encoded, 0 when not known.
    pub bytes: u32,
    /// Drawn as the held one again ([`FrameGen::expects_again`]).
    pub again: bool,
}

/// Pictures presented.
#[derive(Clone, Copy, Debug, Default)]
struct Shown {
    /// The stream's own, and those of them the PC sent again that were moved on.
    real: u32,
    moved: u32,
    /// Between them: on the screen, where it says so, else presented.
    predicted: u32,
    /// Presented between them.
    made: u32,
}

/// The state of a stream with the setting on.
#[derive(Debug, Default)]
pub struct FrameGen {
    method: Method,
    schedule: Schedule,
    searches: guard::Searches,
    cost: guard::Cost,
    late: guard::Late,
    /// The sizes to search at, for a platform that can go to a smaller one in a stream.
    sizes: Vec<(u32, u32)>,
    /// It is to do so.
    smaller: bool,
    /// The picture whose motion is searched for, until it is there.
    searched: Option<u32>,
    /// The search in use, with the size it searches at.
    search: Option<Trial>,
    off: Option<Off>,
    /// The pacing it rests with, by its name in the settings, and whether that was said.
    rests: Option<&'static str>,
    rest_said: bool,
    /// Said once: it says the same as `off`, or that there is no room.
    notice: Option<Off>,
    /// Another search than the chosen one is in use: still to be said, or said.
    instead: Option<bool>,
    /// The chosen one needs the renderer a new stream gets ([`Self::chip_needs_reconnect`]).
    reconnect: bool,
    /// The stream is one of two in split screen, and that this is without it: still to be said, or said.
    aside: Option<bool>,
    /// Since when there have been pictures without a free refresh; None once there was one.
    crowded_since_us: Option<u64>,
    had_room: bool,
    crowded_said: bool,
    /// Since when none was generated although the screen has the refreshes for it, and how many there
    /// were by then.
    none_since: Option<(u64, u32)>,
    none_said: bool,
    /// The platform generates none for now, and said why.
    asleep: bool,
    /// Presented since the overlay asked, and since the stream began.
    shown: Shown,
    all: Shown,
}

impl FrameGen {
    pub fn new(method: Method) -> Self {
        Self {
            method,
            ..Self::default()
        }
    }

    /// How the motion is to be found, as chosen in the settings.
    pub fn method(&self) -> Method {
        self.method
    }

    /// A search answered the test pictures.
    pub fn tried(&mut self, trial: Trial) {
        self.searches.tried(trial);
    }

    /// All searches were tried: the one to use on a screen with this refresh, else off.
    pub fn choose(&mut self, refresh_us: u64) -> Option<Search> {
        self.choose_at(refresh_us, None)
    }

    fn choose_at(&mut self, refresh_us: u64, fixed: Option<(u32, u32)>) -> Option<Search> {
        self.search = (self.searches).choose(self.time_us(refresh_us), self.method);
        if let (Some(trial), Some(size)) = (&mut self.search, fixed) {
            trial.size = size;
        }
        match self.search {
            Some(Trial { search, size, .. }) => {
                eprintln!(
                    "frame generation: searching with {} at {}x{}",
                    search.name(),
                    size.0,
                    size.1
                );
                if !self.method.wants(search) {
                    self.instead.get_or_insert(true);
                }
            }
            None => self.turn_off(if self.searches.any_right() {
                Off::Slow
            } else {
                Off::Search
            }),
        }
        self.search.map(|trial| trial.search)
    }

    /// The longest edge the search in use was chosen for: the renderers search at that size, which need
    /// not be the last one tried.
    pub fn edge(&self) -> u32 {
        self.search
            .map_or(MAX_SEARCH_EDGE, |trial| trial.size.0.max(trial.size.1))
    }

    /// The search in use, or why there is none.
    pub fn state(&self) -> Result<Option<Search>, Off> {
        match self.off() {
            Some(why) => Err(why),
            None => Ok(self.search.map(|trial| trial.search)),
        }
    }

    fn off(&self) -> Option<Off> {
        self.rests.map(|_| Off::Pacing).or(self.off)
    }

    pub fn on(&self) -> bool {
        self.off().is_none() && self.search.is_some()
    }

    /// Rests while `pacing` is in charge, one that shows every picture at once: nothing is searched or
    /// drawn, and that is said once. None goes on.
    pub fn rest(&mut self, pacing: Option<&'static str>) {
        if self.rests != pacing {
            eprintln!(
                "frame generation {}",
                pacing.map_or("goes on".into(), |name| format!("rests with {name}"))
            );
            self.rests = pacing;
            self.schedule.forget();
        }
    }

    pub fn turn_off(&mut self, why: Off) {
        if self.off.is_none() {
            eprintln!("frame generation is off for this stream: {}", why.why());
            self.off = Some(why);
            self.notice = Some(why);
            self.schedule.forget();
        }
    }

    /// The chip's own search was left out only as the renderer was made before it was chosen: the next
    /// stream has it.
    pub fn chip_needs_reconnect(&mut self, needs: bool) {
        self.reconnect = needs;
    }

    pub fn needs_reconnect(&self) -> bool {
        self.reconnect
    }

    /// What is said of the search in use, which is not the chosen one.
    fn instead(&self) -> &'static str {
        if self.reconnect {
            en(
                "Frame generation uses Nightjar’s own search for now: reconnect for the graphics chip’s own",
            )
        } else {
            instead(self.method)
        }
    }

    /// The search in use failed: the next one that passed the test takes over.
    pub fn search_failed(&mut self, why: &str, refresh_us: u64) -> Option<Search> {
        let Trial {
            search: failed,
            size,
            ..
        } = self.search.take()?;
        eprintln!("frame generation: {} failed: {why}", failed.name());
        self.searches.failed(failed);
        self.schedule.forget();
        // Metal keeps its textures when the shader takes over from VideoToolbox.
        self.choose_at(refresh_us, (failed == Search::VideoToolbox).then_some(size))
    }

    /// What has to be said on the stream, once.
    pub fn take_notice(&mut self) -> Option<String> {
        if let Some(pacing) = self.rests {
            return (!std::mem::replace(&mut self.rest_said, true)).then(|| {
                trf(
                    "Frame generation on this device needs Balanced frame pacing, not {}. You can switch in the stream menu under Picture.",
                    &[&tr(pacing)],
                )
            });
        }
        if let Some(off) = self.notice.take() {
            eprintln!("frame generation: {}", off.why());
            return Some(off.notice());
        }
        if self.instead.as_mut().map(std::mem::take) == Some(true) && self.on() {
            let text = self.instead();
            eprintln!("frame generation: {text}");
            return Some(tr(text).into());
        }
        (self.aside.as_mut().map(std::mem::take) == Some(true))
            .then(|| tr("Frame generation is off in split screen").into())
    }

    /// Whether the picture about to be drawn for the first time is likely the held one again
    /// ([`Schedule::expects_again`]).
    pub fn expects_again(&self, bytes: u32) -> bool {
        self.on() && self.schedule.expects_again(bytes)
    }

    /// A new picture of the stream is presented ([`Schedule::picture`]).
    pub fn picture(&mut self, new: Arrival, now_us: u64, screen: &Screen) {
        self.schedule
            .picture(new.number, new.host_us, now_us, new.bytes, new.again);
        self.watch_for_none(now_us, screen);
        // A game slower than the stream has its repeats moved on, on any screen.
        self.had_room |= self.schedule.repeats();
        if self.had_room || !self.on() {
            return;
        }
        let Some(usual) = self.schedule.usual_us() else {
            return;
        };
        if screen.has_room(usual) {
            self.had_room = true;
        } else if now_us.saturating_sub(*self.crowded_since_us.get_or_insert(now_us)) >= NO_ROOM_US
        {
            // Not off: the game may slow down, or the stream move to a faster screen.
            self.had_room = true;
            if !std::mem::replace(&mut self.crowded_said, true) {
                self.notice = Some(Off::Refreshes);
            }
        }
    }

    /// Nothing is generated for seconds although there is room: something else keeps the refreshes, and
    /// that is in the log once.
    fn watch_for_none(&mut self, now_us: u64, screen: &Screen) {
        let generated = self.all.predicted + self.all.moved;
        let could = self.takes_refreshes(screen);
        let since_us = match self.none_since {
            Some((since_us, then)) if could && then == generated => since_us,
            _ => {
                self.none_since = could.then_some((now_us, generated));
                return;
            }
        };
        if now_us.saturating_sub(since_us) >= NO_ROOM_US
            && !std::mem::replace(&mut self.none_said, true)
        {
            eprintln!(
                "frame generation: no refresh was filled for seconds, although there were some to fill"
            );
        }
    }

    /// The platform generates none for now, and said so itself, or goes on.
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
        allow(dead_code)
    )]
    pub fn sleeps(&mut self, asleep: bool) {
        self.asleep = asleep;
    }

    /// Whether the refreshes between the stream's pictures are its own to fill. Fractional V-Sync, which
    /// would hold each picture back and keep the loop meanwhile, stands aside then.
    pub fn takes_refreshes(&self, screen: &Screen) -> bool {
        self.on()
            && !self.asleep
            && (self.schedule.usual_us()).is_some_and(|usual| screen.has_room(usual))
    }

    /// Whether it may use one of those refreshes for the picture on the screen ([`Schedule::moves_on`]).
    /// Over a view that stands still something else can have them, the desktop's pointer.
    pub fn moves_on(&self, now_us: u64, screen: &Screen) -> bool {
        self.takes_refreshes(screen) && self.schedule.moves_on(now_us)
    }

    /// The display takes the presents in another way than it did: whether there is room is open again.
    pub fn screen_changed(&mut self) {
        self.had_room = false;
        self.crowded_since_us = None;
    }

    /// The search for picture `number` was handed to the GPU: later draws find its motion. Whether the
    /// picture shows anything new is said by [`Self::compared`] when it is known.
    pub fn motion_asked(&mut self, number: u32) {
        self.schedule.ready(number);
    }

    /// The search for picture `number` was handed to the GPU, on a platform that says when it is done
    /// ([`Self::motion_found`]).
    pub fn motion_begun(&mut self, number: u32, now_us: u64) {
        if self.searched.replace(number).is_some() {
            // The one before was not done by the next picture.
            self.motion_late(now_us, true);
        }
    }

    /// The motion of picture `number` is there.
    pub fn motion_found(&mut self, number: u32, now_us: u64, refresh_us: u64) {
        if self
            .searched
            .take_if(|searched| *searched == number)
            .is_some()
        {
            let late = (self.schedule).too_late(number, now_us, self.time_us(refresh_us));
            self.motion_late(now_us, late);
        }
    }

    fn motion_late(&mut self, now_us: u64, late: bool) {
        if self.on() && self.schedule.by_the_screen() && self.late.too_many(now_us, late) {
            self.too_slow();
        }
    }

    /// The graphics chip does not keep up: a smaller size to search at, or off.
    fn too_slow(&mut self) {
        let next = self.search.and_then(|used| {
            let texels = |size: (u32, u32)| size.0 * size.1;
            (self.sizes.iter().copied()).find(|&size| texels(size) < texels(used.size))
        });
        let (Some(size), Some(used)) = (next, self.search.as_mut()) else {
            self.turn_off(Off::Slow);
            return;
        };
        eprintln!(
            "frame generation: not in time at {}x{}, searching at {}x{} from now on",
            used.size.0, used.size.1, size.0, size.1
        );
        used.size = size;
        self.cost = guard::Cost::default();
        self.late = guard::Late::default();
        self.searched = None;
        self.smaller = true;
        self.schedule.forget();
    }

    /// The time a search has: a refresh, or half of the time to the stream's next picture, as there is one
    /// for each of those. The refreshes before its end show the picture as it came. Only where the platform
    /// says when a motion is there: elsewhere a draw waits for it, and the next picture behind that draw.
    fn time_us(&self, refresh_us: u64) -> u64 {
        let known = !self.sizes.is_empty() && self.knows_rate();
        let usual = self.usual_us().filter(|_| known);
        refresh_us.max(usual.unwrap_or(0) / 2)
    }

    /// Whether the last picture's motion is of any use: there are refreshes to fill, or a game slower than
    /// the stream had repeats to be moved on. A search for nothing costs power, and with every refresh in
    /// use it could hold a picture up.
    pub fn worth_searching(&self, screen: &Screen) -> bool {
        self.schedule.repeats()
            || self.schedule.probing()
            || (self.usual_us()).is_none_or(|usual| screen.has_room(usual))
    }

    /// The platform says when a motion is there ([`Self::motion_found`]), and can go on at another of these
    /// sizes ([`Self::take_smaller`]) instead of off.
    pub fn may_search_at(&mut self, sizes: Vec<(u32, u32)>) {
        self.sizes = sizes;
    }

    /// The search to go on with at a smaller size ([`Self::edge`]), once.
    pub fn take_smaller(&mut self) -> Option<Search> {
        std::mem::take(&mut self.smaller).then_some(self.search?.search)
    }

    /// The screen showed picture `number` at `at_us` ([`Schedule::seen`]).
    pub fn seen(&mut self, number: u32, at_us: u64) {
        self.schedule.seen(number, at_us);
    }

    /// The screen refreshes by itself, and not as the pictures come.
    pub fn keeps_grid(&mut self, grid: bool) {
        self.schedule.keeps_grid(grid);
    }

    /// The screen showed so many of the generated pictures.
    pub fn generated_seen(&mut self, count: u32) {
        if self.schedule.is_told() {
            self.shown.predicted += count;
            self.all.predicted += count;
        }
    }

    /// Whether it is known which refresh a present is shown at.
    pub fn by_the_screen(&self) -> bool {
        self.schedule.by_the_screen()
    }

    /// Whether the generated picture presented at `now_us` still makes its refresh; None where that is not
    /// known.
    pub fn makes_it(&self, now_us: u64, screen: &Screen) -> Option<bool> {
        self.schedule.makes_it(now_us, screen)
    }

    /// How picture `number` differs from the held one (`compare`'s two numbers): it is new, or the PC sent
    /// the same again. A repeat's textures are free again ([`frame_gen::repeats`]): the next picture is
    /// searched against the held one.
    pub fn compared(&mut self, number: u32, differ: f32, moved: f32) -> bool {
        let new = repeats::is_new(differ, moved);
        self.schedule.told(number, !new);
        if !self.schedule.goes_on() {
            // A view that stands still has none.
            self.none_since = None;
        }
        new
    }

    /// The picture whose motion the draws have to move on by ([`Schedule::moving`]).
    pub fn moving(&self) -> Option<u32> {
        self.schedule.moving()
    }

    /// The usual time between two pictures of the stream on this screen.
    pub fn usual_us(&self) -> Option<u64> {
        self.schedule.usual_us()
    }

    /// Whether enough pictures came for the time a search has ([`Self::choose`]).
    pub fn knows_rate(&self) -> bool {
        self.schedule.knows_rate()
    }

    /// A picture was not searched, so the next one's motion is not from it.
    pub fn unsearched(&mut self) {
        self.searched = None;
        self.schedule.unsearched();
    }

    /// After a cut in the stream, another size or a lost renderer.
    pub fn forget(&mut self) {
        self.searched = None;
        self.schedule.forget();
    }

    /// The presenter draws the picture together with another stream's (split screen).
    pub fn set_aside(&mut self) {
        self.forget();
        if self.on() {
            self.aside.get_or_insert(true);
        }
    }

    /// When the loop has to ask [`Self::fills`] again.
    pub fn due_us(&self, now_us: u64, screen: &Screen, waiting: Option<u64>) -> Option<u64> {
        self.on()
            .then(|| self.schedule.due_us(now_us, screen, waiting))
            .flatten()
    }

    /// Whether the held picture goes out again now ([`Schedule::fills`]).
    pub fn fills(&self, now_us: u64, screen: &Screen, waiting: Option<u64>) -> bool {
        self.on() && self.schedule.fills(now_us, screen, waiting)
    }

    /// Until when a redraw waits for the next picture ([`Schedule::in_the_way_us`]).
    pub fn in_the_way_us(
        &self,
        now_us: u64,
        done_us: u64,
        screen: &Screen,
        waiting: Option<u64>,
    ) -> Option<u64> {
        self.on()
            .then(|| {
                self.schedule
                    .in_the_way_us(now_us, done_us, screen, waiting)
            })
            .flatten()
    }

    /// Whether the held picture, presented at `now_us`, would look other than the last present did: for
    /// a platform that knows the display's refreshes and decides itself which to fill.
    pub fn moves(&self, now_us: u64, screen: &Screen) -> bool {
        self.on() && self.schedule.moves(now_us, screen)
    }

    /// How far on the draw to be presented now shows its picture: 0 for one of the stream's own,
    /// and while motion cover already moves the picture on (`covered`).
    pub fn draw(&mut self, now_us: u64, screen: &Screen, covered: bool) -> f32 {
        let phase = if self.on() && !covered {
            self.schedule.phase_at(now_us, screen)
        } else {
            0.0
        };
        let goal = self.schedule.is_for_us(now_us, screen);
        self.schedule.drawing(phase, goal);
        phase
    }

    /// The draw went out at `at_us`; `new` for a picture's first present.
    pub fn presented(&mut self, at_us: u64, new: bool) {
        let predicted = self.schedule.presented(at_us);
        let told = self.schedule.is_told();
        for shown in [&mut self.shown, &mut self.all] {
            shown.real += u32::from(new);
            shown.moved += u32::from(predicted && new);
            shown.made += u32::from(predicted && !new);
            // Counted when the screen says so: one that is late is replaced by the next picture.
            shown.predicted += u32::from(predicted && !new && !told);
        }
    }

    /// One picture's search, check and draw took `took_us` on the GPU.
    pub fn cost(&mut self, now_us: u64, took_us: u64, refresh_us: u64) {
        if self.on()
            && self
                .cost
                .too_much(now_us, took_us, self.time_us(refresh_us))
        {
            self.too_slow();
        }
    }

    /// What came of it, for the log at the stream's end.
    pub fn summary(&self) -> String {
        let Shown {
            real,
            moved,
            predicted,
            made,
        } = self.all;
        let cost = self.cost.average_us().unwrap_or(0);
        format!(
            "{predicted} pictures of {made} made between {real} from the PC, {moved} repeats moved on, {cost} us GPU a picture"
        )
    }

    /// The search in use and its size, for the stream menu.
    fn search_shown(&self) -> String {
        match self.search {
            Some(trial) if !self.method.wants(trial.search) => tr(self.instead()).into(),
            Some(trial) => searching(Wording::Shown, trial),
            None => tr("starting").into(),
        }
    }

    /// The statistics overlay's line for the `secs` since the last: for reports, and on the screen.
    pub(super) fn lines(&mut self, secs: f64) -> [String; 2] {
        let shown = std::mem::take(&mut self.shown);
        [Wording::English, Wording::Shown].map(|say| self.line(say, shown, secs))
    }

    fn line(&self, say: Wording, shown: Shown, secs: f64) -> String {
        let trial = match (self.off(), self.search) {
            (Some(why), _) => return say.fill(en("off, {}"), &[&say.word(why.why())]),
            (None, None) => return say.word(en("starting")).to_owned(),
            (None, Some(trial)) => trial,
        };
        if shown.predicted + shown.moved == 0 || secs <= 0.0 {
            return say.word(en("no refreshes to fill")).to_owned();
        }
        let rate = |count: u32| format!("{:.0}", f64::from(count) / secs);
        let cost = self.cost.average_us().map_or_else(String::new, |us| {
            format!(", {:.1} ms GPU", us as f64 / 1000.0)
        });
        let how = format!("{}{cost}", searching(say, trial));
        let (all, real) = (rate(shown.real + shown.predicted), rate(shown.real));
        if shown.moved == 0 {
            return say.fill(
                en("{} fps shown, {} from the PC ({})"),
                &[&all, &real, &how],
            );
        }
        say.fill(
            en("{} fps shown, {} from the PC, {} repeats moved on ({})"),
            &[&all, &real, &rate(shown.moved), &how],
        )
    }
}

#[cfg(test)]
mod shaders;
#[cfg(test)]
mod tests;
