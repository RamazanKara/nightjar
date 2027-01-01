//! Clipboard sync (0x5508) on the client side: what is copied on the device goes to the PC,
//! and the PC's copies go on the device's clipboard. The frame and the echo rules are
//! Moonlight V+'s (`ClipboardSyncManager.kt` in https://github.com/qiin2333/moonlight-vplus,
//! GPL-3.0), as the Rubylight host keeps them: every copy sent carries a fresh token, a frame
//! that comes back with one sent in the last [`ECHO`] is dropped, and the item last synced
//! either way is not synced again, so writing the PC's copy to the device's clipboard does
//! not send it back.
//!
//! The app asks with [`rubylight_protocol::clipboard_sync::LAUNCH_PARAMETER`] at launch; when
//! the host announced 0x5508 it sends [`ClipboardSync::hello`] once, then [`ClipboardSync::local`]
//! for each copy on the device, and hands every
//! [`ControlEvent::ClipboardSync`](super::ControlEvent::ClipboardSync) to
//! [`ClipboardSync::received`]. The app does the clipboard work; this is only the rules.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use rand_core::{OsRng, RngCore};
use rubylight_protocol::clipboard_sync::{
    BlobRef, FileChunkRequest, FileOffer, Frame, KIND_FILE_CHUNK_REQ, KIND_FILES, KIND_PNG,
    KIND_REF, KIND_TEXT, MAX_PAYLOAD_BYTES, MIME_FILE_OFFER, MIME_PNG, content_hash_text,
};

use super::ClientMessage;

/// How long a token sent marks a frame as the device's own copy coming back, as V+ and the
/// host keep them.
pub const ECHO: Duration = Duration::from_secs(5);
/// The most tokens / content hashes kept for [`ECHO`].
pub const ECHO_TOKENS: usize = 16;
/// Window during which a `KIND_TEXT` frame can pair with a same-token image frame.
const COMPOUND_WINDOW: Duration = Duration::from_secs(10);

/// One clipboard item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardItem {
    /// UTF-8 text without a NUL.
    Text(String),
    /// A PNG image (inline or dereferenced from `KIND_REF`).
    Png(Vec<u8>),
    /// Combined text + PNG image (token-grouped burst).
    TextAndPng { text: String, png: Vec<u8> },
    /// Out-of-band HTTPS blob reference (`KIND_REF = 3`), optionally carrying compound text.
    BlobRef {
        reference: BlobRef,
        compound_text: Option<String>,
    },
    /// Bidirectional OS clipboard file offer (`KIND_FILES = 4`).
    Files(FileOffer),
    /// Host-to-client on-demand chunk pull request (`KIND_FILE_CHUNK_REQ = 5`).
    FileChunkRequest(FileChunkRequest),
}

impl ClipboardItem {
    fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Png(png) => png.len(),
            Self::TextAndPng { png, .. } => png.len(),
            Self::BlobRef { reference, .. } => reference.encode_json().map_or(0, |s| s.len()),
            Self::Files(offer) => offer.encode_json().map_or(0, |s| s.len()),
            Self::FileChunkRequest(req) => req.encode_json().map_or(0, |s| s.len()),
        }
    }

    /// Whether both are the same copy. Texts compare with CRLF as LF: clipboards turn one
    /// into the other on the way in or out, and the copy must not bounce for it.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => {
                a == b
                    || (a.contains('\r') || b.contains('\r'))
                        && a.replace("\r\n", "\n") == b.replace("\r\n", "\n")
            }
            (Self::TextAndPng { text: ta, png: pa }, Self::TextAndPng { text: tb, png: pb }) => {
                pa == pb && content_hash_text(ta) == content_hash_text(tb)
            }
            _ => self == other,
        }
    }

    fn is_last(&self, last: &Option<ClipboardItem>) -> bool {
        last.as_ref().is_some_and(|last| last.same(self))
    }
}

/// A prepared outbound clipboard frame waiting to be committed once the transport sends it.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingLocal {
    item: ClipboardItem,
    token: u32,
    now: Instant,
    message: ClientMessage,
}

impl PendingLocal {
    pub fn message(&self) -> &ClientMessage {
        &self.message
    }

    pub fn into_message(self) -> ClientMessage {
        self.message
    }
}

/// Decision of [`ClipboardSync::prepare_local`] before `sent`/`last` are committed.
#[derive(Clone, Debug, PartialEq)]
pub enum PreparedLocal {
    Send(PendingLocal),
    Skip,
    TooLarge(usize),
}

/// What to do with a copy on the device.
#[derive(Clone, Debug, PartialEq)]
pub enum Local {
    /// Send this to the host.
    Send(ClientMessage),
    /// Nothing to send: empty, an image while images are off, or what was last synced
    /// (often the host's copy just written here).
    Skip,
    /// The copy is over one frame's [`MAX_PAYLOAD_BYTES`] by this many bytes in all.
    TooLarge(usize),
}

/// What to do with a frame from the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    /// Put this on the device's clipboard.
    Apply(ClipboardItem),
    /// Nothing: the device's own copy coming back, what was last synced, or a hello.
    Nothing,
    /// A frame this client does not put on the clipboard.
    Refused(Refused),
}

/// Why a frame from the host was not put on the device's clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A PNG while this client syncs only text.
    Images,
    /// A malformed or unsupported `KIND_REF` blob reference.
    Reference,
    /// Text that is not UTF-8 or holds a NUL.
    Text,
    /// A file offer while file clipboard sync is disabled or invalid.
    Files,
    /// A kind V+ does not define.
    Kind(u8),
}

impl Refused {
    /// The reason, for the log.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Images => "images are not synced on this device",
            Self::Reference => "blob references are not supported or malformed",
            Self::Text => "the text is not UTF-8 or holds a NUL",
            Self::Files => "clipboard file sync is off or the offer is invalid",
            Self::Kind(_) => "the kind is unknown",
        }
    }
}

/// One stream's clipboard sync rules; a new stream starts a new one.
#[derive(Debug)]
pub struct ClipboardSync {
    /// Whether PNG images go both ways, or only text.
    images: bool,
    /// Whether client -> host OS clipboard file sync (`Feature::FileUpload`) is enabled.
    files_upload: bool,
    /// Whether host -> client OS clipboard file sync (`Feature::FileDownload`) is enabled.
    files_download: bool,
    /// Tokens of the device's copies sent, with when.
    sent: VecDeque<(u32, u8, Instant)>,
    /// Canonical content/pixel hashes recorded to suppress platform re-encode echoes.
    recent_hashes: VecDeque<(u64, Instant)>,
    /// Most recent inbound text frame sharing a non-zero token for compound text+image bursts.
    pending_compound: Option<(u32, String, Instant)>,
    /// The item last synced either way.
    last: Option<ClipboardItem>,
}

impl ClipboardSync {
    pub fn new(images: bool) -> Self {
        Self::with_capabilities(images, false)
    }

    pub fn with_capabilities(images: bool, files: bool) -> Self {
        Self::with_file_directions(images, files, files)
    }

    pub fn with_file_directions(images: bool, files_upload: bool, files_download: bool) -> Self {
        Self {
            images,
            files_upload,
            files_download,
            sent: VecDeque::new(),
            recent_hashes: VecDeque::new(),
            pending_compound: None,
            last: None,
        }
    }

    pub fn images(&self) -> bool {
        self.images
    }

    pub fn files(&self) -> bool {
        self.files_upload || self.files_download
    }

    pub fn files_upload(&self) -> bool {
        self.files_upload
    }

    pub fn files_download(&self) -> bool {
        self.files_download
    }

    /// Records a canonical content/pixel hash (e.g. `content_hash_rgba` of an inbound image
    /// written to the OS clipboard) so lossless OS re-encodes do not bounce back.
    pub fn record_content_hash(&mut self, hash: u64, now: Instant) {
        self.prune(now);
        if self.recent_hashes.iter().any(|(h, _)| *h == hash) {
            return;
        }
        if self.recent_hashes.len() >= ECHO_TOKENS {
            self.recent_hashes.pop_front();
        }
        self.recent_hashes.push_back((hash, now));
    }

    /// Whether `hash` was recently recorded within the [`ECHO`] window.
    pub fn is_recent_hash(&mut self, hash: u64, now: Instant) -> bool {
        self.prune(now);
        self.recent_hashes.iter().any(|(h, _)| *h == hash)
    }

    fn fresh_token(&mut self, now: Instant) -> u32 {
        self.prune(now);
        loop {
            // Never 0 (0 stays standalone in compound bursts) and never collide with recent sent tokens.
            let token = OsRng.next_u32();
            if token != 0 && !self.sent.iter().any(|(sent, _, _)| *sent == token) {
                break token;
            }
        }
    }

    /// Prepares a 2-frame token-grouped compound burst (inline text first, image/ref second)
    /// sharing one fresh non-zero token. Returns `(text_pending, image_pending)`.
    pub fn prepare_local_compound(
        &mut self,
        text: String,
        image_item: ClipboardItem,
        now: Instant,
    ) -> Option<(PendingLocal, PendingLocal)> {
        if !self.images || text.is_empty() || text.contains('\0') || text.len() > MAX_PAYLOAD_BYTES
        {
            return None;
        }
        let (img_kind, img_payload) = match &image_item {
            ClipboardItem::Png(png) if !png.is_empty() && png.len() <= MAX_PAYLOAD_BYTES => {
                (KIND_PNG, png.clone())
            }
            ClipboardItem::BlobRef { reference, .. } => {
                let json = reference.encode_json()?;
                if json.len() > MAX_PAYLOAD_BYTES {
                    return None;
                }
                (KIND_REF, json.into_bytes())
            }
            _ => return None,
        };
        let token = self.fresh_token(now);
        let text_pending = PendingLocal {
            item: ClipboardItem::Text(text.clone()),
            token,
            now,
            message: ClientMessage::ClipboardSync(Frame {
                kind: KIND_TEXT,
                token,
                payload: text.into_bytes(),
            }),
        };
        let img_pending = PendingLocal {
            item: image_item,
            token,
            now,
            message: ClientMessage::ClipboardSync(Frame {
                kind: img_kind,
                token,
                payload: img_payload,
            }),
        };
        Some((text_pending, img_pending))
    }

    /// The empty text frame that starts the host's copies; nothing is copied.
    pub fn hello(&self) -> ClientMessage {
        ClientMessage::ClipboardSync(Frame::hello(OsRng.next_u32()))
    }

    /// Notes the device's clipboard as it is without sending it: at stream start, as the host
    /// keeps the PC's clipboard to itself until something new is copied.
    pub fn baseline(&mut self, item: Option<ClipboardItem>) {
        self.last = item;
    }

    /// Prepares an outbound frame for a copy on the device at `now` without recording `sent` or
    /// `last` yet. Call [`Self::confirm_local`] only once transport delivery succeeds so failed sends
    /// stay retryable.
    pub fn prepare_local(&mut self, item: ClipboardItem, now: Instant) -> PreparedLocal {
        let empty = match &item {
            ClipboardItem::Text(text) => text.is_empty() || text.contains('\0'),
            ClipboardItem::Png(png) => png.is_empty() || !self.images,
            ClipboardItem::BlobRef { reference, .. } => {
                !reference.is_valid()
                    || (reference.mime == MIME_PNG && !self.images)
                    || (reference.mime == MIME_FILE_OFFER && !self.files_upload)
            }
            ClipboardItem::Files(offer) => !self.files_upload || !offer.validate(),
            ClipboardItem::TextAndPng { .. } | ClipboardItem::FileChunkRequest(_) => true,
        };
        if empty || item.is_last(&self.last) {
            return PreparedLocal::Skip;
        }
        if let ClipboardItem::Text(text) = &item
            && self.is_recent_hash(content_hash_text(text), now)
        {
            return PreparedLocal::Skip;
        }
        if item.len() > MAX_PAYLOAD_BYTES {
            return PreparedLocal::TooLarge(item.len());
        }
        let token = self.fresh_token(now);
        let (kind, payload) = match item.clone() {
            ClipboardItem::Text(text) => (KIND_TEXT, text.into_bytes()),
            ClipboardItem::Png(png) => (KIND_PNG, png),
            ClipboardItem::BlobRef { reference, .. } => {
                let Some(json) = reference.encode_json() else {
                    return PreparedLocal::Skip;
                };
                (KIND_REF, json.into_bytes())
            }
            ClipboardItem::Files(offer) => {
                let Some(json) = offer.encode_json() else {
                    return PreparedLocal::Skip;
                };
                (KIND_FILES, json.into_bytes())
            }
            ClipboardItem::TextAndPng { .. } | ClipboardItem::FileChunkRequest(_) => {
                return PreparedLocal::Skip;
            }
        };
        PreparedLocal::Send(PendingLocal {
            item,
            token,
            now,
            message: ClientMessage::ClipboardSync(Frame {
                kind,
                token,
                payload,
            }),
        })
    }

    /// Commits a frame prepared by [`Self::prepare_local`] after transport delivery succeeds.
    pub fn confirm_local(&mut self, pending: &PendingLocal) {
        self.prune(pending.now);
        if let Some((_, count, at)) = self.sent.iter_mut().find(|(t, _, _)| *t == pending.token) {
            *count = count.saturating_add(1).min(8);
            *at = pending.now;
        } else {
            if self.sent.len() == ECHO_TOKENS {
                self.sent.pop_front();
            }
            self.sent.push_back((pending.token, 1, pending.now));
        }
        self.last = Some(pending.item.clone());
    }

    /// A copy on the device at `now`, committing immediately for callers that do not check send success.
    pub fn local(&mut self, item: ClipboardItem, now: Instant) -> Local {
        match self.prepare_local(item, now) {
            PreparedLocal::Send(pending) => {
                self.confirm_local(&pending);
                Local::Send(pending.into_message())
            }
            PreparedLocal::Skip => Local::Skip,
            PreparedLocal::TooLarge(bytes) => Local::TooLarge(bytes),
        }
    }

    /// A frame from the host at `now`.
    pub fn received(&mut self, frame: Frame, now: Instant) -> Received {
        self.prune(now);
        if frame.kind == KIND_FILE_CHUNK_REQ {
            if !self.files_upload {
                return Received::Refused(Refused::Files);
            }
            return match FileChunkRequest::decode_json(&frame.payload) {
                Some(req) => Received::Apply(ClipboardItem::FileChunkRequest(req)),
                None => Received::Refused(Refused::Files),
            };
        }
        if let Some(index) = self
            .sent
            .iter()
            .position(|(token, _, _)| *token == frame.token)
        {
            if self.sent[index].1 <= 1 {
                self.sent.remove(index);
            } else {
                self.sent[index].1 -= 1;
            }
            return Received::Nothing;
        }
        if frame.is_hello() {
            return Received::Nothing;
        }
        if let Some((_, _, at)) = &self.pending_compound
            && now.saturating_duration_since(*at) >= COMPOUND_WINDOW
        {
            self.pending_compound = None;
        }
        let token = frame.token;
        let item = match frame.kind {
            KIND_TEXT => match String::from_utf8(frame.payload) {
                Ok(text) if !text.contains('\0') => {
                    if token != 0 {
                        self.pending_compound = Some((token, text.clone(), now));
                    } else {
                        self.pending_compound = None;
                    }
                    ClipboardItem::Text(text)
                }
                _ => return Received::Refused(Refused::Text),
            },
            KIND_PNG if self.images => {
                if token != 0
                    && self
                        .pending_compound
                        .as_ref()
                        .is_some_and(|(t, _, _)| *t == token)
                {
                    let (_, text, _) = self.pending_compound.take().unwrap();
                    ClipboardItem::TextAndPng {
                        text,
                        png: frame.payload,
                    }
                } else {
                    self.pending_compound = None;
                    ClipboardItem::Png(frame.payload)
                }
            }
            KIND_PNG => return Received::Refused(Refused::Images),
            KIND_REF => {
                let Some(reference) = BlobRef::decode_json(&frame.payload) else {
                    return Received::Refused(Refused::Reference);
                };
                if reference.mime == MIME_PNG {
                    if !self.images {
                        return Received::Refused(Refused::Images);
                    }
                    let compound_text = if token != 0
                        && self
                            .pending_compound
                            .as_ref()
                            .is_some_and(|(t, _, _)| *t == token)
                    {
                        self.pending_compound.take().map(|(_, text, _)| text)
                    } else {
                        self.pending_compound = None;
                        None
                    };
                    ClipboardItem::BlobRef {
                        reference,
                        compound_text,
                    }
                } else if reference.mime == MIME_FILE_OFFER {
                    self.pending_compound = None;
                    if !self.files_download {
                        return Received::Refused(Refused::Files);
                    }
                    ClipboardItem::BlobRef {
                        reference,
                        compound_text: None,
                    }
                } else {
                    return Received::Refused(Refused::Reference);
                }
            }
            KIND_FILES => {
                self.pending_compound = None;
                if !self.files_download {
                    return Received::Refused(Refused::Files);
                }
                match FileOffer::decode_json(&frame.payload) {
                    Some(offer) => ClipboardItem::Files(offer),
                    None => return Received::Refused(Refused::Files),
                }
            }
            kind => return Received::Refused(Refused::Kind(kind)),
        };
        if item.is_last(&self.last) {
            return Received::Nothing;
        }
        if let ClipboardItem::Text(t) = &item {
            self.record_content_hash(content_hash_text(t), now);
        }
        self.last = Some(item.clone());
        Received::Apply(item)
    }

    fn prune(&mut self, now: Instant) {
        self.sent
            .retain(|(_, _, at)| now.saturating_duration_since(*at) < ECHO);
        self.recent_hashes
            .retain(|(_, at)| now.saturating_duration_since(*at) < ECHO);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> ClipboardItem {
        ClipboardItem::Text(s.into())
    }

    fn sent(local: Local) -> Frame {
        match local {
            Local::Send(ClientMessage::ClipboardSync(frame)) => frame,
            other => panic!("{other:?}"),
        }
    }

    fn from_host(kind: u8, token: u32, payload: &[u8]) -> Frame {
        Frame {
            kind,
            token,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn a_copy_goes_out_once_as_text_with_a_fresh_token() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        let frame = sent(sync.local(text("hi"), now));
        assert_eq!(
            (frame.kind, frame.payload.as_slice()),
            (KIND_TEXT, &b"hi"[..])
        );
        // The same copy again, as a focus regain re-reads it, is not sent again.
        assert_eq!(sync.local(text("hi"), now), Local::Skip);
        let other = sent(sync.local(text("ho"), now));
        assert_ne!(other.token, frame.token);
    }

    #[test]
    fn the_hello_is_an_empty_text_frame() {
        let ClientMessage::ClipboardSync(hello) = ClipboardSync::new(false).hello() else {
            panic!();
        };
        assert!(hello.is_hello());
    }

    #[test]
    fn the_hosts_echo_of_a_copy_is_dropped_for_five_seconds() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        let frame = sent(sync.local(text("hi"), now));
        assert_eq!(
            sync.received(frame.clone(), now + ECHO / 2),
            Received::Nothing
        );
        // A token is used up by its echo; a later frame with it is the host's own copy.
        let mut again = frame.clone();
        again.payload = b"new".to_vec();
        assert_eq!(
            sync.received(again, now + ECHO / 2),
            Received::Apply(text("new"))
        );
        // After five seconds a token no longer marks an echo.
        let late = sent(sync.local(text("late"), now));
        let mut changed = late.clone();
        changed.payload = b"changed".to_vec();
        assert_eq!(
            sync.received(changed, now + ECHO),
            Received::Apply(text("changed"))
        );
    }

    #[test]
    fn only_sixteen_tokens_are_kept() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        let first = sent(sync.local(text("0"), now));
        for n in 1..=ECHO_TOKENS {
            sent(sync.local(text(&n.to_string()), now));
        }
        let mut back = first;
        back.payload = b"from the pc".to_vec();
        assert_eq!(
            sync.received(back, now),
            Received::Apply(text("from the pc"))
        );
    }

    #[test]
    fn the_hosts_copy_written_here_is_not_sent_back() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        assert_eq!(
            sync.received(from_host(KIND_TEXT, 42, b"pc"), now),
            Received::Apply(text("pc"))
        );
        // The device's clipboard listener fires for the write.
        assert_eq!(sync.local(text("pc"), now), Local::Skip);
        // The same copy from the host again changes nothing.
        assert_eq!(
            sync.received(from_host(KIND_TEXT, 43, b"pc"), now),
            Received::Nothing
        );
        assert!(matches!(sync.local(text("phone"), now), Local::Send(_)));
    }

    #[test]
    fn line_endings_a_clipboard_changes_do_not_bounce_a_copy() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        assert_eq!(
            sync.received(from_host(KIND_TEXT, 1, b"a\r\nb"), now),
            Received::Apply(text("a\r\nb"))
        );
        assert_eq!(sync.local(text("a\nb"), now), Local::Skip);
        assert!(matches!(sync.local(text("a\n\nb"), now), Local::Send(_)));
        assert_eq!(
            sync.received(from_host(KIND_TEXT, 2, b"a\r\n\r\nb"), now),
            Received::Nothing
        );
    }

    #[test]
    fn the_clipboard_at_stream_start_stays_on_the_device() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        sync.baseline(Some(text("before")));
        assert_eq!(sync.local(text("before"), now), Local::Skip);
        assert!(matches!(sync.local(text("after"), now), Local::Send(_)));
    }

    #[test]
    fn empty_large_and_image_copies_follow_the_rules() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        assert_eq!(
            sync.local(text(""), now),
            Local::Skip,
            "empty text is a hello"
        );
        assert_eq!(sync.local(text("a\0b"), now), Local::Skip);
        assert_eq!(sync.local(ClipboardItem::Png(vec![1]), now), Local::Skip);
        let big = "x".repeat(MAX_PAYLOAD_BYTES + 1);
        assert_eq!(
            sync.local(text(&big), now),
            Local::TooLarge(MAX_PAYLOAD_BYTES + 1)
        );
        assert!(matches!(
            sync.local(text(&big[1..]), now),
            Local::Send(message) if message.is_valid()
        ));
        let mut images = ClipboardSync::new(true);
        let png = sent(images.local(ClipboardItem::Png(vec![0x89, b'P']), now));
        assert_eq!(png.kind, KIND_PNG);
        assert_eq!(images.local(ClipboardItem::Png(vec![]), now), Local::Skip);
    }

    #[test]
    fn frames_this_client_cannot_use_are_refused() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        for (frame, refused) in [
            (from_host(KIND_PNG, 1, &[0x89]), Refused::Images),
            (from_host(KIND_REF, 2, b"{}"), Refused::Reference),
            (from_host(KIND_TEXT, 3, &[0xff]), Refused::Text),
            (from_host(KIND_TEXT, 4, b"a\0"), Refused::Text),
            (from_host(9, 5, b"?"), Refused::Kind(9)),
        ] {
            assert_eq!(sync.received(frame, now), Received::Refused(refused));
            assert!(!refused.reason().is_empty());
        }
        assert_eq!(sync.received(Frame::hello(6), now), Received::Nothing);
        let mut images = ClipboardSync::new(true);
        assert_eq!(
            images.received(from_host(KIND_PNG, 1, &[0x89]), now),
            Received::Apply(ClipboardItem::Png(vec![0x89]))
        );
    }

    #[test]
    fn failed_send_keeps_copy_retryable_until_confirmed() {
        let now = Instant::now();
        let mut sync = ClipboardSync::new(false);
        let PreparedLocal::Send(first) = sync.prepare_local(text("retry me"), now) else {
            panic!("expected Send");
        };
        // Without confirm_local (send failed), preparing the same text again must still produce Send.
        let PreparedLocal::Send(retry) = sync.prepare_local(text("retry me"), now) else {
            panic!("failed send must not suppress retry");
        };
        sync.confirm_local(&retry);
        assert_eq!(
            sync.prepare_local(text("retry me"), now),
            PreparedLocal::Skip
        );
        // Only confirmed tokens count as echoes: move `self.last` to a different host copy
        // first so deduplication does not mask the echo check, then verify `first`'s token
        // applies while `retry`'s confirmed token is suppressed as an echo.
        assert_eq!(
            sync.received(from_host(KIND_TEXT, 999, b"from host"), now),
            Received::Apply(text("from host"))
        );
        let ClientMessage::ClipboardSync(unconfirmed_frame) = first.into_message() else {
            panic!();
        };
        if retry.token != unconfirmed_frame.token {
            assert_eq!(
                sync.received(unconfirmed_frame, now),
                Received::Apply(text("retry me"))
            );
        }
        assert_eq!(
            sync.received(from_host(KIND_TEXT, retry.token, b"echo"), now),
            Received::Nothing
        );
    }

    #[test]
    fn compound_burst_pixel_hash_echo_and_files_work_end_to_end() {
        let now = Instant::now();
        let mut sync = ClipboardSync::with_capabilities(true, true);

        // Inbound compound burst (same non-zero token): text then PNG -> TextAndPng.
        assert_eq!(
            sync.received(from_host(KIND_TEXT, 77, b"https://example.com"), now),
            Received::Apply(ClipboardItem::Text("https://example.com".into()))
        );
        assert_eq!(
            sync.received(from_host(KIND_PNG, 77, b"\x89PNG"), now),
            Received::Apply(ClipboardItem::TextAndPng {
                text: "https://example.com".into(),
                png: b"\x89PNG".to_vec(),
            })
        );

        // Token 0 stays standalone and never aggregates.
        assert_eq!(
            sync.received(from_host(KIND_TEXT, 0, b"standalone"), now),
            Received::Apply(ClipboardItem::Text("standalone".into()))
        );
        assert_eq!(
            sync.received(from_host(KIND_PNG, 0, b"\x89P2"), now),
            Received::Apply(ClipboardItem::Png(b"\x89P2".to_vec()))
        );

        // Outbound compound burst shares one non-zero token.
        let (t_pend, p_pend) = sync
            .prepare_local_compound(
                "caption".into(),
                ClipboardItem::Png(b"\x89P3".to_vec()),
                now,
            )
            .unwrap();
        assert_ne!(t_pend.token, 0);
        assert_eq!(t_pend.token, p_pend.token);

        // Content/pixel hash cache suppresses re-encoded image echo for ECHO duration.
        sync.record_content_hash(0xDEAD_BEEF, now);
        assert!(sync.is_recent_hash(0xDEAD_BEEF, now + ECHO / 2));
        assert!(!sync.is_recent_hash(0xDEAD_BEEF, now + ECHO));

        // Out-of-band KIND_REF for PNG accepted when images=true.
        let blob = BlobRef {
            id: "0123456789abcdef".into(),
            mime: MIME_PNG.into(),
            size: 100_000,
        };
        let blob_bytes = blob.encode_json().unwrap().into_bytes();
        assert_eq!(
            sync.received(from_host(KIND_REF, 88, &blob_bytes), now),
            Received::Apply(ClipboardItem::BlobRef {
                reference: blob,
                compound_text: None,
            })
        );

        // KIND_FILE_CHUNK_REQ decoded cleanly when files=true.
        let chunk = FileChunkRequest {
            ticket: "0123456789abcdef0123456789abcdef".into(),
            id: "fedcba9876543210fedcba9876543210".into(),
            index: 0,
            offset: 0,
            length: 4096,
        };
        let chunk_bytes = chunk.encode_json().unwrap().into_bytes();
        assert_eq!(
            sync.received(from_host(KIND_FILE_CHUNK_REQ, 0, &chunk_bytes), now),
            Received::Apply(ClipboardItem::FileChunkRequest(chunk))
        );
    }

    #[test]
    fn compound_burst_echo_token_suppresses_both_echoed_frames() {
        let now = Instant::now();
        let mut sync = ClipboardSync::with_file_directions(true, true, true);
        let (t_pend, p_pend) = sync
            .prepare_local_compound("caption".into(), ClipboardItem::Png(b"orig".to_vec()), now)
            .unwrap();
        sync.confirm_local(&t_pend);
        sync.confirm_local(&p_pend);
        // Simulate a newer local copy or re-encoded PNG arriving before both echoes return.
        sync.last = Some(ClipboardItem::Text("newer".into()));
        assert_eq!(
            sync.received(from_host(KIND_TEXT, t_pend.token, b"caption"), now),
            Received::Nothing
        );
        assert_eq!(
            sync.received(from_host(KIND_PNG, p_pend.token, b"reencoded"), now),
            Received::Nothing
        );
    }
}
