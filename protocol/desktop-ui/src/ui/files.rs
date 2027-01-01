//! A PC's Files page (Experimental), the desktop counterpart of Nightjar Android's file screen:
//! send files to the PC's transfer folder, list that folder, download from it, with progress,
//! cancel and the reason for each refusal. The transfer list is nightjar-core's, shared with
//! Android: one upload and two downloads at a time, and a retry starts again from the first byte
//! (the host serves no ranges).
//!
//! The page asks the PC's native API what this device may do, then lists the folder. Each
//! transfer runs on its own worker thread and reports through a channel; the UI thread owns the
//! list, and the workers wake the UI loop. Leaving the page (it is neither shown nor on the way
//! back to) keeps the transfers that have not finished: they go on, a button over the launcher
//! says how many and opens the page again, where each can be cancelled, and the page is forgotten
//! once they are done. One that fails meanwhile keeps the page, and the button says how many
//! failed, until the page is opened again and shows them with Try again. A cancelled download leaves no partial file behind, an upload no file on
//! the PC. Files dropped onto a stream go the same way (`drops`). Downloads land in the user's Downloads folder under a name no file there has yet.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock};

use egui::{RichText, Ui};
use nightjar_policy::http::transfers::{
    Direction, Problem, Start, State, Transfer, Transfers, local_name, partial_path, upload_name,
};
use nightjar_policy::http::{
    Availability, Error, Feature, FileError, FileList, HostCapabilities, HostPlatform,
    NativeCapabilities, Reason, RemoteFile, ServerInfo, TransferCancel, Uploaded,
};

use super::pages::{folder_line, item_row, progress_bar};
use super::{
    Command, Launcher, View, clicked_for, primary_button, quiet_button, section, text_button,
    waiting_row,
};
use crate::hosts::{Host, Reach, Waker};
use crate::strings::{en, tr, trf};
use crate::theme::*;

mod drops;

/// Whether a PC's options offer Files: a paired PC that answers with the native API. What this
/// device may do with files is known only once the page asked the PC.
pub fn offers_files(host: &Host) -> bool {
    host.paired()
        && host.reach == Reach::Online
        && host
            .info
            .as_ref()
            .is_some_and(|i| i.capabilities.has(Feature::NativeApi))
}

/// The calls the page makes; `HostClient` in the app, a fake in tests.
pub trait FileHost: Send + Sync + 'static {
    fn capabilities(&self) -> Result<NativeCapabilities, Error>;
    fn list(&self) -> Result<FileList, FileError>;
    fn upload(
        &self,
        name: &str,
        file: &mut dyn Read,
        length: u64,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<Uploaded, FileError>;
    fn download(
        &self,
        name: &str,
        listed: u64,
        dest: &Path,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<u64, FileError>;
}

struct Source {
    path: PathBuf,
    drop: Option<u64>,
}

enum UploadStat {
    Ready { name: String, size: u64 },
    NotFile,
    TooLong,
    Failed(String),
}

struct StatedUpload {
    path: PathBuf,
    kind: UploadStat,
}

/// What a worker or the file dialog reports to the page.
enum Event {
    Access(Result<NativeCapabilities, Error>),
    /// `ask` numbers the read, so an older answer that lands later is dropped.
    Listed {
        ask: u64,
        result: Result<FileList, FileError>,
    },
    Progress {
        id: u64,
        done: u64,
        total: u64,
    },
    Uploaded {
        id: u64,
        result: Result<Uploaded, FileError>,
    },
    Downloaded {
        id: u64,
        result: Result<u64, FileError>,
    },
    Chosen(Result<Vec<PathBuf>, String>),
    Stated(Vec<StatedUpload>),
    /// What the files of the drop numbered `drop` are.
    Dropped {
        drop: u64,
        entries: Vec<StatedUpload>,
    },
}

/// What the PC allows this device.
#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    Checking,
    Known {
        upload: Availability,
        download: Availability,
    },
    /// The PC could not be asked; the error as it came.
    Failed(String),
}

type Downloads = Result<PathBuf, String>;

/// One PC's Files page while it is open or on the way back to.
pub struct Page {
    pub host: u64,
    api: Arc<dyn FileHost>,
    /// The PC's serverinfo capabilities, which the native answer completes.
    base: HostCapabilities,
    platform: HostPlatform,
    pub access: Access,
    /// The folder's last read: the list, or the problem and the error as it came.
    pub list: Option<Result<FileList, (Problem, String)>>,
    /// The number of the read in flight.
    listing: Option<u64>,
    /// An upload or refresh arrived after that read started.
    refresh_pending: bool,
    asks: u64,
    pub transfers: Transfers,
    /// The failed transfers the page showed when it was last drawn: one that failed since, while
    /// the page was left, keeps it until it is shown.
    seen_failed: HashSet<u64>,
    /// Each upload's file on this device, for as long as it is listed.
    sources: HashMap<u64, Source>,
    /// Takes an upload's file once it is not needed again: an iPhone's file picker made a copy.
    discard: fn(&Path),
    /// Where downloads land, or why there is no such folder.
    folder: LazyLock<Downloads, Box<dyn FnOnce() -> Downloads + Send>>,
    /// Chosen files that were not queued, and dialogs that failed, in the words to show.
    pub notices: Vec<String>,
    choosing: bool,
    stating: usize,
    /// The files dropped onto this PC's stream that have no answer yet, by the drop's number.
    drops: BTreeMap<u64, drops::Dropped>,
    drops_made: u64,
    /// What to say about them over the stream.
    said: BTreeMap<u64, String>,
    sender: Sender<Event>,
    events: Receiver<Event>,
    waker: Waker,
}

impl Drop for Page {
    fn drop(&mut self) {
        // The workers end with `Cancelled` and report to a channel nobody reads.
        self.transfers.cancel_all();
        self.sources.values().for_each(|s| (self.discard)(&s.path));
    }
}

impl Page {
    /// A page that starts asking the PC at once.
    pub fn new(
        host: u64,
        api: Arc<dyn FileHost>,
        info: Option<&ServerInfo>,
        folder: impl FnOnce() -> Result<PathBuf, String> + Send + 'static,
        waker: Waker,
    ) -> Self {
        let (sender, events) = channel();
        let mut page = Self {
            host,
            api,
            base: info.map_or(HostCapabilities::UNKNOWN, |i| i.capabilities.clone()),
            platform: info.map_or(HostPlatform::Unknown, |i| i.host_platform),
            access: Access::Checking,
            list: None,
            listing: None,
            refresh_pending: false,
            asks: 0,
            transfers: Transfers::new(),
            seen_failed: HashSet::new(),
            sources: HashMap::new(),
            discard: nightjar_desktop_config::discard_picked_copy,
            folder: LazyLock::new(Box::new(folder)),
            notices: Vec::new(),
            choosing: false,
            stating: 0,
            drops: BTreeMap::new(),
            drops_made: 0,
            said: BTreeMap::new(),
            sender,
            events,
            waker,
        };
        page.check_again();
        page
    }

    /// Asks the PC again what this device may do, then reads the folder again.
    pub fn check_again(&mut self) {
        if self.access == Access::Checking && self.asks > 0 {
            return;
        }
        self.asks += 1;
        self.access = Access::Checking;
        let api = self.api.clone();
        if let Err(e) = self.spawn("files access", move || Event::Access(api.capabilities())) {
            self.access = Access::Failed(e);
        }
    }

    /// Whether something runs that the UI should animate.
    pub fn busy(&self) -> bool {
        self.access == Access::Checking
            || self.listing.is_some()
            || self.choosing
            || self.stating > 0
            || !self.drops.is_empty()
            || self.transfers.is_active()
    }

    /// The page is drawn: the failed transfers it shows count as seen.
    fn seen(&mut self) {
        self.seen_failed = self
            .transfers
            .items()
            .iter()
            .filter(|t| matches!(t.state, State::Failed { .. }))
            .map(|t| t.id)
            .collect();
    }

    /// Failed transfers the page has not shown since they failed.
    pub fn unseen_failures(&self) -> usize {
        self.transfers
            .items()
            .iter()
            .filter(|t| {
                matches!(t.state, State::Failed { .. }) && !self.seen_failed.contains(&t.id)
            })
            .count()
    }

    pub fn may(&self, feature: Feature) -> bool {
        match &self.access {
            Access::Known { upload, download } => if feature == Feature::FileUpload {
                upload
            } else {
                download
            }
            .is_supported(),
            _ => false,
        }
    }

    /// Runs `work` on a worker that sends its event and wakes the UI. Err when no thread started.
    fn spawn(
        &self,
        name: &str,
        work: impl FnOnce() -> Event + Send + 'static,
    ) -> Result<(), String> {
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = sender.send(work());
                waker();
            })
            .map(drop)
            .map_err(|e| e.to_string())
    }

    fn may_list(&self) -> bool {
        self.may(Feature::FileUpload) || self.may(Feature::FileDownload)
    }

    fn read_folder(&mut self) {
        if !self.may_list() {
            return;
        }
        if self.listing.is_some() {
            // The snapshot may predate the upload. One follow-up covers every
            // change received while waiting, without running overlapping reads.
            self.refresh_pending = true;
            return;
        }
        self.asks += 1;
        let ask = self.asks;
        let api = self.api.clone();
        match self.spawn("files list", move || Event::Listed {
            ask,
            result: api.list(),
        }) {
            Ok(()) => self.listing = Some(ask),
            Err(e) => self.list = Some(Err((Problem::Local, e))),
        }
    }

    /// Queues files of this device to send. One that is not a readable file says so instead.
    pub fn send(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let paths_err = paths.clone();
        let platform = self.platform;
        match self.spawn("files stat", move || {
            Event::Stated(look_at(paths, platform))
        }) {
            Ok(()) => self.stating += 1,
            Err(e) => {
                for path in paths_err {
                    let shown = path.display().to_string();
                    self.notices.push(trf("{} was not sent: {}", &[&shown, &e]));
                }
            }
        }
    }

    fn queue_upload(&mut self, name: &str, size: u64, path: PathBuf, drop: Option<u64>) {
        let id = self.transfers.queue_upload(name, size);
        self.sources.insert(id, Source { path, drop });
    }

    /// Queues a download of the PC's `file` into the downloads folder.
    pub fn download(&mut self, file: &RemoteFile) {
        let Ok(folder) = &*self.folder else { return };
        // A cancelled or failed download keeps its name too: trying it again writes to it.
        let taken: Vec<&str> = self
            .transfers
            .items()
            .iter()
            .filter(|t| t.direction == Direction::Download)
            .map(|t| t.local_name.as_str())
            .collect();
        let local = free_name(folder, &upload_name(&file.name), &taken);
        self.transfers.queue_download(&file.name, &local, file.size);
        self.pump();
    }

    pub fn cancel(&mut self, id: u64) {
        self.transfers.cancel(id);
        self.count_upload(id);
        self.pump();
    }

    pub fn retry(&mut self, id: u64) {
        self.transfers.retry(id);
        self.pump();
    }

    pub fn clear_finished(&mut self) {
        self.transfers.clear_finished();
        let (transfers, discard) = (&self.transfers, self.discard);
        self.sources.retain(|id, source| {
            let listed = transfers.get(*id).is_some();
            if !listed {
                discard(&source.path);
            }
            listed
        });
    }

    /// Starts what the host's limits leave room for.
    fn pump(&mut self) {
        loop {
            let mut failed = false;
            for start in self.transfers.start_next() {
                let id = start.id;
                let started = match start.direction {
                    Direction::Upload => {
                        let source = self.sources.get(&id).map(|s| s.path.clone());
                        self.spawn("file upload", self.uploader(start, source))
                    }
                    Direction::Download => match &*self.folder {
                        Ok(folder) => {
                            let dest = folder.join(&start.local_name);
                            self.spawn("file download", self.downloader(start, dest))
                        }
                        Err(e) => Err(e.clone()),
                    },
                };
                if let Err(e) = started {
                    failed = true;
                    let error = FileError::Local(std::io::Error::other(e));
                    match self.transfers.get(id).map(|t| t.direction) {
                        Some(Direction::Upload) => {
                            self.transfers.finish_upload(id, Err(error));
                            self.count_upload(id);
                        }
                        _ => self.transfers.finish_download(id, Err(error)),
                    }
                }
            }
            if !failed {
                break;
            }
        }
    }

    fn progress(&self, id: u64) -> impl FnMut(u64, u64) + Send + 'static + use<> {
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        move |done, total| {
            let _ = sender.send(Event::Progress { id, done, total });
            waker();
        }
    }

    fn uploader(
        &self,
        start: Start,
        source: Option<PathBuf>,
    ) -> impl FnOnce() -> Event + Send + 'static + use<> {
        let (api, mut progress) = (self.api.clone(), self.progress(start.id));
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        move || {
            let result = source
                .ok_or_else(|| {
                    FileError::Local(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "the file to send is no longer listed",
                    ))
                })
                .and_then(|path| open_upload(&path).map_err(FileError::Local))
                .and_then(|mut file| {
                    // Re-measure the open file so growth while queued isn't truncated at queue-time length.
                    let meta = file.metadata().map_err(FileError::Local)?;
                    if !meta.is_file() {
                        return Err(FileError::Local(std::io::ErrorKind::InvalidInput.into()));
                    }
                    let size = meta.len();
                    if size != start.size {
                        let _ = sender.send(Event::Progress {
                            id: start.id,
                            done: 0,
                            total: size,
                        });
                        waker();
                    }
                    api.upload(&start.name, &mut file, size, &mut progress, &start.cancel)
                });
            Event::Uploaded {
                id: start.id,
                result,
            }
        }
    }

    fn downloader(
        &self,
        start: Start,
        dest: PathBuf,
    ) -> impl FnOnce() -> Event + Send + 'static + use<> {
        let (api, mut progress) = (self.api.clone(), self.progress(start.id));
        move || {
            // Its name was free when it was queued; a file that took it since is not replaced.
            let result = if dest.exists() {
                Err(FileError::Local(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("{} already exists", dest.display()),
                )))
            } else {
                api.download(&start.name, start.size, &dest, &mut progress, &start.cancel)
            };
            Event::Downloaded {
                id: start.id,
                result,
            }
        }
    }

    /// Takes in what the workers reported.
    pub fn poll(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event);
        }
    }

    fn handle(&mut self, event: Event) {
        let unblocks_drops = matches!(event, Event::Access(_) | Event::Listed { .. });
        self.take_in(event);
        if unblocks_drops {
            self.follow_drops();
        }
    }

    fn take_in(&mut self, event: Event) {
        match event {
            Event::Dropped { drop, entries } => self.looked_at_drop(drop, entries),
            Event::Access(Ok(native)) => {
                let caps = self.base.with_native(&native);
                let (upload, download) = (
                    caps.availability(Feature::FileUpload),
                    caps.availability(Feature::FileDownload),
                );
                self.access = Access::Known { upload, download };
                // A device that may only send still learns the folder, its free space and limit.
                if self.may_list() {
                    self.read_folder();
                } else {
                    self.list = None;
                }
            }
            Event::Access(Err(e)) => self.access = Access::Failed(e.to_string()),
            Event::Listed { ask, result } => {
                if self.listing != Some(ask) {
                    return;
                }
                self.listing = None;
                let refresh = std::mem::take(&mut self.refresh_pending);
                if !self.may_list() {
                    return;
                }
                self.list = Some(
                    result.map_err(|e| (Problem::of(&e).unwrap_or(Problem::Host), e.to_string())),
                );
                if refresh {
                    self.read_folder();
                }
            }
            Event::Progress { id, done, total } => {
                self.transfers.progress(id, done, total);
            }
            Event::Uploaded { id, result } => {
                // A failed or cancelled one keeps its file for Try again.
                self.transfers.finish_upload(id, result);
                self.count_upload(id);
                if self
                    .transfers
                    .get(id)
                    .is_some_and(|t| matches!(t.state, State::Done { .. }))
                {
                    if let Some(source) = self.sources.remove(&id) {
                        (self.discard)(&source.path);
                    }
                    self.read_folder();
                }
                self.pump();
            }
            Event::Downloaded { id, result } => {
                self.transfers.finish_download(id, result);
                self.pump();
            }
            Event::Chosen(chosen) => {
                self.choosing = false;
                match chosen {
                    Ok(paths) => self.send(paths),
                    Err(e) => self
                        .notices
                        .push(trf("The file dialog did not open: {}", &[&e])),
                }
            }
            Event::Stated(entries) => {
                self.stating = self.stating.saturating_sub(1);
                for entry in entries {
                    let shown = entry.path.display().to_string();
                    match entry.kind {
                        UploadStat::Ready { name, size } => {
                            self.queue_upload(&name, size, entry.path, None);
                        }
                        UploadStat::NotFile => {
                            self.notices
                                .push(trf("{} was not sent: it is not a file.", &[&shown]));
                        }
                        UploadStat::TooLong => self
                            .notices
                            .push(trf("{} was not sent: {}", &[&shown, &tr(TOO_LONG)])),
                        UploadStat::Failed(e) => {
                            self.notices.push(trf("{} was not sent: {}", &[&shown, &e]));
                        }
                    }
                }
                self.pump();
            }
        }
    }
}

/// The name `path` ends in.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

const TOO_LONG: &str = en("The file name is too long for the PC.");

fn ready(name: String, size: u64, platform: HostPlatform) -> UploadStat {
    // The host can publish at most 255 bytes per component on a Unix filesystem.
    if matches!(platform, HostPlatform::Linux | HostPlatform::MacOs)
        && upload_name(&name).len() > 255
    {
        UploadStat::TooLong
    } else {
        UploadStat::Ready { name, size }
    }
}

/// A queued path may now name a pipe. Never wait for a writer, and check the opened handle
/// before sending anything, including on retry.
fn open_upload(path: &Path) -> std::io::Result<std::fs::File> {
    if !path.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    // A swap after metadata must not block Linux or macOS waiting for a pipe writer.
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};
        Ok(open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
            Mode::empty(),
        )?
        .into())
    }
    // Windows has no POSIX nonblocking open.
    #[cfg(not(unix))]
    std::fs::File::open(path)
}

/// What each of `paths` is, read on a worker.
fn look_at(paths: Vec<PathBuf>, platform: HostPlatform) -> Vec<StatedUpload> {
    paths
        .into_iter()
        .map(|path| {
            let kind = match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => ready(file_name(&path), meta.len(), platform),
                Ok(_) => UploadStat::NotFile,
                Err(e) => UploadStat::Failed(e.to_string()),
            };
            StatedUpload { path, kind }
        })
        .collect()
}

/// What the button over the launcher says about a Files page that is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Away {
    /// This many transfers are queued or running.
    Running(usize),
    /// This many failed since the page was last shown.
    Failed(usize),
}

/// The Files page of the PC it is open for, if any.
#[derive(Default)]
pub struct Files {
    pub page: Option<Page>,
    /// The files of a drop that is still being handed over, one event each.
    pub dropping: Vec<PathBuf>,
}

impl Files {
    /// Takes in what the workers reported. `open` is the PC whose page is shown or on the way
    /// back to: a page left is forgotten once no transfer of it is queued or running and none
    /// failed that it has not shown.
    pub fn poll(&mut self, open: Option<u64>) {
        if self.page.as_ref().is_some_and(|p| {
            open != Some(p.host)
                && p.stating == 0
                && !p.transfers.is_active()
                && p.unseen_failures() == 0
                && p.drops.is_empty()
                && p.said.is_empty()
        }) {
            self.page = None;
        }
        if let Some(page) = &mut self.page {
            page.poll();
        }
    }

    pub fn busy(&self) -> bool {
        self.page.as_ref().is_some_and(Page::busy)
    }

    /// Whether a transfer is queued or running, or dropped files wait for the PC's answer.
    pub fn transferring(&self) -> bool {
        self.page
            .as_ref()
            .is_some_and(|p| p.transfers.is_active() || !p.drops.is_empty())
    }

    /// The PC whose transfers go on, or failed, while its page is not shown (`shown`), and what
    /// the button says: failures the page has not shown come first, since they need the user.
    pub fn running_away(&self, shown: Option<u64>) -> Option<(u64, Away)> {
        let page = self.page.as_ref().filter(|p| shown != Some(p.host))?;
        let failed = page.unseen_failures();
        if failed > 0 {
            return Some((page.host, Away::Failed(failed)));
        }
        let running = page
            .transfers
            .items()
            .iter()
            .filter(|t| !t.state.is_finished())
            .count();
        (running > 0).then_some((page.host, Away::Running(running)))
    }

    /// Command::ChooseFiles: `pick` shows the system's file dialog and calls back with the files
    /// chosen (none when it was closed), on any thread. One dialog at a time.
    pub fn choose(
        &mut self,
        pick: impl FnOnce(Box<dyn FnOnce(Result<Vec<PathBuf>, String>) + Send>),
    ) {
        let Some(page) = &mut self.page else { return };
        if page.choosing {
            return;
        }
        page.choosing = true;
        let (sender, waker) = (page.sender.clone(), page.waker.clone());
        pick(Box::new(move |chosen| {
            let _ = sender.send(Event::Chosen(chosen));
            waker();
        }));
    }
}

/// The user's Downloads folder.
pub fn downloads_folder() -> Result<PathBuf, String> {
    crate::config::downloads_dir().ok_or_else(|| {
        tr("This system names no Downloads folder, so nothing can be downloaded.").to_owned()
    })
}

/// `name`, or `name (2)`, `name (3)`, ... before its extension: the first that no file in
/// `folder` has, as itself or as its `.part` file, and no download in `taken` is going to. A name
/// too long for this system is cut ([`local_name`]).
fn free_name(folder: &Path, name: &str, taken: &[&str]) -> String {
    let free = |candidate: &str| {
        let path = folder.join(candidate);
        !taken.iter().any(|t| t.eq_ignore_ascii_case(candidate))
            && !path.exists()
            && !partial_path(&path).exists()
    };
    let whole = local_name(name, false);
    if free(&whole) {
        return whole;
    }
    let name = local_name(name, true);
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name.as_str(), ""),
    };
    (2..)
        .map(|n| format!("{stem} ({n}){extension}"))
        .find(|candidate| free(candidate))
        .expect("some number is free")
}

/// A size in the units file managers show (1000-based, like Android's).
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// What a failed transfer or folder read means for the user.
pub fn problem_text(problem: Problem) -> &'static str {
    match problem {
        Problem::NoPermission => {
            en("This device lacks the permission; allow it in the PC’s web UI, under Devices.")
        }
        Problem::TransferOff => en("File transfer is off on the PC; turn it on in its web UI."),
        Problem::InvalidName => en("The PC refused the file name."),
        Problem::Interrupted => en("The upload stopped before its end."),
        Problem::TooLarge => en("The file is larger than the PC allows."),
        Problem::NoSpace => en("The PC does not have enough free space."),
        Problem::NoConsoleUser => en("Nobody is signed in on the PC."),
        Problem::Busy => en("The PC is busy with other transfers; try again shortly."),
        Problem::NotFound => en("The file is no longer on the PC."),
        Problem::Network => en("The connection to the PC failed."),
        Problem::Local => en("The file on this device could not be read or written."),
        Problem::Host => en("The PC answered with an error."),
    }
}

/// Why this device cannot send (`upload`) or download, or None when it can.
pub fn refusal_text(availability: Availability, upload: bool) -> Option<&'static str> {
    match availability {
        Availability::Supported => None,
        Availability::Unsupported(Some(Reason::FilePermission)) if upload => Some(en(
            "This device may not send files to this PC. On the PC, open the web UI’s Devices page and allow Upload files for it.",
        )),
        Availability::Unsupported(Some(Reason::FilePermission)) => Some(en(
            "This device may not download this PC’s files. On the PC, open the web UI’s Devices page and allow Download files for it.",
        )),
        Availability::Unsupported(None) if upload => Some(en("This PC takes no files.")),
        Availability::Unsupported(None) => Some(en("This PC offers no files to download.")),
        Availability::Unsupported(Some(_)) => {
            Some(en("This PC’s streaming app has no file transfer."))
        }
        Availability::Unknown => Some(en("The PC is not online.")),
    }
}

/// Why this device cannot send, or None when it can. With neither direction offered, the PC's
/// File transfer setting is off.
fn cannot_send(upload: Availability, download: Availability) -> Option<&'static str> {
    if upload.is_never() && download.is_never() {
        Some(FILES_OFF)
    } else {
        refusal_text(upload, true)
    }
}

const FILES_OFF: &str =
    en("File transfer is off on this PC. Turn it on in the PC’s web UI, under File transfer.");

/// Where a transfer stands, as its row says it.
pub fn status(transfer: &Transfer, folder: Option<&Path>) -> String {
    let upload = transfer.direction == Direction::Upload;
    match &transfer.state {
        State::Queued => tr("Waiting").to_owned(),
        State::Running { .. } if transfer.is_cancelling() => tr("Cancelling…").to_owned(),
        State::Running { done, total } if *total > 0 => {
            let percent = (transfer.fraction().unwrap_or(0.0) * 100.0) as u32;
            let template = if upload {
                en("Sending · {0} % ({1} of {2})")
            } else {
                en("Downloading · {0} % ({1} of {2})")
            };
            trf(template, &[&percent, &size(*done), &size(*total)])
        }
        State::Running { done, .. } => trf(
            if upload {
                en("Sending · {}")
            } else {
                en("Downloading · {}")
            },
            &[&size(*done)],
        ),
        State::Done { name, .. } if upload && *name == transfer.name => tr("Sent").to_owned(),
        State::Done { name, .. } if upload => trf("Sent as {}", &[name]),
        State::Done { name, .. } => match folder {
            Some(folder) => trf(
                "Saved to {}",
                &[&nightjar_desktop_config::shown_path(&folder.join(name))],
            ),
            None => tr("Saved").to_owned(),
        },
        State::Failed { problem, .. } => tr(problem_text(*problem)).to_owned(),
        State::Cancelled => tr("Cancelled").to_owned(),
    }
}

/// A transfer's name: both when the name on the PC differs from the one here.
fn title(transfer: &Transfer) -> String {
    match transfer.direction {
        _ if transfer.name == transfer.local_name => transfer.name.clone(),
        // Figtree has no arrow (U+2192 draws as a box); it has the angle quote.
        Direction::Upload => format!("{} › {}", transfer.local_name, transfer.name),
        Direction::Download => format!("{} › {}", transfer.name, transfer.local_name),
    }
}

/// The button over the launcher while a Files page that is not shown still transfers, or had
/// transfers fail: how many, and a click opens that page again, where each transfer can be
/// cancelled or tried again. True when clicked.
pub(super) fn running_button(ctx: &egui::Context, away: Away) -> bool {
    let label = match away {
        Away::Running(count) => trf("File transfers running: {}", &[&count]),
        Away::Failed(count) => trf("File transfers failed: {}", &[&count]),
    };
    egui::Area::new(egui::Id::unique("files-running"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(24.0, -24.0))
        .show(ctx, |ui| quiet_button(ui, &label).clicked())
        .inner
}

impl Launcher {
    pub(super) fn files_page(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        id: u64,
        commands: &mut Vec<Command>,
    ) {
        // The page is taken out while it is drawn, so focus can be handed out on `self`.
        let page = self.files.page.take().filter(|p| p.host == id);
        let (Some(mut page), Some(_)) = (page, view.hosts.get(id)) else {
            // The PC was removed: its transfers end with the page.
            let root = self.root();
            self.pop(root);
            return;
        };
        self.draw_files(ui, &mut page, commands);
        self.files.page = Some(page);
    }

    fn draw_files(&mut self, ui: &mut Ui, page: &mut Page, commands: &mut Vec<Command>) {
        page.seen();
        let folder = page.folder.as_ref().ok().cloned();
        let may_send = page.may(Feature::FileUpload);
        let may_download = page.may(Feature::FileDownload) && folder.is_some();
        ui.label(RichText::new(tr("Transfers go on when you leave this page. A transfer tried again starts from its first byte.")).color(ON_SURFACE_VARIANT));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let send = ui
                .add_enabled_ui(may_send && !page.choosing, |ui| {
                    primary_button(ui, "Send files…")
                })
                .inner;
            self.focus_item(&send, "files-send", true);
            if send.clicked() {
                commands.push(Command::ChooseFiles);
            }
            let again = ui
                .add_enabled_ui(page.access != Access::Checking, |ui| {
                    quiet_button(ui, "Check again")
                })
                .inner;
            self.focus_item(&again, "files-check", !may_send);
            if again.clicked() {
                page.check_again();
            }
        });
        match &page.access {
            Access::Checking => {
                waiting_row(ui, tr("Asking the PC…"));
            }
            Access::Failed(e) => {
                ui.label(RichText::new(trf("Could not ask the PC: {}", &[e])).color(ERROR));
            }
            Access::Known { upload, download } => {
                let both_off = upload.is_never() && download.is_never();
                let reasons = if both_off {
                    vec![FILES_OFF]
                } else {
                    [refusal_text(*upload, true), refusal_text(*download, false)]
                        .into_iter()
                        .flatten()
                        .collect()
                };
                for reason in reasons {
                    ui.label(RichText::new(tr(reason)).color(ERROR));
                }
            }
        }
        if let Err(why) = &*page.folder {
            ui.label(RichText::new(why).color(ERROR));
        }
        for notice in &page.notices {
            ui.label(RichText::new(notice).color(ERROR));
        }
        if !page.notices.is_empty() && text_button(ui, "Dismiss").clicked() {
            page.notices.clear();
        }

        if !page.transfers.items().is_empty() {
            section(ui, "Transfers");
            let mut act: Option<(u64, bool)> = None;
            for transfer in page.transfers.items() {
                let failed = matches!(transfer.state, State::Failed { .. });
                let line = status(transfer, folder.as_deref());
                let id = transfer.id;
                let details = |ui: &mut Ui| {
                    if let State::Failed { message, .. } = &transfer.state {
                        ui.label(
                            RichText::new(message)
                                .font(regular(text::CAPTION))
                                .color(ON_SURFACE_VARIANT),
                        );
                    }
                    let running = matches!(transfer.state, State::Running { .. });
                    if let Some(fraction) = transfer.fraction().filter(|_| running) {
                        progress_bar(ui, (fraction * 1000.0) as u64, 1000);
                    }
                };
                let ink = if failed { *ERROR } else { *ON_SURFACE_VARIANT };
                let button = item_row(ui, &title(transfer), &line, ink, details, |ui| {
                    if !transfer.state.is_finished() && !transfer.is_cancelling() {
                        Some(quiet_button(ui, "Cancel"))
                    } else if transfer.can_retry() {
                        Some(quiet_button(ui, "Try again"))
                    } else {
                        None
                    }
                });
                if let Some(button) = button {
                    self.focus_item(&button, &format!("transfer-{id}"), false);
                    if clicked_for(&button, (id, transfer.can_retry())) {
                        act = Some((id, transfer.can_retry()));
                    }
                }
            }
            match act {
                Some((id, true)) => page.retry(id),
                Some((id, false)) => page.cancel(id),
                None => {}
            }
            if page.transfers.items().iter().any(|t| t.state.is_finished()) {
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                let clear = quiet_button(ui, "Clear finished");
                self.focus_item(&clear, "files-clear", false);
                if clear.clicked() {
                    page.clear_finished();
                }
            }
        }

        section(ui, "On the PC");
        if page.listing.is_some() {
            waiting_row(ui, tr("Reading the PC’s folder…"));
        }
        let mut fetch = None;
        match &page.list {
            None => {}
            Some(Err((problem, message))) => {
                ui.label(RichText::new(tr(problem_text(*problem))).color(ERROR));
                ui.label(
                    RichText::new(message)
                        .font(regular(text::CAPTION))
                        .color(ON_SURFACE_VARIANT),
                );
            }
            Some(Ok(list)) => {
                ui.label(
                    RichText::new(trf(
                        "{0} · {1} free",
                        &[&list.folder, &size(list.free_bytes)],
                    ))
                    .color(ON_SURFACE_VARIANT),
                );
                ui.add_space(4.0);
                if list.files.is_empty() && page.may(Feature::FileDownload) {
                    ui.label(
                        RichText::new(tr("No files in the PC’s folder yet."))
                            .color(ON_SURFACE_VARIANT),
                    );
                }
                for file in &list.files {
                    let button = folder_line(ui, &file.name, &size(file.size), |ui| {
                        ui.add_enabled_ui(may_download, |ui| quiet_button(ui, "Download"))
                            .inner
                    });
                    self.focus_item(&button, &format!("file-{}", file.name), false);
                    if clicked_for(&button, &file.name) {
                        fetch = Some(file.clone());
                    }
                }
            }
        }
        if let Some(file) = fetch {
            page.download(&file);
        }
        ui.add_space(12.0);
    }
}

#[cfg(test)]
pub(crate) mod tests;
