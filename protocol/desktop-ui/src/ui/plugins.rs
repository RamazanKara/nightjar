//! Launcher-owned look selection, author preview and the two recovery paths. Only the
//! launcher drives this state. A running game keeps its precomputed drawing resources.

use super::*;
use crate::{config::Store, strings::Lang, theme::plugin as paint};
use nightjar_desktop_config::plugin_text as words;
use nightjar_policy::plugin::{self as p, Event, Form, Reason};
use std::path::PathBuf;
use std::time::{Duration, Instant};

mod background;
mod catalog;
mod trial;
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
    prepared: Option<paint::Prepared>,
    pub(super) background: Option<TextureHandle>,
    author: Option<Author>,
    library: Option<p::Library>,
    bar: trial::Bar,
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
        Reason::Missing => words::MISSING,
        Reason::Crashes if STORE_BUILD => words::CRASHES_LOOKS,
        Reason::Crashes => words::CRASHES,
    };
    trf(key, &[&n.name])
}

/// Poll only in author mode, and compare the bounded contents, including on filesystems
/// with coarse modification times. An atomic editor rename is picked up on the next pass.
struct Author {
    path: PathBuf,
    bytes: Option<Result<Vec<u8>, Reason>>,
    next: Instant,
}

impl Author {
    fn refresh(&mut self, ctx: &egui::Context) -> bool {
        use std::io::Read;
        let now = Instant::now();
        if self.next > now {
            ctx.request_repaint_after(self.next - now);
            return false;
        }
        let bytes = std::fs::File::open(&self.path)
            .map_err(|_| Reason::Missing)
            .and_then(|file| {
                let mut bytes = vec![];
                file.take(p::MAX_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| Reason::Invalid)?;
                Ok(bytes)
            });
        self.next = now + Duration::from_millis(400);
        ctx.request_repaint_after(self.next - now);
        if self.bytes.as_ref() == Some(&bytes) {
            return false;
        }
        self.bytes = Some(bytes);
        true
    }
}

impl Plugins {
    fn now(&self) -> u64 {
        self.start
            .map_or(0, |time| time.elapsed().as_millis() as u64)
    }

    fn change(&mut self, event: Event) {
        let start = matches!(event, Event::Start);
        let saved = self.state.saved.clone();
        let guard = self.state.guard.clone();
        if let Some(n) = self.state.apply(event, self.now(), self.reader) {
            self.pending = Some(n);
        }
        self.key = None;
        let g = &self.state.guard;
        if (start
            || saved != self.state.saved
            || guard.id != g.id
            || guard.failures != g.failures
            || guard.started_ms != g.started_ms)
            && let Some(store) = &self.store
            && let Err(e) = store.save_plugin_state(&self.state)
        {
            eprintln!("Nightjar: could not save appearance: {e}");
            // An unrecorded launch cannot be recovered after a crash. Keep the
            // previous disk choice for a later run, and stay in the built-in look.
            if self.state.guard.started_ms.is_some() {
                let name = std::mem::take(&mut self.state.saved.name);
                self.state = p::State::default();
                self.pending = Some(p::Notice {
                    reason: Reason::Invalid,
                    name,
                });
            }
        }
    }

    fn tick(&mut self, ctx: &egui::Context, reader: bool, pad: bool) {
        self.reader = reader;
        let now = self.now();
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
    }

    fn resolve(&self, options: &p::Options) -> Result<Option<p::Look>, Reason> {
        if let Some(bytes) = self.author.as_ref().and_then(|a| a.bytes.as_ref()) {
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
        let plugins = &mut self.plugins;
        plugins.state = store.plugin_state();
        plugins.library = None;
        plugins.key = None;
        if !store.is_read_only() {
            plugins.store = Some(store.clone());
        }
        if own {
            plugins.change(Event::Own);
        } else if let Some(folder) = folder {
            plugins.author = Some(Author {
                path: folder.join("plugin.json"),
                bytes: None,
                next: Instant::now(),
            });
        } else if !plugins.state.saved.id.is_empty() && !store.is_read_only() {
            plugins.start = Some(Instant::now());
            plugins.change(Event::Start);
        } else {
            plugins.state.guard = p::Guard::default();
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
        {
            return (base, still);
        }
        if plugins.paused && !plugins.backgrounded {
            plugins.paused = false;
            let trial = plugins.state.trial.take();
            if !plugins.state.saved.id.is_empty() {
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
            if plugins.library.is_none() {
                plugins.library = plugins.store.as_ref().and_then(Store::plugin_library).or(
                    match self.settings.home_layout {
                        HomeLayout::List => Some(p::Library::List),
                        HomeLayout::Grid => Some(p::Library::Grid),
                        HomeLayout::Rows => None,
                    },
                );
            }
            plugins.key = Some(key);
            plugins.look = match plugins.resolve(&key.options(plugins.library)) {
                Ok(look) => look.map(Box::new),
                Err(reason) => {
                    let name = plugins.author.as_ref().map_or_else(
                        || plugins.state.saved.name.clone(),
                        |a| a.path.display().to_string(),
                    );
                    plugins.pending = Some(p::Notice { reason, name });
                    if plugins.author.is_none() {
                        plugins.change(Event::Own);
                    }
                    None
                }
            };
            plugins.prepared = plugins.look.as_deref().map(paint::Prepared::new);
            plugins.background = plugins
                .look
                .as_deref()
                .and_then(|l| background::make(ctx, l));
            self.look = None;
            ctx.data_mut(|d| d.remove::<Lang>(crate::theme::fonts_key()));
        }
        paint::set(plugins.prepared);
        let mut message = plugins.pending.take().map(|n| notice(&n));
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
    pub(super) fn home_layout(&self) -> HomeLayout {
        self.plugins
            .look
            .as_ref()
            .map_or(self.settings.home_layout, |l| match l.parts.home.library {
                p::Library::Rows => HomeLayout::Rows,
                p::Library::List => HomeLayout::List,
                p::Library::Grid => HomeLayout::Grid,
            })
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

    pub(super) fn view_changed(&mut self, layout: HomeLayout) {
        self.library = Some(match layout {
            HomeLayout::Rows => p::Library::Rows,
            HomeLayout::List => p::Library::List,
            HomeLayout::Grid => p::Library::Grid,
        });
        self.key = None;
        if let Some(store) = &self.store
            && let Err(e) = store.save_plugin_library(self.library)
        {
            eprintln!("Nightjar: could not save View: {e}");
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
        self.author = Some(Author {
            path,
            bytes: None,
            next: Instant::now(),
        });
    }
}
