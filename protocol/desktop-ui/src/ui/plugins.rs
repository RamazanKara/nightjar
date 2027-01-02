//! Launcher-owned look selection, author preview and the two recovery paths. Only the
//! launcher drives this state. A running game keeps its precomputed drawing resources.

use super::launch_scene::front::keeps_stage;
use super::*;
use crate::{config::Store, strings::Lang, theme::plugin as paint};
use nightjar_desktop_config::plugin_text as words;
use nightjar_policy::plugin::{self as p, Event, Form, Reason};
use std::path::PathBuf;
use std::time::{Duration, Instant};

mod author;
mod background;
mod catalog;
mod trial;
use author::Author;
pub use trial::hold_settings_key;

#[derive(Default)]
pub(super) struct Plugins {
    pub(super) catalog: catalog::Catalogue,
    store: Option<Store>,
    state: p::State,
    start: Option<Instant>,
    pending: Option<p::Notice>,
    key: Option<Key>,
    pub(super) look: Option<Box<p::Look>>,
    pub(super) prepared: Option<paint::Prepared>,
    pub(super) background: Option<TextureHandle>,
    author: Option<Author>,
    view: Option<crate::config::PluginView>,
    edited: bool,
    secondary: bool,
    deferred: bool,
    lock_error: Option<String>,
    save_error: Option<String>,
    bar: trial::Bar,
    reserved: bool,
    reader: bool,
    paused: bool,
    backgrounded: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    form: Form,
    language: Lang,
    base: Look,
    still: bool,
    muted: bool,
}

impl Key {
    fn options(self, library: Option<p::Library>) -> p::Options {
        p::Options {
            form: self.form,
            language: code(self.language).into(),
            day: self.base == Look::Day,
            oled: self.base == Look::Oled,
            high_contrast: self.base == Look::HighContrast,
            reduced_motion: self.still,
            muted: self.muted,
            library,
        }
    }
}

fn code(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "en",
        Lang::De => "de",
        Lang::Es => "es",
        Lang::Fr => "fr",
        Lang::It => "it",
        Lang::Ja => "ja",
        Lang::Ko => "ko",
        Lang::Pl => "pl",
        Lang::PtBr => "pt-BR",
        Lang::Ru => "ru",
        Lang::Tr => "tr",
        Lang::Uk => "uk",
        Lang::Vi => "vi",
        Lang::ZhHans => "zh-Hans",
        Lang::ZhHant => "zh-Hant",
    }
}

fn form(ctx: &egui::Context, ios: bool) -> Form {
    match frame::Form::of(ctx) {
        frame::Form::Tv => Form::Tv,
        frame::Form::Phone => Form::Phone,
        frame::Form::Handheld if ios => Form::Phone,
        _ if ios => Form::Tablet,
        _ => Form::Desktop,
    }
}

const STORE_BUILD: bool = cfg!(any(target_os = "ios", target_os = "tvos"));
pub(super) const TITLE: &str = if STORE_BUILD {
    words::LOOKS
} else {
    words::TITLE
};

fn notice(n: &p::Notice) -> String {
    let key = match n.reason {
        Reason::TooLarge => words::TOO_LARGE,
        Reason::Invalid => words::INVALID,
        Reason::Format | Reason::Needs => words::NEEDS,
        Reason::Missing if STORE_BUILD => words::MISSING_LOOKS,
        Reason::Missing => words::MISSING,
        Reason::Crashes if STORE_BUILD => words::CRASHES_LOOKS,
        Reason::Crashes => words::CRASHES,
    };
    trf(key, &[&n.name])
}

impl Plugins {
    pub(super) fn renderer_changed(&mut self) {
        self.catalog = Default::default();
        self.key = None;
        self.background = None;
    }

    fn now(&self) -> u64 {
        self.start
            .map_or(0, |time| time.elapsed().as_millis() as u64)
    }

    pub(super) fn change(&mut self, event: Event) {
        let start = matches!(event, Event::Start);
        let keep = matches!(event, Event::Keep);
        let saved = self.state.saved.clone();
        let switching = matches!(
            event,
            Event::Use { .. } | Event::Try { .. } | Event::Back | Event::Own
        );
        let guard = self.state.guard.clone();
        if let Some(n) = self.state.apply(event, self.now(), self.reader) {
            self.pending = Some(n);
        }
        self.key = None;
        if switching {
            self.view = None;
            self.edited = false;
        }
        let changed = saved != self.state.saved;
        if changed && let Some(error) = &self.lock_error {
            self.state = p::State::default();
            self.save_error = Some(error.clone());
            self.view = None;
            self.edited = false;
            return;
        }
        if self.secondary {
            self.state.guard = p::Guard::default();
        }
        let g = &self.state.guard;
        let marker = !self.secondary
            && (start
                || guard.id != g.id
                || guard.failures != g.failures
                || guard.started_ms != g.started_ms);
        if (changed || marker)
            && let Some(store) = &self.store
        {
            let result = if self.secondary {
                store.save_plugin_choice(&self.state.saved)
            } else if changed {
                store.save_plugin_state(&self.state)
            } else {
                store.save_plugin_guard(g)
            };
            if let Err(e) = result {
                self.save_error = Some(e.to_string());
                if self.state.guard.started_ms.is_some() {
                    self.state = p::State::default();
                    self.view = None;
                }
                return;
            }
        }
        if keep && self.edited && self.state.trial.is_none() {
            self.persist_view();
        }
    }

    fn tick(&mut self, ctx: &egui::Context, reader: bool, pad: bool) {
        self.reader = reader;
        let now = self.now();
        let trying = self.state.trial.is_some();
        if let Some(started) = self.state.guard.started_ms {
            let wait = (started + p::START_MS).saturating_sub(now);
            if wait == 0 {
                self.change(Event::Healthy);
            } else {
                ctx.request_repaint_after(Duration::from_millis(wait));
            }
        }
        if self.state.trial.is_some() {
            if pad || ctx.input(|i| !i.events.is_empty()) {
                self.state.apply(Event::Input, now, reader);
                if self.state.trial.is_none() {
                    self.key = None;
                    self.bar = trial::Bar::default();
                }
            }
            if !reader && let Some(trial) = &self.state.trial {
                let wait = (trial.last_input_ms + p::TRIAL_MS).saturating_sub(now);
                if wait == 0 {
                    self.state.apply(Event::Tick, now, false);
                    self.key = None;
                    self.bar = trial::Bar::default();
                } else {
                    ctx.request_repaint_after(Duration::from_millis(wait));
                }
            }
        }
        if trying && self.state.trial.is_none() {
            self.view = None;
            self.edited = false;
        }
    }

    fn resolve(&self, options: &p::Options) -> Result<Option<p::Look>, Reason> {
        if let Some(author) = &self.author {
            let Some(bytes) = &author.bytes else {
                return Ok(None);
            };
            return p::read(bytes.as_deref().map_err(|e| *e)?)?
                .resolve("", options)
                .map(Some);
        }
        if self.state.active().id.is_empty() {
            return Ok(None);
        }
        p::resolve(self.state.active(), options)
    }
}

impl Launcher {
    /// Called once in the main window, after a possible backup restore and before first paint.
    /// No policy or catalogue call on the ordinary, never-customised path.
    pub fn start_plugins(&mut self, store: &Store, own: bool, folder: Option<PathBuf>) {
        self.load_plugins(store, own, folder, true, false);
    }

    /// The window lock was unavailable. Trials still work in memory, but do
    /// not claim to save a choice whose crash guard cannot be maintained.
    pub fn plugin_lock_failed(&mut self, error: &std::io::Error) {
        self.plugins.lock_error = Some(error.to_string());
    }

    /// Direct game starts defer the marker until control returns to the launcher.
    /// Additional windows share saved choices but never consume or end the first window's guard.
    pub fn load_plugins(
        &mut self,
        store: &Store,
        own: bool,
        folder: Option<PathBuf>,
        primary: bool,
        direct: bool,
    ) {
        let plugins = &mut self.plugins;
        plugins.state = store.plugin_state();
        plugins.secondary = !primary || store.is_read_only();
        plugins.deferred = primary && direct && !store.is_read_only();
        plugins.view = None;
        plugins.edited = false;
        plugins.key = None;
        if !store.is_read_only() {
            plugins.store = Some(store.clone());
        }
        if own {
            plugins.change(Event::Own);
        } else if let Some(folder) = folder {
            plugins.author = Some(Author::new(folder.join("plugin.json")));
        } else if !plugins.state.saved.id.is_empty() && !plugins.secondary && !plugins.deferred {
            plugins.start = Some(Instant::now());
            plugins.change(Event::Start);
        } else {
            plugins.state.guard = p::Guard::default();
        }
    }

    pub fn returned_to_launcher(&mut self) {
        let p = &mut self.plugins;
        if std::mem::take(&mut p.deferred) && !p.state.saved.id.is_empty() {
            if let Some(store) = &p.store {
                p.state = store.plugin_state();
            }
            p.start = Some(Instant::now());
            p.paused = false;
            p.change(Event::Start);
        }
    }

    /// Idempotent across the OS's will/did pair. The next *launcher* paint,
    /// after a stream or a suspension, starts a new minute for the saved look.
    pub fn finish_plugins(&mut self) {
        let p = &mut self.plugins;
        if p.author.is_none() && (!p.state.saved.id.is_empty() || p.state.trial.is_some()) {
            p.paused = true;
            if p.state.guard.started_ms.is_some() {
                p.change(Event::Exit);
            }
        }
    }

    #[cfg(feature = "test-support")]
    pub fn plugins_backgrounded(&self) -> bool {
        self.plugins.backgrounded
    }

    pub fn plugin_background(&mut self, background: bool) {
        self.plugins.backgrounded = background;
        if background {
            self.finish_plugins();
        }
    }

    pub(super) fn sync_plugin(
        &mut self,
        ui: &Ui,
        base: Look,
        still: bool,
        lang: Lang,
    ) -> (Look, bool) {
        let ctx = ui.ctx();
        let plugins = &mut self.plugins;
        if plugins.look.is_none()
            && plugins.author.is_none()
            && plugins.state.saved.id.is_empty()
            && plugins.state.trial.is_none()
            && plugins.pending.is_none()
            && plugins.save_error.is_none()
        {
            return (base, still);
        }
        if plugins.paused && !plugins.backgrounded {
            plugins.paused = false;
            let trial = plugins.state.trial.take();
            if !plugins.secondary && !plugins.deferred && !plugins.state.saved.id.is_empty() {
                plugins.change(Event::Start);
            }
            if plugins.pending.is_none()
                && let Some(mut t) = trial
            {
                t.last_input_ms = plugins.now();
                plugins.state.trial = Some(t);
                plugins.key = None;
            }
        }
        if plugins.backgrounded {
            return (base, still);
        }
        plugins.tick(
            ctx,
            ctx.accesskit_node_builder(ui.unique_id(), |_| ()).is_some(),
            self.pad_pressed,
        );
        if plugins.author.as_mut().is_some_and(|a| a.refresh(ctx)) {
            plugins.key = None;
        }
        let key = Key {
            form: form(ctx, self.ios),
            language: lang,
            base,
            still,
            muted: !self.settings.ui_sounds,
        };
        let changed = plugins.key != Some(key);
        if changed {
            let id = &plugins.state.active().id;
            if plugins.view.is_none() && plugins.author.is_none() && !id.is_empty() {
                plugins.view = plugins
                    .store
                    .as_ref()
                    .and_then(|store| store.plugin_view(id));
            }
            let library = plugins.view.map(|v| match v.layout {
                HomeLayout::Rows => p::Library::Rows,
                HomeLayout::List => p::Library::List,
                HomeLayout::Grid => p::Library::Grid,
            });
            plugins.key = Some(key);
            let kept = keeps_stage(plugins.look.as_deref());
            plugins.look = match plugins.resolve(&key.options(library)) {
                Ok(look) => look.map(Box::new),
                Err(reason) => {
                    let name = plugins.author.as_ref().map_or_else(
                        || {
                            if plugins.state.saved.name.is_empty() {
                                plugins.state.saved.id.clone()
                            } else {
                                plugins.state.saved.name.clone()
                            }
                        },
                        |a| a.path.display().to_string(),
                    );
                    plugins.pending = Some(p::Notice { reason, name });
                    if plugins.author.is_none() {
                        plugins.change(Event::Own);
                    }
                    None
                }
            };
            if kept && !keeps_stage(plugins.look.as_deref()) {
                super::release_stage_art(ctx);
                crate::hosts_model::let_wide_go(ctx);
            }
            plugins.prepared = plugins.look.as_deref().map(|look| {
                let night = if look.day {
                    let mut options = key.options(library);
                    options.day = false;
                    plugins
                        .resolve(&options)
                        .ok()
                        .flatten()
                        .and_then(|l| l.colors)
                } else {
                    look.colors
                };
                paint::Prepared::new(look, night)
            });
            plugins.background = plugins
                .look
                .as_deref()
                .and_then(|l| background::make(ctx, l));
            self.look = None;
            ctx.data_mut(|d| d.remove::<Lang>(crate::theme::fonts_key()));
        }
        paint::set(plugins.prepared);
        let mut message = plugins.pending.take().map(|n| notice(&n));
        if let Some(error) = plugins.save_error.take() {
            message = Some(trf("The settings were not saved: {}", &[&error]));
        }
        let mut effective = (base, still);
        if let Some(look) = &plugins.look {
            if !look.day && base == Look::Day {
                effective.0 = Look::Night;
            }
            effective.1 |= look.parts.motion == p::Motion::None;
            if changed && plugins.author.is_some() {
                let corrections = look
                    .corrections
                    .iter()
                    .map(|c| {
                        let hex = |v: p::Rgb| format!("#{:06X}", v.0);
                        trf(words::CORRECTION, &[&c.field, &hex(c.from), &hex(c.to)])
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if !corrections.is_empty() {
                    eprintln!("{corrections}");
                    message = Some(corrections);
                }
            }
        }
        if let Some(text) = message {
            self.toast(text);
        }
        effective
    }
}

impl Launcher {
    pub(super) fn home_view(&self) -> crate::config::PluginView {
        use crate::config::{HomeSort, PluginView};
        if let Some(look) = &self.plugins.look {
            // The one row under a page of artwork starts with the game that page shows.
            let (sort, order) = if look.parts.art_is_page() {
                (HomeSort::LastPlayed, HomeOrder::Descending)
            } else {
                Default::default()
            };
            return self.plugins.view.unwrap_or_else(|| PluginView {
                layout: match look.parts.home.library {
                    // Under a stage in the middle all games are a grid here. Android's are what the file says of the library.
                    p::Library::Rows
                        if look.parts.home.stage == p::Stage::Center
                            && look.parts.home.rows.contains(&p::Row::All) =>
                    {
                        HomeLayout::Grid
                    }
                    p::Library::Rows => HomeLayout::Rows,
                    p::Library::List => HomeLayout::List,
                    p::Library::Grid => HomeLayout::Grid,
                },
                group: if look.parts.home.rows.contains(&p::Row::Stores) {
                    HomeGroup::Store
                } else {
                    HomeGroup::None
                },
                sort,
                order,
                ..PluginView::default()
            });
        }
        let s = &self.settings;
        PluginView {
            layout: s.home_layout,
            group: s.home_group,
            sort: s.home_sort,
            order: s.home_order,
            size: s.home_card_size,
        }
    }

    pub(super) fn home_layout(&self) -> HomeLayout {
        self.home_view().layout
    }

    pub(super) fn home_sort(&self) -> console::Sort {
        let v = self.home_view();
        console::Sort {
            by: v.sort,
            order: v.order,
        }
    }

    pub(super) fn change_view(
        &mut self,
        view: crate::config::PluginView,
        commands: &mut Vec<Command>,
    ) {
        if self.plugins.look.is_none() {
            let s = &mut self.settings;
            s.home_layout = view.layout;
            s.home_group = view.group;
            s.home_sort = view.sort;
            s.home_order = view.order;
            s.home_card_size = view.size;
            commands.push(Command::SaveSettings);
            return;
        }
        self.plugins.view = Some(view);
        self.plugins.edited = true;
        if !self.trial_active() {
            self.plugins.persist_view();
        }
    }
}

impl Plugins {
    pub(super) fn background_uv(&self, game: bool) -> Rect {
        let floor = self
            .look
            .as_ref()
            .is_some_and(|l| l.parts.background.kind == p::Background::Floor);
        if floor {
            let y = if game { 0.5 } else { 0. };
            Rect::from_min_max(pos2(0., y + 0.001), pos2(1., y + 0.499))
        } else {
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.))
        }
    }

    fn persist_view(&mut self) {
        self.edited = false;
        if self.author.is_none()
            && let (Some(store), Some(view)) = (&self.store, self.view)
            && !self.state.saved.id.is_empty()
            && let Err(e) = store.save_plugin_view(&self.state.saved.id, view)
        {
            self.save_error = Some(e.to_string());
        }
    }
}

#[cfg(test)]
impl Plugins {
    pub(super) fn elapse(&mut self, seconds: u64) {
        if let Some(start) = &mut self.start {
            *start -= Duration::from_secs(seconds);
        }
    }

    pub(super) fn preview(&mut self, path: PathBuf) {
        // What it shows is there in the first frame.
        let mut author = Author::new(path);
        author.read_now();
        self.author = Some(author);
    }
}
