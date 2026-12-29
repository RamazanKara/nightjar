//! "Choose picture" on a computer: how its dialog reaches SteamGridDB, the form a picture is kept in,
//! and taking in what was picked. The pictures and their list are the shared store's
//! (`nightjar_core::console::pictures`); [`crate::hosts::Hosts`] draws covers with them.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use nightjar_core::console::pictures::{ChosenPictures, PcApp};
use nightjar_core::http::is_placeholder_box_art;
use nightjar_desktop_ui::cover_choice::{CoverService, CoverSource, PickFailed, Picked};
use nightjar_policy::game_info::choices::own_picture;
use nightjar_policy::game_info::job::{Reply, Request, Service};

use crate::config::Store;
use crate::game_info::{Answer, Direct, GameInfo, Http, Https};
use crate::hosts::{Hosts, Waker, small_cover};
use crate::strings::tr;
use crate::{sdl, update_net};

/// The size a picture is kept at: SteamGridDB's covers have it, and it is enough for the largest frame.
const KEPT: (f64, f64) = (600.0, 900.0);
/// Frames show the middle of a picture: more than this along a side is never seen.
const LONGEST: u32 = 1200;
const QUALITY: u8 = 92;
/// What a picture of this device may be: every camera's photos, and no more than memory has room for.
const MOST_FILE: u64 = 200 << 20;
const MOST_SIDE: u32 = 20_000;
const MOST_MEMORY: u64 = 1 << 30;
/// The small copies a dialog keeps so that scrolling back loads nothing again.
const MOST_SMALL: usize = 32 << 20;

/// A question for a picture of this device: its dialog's number, the game's copies, and the file as far as
/// it is known.
type Asked<F> = (u64, Vec<PcApp>, F);

/// What the app has under way for "Choose picture".
pub(crate) struct Choosing {
    http: Arc<dyn Http>,
    /// The file dialog and the question it answers.
    file: Option<Asked<sdl::FileChoice>>,
    loading: Option<Loading>,
}

impl Choosing {
    pub(crate) fn new() -> Self {
        Self {
            http: Arc::new(Direct(Https(update_net::Native::new("Nightjar".into())))),
            file: None,
            loading: None,
        }
    }

    /// What the launcher's dialogs ask, with the key `info` holds.
    pub(crate) fn service(&self, info: Arc<GameInfo>, waker: Waker) -> CoverService {
        let http = Arc::clone(&self.http);
        let open = move || -> Arc<dyn CoverSource> {
            Arc::new(Picker::new(Arc::clone(&info), Arc::clone(&http)))
        };
        CoverService {
            open: Arc::new(open),
            waker,
        }
    }

    /// Asks for a picture of this device with `open`. A file dialog still there from an earlier question
    /// answers this one: two would only stand on each other.
    fn ask_file(&mut self, ask: u64, copies: Vec<PcApp>, open: impl FnOnce() -> sdl::FileChoice) {
        let earlier = self.file.take().map(|(.., file)| file);
        self.file = Some((ask, copies, earlier.unwrap_or_else(open)));
    }

    /// The file dialog's answer and the question it belongs to. One that ends without a word chose nothing.
    fn file_answer(&mut self) -> Option<Asked<Result<Option<PathBuf>, String>>> {
        let (.., file) = self.file.as_ref()?;
        let answer = match file.try_recv() {
            Err(TryRecvError::Empty) => return None,
            answer => answer.unwrap_or(Ok(None)),
        };
        self.file
            .take()
            .map(|(ask, copies, _)| (ask, copies, answer))
    }
}

/// The files of small copies by their address, and how large they are together.
#[derive(Default)]
struct Small {
    files: HashMap<String, Arc<Vec<u8>>>,
    bytes: usize,
}

/// SteamGridDB for one dialog.
struct Picker {
    info: Arc<GameInfo>,
    http: Arc<dyn Http>,
    small: Mutex<Small>,
}

impl Picker {
    fn new(info: Arc<GameInfo>, http: Arc<dyn Http>) -> Self {
        Self {
            info,
            http,
            small: Mutex::default(),
        }
    }

    fn kept(&self, url: &str) -> Option<Arc<Vec<u8>>> {
        let small = self.small.lock().unwrap_or_else(PoisonError::into_inner);
        small.files.get(url).cloned()
    }
}

impl CoverSource for Picker {
    fn key(&self) -> String {
        self.info.keys().steamgriddb
    }

    fn ask(&self, request: &Request) -> Reply {
        let answer = self.http.send(request);
        Reply {
            status: answer.status,
            body: String::from_utf8_lossy(&answer.body).into_owned(),
            retry_after: answer.retry_after,
        }
    }

    fn small(&self, url: &str, width: u32) -> Option<egui::ColorImage> {
        if let Some(file) = self.kept(url) {
            return small_cover(&file, width);
        }
        let file = fetch(&*self.http, url)?;
        let image = small_cover(&file, width)?;
        let mut small = self.small.lock().unwrap_or_else(PoisonError::into_inner);
        if small.bytes + file.len() <= MOST_SMALL {
            small.bytes += file.len();
            small.files.insert(url.to_owned(), Arc::new(file));
        }
        Some(image)
    }
}

/// The picture at `url`, from SteamGridDB's own servers only and without the key.
fn fetch(http: &dyn Http, url: &str) -> Option<Vec<u8>> {
    if !own_picture(url) {
        return None;
    }
    let Answer { status, body, .. } = http.send(&Request {
        service: Service::Image,
        method: "GET".into(),
        url: url.to_owned(),
        headers: Vec::new(),
        body: None,
    });
    (status == 200 && !body.is_empty()).then_some(body)
}

/// The picture in `file`, none of it read yet but its header. None when it is no picture that can be read
/// here, or one that takes more than [`MOST_MEMORY`].
fn opened(file: &[u8]) -> Option<impl ImageDecoder> {
    let mut reader = ImageReader::new(Cursor::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MOST_SIDE);
    limits.max_image_height = Some(MOST_SIDE);
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    // The limits hold for what the decoder needs beside the picture, not for the picture itself.
    (decoder.total_bytes() <= MOST_MEMORY).then_some(decoder)
}

/// A picture as it is kept: upright, no larger than a cover needs, the middle of a very long one, and
/// written anew, so nothing of a photo's file but what it shows is left (where it was taken). None when
/// `file` holds no picture that can be read here.
fn kept_form(file: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = opened(file)?;
    let turned = decoder.orientation().ok();
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turned) = turned {
        picture.apply_orientation(turned);
    }
    let (width, height) = (f64::from(picture.width()), f64::from(picture.height()));
    let scale = (KEPT.0 / width).max(KEPT.1 / height);
    if scale < 1.0 {
        let side = |from: f64| ((from * scale).round() as u32).max(1);
        let (width, height) = (side(width), side(height));
        // A photo is brought near its size by averaging first: the fine filter alone takes seconds.
        if scale < 0.25 {
            picture = picture.thumbnail_exact(width * 2, height * 2);
        }
        picture = picture.resize_exact(width, height, FilterType::Lanczos3);
    }
    let (width, height) = (picture.width(), picture.height());
    let middle = (width.min(LONGEST), height.min(LONGEST));
    if middle != (width, height) {
        let at = ((width - middle.0) / 2, (height - middle.1) / 2);
        picture = picture.crop_imm(at.0, at.1, middle.0, middle.1);
    }
    let mut out = Vec::new();
    // A picture one can see through keeps that: as a JPEG it would stand on black.
    let clear = picture.color().has_alpha() && picture.to_rgba8().pixels().any(|p| p.0[3] < 250);
    if clear {
        let picture = DynamicImage::ImageRgba8(picture.to_rgba8());
        picture
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .ok()?;
    } else {
        JpegEncoder::new_with_quality(&mut out, QUALITY)
            .encode_image(&picture.to_rgb8())
            .ok()?;
    }
    Some(out)
}

/// The size of a cover shown outside the app, on the Apple TV's Top Shelf.
pub(crate) const POSTER: (u32, u32) = (808, 1216);

/// A cover as the Top Shelf shows it: 2:3 like every cover in the app, cut at the sides or at top and
/// bottom. None when `file` holds no picture, or only the PC's stand-in for one.
pub(crate) fn poster(file: &[u8]) -> Option<Vec<u8>> {
    if is_placeholder_box_art(file) {
        return None;
    }
    let picture = DynamicImage::from_decoder(opened(file)?).ok()?;
    let picture = picture.resize_to_fill(POSTER.0, POSTER.1, FilterType::Lanczos3);
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, QUALITY)
        .encode_image(&picture.to_rgb8())
        .ok()?;
    Some(out)
}

/// Changes what was chosen while no other window of Nightjar does, and shows it.
pub(crate) fn change(
    hosts: &mut Hosts,
    store: &Store,
    change: impl FnOnce(&ChosenPictures) -> Result<(), String>,
) -> Result<(), String> {
    if store.is_read_only() {
        return Err("this window changes no files".into());
    }
    let pictures = ChosenPictures::open(store.dir());
    let done = store
        .alone(|| {
            pictures.read_again();
            change(&pictures).map_err(std::io::Error::other)
        })
        .map_err(|error| error.to_string());
    hosts.set_chosen(pictures.list());
    done
}

/// Shows `picture` for every copy of a game, or Nightjar's own tile without.
fn choose(
    hosts: &mut Hosts,
    store: &Store,
    copies: Vec<PcApp>,
    picture: Option<&[u8]>,
) -> Result<(), String> {
    change(hosts, store, |pictures| {
        copies
            .into_iter()
            .try_for_each(|app| pictures.choose(app, picture).map(drop))
    })
}

/// A picture on its way for a dialog: its number, the game's copies, and what the worker makes of it.
struct Loading {
    ask: u64,
    copies: Vec<PcApp>,
    picture: Receiver<Option<Vec<u8>>>,
}

impl Loading {
    /// Loads a picture with `load` and brings it into the form it is kept in, off the UI thread.
    fn start(
        ask: u64,
        copies: Vec<PcApp>,
        waker: Waker,
        load: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
    ) -> Self {
        let (sender, picture) = channel();
        // Without a thread the sender goes and the answer is that there is no picture.
        let _ = std::thread::Builder::new()
            .name("picture-choice".into())
            .spawn(move || {
                let _ = sender.send(load().and_then(|file| kept_form(&file)));
                waker();
            });
        Self {
            ask,
            copies,
            picture,
        }
    }
}

/// The bytes of a picture of this device. `copy`: the system made this file for Nightjar alone, so it goes
/// once it is read: a photo can say where it was taken.
fn read(path: &Path, copy: bool) -> Option<Vec<u8>> {
    let size = std::fs::metadata(path).ok()?.len();
    let file = (size <= MOST_FILE)
        .then(|| std::fs::read(path).ok())
        .flatten();
    if copy {
        let _ = std::fs::remove_file(path);
    }
    file
}

impl crate::App {
    /// What was picked in "Choose picture": a file dialog, a picture to load, or a choice made at once.
    pub(crate) fn choose_picture(&mut self, ask: u64, copies: Vec<PcApp>, picked: Picked) {
        let done = match picked {
            Picked::Automatic => change(&mut self.hosts, &self.store, |pictures| {
                copies.iter().try_for_each(|app| pictures.automatic(app))
            }),
            Picked::OwnTile => choose(&mut self.hosts, &self.store, copies, None),
            Picked::Cover { url, .. } => {
                let http = Arc::clone(&self.choosing.http);
                let load = move || fetch(&*http, &url);
                let waker = Arc::clone(&self.waker);
                self.choosing.loading = Some(Loading::start(ask, copies, waker, load));
                return;
            }
            Picked::File => {
                let window = self.window;
                let open = || sdl::choose_picture_file(window, tr("Pictures"));
                self.choosing.ask_file(ask, copies, open);
                return;
            }
        };
        self.picture_chosen(ask, done);
    }

    fn picture_chosen(&mut self, ask: u64, done: Result<(), String>) {
        if let Err(error) = &done {
            eprintln!("nightjar: a chosen picture was not kept: {error}");
        }
        self.launcher
            .picture_answered(ask, done.map_err(|_| Some(PickFailed::Kept)));
    }

    /// Takes in the file dialog's answer and the loaded picture. True when something changed.
    pub(crate) fn poll_pictures(&mut self) -> bool {
        let mut changed = false;
        if let Some((ask, copies, answer)) = self.choosing.file_answer() {
            changed = true;
            match answer {
                Ok(Some(_)) if !self.launcher.picture_wanted(ask) => {}
                Ok(Some(path)) => {
                    let waker = Arc::clone(&self.waker);
                    // An iPhone or iPad hands over a copy (`ios_bridge.m`), all others the player's own file.
                    let load = move || read(&path, cfg!(target_os = "ios"));
                    let loading = Loading::start(ask, copies, waker, load);
                    self.choosing.loading = Some(loading);
                }
                Ok(None) => self.launcher.picture_answered(ask, Err(None)),
                Err(error) => {
                    self.launcher.picture_answered(ask, Err(None));
                    self.launcher.message(tr("File dialog unavailable"), error);
                }
            }
        }
        let loading = self.choosing.loading.as_ref();
        let loaded = loading.and_then(|loading| match loading.picture.try_recv() {
            Err(TryRecvError::Empty) => None,
            picture => Some(picture.ok().flatten()),
        });
        if let Some(picture) = loaded
            && let Some(loading) = self.choosing.loading.take()
        {
            changed = true;
            match picture {
                // Its dialog was closed while the picture loaded.
                _ if !self.launcher.picture_wanted(loading.ask) => {}
                Some(picture) => {
                    let (hosts, store) = (&mut self.hosts, &self.store);
                    let done = choose(hosts, store, loading.copies, Some(&picture));
                    self.picture_chosen(loading.ask, done);
                }
                None => self
                    .launcher
                    .picture_answered(loading.ask, Err(Some(PickFailed::Picture))),
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests;
