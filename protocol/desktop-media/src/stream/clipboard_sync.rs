//! Clipboard sync (`0x5508`) with a Rubylight PC that offered it: text, PNG images (inline
//! up to 60 KiB and out-of-band `KIND_REF = 3` over paired HTTPS above that), compound
//! text+image copies, and OS clipboard files (`KIND_FILES = 4` / `KIND_FILE_CHUNK_REQ = 5`)
//! travel both ways automatically on `Ctrl+C`/`Ctrl+V`.
//!
//! SDL reports clipboard updates (`SDL_EVENT_CLIPBOARD_UPDATE`), so nothing polls. Echo
//! suppression uses both Moonlight V+ token tracking (`nightjar_core::control::clipboard_sync`)
//! and canonical RGBA8 pixel / file-offer hashes so lossless OS re-encodes (Windows DIB <->
//! PNG, Linux Wayland `data-control`, macOS pasteboard) never bounce back.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use nightjar_core::control::ClientMessage;
use nightjar_core::control::clipboard_sync::{
    ClipboardItem, ClipboardSync, PendingLocal, PreparedLocal, Received, Refused,
};
use nightjar_core::http::{
    MAX_CLIPBOARD_IMAGE_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE, TransferCancel,
};
use rubylight_protocol::clipboard_sync::{
    BlobRef, FileChunkRequest, FileOffer, Frame, INLINE_THRESHOLD_BYTES, MAX_BLOB_BYTES,
    MIME_FILE_OFFER, MIME_PNG, content_hash_file_offer, content_hash_rgba, content_hash_text,
};

use crate::clipboard_files::{ClientStagingGuard, LocalFileOffer, came_from_a_pc};
use crate::strings::tr;
use crate::workstation::clipboard::exclude_browser_code;

/// Platform clipboard abstraction used by live clipboard sync (SDL3 + OS file helpers in
/// production; an in-memory fake in tests).
pub trait Clipboard {
    /// The text, empty while there is none.
    fn text(&self) -> Result<String, String>;
    fn set_text(&mut self, text: &str) -> Result<(), String>;
    /// Whether the clipboard currently holds local file references (`CF_HDROP`,
    /// `text/uri-list`, or Finder URLs).
    fn holds_files(&self) -> bool;
    /// Like [`Self::holds_files`], allowing the OS backend to skip background file-offer probes
    /// when `files_upload` is disabled.
    fn holds_files_for_sync(&self, files_upload: bool) -> bool {
        let _ = files_upload;
        self.holds_files()
    }

    /// Reads an image currently on the clipboard as PNG bytes, or `Ok(None)` if none.
    fn read_png(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    /// Reads an image currently on the clipboard in raw container form without synchronous
    /// PNG encoding or pixel hashing on the caller's thread.
    fn read_raw_image(&self) -> Result<Option<crate::clipboard::Local>, String> {
        Ok(self.read_png()?.map(crate::clipboard::Local::Png))
    }
    /// Writes a PNG image onto the clipboard.
    fn write_png(&mut self, _png: &[u8]) -> Result<(), String> {
        Err("image clipboard unsupported".into())
    }
    /// Writes an already-decoded/prepared image onto the clipboard (avoids re-decoding PNGs).
    fn write_prepared_png(
        &mut self,
        prepared: crate::clipboard::Prepared,
        png: &[u8],
    ) -> Result<(), String> {
        let _ = prepared;
        self.write_png(png)
    }
    /// Atomically writes both UTF-8 text and a PNG image onto the clipboard.
    fn write_text_and_png(&mut self, text: &str, _png: &[u8]) -> Result<(), String> {
        self.set_text(text)
    }
    /// Atomically writes UTF-8 text and an already-decoded/prepared image onto the clipboard.
    fn write_text_and_prepared_png(
        &mut self,
        text: &str,
        prepared: crate::clipboard::Prepared,
        png: &[u8],
    ) -> Result<(), String> {
        let _ = prepared;
        self.write_text_and_png(text, png)
    }
    /// Reads local file paths currently on the OS clipboard.
    fn read_files(&self) -> Result<Vec<PathBuf>, String> {
        Ok(Vec::new())
    }
    /// Writes local file paths onto the OS clipboard for native `Ctrl+V`/`Cmd+V`.
    fn write_files(&mut self, _paths: &[PathBuf]) -> Result<(), String> {
        Err("file clipboard unsupported".into())
    }
    /// Skip reading the local clipboard at stream start (on iOS 16+, reading `UIPasteboard`
    /// without a user paste action triggers the system "Allow Paste" permission prompt).
    fn skip_startup_baseline(&self) -> bool {
        false
    }
    /// Cheap metadata check before reading clipboard text (on iOS, checks `hasStrings` without
    /// prompting the user).
    fn should_read_text(&self) -> bool {
        true
    }
    /// Cheap metadata check before reading clipboard PNG image (on iOS, checks `hasImages`).
    fn should_read_png(&self) -> bool {
        true
    }
    /// Monotonic OS clipboard generation counter (`UIPasteboard.changeCount` on iOS) that avoids
    /// reading pasteboard content — and triggering iOS 16+ paste alert banners — when unchanged or
    /// reflecting our own write.
    fn change_count(&self) -> Option<i64> {
        None
    }
}

/// SDL3 + native OS clipboard backend. Main thread.
pub struct Sdl;

impl Clipboard for Sdl {
    #[cfg(windows)]
    fn holds_files(&self) -> bool {
        use windows::Win32::System::DataExchange::{
            IsClipboardFormatAvailable, RegisterClipboardFormatW,
        };
        use windows::core::w;
        const CF_HDROP: u32 = 15;
        let promised = [
            w!("FileGroupDescriptorW"),
            w!("FileGroupDescriptor"),
            w!("FileContents"),
            w!("FileNameW"),
            w!("Shell IDList Array"),
        ];
        // SAFETY: queries that leave the clipboard closed; the names are NUL-terminated.
        unsafe {
            IsClipboardFormatAvailable(CF_HDROP).is_ok()
                || promised.into_iter().any(|name| {
                    let format = RegisterClipboardFormatW(name);
                    format != 0 && IsClipboardFormatAvailable(format).is_ok()
                })
        }
    }

    #[cfg(not(windows))]
    fn holds_files(&self) -> bool {
        crate::clipboard_files::has_os_files()
    }

    #[cfg(not(windows))]
    fn holds_files_for_sync(&self, files_upload: bool) -> bool {
        crate::clipboard_files::has_os_files_with_probe(files_upload)
    }

    fn text(&self) -> Result<String, String> {
        use sdl3_sys::everything::*;
        // SAFETY: SDL returns a NUL-terminated buffer we free, or null on failure.
        unsafe {
            if !SDL_HasClipboardText() {
                return Ok(String::new());
            }
            let text = SDL_GetClipboardText();
            if text.is_null() {
                return Err(crate::sdl::error());
            }
            let value = std::ffi::CStr::from_ptr(text)
                .to_string_lossy()
                .into_owned();
            SDL_free(text.cast());
            Ok(value)
        }
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        use sdl3_sys::everything::*;
        let text = std::ffi::CString::new(text).map_err(|e| e.to_string())?;
        // SAFETY: a NUL-terminated string SDL copies.
        if unsafe { SDL_SetClipboardText(text.as_ptr()) } {
            Ok(())
        } else {
            Err(crate::sdl::error())
        }
    }

    fn read_png(&self) -> Result<Option<Vec<u8>>, String> {
        match crate::clipboard::read()? {
            Some(local) => crate::clipboard::to_png(local).map(Some),
            None => Ok(None),
        }
    }

    fn read_raw_image(&self) -> Result<Option<crate::clipboard::Local>, String> {
        crate::clipboard::read()
    }

    fn write_png(&mut self, png: &[u8]) -> Result<(), String> {
        let prepared = crate::clipboard::from_png(png)?;
        crate::clipboard::write(prepared)
    }

    fn write_prepared_png(
        &mut self,
        prepared: crate::clipboard::Prepared,
        _png: &[u8],
    ) -> Result<(), String> {
        crate::clipboard::write(prepared)
    }

    fn write_text_and_png(&mut self, text: &str, png: &[u8]) -> Result<(), String> {
        let prepared = crate::clipboard::from_png(png)?;
        crate::clipboard::write_text_and_image(text, prepared)
    }

    fn write_text_and_prepared_png(
        &mut self,
        text: &str,
        prepared: crate::clipboard::Prepared,
        _png: &[u8],
    ) -> Result<(), String> {
        crate::clipboard::write_text_and_image(text, prepared)
    }

    fn read_files(&self) -> Result<Vec<PathBuf>, String> {
        crate::clipboard_files::read_os_files()
    }

    fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        crate::clipboard_files::write_os_files(paths)
    }

    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    fn skip_startup_baseline(&self) -> bool {
        true
    }

    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    fn should_read_text(&self) -> bool {
        crate::ios_bridge::pasteboard_has_strings()
    }

    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    fn should_read_png(&self) -> bool {
        crate::ios_bridge::pasteboard_has_image()
    }

    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    fn change_count(&self) -> Option<i64> {
        Some(crate::ios_bridge::pasteboard_change_count())
    }
}

/// Result of walking and hashing a local file offer off the SDL main thread.
pub struct PreparedFiles {
    pub offer: LocalFileOffer,
    pub offer_hash: u64,
    pub json: String,
}

impl std::fmt::Debug for PreparedFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedFiles")
            .field("offer_hash", &self.offer_hash)
            .field("json_len", &self.json.len())
            .finish()
    }
}

impl PartialEq for PreparedFiles {
    fn eq(&self, other: &Self) -> bool {
        self.offer.offer == other.offer.offer
            && self.offer.paths == other.offer.paths
            && self.offer_hash == other.offer_hash
            && self.json == other.json
    }
}

/// Out-of-band HTTPS or local CPU/filesystem clipboard work executed off the SDL main thread.
#[derive(Debug, PartialEq, Eq)]
pub enum AsyncAction {
    PrepareBaselineFiles {
        paths: Vec<PathBuf>,
    },
    PrepareBaselineImage {
        local: crate::clipboard::Local,
    },
    PrepareLocalFiles {
        seq: u64,
        paths: Vec<PathBuf>,
    },
    PrepareLocalImage {
        seq: u64,
        text: Option<String>,
        local: crate::clipboard::Local,
    },
    PrepareIncoming {
        seq: u64,
        data: Vec<u8>,
        companion_text: Option<String>,
    },
    UploadBlob {
        seq: u64,
        mime: &'static str,
        data: Vec<u8>,
        companion_text: Option<String>,
        content_hash: Option<u64>,
    },
    DownloadBlob {
        seq: u64,
        blob_ref: BlobRef,
        companion_text: Option<String>,
    },
    DownloadFiles {
        seq: u64,
        offer: FileOffer,
    },
    ServeFileChunk {
        req: FileChunkRequest,
        path: PathBuf,
    },
    RejectFileChunk {
        ticket: String,
        reason: String,
    },
}

/// Result posted back to the SDL main thread via `Notice::ClipboardSyncAsync`.
pub enum AsyncDone {
    BaselineFiles {
        offer: Result<PreparedFiles, String>,
    },
    BaselineImage {
        pixel_hash: Option<u64>,
    },
    LocalFilesPrepared {
        seq: u64,
        result: Result<PreparedFiles, String>,
    },
    LocalImagePrepared {
        seq: u64,
        text: Option<String>,
        result: Result<(Vec<u8>, Option<u64>), String>,
    },
    BlobUploaded {
        seq: u64,
        blob_ref: BlobRef,
        companion_text: Option<String>,
        content_hash: Option<u64>,
    },
    BlobDownloaded {
        seq: u64,
        mime: String,
        data: Vec<u8>,
        /// Pre-validated and decoded PNG + pixel hash produced off the SDL main thread.
        prepared: Option<(crate::clipboard::Prepared, u64)>,
        companion_text: Option<String>,
    },
    FilesDownloaded {
        seq: u64,
        staging: ClientStagingGuard,
        paths: Vec<PathBuf>,
    },
    InvalidImage(u64, String),
    ChunkServed,
    Failed(String),
}

/// What the stream does after a clipboard step.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub sends: Vec<ClientMessage>,
    pub actions: Vec<AsyncAction>,
    /// Said once per kind of trouble.
    pub toast: Option<&'static str>,
    pending: Vec<PendingLocal>,
}

/// One stream's clipboard sync.
pub struct Sync<C> {
    clipboard: C,
    rules: ClipboardSync,
    /// Kinds of trouble already toasted.
    told: u8,
    /// Last synced image pixel hash (baseline, received, or sent) so late OS clipboard
    /// notifications beyond the 5 s echo window never bounce an already-synced image.
    last_pixel_hash: Option<u64>,
    /// Active local OS file offer served on demand when the host sends `KIND_FILE_CHUNK_REQ`.
    active_local_offer: Option<LocalFileOffer>,
    /// RAII temp-staging directory for host-copied files currently on this device's clipboard.
    staging: Option<ClientStagingGuard>,
    /// Last observed `Clipboard::change_count()` (iOS `UIPasteboard.changeCount`) to avoid
    /// redundant reads and suppress echoes of our own writes without touching pasteboard contents.
    last_change_count: Option<i64>,
    /// SDL can announce the leading text after the companion image was queued.
    written_text: Option<u64>,
    /// Both local and received copies supersede work queued for older clipboard contents.
    local_seq: u64,
    /// Ends the transfers of the newest copy once a newer one comes: they share one thread,
    /// so the newest would wait for every older one.
    transfers: Arc<TransferCancel>,
    /// The files copied here last. Announcing the same ones again keeps their upload running.
    copied_paths: Vec<PathBuf>,
    /// Hash of the startup baseline file offer so initial duplicate change events are suppressed.
    baseline_file_hash: Option<u64>,
    /// False once a remote clipboard write overwrites the startup clipboard.
    baseline_valid: bool,
    /// The stream is or was a side of a split screen ([`Self::beside_another_pc`]).
    split_side: bool,
}

const TOLD_LARGE: u8 = 1;
const TOLD_WRITE: u8 = 2;
const TOLD_READ: u8 = 4;
const TOLD_IMAGE: u8 = 8;
const TOLD_REFUSED: u8 = 16;

impl<C: Clipboard> Sync<C> {
    /// Starts text-only clipboard sync (preserves existing default for hosts without image/file caps).
    #[cfg(test)]
    pub fn start(clipboard: C) -> (Self, ClientMessage, Vec<AsyncAction>) {
        Self::start_with_caps(clipboard, false, false, false)
    }

    /// Starts clipboard sync with negotiated image and directional OS file copy/paste capabilities.
    /// Expensive baseline file-tree walks and PNG conversions are returned as [`AsyncAction`]s to
    /// run off the SDL main thread.
    pub fn start_with_caps(
        clipboard: C,
        images: bool,
        files_upload: bool,
        files_download: bool,
    ) -> (Self, ClientMessage, Vec<AsyncAction>) {
        #[cfg(target_os = "linux")]
        crate::clipboard_files::configure_wayland_data_control();

        let mut rules = ClipboardSync::with_file_directions(images, files_upload, files_download);
        let mut startup_actions = Vec::new();
        if clipboard.skip_startup_baseline() {
            // Avoid triggering iOS 16+ "Allow Paste" banner at stream start.
        } else if files_upload && clipboard.holds_files() {
            if let Ok(paths) = clipboard.read_files()
                && !paths.is_empty()
            {
                startup_actions.push(AsyncAction::PrepareBaselineFiles { paths });
            }
        } else {
            match clipboard.text().map(exclude_browser_code) {
                Ok(text) => rules.baseline((!text.is_empty()).then_some(ClipboardItem::Text(text))),
                Err(error) => eprintln!(
                    "nightjar: clipboard sync: could not read the clipboard at the start: {error}"
                ),
            }
            if images
                && clipboard.should_read_png()
                && let Ok(Some(local)) = clipboard.read_raw_image()
            {
                startup_actions.push(AsyncAction::PrepareBaselineImage { local });
            }
        }
        let last_change_count = clipboard.change_count();
        let hello = rules.hello();
        (
            Self {
                clipboard,
                rules,
                told: 0,
                last_pixel_hash: None,

                active_local_offer: None,
                staging: None,
                last_change_count,
                written_text: None,
                local_seq: 0,
                transfers: Arc::default(),
                copied_paths: Vec::new(),
                baseline_file_hash: None,
                baseline_valid: true,
                split_side: false,
            },
            hello,
            startup_actions,
        )
    }

    /// The stream shares the window with another PC's: files a PC copied stay here from now on. That
    /// holds until this stream ends, for the side that is left too, as the clipboard may still hold
    /// what the other PC copied.
    pub fn beside_another_pc(&mut self) {
        self.split_side = true;
    }

    fn next_copy(&mut self) -> u64 {
        std::mem::take(&mut self.transfers).cancel();
        self.copied_paths.clear();
        self.local_seq = self.local_seq.wrapping_add(1);
        self.local_seq
    }

    /// What ends the transfers this copy asks for from now on.
    pub fn transfers(&self) -> Arc<TransferCancel> {
        self.transfers.clone()
    }

    fn tell(&mut self, kind: u8, toast: &'static str) -> Option<&'static str> {
        let first = self.told & kind == 0;
        self.told |= kind;
        first.then_some(toast)
    }

    /// The clipboard here changed.
    pub fn changed(&mut self, now: Instant) -> Step {
        if let Some(count) = self.clipboard.change_count() {
            if self.last_change_count == Some(count) {
                return Step::default();
            }
            self.last_change_count = Some(count);
            // A new OS generation is a new copy even if it repeats the text we wrote.
            self.written_text = None;
        }
        // 1. OS clipboard files: read path list quickly and walk/hash files off the main thread.
        if self
            .clipboard
            .holds_files_for_sync(self.rules.files_upload())
        {
            self.last_pixel_hash = None;
            if !self.rules.files_upload() {
                self.next_copy();
                eprintln!("nightjar: clipboard sync: copied files stay here; not synced");
                return Step::default();
            }
            let paths = match self.clipboard.read_files() {
                Ok(paths)
                    if paths.is_empty()
                        || (self.split_side && came_from_a_pc(&paths))
                        || self.staging.as_ref().is_some_and(|guard| {
                            paths.iter().any(|p| p.starts_with(guard.dir()))
                        }) =>
                {
                    return Step::default();
                }
                Ok(paths) => paths,
                Err(error) => {
                    eprintln!("nightjar: clipboard sync: could not read copied files: {error}");
                    return Step::default();
                }
            };
            self.written_text = None;
            if self.copied_paths == paths {
                self.local_seq = self.local_seq.wrapping_add(1);
            } else {
                self.next_copy();
                self.copied_paths.clone_from(&paths);
            }
            return Step {
                actions: vec![AsyncAction::PrepareLocalFiles {
                    seq: self.local_seq,
                    paths,
                }],
                ..Step::default()
            };
        }

        // 2. Text and/or image: read raw image container without blocking on PNG conversion/hashing.
        let text = if !self.clipboard.should_read_text() {
            String::new()
        } else {
            match self.clipboard.text().map(exclude_browser_code) {
                Ok(text) => text,
                Err(error) => {
                    eprintln!("nightjar: clipboard sync: could not read the clipboard: {error}");
                    let toast = self.tell(
                        TOLD_READ,
                        tr("Clipboard sync could not read this device’s clipboard."),
                    );
                    return Step {
                        toast,
                        ..Step::default()
                    };
                }
            }
        };
        let raw_image = if self.rules.images() && self.clipboard.should_read_png() {
            match self.clipboard.read_raw_image() {
                Ok(image) => image,
                Err(error) => {
                    eprintln!("nightjar: clipboard sync: could not read image: {error}");
                    None
                }
            }
        } else {
            None
        };

        if raw_image.is_none() && self.written_text == Some(content_hash_text(&text)) {
            return Step::default();
        }
        self.written_text = None;
        self.next_copy();
        if let Some(local) = raw_image {
            let companion_text = (!text.is_empty() && !text.contains('\0')).then_some(text);
            return Step {
                actions: vec![AsyncAction::PrepareLocalImage {
                    seq: self.local_seq,
                    text: companion_text,
                    local,
                }],
                ..Step::default()
            };
        }

        self.last_pixel_hash = None;
        self.baseline_file_hash = None;
        match self.rules.prepare_local(ClipboardItem::Text(text), now) {
            PreparedLocal::Send(pending) => {
                let msg = pending.message().clone();
                Step {
                    sends: vec![msg],
                    pending: vec![pending],
                    ..Step::default()
                }
            }
            PreparedLocal::Skip => Step::default(),
            PreparedLocal::TooLarge(bytes) => {
                eprintln!("nightjar: clipboard sync: a copy of {bytes} bytes is too large to send");
                let toast = self.tell(
                    TOLD_LARGE,
                    tr("This copy is too large for clipboard sync. Send it with Send clipboard to PC."),
                );
                Step {
                    toast,
                    ..Step::default()
                }
            }
        }
    }

    /// Commits local clipboard frames after the session sends them so failed sends remain retryable.
    pub fn confirm_sent(&mut self, step: &mut Step) {
        for pending in step.pending.drain(..) {
            self.rules.confirm_local(&pending);
        }
    }

    /// A frame from the PC.
    pub fn received(&mut self, frame: Frame, now: Instant) -> Step {
        let refused = match self.rules.received(frame, now) {
            Received::Apply(ClipboardItem::Text(text)) => {
                if self
                    .clipboard
                    .holds_files_for_sync(self.rules.files_upload())
                    && !self.rules.files()
                {
                    eprintln!(
                        "nightjar: clipboard sync: kept the files copied here instead of the PC's text"
                    );
                    return Step::default();
                }
                self.next_copy();
                self.baseline_valid = false;
                self.baseline_file_hash = None;
                self.last_pixel_hash = None;
                self.staging = None;
                return match self.clipboard.set_text(&text) {
                    Ok(()) => {
                        self.written_text = Some(content_hash_text(&text));
                        self.last_change_count = self.clipboard.change_count();
                        Step::default()
                    }
                    Err(error) => {
                        eprintln!(
                            "nightjar: clipboard sync: could not put the PC's copy on the clipboard: {error}"
                        );
                        let toast = self.tell(
                            TOLD_WRITE,
                            tr("Clipboard sync could not put the PC’s copy on this device’s clipboard."),
                        );
                        Step {
                            toast,
                            ..Step::default()
                        }
                    }
                };
            }
            Received::Apply(ClipboardItem::Png(data)) => return self.prepare_incoming(data, None),
            Received::Apply(ClipboardItem::TextAndPng { text, png }) => {
                return self.prepare_incoming(png, Some(text));
            }
            Received::Apply(ClipboardItem::BlobRef {
                reference,
                compound_text,
            }) => {
                return Step {
                    actions: vec![AsyncAction::DownloadBlob {
                        seq: self.next_copy(),
                        blob_ref: reference,
                        companion_text: compound_text,
                    }],
                    ..Step::default()
                };
            }
            Received::Apply(ClipboardItem::Files(offer)) => {
                return Step {
                    actions: vec![AsyncAction::DownloadFiles {
                        seq: self.next_copy(),
                        offer,
                    }],
                    ..Step::default()
                };
            }
            Received::Apply(ClipboardItem::FileChunkRequest(req)) => {
                if let Some(offer) = self
                    .active_local_offer
                    .as_ref()
                    .filter(|o| o.offer.id == req.id)
                    && let Some(Some(path)) = offer.paths.get(req.index as usize)
                {
                    return Step {
                        actions: vec![AsyncAction::ServeFileChunk {
                            req,
                            path: path.clone(),
                        }],
                        ..Step::default()
                    };
                }
                eprintln!(
                    "nightjar: clipboard sync: rejecting file chunk request for unknown/superseded offer"
                );
                return Step {
                    actions: vec![AsyncAction::RejectFileChunk {
                        ticket: req.ticket,
                        reason: "offer_not_found".into(),
                    }],
                    ..Step::default()
                };
            }
            Received::Nothing => return Step::default(),
            Received::Refused(refused) => refused,
        };
        eprintln!(
            "nightjar: clipboard sync: refused the PC's copy: {}",
            refused.reason()
        );
        let toast = if refused == Refused::Images {
            self.tell(
                TOLD_IMAGE,
                tr("The PC copied an image. Clipboard sync carries text; use Copy PC image here."),
            )
        } else {
            self.tell(
                TOLD_REFUSED,
                tr("Clipboard sync could not use a copy from the PC."),
            )
        };
        Step {
            toast,
            ..Step::default()
        }
    }

    fn prepare_incoming(&mut self, data: Vec<u8>, companion_text: Option<String>) -> Step {
        Step {
            actions: vec![AsyncAction::PrepareIncoming {
                seq: self.next_copy(),
                data,
                companion_text,
            }],
            ..Step::default()
        }
    }

    /// Handles the completion of an out-of-band HTTPS / preparation worker task on the main thread.
    pub fn async_done(&mut self, done: AsyncDone, now: Instant) -> Step {
        // Dropping a stale file result also releases its staging directory.
        match &done {
            AsyncDone::BlobUploaded { seq, .. }
            | AsyncDone::BlobDownloaded { seq, .. }
            | AsyncDone::FilesDownloaded { seq, .. }
            | AsyncDone::InvalidImage(seq, _)
                if *seq != self.local_seq =>
            {
                return Step::default();
            }
            _ => {}
        }
        match done {
            AsyncDone::InvalidImage(_, error) => {
                eprintln!("nightjar: clipboard sync: rejected image: {error}");
                Step {
                    toast: self.tell(
                        TOLD_REFUSED,
                        tr("Clipboard sync could not use a copy from the PC."),
                    ),
                    ..Step::default()
                }
            }
            AsyncDone::BaselineFiles { offer } => {
                if let Ok(prepared) = offer
                    && self.baseline_valid
                {
                    self.baseline_file_hash = Some(prepared.offer_hash);
                    if self.local_seq == 0 {
                        self.rules
                            .baseline(Some(ClipboardItem::Files(prepared.offer.offer)));
                    }
                }
                Step::default()
            }
            AsyncDone::BaselineImage { pixel_hash } => {
                if self.baseline_valid {
                    self.last_pixel_hash = pixel_hash;
                }
                Step::default()
            }
            AsyncDone::LocalFilesPrepared { seq, result } => {
                if seq != self.local_seq {
                    return Step::default();
                }
                let prepared = match result {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        eprintln!("nightjar: clipboard sync: skipped copied files: {error}");
                        return Step::default();
                    }
                };
                if self.baseline_file_hash.take() == Some(prepared.offer_hash)
                    && self.last_change_count.is_none()
                {
                    return Step::default();
                }
                if prepared.json.len() > INLINE_THRESHOLD_BYTES {
                    self.active_local_offer = Some(prepared.offer);
                    return Step {
                        actions: vec![AsyncAction::UploadBlob {
                            seq,
                            mime: MIME_FILE_OFFER,
                            data: prepared.json.into_bytes(),
                            companion_text: None,
                            content_hash: None,
                        }],
                        ..Step::default()
                    };
                }
                match self
                    .rules
                    .prepare_local(ClipboardItem::Files(prepared.offer.offer.clone()), now)
                {
                    PreparedLocal::Send(pending) => {
                        self.active_local_offer = Some(prepared.offer);
                        let msg = pending.message().clone();
                        Step {
                            sends: vec![msg],
                            pending: vec![pending],
                            ..Step::default()
                        }
                    }
                    PreparedLocal::Skip | PreparedLocal::TooLarge(_) => Step::default(),
                }
            }
            AsyncDone::LocalImagePrepared { seq, text, result } => {
                if seq != self.local_seq {
                    return Step::default();
                }
                let (png, pixel_hash) = match result {
                    Ok(ready) => ready,
                    Err(error) => {
                        eprintln!("nightjar: clipboard sync: could not encode image: {error}");
                        return Step::default();
                    }
                };
                if pixel_hash.is_some() && pixel_hash == self.last_pixel_hash {
                    return Step::default();
                }
                if pixel_hash.is_some_and(|h| self.rules.is_recent_hash(h, now)) {
                    self.last_pixel_hash = pixel_hash;
                    return Step::default();
                }
                if png.len() > MAX_BLOB_BYTES {
                    self.last_pixel_hash = None;
                    eprintln!(
                        "nightjar: clipboard sync: image of {} bytes exceeds limit",
                        png.len()
                    );
                    let toast = self.tell(
                        TOLD_LARGE,
                        tr("This copy is too large for clipboard sync. Send it with Send clipboard to PC."),
                    );
                    return Step {
                        toast,
                        ..Step::default()
                    };
                }
                self.baseline_file_hash = None;
                if png.len() <= INLINE_THRESHOLD_BYTES {
                    if let Some(text) = text
                        && let Some((tp, ip)) = self.rules.prepare_local_compound(
                            text,
                            ClipboardItem::Png(png.clone()),
                            now,
                        )
                    {
                        self.last_pixel_hash = pixel_hash;
                        let sends = vec![tp.message().clone(), ip.message().clone()];
                        return Step {
                            sends,
                            pending: vec![tp, ip],
                            ..Step::default()
                        };
                    }
                    return match self.rules.prepare_local(ClipboardItem::Png(png), now) {
                        PreparedLocal::Send(pending) => {
                            self.last_pixel_hash = pixel_hash;
                            let msg = pending.message().clone();
                            Step {
                                sends: vec![msg],
                                pending: vec![pending],
                                ..Step::default()
                            }
                        }
                        PreparedLocal::Skip | PreparedLocal::TooLarge(_) => Step::default(),
                    };
                }
                // Large PNG (> 60 KiB): upload out-of-band via paired HTTPS and emit KIND_REF.
                Step {
                    actions: vec![AsyncAction::UploadBlob {
                        seq,
                        mime: MIME_PNG,
                        data: png,
                        companion_text: text,
                        content_hash: pixel_hash,
                    }],
                    ..Step::default()
                }
            }
            AsyncDone::BlobUploaded {
                seq: _,
                blob_ref,
                companion_text,
                content_hash,
            } => {
                let is_png_blob = blob_ref.mime == MIME_PNG;
                let item = ClipboardItem::BlobRef {
                    reference: blob_ref,
                    compound_text: None,
                };
                if let Some(text) = companion_text
                    && let Some((tp, ip)) =
                        self.rules.prepare_local_compound(text, item.clone(), now)
                {
                    if let Some(h) = content_hash {
                        self.rules.record_content_hash(h, now);
                        self.last_pixel_hash = Some(h);
                    }
                    let sends = vec![tp.message().clone(), ip.message().clone()];
                    return Step {
                        sends,
                        pending: vec![tp, ip],
                        ..Step::default()
                    };
                }
                match self.rules.prepare_local(item, now) {
                    PreparedLocal::Send(pending) => {
                        if let Some(h) = content_hash {
                            self.rules.record_content_hash(h, now);
                            if is_png_blob {
                                self.last_pixel_hash = Some(h);
                            }
                        }
                        let msg = pending.message().clone();
                        Step {
                            sends: vec![msg],
                            pending: vec![pending],
                            ..Step::default()
                        }
                    }
                    _ => Step::default(),
                }
            }
            AsyncDone::BlobDownloaded {
                seq,
                mime,
                data,
                prepared,
                companion_text,
            } => {
                if mime == MIME_FILE_OFFER {
                    if let Some(offer) = FileOffer::decode_json(&data)
                        && self.rules.files_download()
                    {
                        return Step {
                            actions: vec![AsyncAction::DownloadFiles { seq, offer }],
                            ..Step::default()
                        };
                    }
                    return Step::default();
                }
                if mime != MIME_PNG {
                    return Step::default();
                }
                let Some((prepared, pixel_hash)) = prepared else {
                    return Step::default();
                };
                self.rules.record_content_hash(pixel_hash, now);
                self.baseline_valid = false;
                self.baseline_file_hash = None;
                self.last_pixel_hash = Some(pixel_hash);
                self.written_text = None;
                self.staging = None;
                let res = if let Some(text) = companion_text {
                    self.rules
                        .record_content_hash(content_hash_text(&text), now);
                    self.clipboard
                        .write_text_and_prepared_png(&text, prepared, &data)
                } else {
                    self.clipboard.write_prepared_png(prepared, &data)
                };
                if let Err(error) = res {
                    eprintln!(
                        "nightjar: clipboard sync: could not write downloaded image: {error}"
                    );
                    let toast = self.tell(TOLD_WRITE, tr("Clipboard sync could not put the PC’s copy on this device’s clipboard."));
                    return Step {
                        toast,
                        ..Step::default()
                    };
                } else {
                    self.last_change_count = self.clipboard.change_count();
                }
                Step::default()
            }
            AsyncDone::FilesDownloaded {
                seq: _,
                staging,
                paths,
            } => {
                self.baseline_valid = false;
                self.baseline_file_hash = None;
                self.written_text = None;
                self.staging = Some(staging);
                if let Err(error) = self.clipboard.write_files(&paths) {
                    eprintln!(
                        "nightjar: clipboard sync: could not place downloaded files on clipboard: {error}"
                    );
                } else {
                    self.last_change_count = self.clipboard.change_count();
                }
                Step::default()
            }
            AsyncDone::ChunkServed => Step::default(),
            AsyncDone::Failed(error) => {
                eprintln!("nightjar: clipboard sync async error: {error}");
                Step::default()
            }
        }
    }

    /// A `0x5508` message from the PC that was not a frame.
    pub fn rejected(&mut self, bytes: usize) -> Step {
        eprintln!(
            "nightjar: clipboard sync: dropped a {bytes}-byte message that is not a clipboard frame"
        );
        let toast = self.tell(
            TOLD_REFUSED,
            tr("Clipboard sync could not use a copy from the PC."),
        );
        Step {
            toast,
            ..Step::default()
        }
    }
}

fn check_image_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(format!("empty {width}x{height} image"));
    }
    if width > MAX_IMAGE_SIDE
        || height > MAX_IMAGE_SIDE
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(format!(
            "image {width}x{height} exceeds {MAX_IMAGE_SIDE}px side or {MAX_IMAGE_PIXELS} pixels"
        ));
    }
    Ok(())
}

fn validate_bmp_header_dimensions(bmp: &[u8]) -> Result<(), String> {
    use crate::clipboard::bmp::{FILE_HEADER, u32_at};
    if !bmp.starts_with(b"BM") {
        return Ok(());
    }
    let Some(header) = u32_at(bmp, FILE_HEADER) else {
        return Ok(());
    };
    if header == 12 {
        let Some(w_bytes) = bmp.get(FILE_HEADER + 4..FILE_HEADER + 6) else {
            return Ok(());
        };
        let Some(h_bytes) = bmp.get(FILE_HEADER + 6..FILE_HEADER + 8) else {
            return Ok(());
        };
        let width = u32::from(u16::from_le_bytes([w_bytes[0], w_bytes[1]]));
        let height = u32::from(u16::from_le_bytes([h_bytes[0], h_bytes[1]]));
        return check_image_dimensions(width, height);
    }
    if header >= 40 {
        let Some(w_raw) = u32_at(bmp, FILE_HEADER + 4) else {
            return Ok(());
        };
        let Some(h_raw) = u32_at(bmp, FILE_HEADER + 8) else {
            return Ok(());
        };
        let width_signed = w_raw as i32;
        if width_signed <= 0 {
            return Err(format!("invalid BMP width {width_signed}"));
        }
        let width = width_signed as u32;
        let height = (h_raw as i32).unsigned_abs();
        return check_image_dimensions(width, height);
    }
    Ok(())
}

/// Decodes a local clipboard BMP directly into validated RGBA8 pixels without any PNG
/// intermediate or double decode.
fn decode_local_bmp_rgba(bmp: &[u8]) -> Result<image::RgbaImage, String> {
    validate_bmp_header_dimensions(bmp)?;
    let image = crate::clipboard::decode_bmp(bmp)?;
    let (width, height) = image.dimensions();
    check_image_dimensions(width, height)?;
    Ok(image)
}

fn rgba_pixel_hash(image: &image::RgbaImage) -> u64 {
    let (width, height) = image.dimensions();
    content_hash_rgba(width, height, image.as_raw())
}

fn encode_rgba_png(image: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let png = crate::clipboard::encode_png(image)?;
    if png.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(format!(
            "encoded PNG is {} bytes, over {MAX_CLIPBOARD_IMAGE_BYTES}",
            png.len()
        ));
    }
    Ok(png)
}

fn prepare_local_image(local: crate::clipboard::Local) -> Result<(Vec<u8>, Option<u64>), String> {
    match local {
        crate::clipboard::Local::Png(png) => {
            let hash = crate::clipboard::png_pixel_hash(&png);
            Ok((png, hash))
        }
        crate::clipboard::Local::Bmp(bmp) => {
            let rgba = decode_local_bmp_rgba(&bmp)?;
            let hash = Some(rgba_pixel_hash(&rgba));
            let png = encode_rgba_png(&rgba)?;
            Ok((png, hash))
        }
    }
}

fn prepare_files_off_thread(paths: &[PathBuf]) -> Result<PreparedFiles, String> {
    let offer = LocalFileOffer::collect(paths)?;
    // Only the startup notification is compared to the baseline. Include source paths and dates.
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut baseline = DefaultHasher::new();
    content_hash_file_offer(&offer.offer).hash(&mut baseline);
    paths.hash(&mut baseline);
    for entry in &offer.offer.files {
        entry.mtime.hash(&mut baseline);
    }
    let offer_hash = baseline.finish();
    let json = offer.offer.encode_json().unwrap_or_default();
    Ok(PreparedFiles {
        offer,
        offer_hash,
        json,
    })
}

fn prepare_incoming_png(seq: u64, data: Vec<u8>, companion_text: Option<String>) -> AsyncDone {
    match crate::clipboard::prepare_png_with_hash(&data) {
        Ok(prepared) => AsyncDone::BlobDownloaded {
            seq,
            mime: MIME_PNG.into(),
            data,
            prepared: Some(prepared),
            companion_text,
        },
        Err(error) => AsyncDone::InvalidImage(seq, error),
    }
}

/// Runs one background clipboard action (`Prepare*`, `UploadBlob`, `DownloadBlob`,
/// `DownloadFiles`, or file chunk I/O) off the SDL main thread.
pub fn run_async_action(
    client: Option<&nightjar_core::http::HostClient>,
    action: AsyncAction,
    stop: &TransferCancel,
) -> AsyncDone {
    match action {
        AsyncAction::PrepareIncoming {
            seq,
            data,
            companion_text,
        } => prepare_incoming_png(seq, data, companion_text),
        AsyncAction::PrepareBaselineFiles { paths } => AsyncDone::BaselineFiles {
            offer: prepare_files_off_thread(&paths),
        },
        AsyncAction::PrepareBaselineImage { local } => {
            let pixel_hash = match local {
                crate::clipboard::Local::Png(png) => crate::clipboard::png_pixel_hash(&png),
                crate::clipboard::Local::Bmp(bmp) => decode_local_bmp_rgba(&bmp)
                    .ok()
                    .map(|rgba| rgba_pixel_hash(&rgba)),
            };
            AsyncDone::BaselineImage { pixel_hash }
        }
        AsyncAction::PrepareLocalFiles { seq, paths } => AsyncDone::LocalFilesPrepared {
            seq,
            result: prepare_files_off_thread(&paths),
        },
        AsyncAction::PrepareLocalImage { seq, text, local } => AsyncDone::LocalImagePrepared {
            seq,
            text,
            result: prepare_local_image(local),
        },
        AsyncAction::UploadBlob {
            seq,
            mime,
            data,
            companion_text,
            content_hash,
        } => match client {
            Some(client) => match client.upload_clipboard_blob(mime, &data, stop) {
                Ok(blob_ref) => AsyncDone::BlobUploaded {
                    seq,
                    blob_ref,
                    companion_text,
                    content_hash,
                },
                Err(e) => AsyncDone::Failed(format!("upload blob: {e}")),
            },
            None => AsyncDone::Failed("upload blob: not connected".into()),
        },
        AsyncAction::DownloadBlob {
            seq,
            blob_ref,
            companion_text,
        } => match client {
            Some(client) => match client.download_clipboard_blob(&blob_ref.id, stop) {
                Ok((mime, data)) => {
                    if mime == MIME_PNG {
                        prepare_incoming_png(seq, data, companion_text)
                    } else {
                        AsyncDone::BlobDownloaded {
                            seq,
                            mime,
                            data,
                            prepared: None,
                            companion_text,
                        }
                    }
                }
                Err(e) => AsyncDone::Failed(format!("download blob: {e}")),
            },
            None => AsyncDone::Failed("download blob: not connected".into()),
        },
        AsyncAction::DownloadFiles { seq, offer } => match client {
            Some(client) => match download_offer_to_staging(client, &offer, stop) {
                Ok((staging, paths)) => AsyncDone::FilesDownloaded {
                    seq,
                    staging,
                    paths,
                },
                Err(e) => AsyncDone::Failed(format!("download files: {e}")),
            },
            None => AsyncDone::Failed("download files: not connected".into()),
        },
        AsyncAction::ServeFileChunk { req, path } => match client {
            Some(client) => match read_file_chunk(&path, req.offset, req.length) {
                Ok(bytes) => match client.upload_file_transfer_chunk(&req.ticket, &bytes, stop) {
                    Ok(()) => AsyncDone::ChunkServed,
                    Err(e) => AsyncDone::Failed(format!("serve chunk: {e}")),
                },
                Err(e) => {
                    let _ = client.reject_file_transfer_chunk(&req.ticket, &e);
                    AsyncDone::Failed(format!("read chunk: {e}"))
                }
            },
            None => AsyncDone::Failed("serve chunk: not connected".into()),
        },
        AsyncAction::RejectFileChunk { ticket, reason } => {
            if let Some(client) = client {
                let _ = client.reject_file_transfer_chunk(&ticket, &reason);
            }
            AsyncDone::ChunkServed
        }
    }
}

/// Downloads all files in a host `FileOffer` into a new RAII `ClientStagingGuard`,
/// enforcing `validate_relative_path` and returning `(guard, top_level_paths)`.
pub fn download_offer_to_staging(
    client: &nightjar_core::http::HostClient,
    offer: &FileOffer,
    stop: &TransferCancel,
) -> Result<(ClientStagingGuard, Vec<PathBuf>), String> {
    if !offer.validate() {
        return Err("invalid file offer".into());
    }
    let staging = ClientStagingGuard::create(&offer.id)?;
    for (index, entry) in offer.files.iter().enumerate() {
        if entry.dir {
            staging.create_dir(&entry.path)?;
        } else {
            let mut file = staging.create_file(&entry.path)?;
            let written = client
                .download_clipboard_file_to_writer(&offer.id, index, entry.size, &mut file, stop)
                .map_err(|e| e.to_string())?;
            if written != entry.size {
                return Err(format!(
                    "downloaded size mismatch for {}: got {}, expected {}",
                    entry.path, written, entry.size
                ));
            }
        }
    }
    let top_paths = staging.top_level_paths(offer)?;
    Ok((staging, top_paths))
}

/// Reads a bounded byte range `[offset, offset + length)` from a local file for `KIND_FILE_CHUNK_REQ`.
pub fn read_file_chunk(
    path: &std::path::Path,
    offset: u64,
    length: u32,
) -> Result<Vec<u8>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let len = usize::try_from(length).map_err(|_| "chunk length overflow".to_owned())?;
    if len == 0 || len > rubylight_protocol::clipboard_sync::MAX_FILE_CHUNK_BYTES {
        return Err("chunk length out of bounds".into());
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; len];
    let mut total = 0;
    while total < len {
        let n = file.read(&mut buf[total..]).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total += n;
    }
    buf.truncate(total);
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_files::names_local_files;
    use rubylight_protocol::clipboard_sync::{
        KIND_FILE_CHUNK_REQ, KIND_FILES, KIND_PNG, KIND_REF, KIND_TEXT, MAX_PAYLOAD_BYTES,
    };

    #[derive(Default)]
    struct Fake {
        text: String,
        png: Option<Vec<u8>>,
        file_paths: Vec<PathBuf>,
        fail_read: bool,
        fail_write: bool,
        writes: u32,
        image_writes: u32,
        compound_writes: u32,
        file_writes: u32,
        files: bool,
        change_count: Option<i64>,
        reads: std::cell::Cell<u32>,
    }

    impl Clipboard for &mut Fake {
        fn holds_files(&self) -> bool {
            self.files || !self.file_paths.is_empty()
        }
        fn change_count(&self) -> Option<i64> {
            self.change_count
        }
        fn text(&self) -> Result<String, String> {
            self.reads.set(self.reads.get() + 1);
            if self.fail_read {
                Err("locked".into())
            } else {
                Ok(self.text.clone())
            }
        }
        fn set_text(&mut self, text: &str) -> Result<(), String> {
            if self.fail_write {
                return Err("locked".into());
            }
            self.writes += 1;
            self.text = text.into();
            if let Some(c) = &mut self.change_count {
                *c += 1;
            }
            Ok(())
        }
        fn read_png(&self) -> Result<Option<Vec<u8>>, String> {
            Ok(self.png.clone())
        }
        fn write_png(&mut self, png: &[u8]) -> Result<(), String> {
            if self.fail_write {
                return Err("locked".into());
            }
            self.image_writes += 1;
            self.png = Some(png.to_vec());
            Ok(())
        }
        fn write_text_and_png(&mut self, text: &str, png: &[u8]) -> Result<(), String> {
            if self.fail_write {
                return Err("locked".into());
            }
            self.compound_writes += 1;
            self.text = text.into();
            self.png = Some(png.to_vec());
            Ok(())
        }
        fn read_files(&self) -> Result<Vec<PathBuf>, String> {
            Ok(self.file_paths.clone())
        }
        fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), String> {
            if self.fail_write {
                return Err("locked".into());
            }
            self.file_writes += 1;
            self.file_paths = paths.to_vec();
            Ok(())
        }
    }

    fn tiny_png(rgba: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn is_local_prepare(action: &AsyncAction) -> bool {
        matches!(
            action,
            AsyncAction::PrepareBaselineFiles { .. }
                | AsyncAction::PrepareBaselineImage { .. }
                | AsyncAction::PrepareIncoming { .. }
                | AsyncAction::PrepareLocalFiles { .. }
                | AsyncAction::PrepareLocalImage { .. }
        )
    }

    fn drain_local<C: Clipboard>(sync: &mut Sync<C>, mut step: Step, now: Instant) -> Step {
        let mut combined_sends = std::mem::take(&mut step.sends);
        let mut combined_pending = std::mem::take(&mut step.pending);
        let mut combined_toast = step.toast;
        let mut remaining_actions = Vec::new();
        let mut queue: std::collections::VecDeque<AsyncAction> = step.actions.into();
        while let Some(action) = queue.pop_front() {
            if is_local_prepare(&action) {
                let done = run_async_action(None, action, &TransferCancel::new());
                let next = sync.async_done(done, now);
                combined_sends.extend(next.sends);
                combined_pending.extend(next.pending);
                combined_toast = combined_toast.or(next.toast);
                queue.extend(next.actions);
            } else {
                remaining_actions.push(action);
            }
        }
        Step {
            sends: combined_sends,
            actions: remaining_actions,
            toast: combined_toast,
            pending: combined_pending,
        }
    }

    fn changed_sync<C: Clipboard>(sync: &mut Sync<C>, now: Instant) -> Step {
        let step = sync.changed(now);
        drain_local(sync, step, now)
    }

    fn sent_frame(sync: &mut Sync<&mut Fake>, now: Instant) -> Frame {
        let mut step = changed_sync(sync, now);
        sync.confirm_sent(&mut step);
        assert_eq!(step.sends.len(), 1);
        match step.sends.into_iter().next() {
            Some(ClientMessage::ClipboardSync(frame)) => frame,
            other => panic!("{other:?}"),
        }
    }

    fn from_pc(token: u32, text: &str) -> Frame {
        Frame {
            kind: KIND_TEXT,
            token,
            payload: text.as_bytes().to_vec(),
        }
    }

    #[test]
    fn the_start_sends_a_hello_and_keeps_the_clipboard_here() {
        let mut fake = Fake {
            text: "before".into(),
            ..Fake::default()
        };
        let (mut sync, hello, startup) = Sync::start(&mut fake);
        assert!(startup.is_empty());
        assert!(matches!(hello, ClientMessage::ClipboardSync(ref f) if f.is_hello()));
        let now = Instant::now();
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        sync.clipboard.text = "copied".into();
        let sent = sent_frame(&mut sync, now);
        assert_eq!(
            (sent.kind, sent.payload.as_slice()),
            (KIND_TEXT, &b"copied"[..])
        );
    }

    #[test]
    fn game_sync_skips_a_copied_work_browser_invitation() {
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start(&mut fake);
        let now = Instant::now();
        crate::workstation::clipboard::remember_browser_code("invite-for-local-browser");
        sync.clipboard.text = "invite-for-local-browser".into();
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        sync.clipboard.text = "ordinary text".into();
        assert_eq!(sent_frame(&mut sync, now).payload, b"ordinary text");
    }

    #[test]
    fn failed_send_keeps_local_clipboard_retryable() {
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start(&mut fake);
        let now = Instant::now();
        sync.clipboard.text = "retry".into();
        let unsent = changed_sync(&mut sync, now);
        assert_eq!(unsent.sends.len(), 1);
        let mut retried = changed_sync(&mut sync, now);
        assert_eq!(retried.sends.len(), 1);
        sync.confirm_sent(&mut retried);
        assert_eq!(changed_sync(&mut sync, now), Step::default());
    }

    #[test]
    fn the_pcs_copy_lands_here_and_does_not_go_back() {
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start(&mut fake);
        let now = Instant::now();
        assert_eq!(
            sync.received(from_pc(7, "from the pc"), now),
            Step::default()
        );
        assert_eq!(
            (sync.clipboard.text.as_str(), sync.clipboard.writes),
            ("from the pc", 1)
        );
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        sync.clipboard.text = "mine".into();
        let mine = sent_frame(&mut sync, now);
        sync.clipboard.text = "newer".into();
        sent_frame(&mut sync, now);
        assert_eq!(sync.received(mine, now), Step::default());
        assert_eq!(
            (sync.clipboard.text.as_str(), sync.clipboard.writes),
            ("newer", 1)
        );
    }

    #[test]
    fn files_copied_here_are_not_replaced_by_the_pcs_text_nor_sent_as_paths() {
        let mut fake = Fake {
            text: "/home/me/report.pdf".into(),
            files: true,
            ..Fake::default()
        };
        let (mut sync, _, _) = Sync::start(&mut fake);
        let now = Instant::now();
        assert_eq!(
            sync.received(from_pc(7, "from the pc"), now),
            Step::default()
        );
        assert_eq!(
            (sync.clipboard.text.as_str(), sync.clipboard.writes),
            ("/home/me/report.pdf", 0)
        );
        sync.clipboard.text = "/home/me/other.pdf".into();
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        sync.clipboard.files = false;
        sync.clipboard.text = "words".into();
        sent_frame(&mut sync, now);
        assert_eq!(
            sync.received(from_pc(8, "the pc's words"), now),
            Step::default()
        );
        assert_eq!(
            (sync.clipboard.text.as_str(), sync.clipboard.writes),
            ("the pc's words", 1)
        );
    }

    #[test]
    fn only_file_addresses_count_as_files() {
        assert!(names_local_files(
            "file:///home/me/a.txt\r\nfile:///home/me/b.txt\r\n"
        ));
        assert!(names_local_files(
            "# a comment\nhttps://example.com/\nFILE:///tmp/x\n"
        ));
        assert!(!names_local_files("https://example.com/picture.png\n"));
        assert!(!names_local_files("# file:///commented\n"));
        assert!(!names_local_files(""));
    }

    #[test]
    fn trouble_is_said_once_per_kind() {
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start(&mut fake);
        let now = Instant::now();
        sync.clipboard.text = "x".repeat(MAX_PAYLOAD_BYTES + 1);
        let large = changed_sync(&mut sync, now);
        assert!(large.sends.is_empty() && large.toast.is_some());
        assert_eq!(changed_sync(&mut sync, now), Step::default());

        sync.clipboard.fail_write = true;
        assert!(sync.received(from_pc(1, "a"), now).toast.is_some());
        assert!(sync.received(from_pc(2, "b"), now).toast.is_none());

        let png = Frame {
            kind: KIND_PNG,
            token: 3,
            payload: vec![0x89],
        };
        assert!(sync.received(png.clone(), now).toast.is_some());
        assert!(sync.received(png, now).toast.is_none());

        assert!(sync.rejected(3).toast.is_some());
        assert!(
            sync.received(
                Frame {
                    kind: 9,
                    token: 4,
                    payload: vec![1]
                },
                now
            )
            .toast
            .is_none()
        );

        sync.clipboard.fail_read = true;
        assert!(changed_sync(&mut sync, now).toast.is_some());
        assert!(changed_sync(&mut sync, now).toast.is_none());
    }

    #[test]
    fn live_png_compound_burst_kind_ref_and_pixel_hash_echo_suppression() {
        let mut fake = Fake::default();
        let (mut sync, _, startup) = Sync::start_with_caps(&mut fake, true, true, true);
        let now = Instant::now();
        drain_local(
            &mut sync,
            Step {
                actions: startup,
                ..Step::default()
            },
            now,
        );
        let png = tiny_png([10, 20, 30, 255]);

        // 1. Outbound compound text + inline PNG shares one non-zero token after async prepare.
        sync.clipboard.text = "caption".into();
        sync.clipboard.png = Some(png.clone());
        let mut step = changed_sync(&mut sync, now);
        sync.confirm_sent(&mut step);
        assert_eq!(step.sends.len(), 2);
        let (t1, t2) = match (&step.sends[0], &step.sends[1]) {
            (ClientMessage::ClipboardSync(f1), ClientMessage::ClipboardSync(f2)) => {
                assert_eq!(f1.kind, KIND_TEXT);
                assert_eq!(f2.kind, KIND_PNG);
                (f1.token, f2.token)
            }
            other => panic!("{other:?}"),
        };
        assert_ne!(t1, 0);
        assert_eq!(t1, t2);

        // 2. Inbound compound burst writes both atomically and suppresses re-encoded echo.
        let png2 = tiny_png([99, 88, 77, 255]);
        assert_eq!(
            sync.received(from_pc(55, "from host"), now),
            Step::default()
        );
        let queued = sync.received(
            Frame {
                kind: KIND_PNG,
                token: 55,
                payload: png2.clone(),
            },
            now,
        );
        assert!(matches!(
            queued.actions.as_slice(),
            [AsyncAction::PrepareIncoming { .. }]
        ));
        assert_eq!(sync.clipboard.compound_writes, 0);
        sync.clipboard.png = None;
        assert_eq!(sync.changed(now), Step::default());
        assert_eq!(drain_local(&mut sync, queued, now), Step::default());
        assert_eq!(sync.clipboard.compound_writes, 1);
        // Simulate OS re-encoding the exact same pixel image (different PNG bytes, same RGBA).
        let mut reencoded = Vec::new();
        {
            let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([99, 88, 77, 255]));
            let encoder = image::codecs::png::PngEncoder::new_with_quality(
                &mut reencoded,
                image::codecs::png::CompressionType::Fast,
                image::codecs::png::FilterType::NoFilter,
            );
            image::ImageEncoder::write_image(
                encoder,
                img.as_raw(),
                1,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        }
        sync.clipboard.text.clear();
        sync.clipboard.png = Some(reencoded);
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        // Even well past the 5 s ECHO window, late OS notifications of the same received image
        // must not bounce back (`last_pixel_hash` persists until the clipboard actually changes).
        assert_eq!(
            changed_sync(&mut sync, now + std::time::Duration::from_secs(30)),
            Step::default()
        );

        // 3. Large PNG (> 60 KiB) triggers AsyncAction::UploadBlob -> AsyncDone::BlobUploaded -> KIND_REF.
        let mut large_png = png.clone();
        large_png.resize(INLINE_THRESHOLD_BYTES + 128, 0);
        sync.clipboard.png = Some(large_png);
        let upload_step = changed_sync(&mut sync, now);
        assert!(upload_step.sends.is_empty());
        assert!(matches!(
            upload_step.actions.as_slice(),
            [AsyncAction::UploadBlob { mime: MIME_PNG, .. }]
        ));
        let blob_ref = BlobRef {
            id: "0123456789abcdef0123456789abcdef".into(),
            mime: MIME_PNG.into(),
            size: (INLINE_THRESHOLD_BYTES + 128) as u64,
        };
        let mut ref_step = sync.async_done(
            AsyncDone::BlobUploaded {
                seq: sync.local_seq,
                blob_ref,
                companion_text: None,
                content_hash: None,
            },
            now,
        );
        sync.confirm_sent(&mut ref_step);
        assert_eq!(ref_step.sends.len(), 1);
        assert!(matches!(
            ref_step.sends[0],
            ClientMessage::ClipboardSync(Frame { kind: KIND_REF, .. })
        ));
    }

    /// Split screen: both sides hear of the one clipboard, and the files on it are the other PC's.
    #[test]
    fn files_one_pc_copied_never_go_to_the_other() {
        let staging = ClientStagingGuard::create("0123456789abcdef0123456789abcdef").unwrap();
        let theirs = staging.safe_join("doc.txt").unwrap();
        std::fs::write(&theirs, b"from the other PC").unwrap();
        let mut fake = Fake {
            file_paths: vec![theirs],
            ..Fake::default()
        };
        let (mut sync, _, _) = Sync::start_with_caps(&mut fake, true, true, true);
        let offered = |step: Step| {
            matches!(
                step.actions.as_slice(),
                [AsyncAction::PrepareLocalFiles { .. }]
            )
        };
        assert!(offered(sync.changed(Instant::now())), "a stream alone");
        sync.beside_another_pc();
        assert_eq!(sync.changed(Instant::now()), Step::default());
        sync.clipboard.file_paths = vec![std::env::temp_dir().join("own.txt")];
        assert!(offered(sync.changed(Instant::now())), "copied here");
    }

    #[test]
    fn live_file_offer_and_chunk_request_round_trip() {
        let dir = std::env::temp_dir().join(format!("nj-clip-files-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fpath = dir.join("doc.txt");
        std::fs::write(&fpath, b"hello world").unwrap();

        let mut fake = Fake {
            file_paths: vec![fpath.clone()],
            ..Fake::default()
        };
        // Pre-existing baseline files must be queued as PrepareBaselineFiles (not collected on
        // the SDL main thread) and suppressed on unchanged updates.
        let (mut sync, _, startup) = Sync::start_with_caps(&mut fake, true, true, true);
        let now = Instant::now();
        assert!(matches!(
            startup.as_slice(),
            [AsyncAction::PrepareBaselineFiles { .. }]
        ));
        drain_local(
            &mut sync,
            Step {
                actions: startup,
                ..Step::default()
            },
            now,
        );
        assert_eq!(changed_sync(&mut sync, now), Step::default());

        // Switching to a new file queues PrepareLocalFiles off the main thread, then sends KIND_FILES.
        let fpath2 = dir.join("doc2.txt");
        std::fs::write(&fpath2, b"second file").unwrap();
        sync.clipboard.file_paths = vec![fpath2.clone()];
        let queued = sync.changed(now);
        assert!(queued.sends.is_empty());
        assert!(matches!(
            queued.actions.as_slice(),
            [AsyncAction::PrepareLocalFiles { .. }]
        ));
        let mut step = drain_local(&mut sync, queued, now);
        sync.confirm_sent(&mut step);
        assert_eq!(step.sends.len(), 1);
        let offer = match &step.sends[0] {
            ClientMessage::ClipboardSync(Frame {
                kind: KIND_FILES,
                payload,
                ..
            }) => FileOffer::decode_json(payload).unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!(offer.files.len(), 1);
        assert_eq!(offer.files[0].path, "doc2.txt");

        // Host requests a chunk of index 0 -> AsyncAction::ServeFileChunk.
        let req = FileChunkRequest {
            id: offer.id.clone(),
            index: 0,
            offset: 0,
            length: 11,
            ticket: "abcdef0123456789abcdef0123456789".into(),
        };
        let chunk_step = sync.received(
            Frame {
                kind: KIND_FILE_CHUNK_REQ,
                token: 99,
                payload: req.encode_json().unwrap().into_bytes(),
            },
            now,
        );
        assert_eq!(
            chunk_step.actions,
            vec![AsyncAction::ServeFileChunk { req, path: fpath2 }]
        );

        // Request for an unknown/superseded offer must emit RejectFileChunk (not drop silently).
        let stale_req = FileChunkRequest {
            id: "00000000000000000000000000000000".into(),
            index: 0,
            offset: 0,
            length: 11,
            ticket: "fedcba9876543210fedcba9876543210".into(),
        };
        let reject_step = sync.received(
            Frame {
                kind: KIND_FILE_CHUNK_REQ,
                token: 100,
                payload: stale_req.encode_json().unwrap().into_bytes(),
            },
            now,
        );
        assert_eq!(
            reject_step.actions,
            vec![AsyncAction::RejectFileChunk {
                ticket: "fedcba9876543210fedcba9876543210".into(),
                reason: "offer_not_found".into(),
            }]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inline_png_enforces_png_size_limits_and_same_offer_staging_replacement_keeps_new_files() {
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start_with_caps(&mut fake, true, true, true);
        let now = Instant::now();

        // Inline PNG claiming 20000x20000 dimensions must be refused before decoding/writing.
        let mut bomb = nightjar_core::http::PNG_SIGNATURE.to_vec();
        bomb.extend_from_slice(b"\0\0\0\x0dIHDR");
        bomb.extend_from_slice(&20_000u32.to_be_bytes());
        bomb.extend_from_slice(&20_000u32.to_be_bytes());
        bomb.extend_from_slice(&[8, 6, 0, 0, 0]);
        let refused = sync.received(
            Frame {
                kind: KIND_PNG,
                token: 77,
                payload: bomb,
            },
            now,
        );
        assert!(drain_local(&mut sync, refused, now).toast.is_some());
        assert_eq!(sync.clipboard.image_writes, 0);

        // Re-receiving the same offer_id must NOT delete freshly downloaded files on Drop.
        let offer_id = "0123456789abcdef0123456789abcdef";
        let staging1 = ClientStagingGuard::create(offer_id).unwrap();
        let file1 = staging1.safe_join("a.txt").unwrap();
        {
            use std::io::Write;
            staging1
                .create_file("a.txt")
                .unwrap()
                .write_all(b"v1")
                .unwrap();
        }
        sync.async_done(
            AsyncDone::FilesDownloaded {
                seq: sync.local_seq,
                staging: staging1,
                paths: vec![file1.clone()],
            },
            now,
        );
        assert!(file1.exists());

        let staging2 = ClientStagingGuard::create(offer_id).unwrap();
        let file2 = staging2.safe_join("a.txt").unwrap();
        {
            use std::io::Write;
            staging2
                .create_file("a.txt")
                .unwrap()
                .write_all(b"v2")
                .unwrap();
        }
        sync.async_done(
            AsyncDone::FilesDownloaded {
                seq: sync.local_seq,
                staging: staging2,
                paths: vec![file2.clone()],
            },
            now,
        );
        assert!(!file1.exists(), "old staging dir should be cleaned up");
        assert!(file2.exists(), "new staging dir must remain intact");
        assert_eq!(std::fs::read(&file2).unwrap(), b"v2");
    }

    #[test]
    fn change_count_skips_unchanged_reads_and_ignores_own_writes() {
        let mut fake = Fake {
            text: "initial".into(),
            change_count: Some(10),
            ..Fake::default()
        };
        let (mut sync, _, _) = Sync::start_with_caps(&mut fake, true, false, false);
        let initial_reads = sync.clipboard.reads.get();
        let now = Instant::now();

        // Unchanged changeCount must NOT touch `text()` (no iOS 16+ paste alert).
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        assert_eq!(sync.clipboard.reads.get(), initial_reads);

        // Receiving text from host updates changeCount to 11; subsequent changed() must skip reading.
        assert_eq!(sync.received(from_pc(1, "from host"), now), Step::default());
        assert_eq!(sync.clipboard.change_count, Some(11));
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        assert_eq!(sync.clipboard.reads.get(), initial_reads);

        // External local copy increments changeCount to 12 -> reads and sends once.
        sync.clipboard.text = "local copy".into();
        sync.clipboard.change_count = Some(12);
        let sent = sent_frame(&mut sync, now);
        assert_eq!(sent.payload, b"local copy");
        assert_eq!(sync.clipboard.reads.get(), initial_reads + 1);
        assert_eq!(changed_sync(&mut sync, now), Step::default());
        assert_eq!(sync.clipboard.reads.get(), initial_reads + 1);
    }

    #[test]
    fn holds_files_for_sync_passes_files_upload_capability_flag() {
        struct ProbeFlagRecorder {
            seen: std::cell::RefCell<Vec<bool>>,
            text: String,
        }
        impl Clipboard for &ProbeFlagRecorder {
            fn text(&self) -> Result<String, String> {
                Ok(self.text.clone())
            }
            fn set_text(&mut self, _text: &str) -> Result<(), String> {
                Ok(())
            }
            fn holds_files(&self) -> bool {
                false
            }
            fn holds_files_for_sync(&self, files_upload: bool) -> bool {
                self.seen.borrow_mut().push(files_upload);
                false
            }
        }

        let rec = ProbeFlagRecorder {
            seen: std::cell::RefCell::new(Vec::new()),
            text: String::new(),
        };
        let (mut sync_off, _, _) = Sync::start_with_caps(&rec, false, false, false);
        let _ = sync_off.changed(Instant::now());
        assert_eq!(*rec.seen.borrow(), vec![false]);

        rec.seen.borrow_mut().clear();
        let (mut sync_on, _, _) = Sync::start_with_caps(&rec, false, true, false);
        let _ = sync_on.changed(Instant::now());
        assert_eq!(*rec.seen.borrow(), vec![true]);
    }

    #[test]
    fn main_thread_offloads_png_conversion_hashing_and_drops_superseded_prepare() {
        struct RawOnlyClipboard {
            raw: Option<crate::clipboard::Local>,
            read_png_called: std::cell::Cell<bool>,
        }
        impl Clipboard for &mut RawOnlyClipboard {
            fn text(&self) -> Result<String, String> {
                Ok(String::new())
            }
            fn set_text(&mut self, _text: &str) -> Result<(), String> {
                Ok(())
            }
            fn holds_files(&self) -> bool {
                false
            }
            fn read_png(&self) -> Result<Option<Vec<u8>>, String> {
                self.read_png_called.set(true);
                panic!("main thread must call read_raw_image, not synchronous read_png");
            }
            fn read_raw_image(&self) -> Result<Option<crate::clipboard::Local>, String> {
                Ok(self.raw.as_ref().map(|r| match r {
                    crate::clipboard::Local::Png(v) => crate::clipboard::Local::Png(v.clone()),
                    crate::clipboard::Local::Bmp(v) => crate::clipboard::Local::Bmp(v.clone()),
                }))
            }
        }

        let mut bmp = Vec::new();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();

        let mut raw_clip = RawOnlyClipboard {
            raw: Some(crate::clipboard::Local::Bmp(bmp.clone())),
            read_png_called: std::cell::Cell::new(false),
        };
        let (mut sync, _, startup) = Sync::start_with_caps(&mut raw_clip, true, false, false);
        assert!(matches!(
            startup.as_slice(),
            [AsyncAction::PrepareBaselineImage {
                local: crate::clipboard::Local::Bmp(_)
            }]
        ));
        let now = Instant::now();
        for action in startup {
            let done = run_async_action(None, action, &TransferCancel::new());
            assert_eq!(sync.async_done(done, now), Step::default());
        }

        // First changed() queues seq 1, then a second changed() supersedes it with seq 2.
        let mut bmp2 = Vec::new();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([200, 100, 50, 255]))
            .write_to(
                &mut std::io::Cursor::new(&mut bmp2),
                image::ImageFormat::Bmp,
            )
            .unwrap();
        sync.clipboard.raw = Some(crate::clipboard::Local::Bmp(bmp2));
        let step1 = sync.changed(now);
        assert!(matches!(
            step1.actions.as_slice(),
            [AsyncAction::PrepareLocalImage { seq: 1, .. }]
        ));
        let step2 = sync.changed(now);
        assert!(matches!(
            step2.actions.as_slice(),
            [AsyncAction::PrepareLocalImage { seq: 2, .. }]
        ));

        // Stale seq 1 answer is dropped silently without sending.
        let stale_done = run_async_action(
            None,
            step1.actions.into_iter().next().unwrap(),
            &TransferCancel::new(),
        );
        assert_eq!(sync.async_done(stale_done, now), Step::default());

        // Active seq 2 answer converts BMP -> PNG off thread and emits KIND_PNG.
        let mut live_step = drain_local(&mut sync, step2, now);
        sync.confirm_sent(&mut live_step);
        assert_eq!(live_step.sends.len(), 1);
        assert!(matches!(
            live_step.sends[0],
            ClientMessage::ClipboardSync(Frame { kind: KIND_PNG, .. })
        ));
        assert!(!sync.clipboard.read_png_called.get());
    }

    #[test]
    fn bmp_baseline_and_local_prepare_hash_rgba_directly_without_png_roundtrip() {
        let mut rgba = image::RgbaImage::new(2, 1);
        rgba.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        rgba.put_pixel(1, 0, image::Rgba([40, 50, 60, 255]));
        let expected_hash = content_hash_rgba(2, 1, rgba.as_raw());

        // 32-bit BI_RGB DIB with zeroed alpha bytes (Windows opaque screenshot case).
        let mut zero_alpha_bmp = Vec::new();
        image::RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([10, 20, 30, 0])
            } else {
                image::Rgba([40, 50, 60, 0])
            }
        })
        .write_to(
            &mut std::io::Cursor::new(&mut zero_alpha_bmp),
            image::ImageFormat::Bmp,
        )
        .unwrap();

        let baseline = run_async_action(
            None,
            AsyncAction::PrepareBaselineImage {
                local: crate::clipboard::Local::Bmp(zero_alpha_bmp.clone()),
            },
            &TransferCancel::new(),
        );
        assert!(matches!(
            baseline,
            AsyncDone::BaselineImage { pixel_hash: Some(h) } if h == expected_hash
        ));

        let local = run_async_action(
            None,
            AsyncAction::PrepareLocalImage {
                seq: 42,
                text: None,
                local: crate::clipboard::Local::Bmp(zero_alpha_bmp),
            },
            &TransferCancel::new(),
        );
        match local {
            AsyncDone::LocalImagePrepared {
                seq,
                result: Ok((png, hash)),
                ..
            } => {
                assert_eq!(seq, 42);
                assert_eq!(hash, Some(expected_hash));
                assert_eq!(crate::clipboard::png_pixel_hash(&png), Some(expected_hash));
            }
            _ => panic!("expected LocalImagePrepared"),
        }

        // Oversized DIB dimensions are rejected before full pixel decode/PNG encode.
        let mut giant_bmp = vec![0u8; 54];
        giant_bmp[0..2].copy_from_slice(b"BM");
        giant_bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        giant_bmp[18..22].copy_from_slice(&((MAX_IMAGE_SIDE as i32) + 1).to_le_bytes());
        giant_bmp[22..26].copy_from_slice(&1i32.to_le_bytes());
        assert!(decode_local_bmp_rgba(&giant_bmp).is_err());
    }

    #[test]
    fn inbound_compound_text_and_png_invalidates_stale_local_prep() {
        let mut fake = Fake {
            text: "local".into(),
            png: Some(tiny_png([200, 10, 20, 255])),
            ..Fake::default()
        };
        let (mut sync, _, startup) = Sync::start_with_caps(&mut fake, true, true, true);
        let now = Instant::now();
        drain_local(
            &mut sync,
            Step {
                actions: startup,
                ..Step::default()
            },
            now,
        );
        sync.local_seq = 7;
        sync.baseline_valid = true;
        sync.baseline_file_hash = Some(12345);
        let png = tiny_png([10, 200, 30, 255]);
        assert_eq!(sync.received(from_pc(55, "hi"), now), Step::default());
        // Re-arm stale baseline after the leading Text frame so this asserts TextAndPng itself.
        let seq_before_compound = sync.local_seq;
        sync.baseline_valid = true;
        sync.baseline_file_hash = Some(12345);
        let queued = sync.received(
            Frame {
                kind: KIND_PNG,
                token: 55,
                payload: png,
            },
            now,
        );
        assert!(matches!(
            queued.actions.as_slice(),
            [AsyncAction::PrepareIncoming { .. }]
        ));
        assert_eq!(sync.clipboard.compound_writes, 0);
        sync.clipboard.png = None;
        assert_eq!(sync.changed(now), Step::default());
        assert_eq!(drain_local(&mut sync, queued, now), Step::default());
        assert_eq!(sync.clipboard.compound_writes, 1);
        assert_eq!(sync.local_seq, seq_before_compound + 1);
        assert!(!sync.baseline_valid);
        assert_eq!(sync.baseline_file_hash, None);
    }

    #[test]
    fn copying_the_same_text_again_supersedes_a_pending_picture_with_a_change_count() {
        let mut fake = Fake {
            change_count: Some(10),
            ..Fake::default()
        };
        let (mut sync, _, _) = Sync::start_with_caps(&mut fake, true, false, false);
        let now = Instant::now();
        sync.received(from_pc(1, "same"), now);
        let queued = sync.received(
            Frame {
                kind: KIND_PNG,
                token: 2,
                payload: tiny_png([1, 2, 3, 255]),
            },
            now,
        );
        assert!(matches!(
            queued.actions.as_slice(),
            [AsyncAction::PrepareIncoming { .. }]
        ));
        let pending = sync.local_seq;
        assert_eq!(sync.clipboard.change_count, Some(11));
        assert_eq!(sync.changed(now), Step::default());
        sync.clipboard.change_count = Some(12);
        sync.changed(now);
        assert_ne!(sync.local_seq, pending);
        drain_local(&mut sync, queued, now);
        assert_eq!(sync.clipboard.image_writes, 0);
        assert_eq!(sync.clipboard.text, "same");
    }

    #[test]
    fn a_newer_copy_ends_older_transfers_but_the_same_files_keep_theirs() {
        let files = ["a", "b"].map(|name| {
            let name = format!("nj-clip-newer-{}-{name}", std::process::id());
            let path = std::env::temp_dir().canonicalize().unwrap().join(name);
            std::fs::write(&path, "copied").unwrap();
            path
        });
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start_with_caps(&mut fake, true, true, true);
        let now = Instant::now();
        sync.clipboard.file_paths = vec![files[0].clone()];
        changed_sync(&mut sync, now);
        let first = sync.transfers();
        // The same copy announced twice must not break the paste the PC is making of it.
        changed_sync(&mut sync, now);
        assert!(!first.is_cancelled());
        sync.clipboard.file_paths = vec![files[1].clone()];
        changed_sync(&mut sync, now);
        assert!(first.is_cancelled());
        let second = sync.transfers();
        assert!(!second.is_cancelled());
        sync.received(from_pc(47, "copied on the PC"), now);
        assert!(second.is_cancelled());
        for path in files {
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn text_supersedes_images_uploads_and_staged_files() {
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start_with_caps(&mut fake, true, true, true);
        let now = Instant::now();
        let pending = sync.received(
            Frame {
                kind: KIND_PNG,
                token: 45,
                payload: tiny_png([1, 2, 3, 255]),
            },
            now,
        );
        let seq = sync.local_seq;
        sync.received(from_pc(46, "newer"), now);
        drain_local(&mut sync, pending, now);
        assert_eq!(sync.clipboard.image_writes, 0);
        let id = "0123456789abcdef0123456789abcdef";
        let staging = ClientStagingGuard::create(id).unwrap();
        let dir = staging.dir().to_owned();
        sync.async_done(
            AsyncDone::FilesDownloaded {
                seq,
                staging,
                paths: vec![],
            },
            now,
        );
        assert!(!dir.exists());
        assert_eq!(sync.clipboard.file_writes, 0);
        assert_eq!(sync.clipboard.text, "newer");
        let done = AsyncDone::BlobUploaded {
            seq,
            blob_ref: BlobRef {
                id: id.into(),
                mime: MIME_PNG.into(),
                size: 100_000,
            },
            companion_text: None,
            content_hash: None,
        };
        assert_eq!(sync.async_done(done, now), Step::default());
    }

    #[test]
    fn equal_length_file_updates_are_distinct_copies_in_both_directions() {
        let dir = std::env::temp_dir().join(format!("nj-clip-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("save.dat");
        let mut fake = Fake::default();
        let (mut sync, _, _) = Sync::start_with_caps(&mut fake, true, true, true);
        let mut other = Fake::default();
        let (mut peer, _, _) = Sync::start_with_caps(&mut other, true, true, true);
        let now = Instant::now();
        for bytes in [b"first", b"other"] {
            std::fs::write(&file, bytes).unwrap();
            sync.clipboard.file_paths = vec![file.clone()];
            let frame = sent_frame(&mut sync, now);
            let step = peer.received(frame, now);
            assert!(matches!(
                step.actions.as_slice(),
                [AsyncAction::DownloadFiles { .. }]
            ));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
